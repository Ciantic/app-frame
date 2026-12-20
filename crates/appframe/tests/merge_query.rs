use appframe::db::DbMerge;
use appframe::db::DbModel;
use appframe::db::MergeError;
use appframe::db::MergeLimits;
use appframe::db::Patch;
use chrono::DateTime;
use chrono::Utc;
use serde::Deserialize;
use serde::Serialize;
use uuid::Uuid;

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    sqlx::Type,
    garde::Validate,
    appframe::db::DbCodec,
)]
#[sqlx(transparent)]
pub struct WidgetId(#[garde(skip)] pub Uuid);

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    sqlx::Type,
    garde::Validate,
    appframe::db::DbCodec,
)]
#[sqlx(transparent)]
pub struct TenantId(#[garde(skip)] pub Uuid);

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow, DbModel, DbMerge)]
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

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow, DbModel, DbMerge)]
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
