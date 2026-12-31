use appframe::db::DbMerge;
use appframe::db::DbModel;
use appframe::db::MergeError;
use appframe::db::MergeLimits;
use appframe::db::Patch;
use appframe::payload;
use chrono::DateTime;
use chrono::Utc;
use uuid::Uuid;

#[payload]
#[derive(Copy, sqlx::Type, appframe::db::DbCodec)]
#[sqlx(transparent)]
pub struct WidgetId(pub Uuid);

#[payload]
#[derive(Copy, sqlx::Type, appframe::db::DbCodec)]
#[sqlx(transparent)]
pub struct TenantId(pub Uuid);

#[payload(skip(PartialEq))]
#[derive(sqlx::FromRow, DbModel, DbMerge)]
#[db(table = "widget")]
pub struct Widget {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    pub id: WidgetId,

    #[db(write_guard)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    pub tenant_id: TenantId,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub name: String,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub note: Option<String>,

    #[db(pgtype = "text[]")]
    #[db(sqlite_type = "text")]
    pub tags: Vec<String>,

    #[db(created_at)]
    #[db(pgtype = "timestamptz")]
    #[db(sqlite_type = "text")]
    #[db(pgdefault = "now()")]
    #[db(sqlite_default = appframe::db::SQLITE_NOW_EXPR)]
    pub created_at: DateTime<Utc>,

    #[db(updated_at)]
    #[db(pgtype = "timestamptz")]
    #[db(sqlite_type = "text")]
    #[db(pgdefault = "now()")]
    #[db(sqlite_default = appframe::db::SQLITE_NOW_EXPR)]
    pub updated_at: DateTime<Utc>,

    #[db(version)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    #[db(pgdefault = "0")]
    #[db(sqlite_default = "0")]
    pub version: i64,
}

#[payload(skip(PartialEq))]
#[derive(sqlx::FromRow, DbModel, DbMerge)]
#[db(table = "translation")]
pub struct Translation {
    #[db(primary_key)]
    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub lang: String,

    #[db(primary_key)]
    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub key: String,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub value: String,
}

fn id(n: u128) -> WidgetId {
    WidgetId(Uuid::from_u128(n))
}

fn tenant(n: u128) -> TenantId {
    TenantId(Uuid::from_u128(n))
}

#[cfg(feature = "postgres")]
#[test]
fn versioned_tenant_merge_renders_expected_sql() {
    let entry = WidgetMerge {
        id: id(1),
        tenant_id: tenant(10),
        name: "Alpha".to_owned(),
        note: None,
        tags: vec!["a".to_owned(), "b".to_owned()],
        created_at: Patch::Absent,
        updated_at: Patch::Absent,
        version: None,
    };

    let rendered = Widget::merge([entry])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert!(rendered.sql.contains("MERGE INTO \"widget\" AS _t"));
    assert!(
        rendered
            .sql
            .contains("ON _t.\"id\" = _v.\"k_0\" WHEN MATCHED AND _t.\"tenant_id\" = _v.\"wg_0\"")
    );
    assert!(
        rendered
            .sql
            .contains("AND _v.\"ver\" IS NOT NULL AND _t.\"version\" = _v.\"ver\"")
    );
    assert!(
        rendered
            .sql
            .contains("WHEN NOT MATCHED AND _v.\"ver\" IS NULL THEN INSERT")
    );
    assert!(
        rendered
            .sql
            .contains("\"tags\" = _v.\"v_2\"::text[], \"updated_at\" = now()")
    );
    assert!(
        rendered
            .sql
            .contains("RETURNING merge_action() AS \"_merge_action\", _t.\"id\", _t.\"version\"")
    );
}

#[cfg(feature = "postgres")]
#[test]
fn unversioned_composite_key_merge_renders_without_version_guards() {
    let entry = TranslationMerge {
        lang: "en".to_owned(),
        key: "hello".to_owned(),
        value: "Hello!".to_owned(),
    };

    let rendered = Translation::merge([entry])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert!(rendered.sql.contains(
        "ON _t.\"lang\" = _v.\"k_0\" AND _t.\"key\" = _v.\"k_1\" WHEN MATCHED THEN UPDATE SET"
    ));
    assert!(
        rendered
            .sql
            .contains("WHEN NOT MATCHED THEN INSERT (\"lang\", \"key\", \"value\")")
    );
    assert!(
        rendered
            .sql
            .contains("RETURNING merge_action() AS \"_merge_action\", _t.\"lang\", _t.\"key\"")
    );
}

#[test]
fn preconditions_reject_empty_oversized_and_duplicate_batches() {
    #[cfg(feature = "postgres")]
    let dialect = appframe::db::Postgres;
    #[cfg(all(not(feature = "postgres"), feature = "sqlite"))]
    let dialect = appframe::db::Sqlite;

    let empty_err = Widget::merge([]).render(&dialect).unwrap_err();
    assert!(matches!(empty_err, MergeError::EmptyBatch), "{empty_err}");

    let entry = WidgetMerge {
        id: id(1),
        tenant_id: tenant(10),
        name: "Alpha".to_owned(),
        note: None,
        tags: vec![],
        created_at: Patch::Absent,
        updated_at: Patch::Absent,
        version: None,
    };

    let dup_err = Widget::merge([entry.clone(), entry.clone()])
        .render(&dialect)
        .unwrap_err();
    assert!(
        matches!(dup_err, MergeError::DuplicateKey { .. }),
        "{dup_err}"
    );

    let big_err = Widget::merge([entry])
        .with_limits(MergeLimits { max_batch_size: 0 })
        .render(&dialect)
        .unwrap_err();
    assert!(
        matches!(big_err, MergeError::BatchTooLarge { actual: 1, max: 0 }),
        "{big_err}"
    );
}

#[cfg(feature = "sqlite")]
#[test]
fn sqlite_plans_conditional_insert_for_unversioned_merge() {
    let entry = TranslationMerge {
        lang: "en".to_owned(),
        key: "hello".to_owned(),
        value: "Hello!".to_owned(),
    };
    let plan = Translation::merge([entry])
        .render(&appframe::db::Sqlite)
        .unwrap();
    let [appframe::db::MergeStep::UpdateOrInsert { update, insert }] = plan.as_slice() else {
        panic!("{plan:?}")
    };
    assert!(update.sql.starts_with("UPDATE "));
    assert!(insert.sql.starts_with("INSERT "));
    assert_eq!(insert.values.len(), 3);
}

#[payload(skip(PartialEq))]
#[derive(sqlx::FromRow, DbModel, DbMerge)]
#[db(table = "device")]
pub struct Device {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    pub id: WidgetId,

    #[db(write_guard)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    pub space_id: Option<TenantId>,

    #[db(write_guard)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    pub estate_id: Option<TenantId>,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub name: String,
}

#[cfg(feature = "postgres")]
#[test]
fn postgres_nullable_write_guards_use_is_not_distinct_from_and_skip_update_set() {
    let entry = DeviceMerge {
        id: id(1),
        space_id: Some(tenant(10)),
        estate_id: None,
        name: "Sensor".to_owned(),
    };
    let rendered = Device::merge([entry])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert!(
        rendered.sql.contains(
            "ON _t.\"id\" = _v.\"k_0\" WHEN MATCHED AND _t.\"space_id\" IS NOT DISTINCT FROM \
             _v.\"wg_0\" AND _t.\"estate_id\" IS NOT DISTINCT FROM _v.\"wg_1\" THEN UPDATE SET \
             \"name\" = _v.\"v_0\""
        ),
        "{}",
        rendered.sql
    );
    assert!(
        rendered.sql.contains(
            "WHEN NOT MATCHED THEN INSERT (\"id\", \"space_id\", \"estate_id\", \"name\") VALUES \
             (_v.\"k_0\", _v.\"wg_0\", _v.\"wg_1\", _v.\"v_0\")"
        ),
        "{}",
        rendered.sql
    );
}

#[cfg(feature = "sqlite")]
#[test]
fn sqlite_nullable_write_guards_use_is_operator_and_bind_null_on_insert() {
    let entry = DeviceMerge {
        id: id(1),
        space_id: Some(tenant(10)),
        estate_id: None,
        name: "Sensor".to_owned(),
    };
    let plan = Device::merge([entry])
        .render(&appframe::db::Sqlite)
        .unwrap();
    let [appframe::db::MergeStep::UpdateOrInsert { update, insert }] = plan.as_slice() else {
        panic!("{plan:?}")
    };

    assert_eq!(
        update.sql,
        "UPDATE \"device\" SET \"name\" = ? WHERE \"id\" = ? AND \"space_id\" IS ? AND \
         \"estate_id\" IS ? RETURNING \"id\""
    );
    assert_eq!(
        insert.sql,
        "INSERT INTO \"device\" (\"id\", \"space_id\", \"estate_id\", \"name\") VALUES (?, ?, ?, \
         ?) ON CONFLICT(\"id\") DO NOTHING RETURNING \"id\""
    );
    assert_eq!(
        insert.values,
        vec![
            serde_json::json!(id(1)),
            serde_json::json!(tenant(10)),
            serde_json::Value::Null,
            serde_json::json!("Sensor"),
        ]
    );
}

#[test]
fn nullable_write_guard_merge_json_omits_none_and_accepts_omitted_or_null() {
    let entry = DeviceMerge {
        id: id(1),
        space_id: Some(tenant(10)),
        estate_id: None,
        name: "Sensor".to_owned(),
    };
    let json = serde_json::to_value(&entry).unwrap();
    assert!(json.get("space_id").is_some());
    assert!(json.get("estate_id").is_none());

    let from_omitted: DeviceMerge = serde_json::from_value(json).unwrap();
    assert_eq!(from_omitted.space_id, Some(tenant(10)));
    assert_eq!(from_omitted.estate_id, None);

    let from_null: DeviceMerge = serde_json::from_value(serde_json::json!({
        "id": id(1),
        "space_id": null,
        "estate_id": tenant(20),
        "name": "Sensor"
    }))
    .unwrap();
    assert_eq!(from_null.space_id, None);
    assert_eq!(from_null.estate_id, Some(tenant(20)));
}
