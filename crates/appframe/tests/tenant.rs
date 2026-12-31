use appframe::db::DbDelete;
use appframe::db::DbInsert;
use appframe::db::DbModel;
use appframe::db::DbPatch;
use appframe::db::Model;
use appframe::db::WriteGuardRow;
use appframe::payload;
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
#[derive(DbModel, DbInsert, DbPatch, DbDelete)]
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

    #[db(version)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    #[db(pgdefault = "0")]
    #[db(sqlite_default = "0")]
    pub version: i64,
}

#[payload(skip(PartialEq))]
#[derive(DbModel, DbPatch, DbDelete)]
#[db(table = "membership")]
pub struct Membership {
    #[db(primary_key)]
    #[db(write_guard)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    pub tenant_id: TenantId,

    #[db(primary_key)]
    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub key: String,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub value: String,

    #[db(version)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    #[db(pgdefault = "0")]
    #[db(sqlite_default = "0")]
    pub version: i64,
}

fn id() -> WidgetId {
    WidgetId(Uuid::from_u128(1))
}

fn tenant() -> TenantId {
    TenantId(Uuid::from_u128(2))
}

#[test]
fn metadata_names_the_write_guard_columns() {
    let meta = Widget::meta();

    assert_eq!(meta.write_guards(), &["tenant_id"]);
}

#[test]
fn the_delete_token_carries_optional_write_guards() {
    let key = WidgetDelete {
        id: id(),
        tenant_id: Some(tenant()),
        version: 3,
    };

    assert!(key.write_guard("tenant_id").is_some());
    assert!(key.write_guard("other").is_none());

    let unguarded = WidgetDelete {
        id: id(),
        tenant_id: None,
        version: 3,
    };
    assert!(unguarded.write_guard("tenant_id").is_none());
}

#[test]
fn insert_carries_the_write_guard() {
    let insert = WidgetInsert::new(id(), tenant(), "sample");

    assert!(insert.write_guard("tenant_id").is_some());
}

#[cfg(feature = "postgres")]
#[test]
fn patch_with_write_guard_renders_a_predicate() {
    let patch = WidgetPatch::new(id(), 3)
        .set_tenant_id(tenant())
        .set_name("sample");
    let rendered = Widget::patch([patch])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered.sql,
        "UPDATE \"widget\" SET \"name\" = $1, \"version\" = \"version\" + 1 WHERE \"id\" = $2 AND \
         \"tenant_id\" = $3 AND \"version\" = $4 RETURNING \"id\", \"version\""
    );
    assert_eq!(
        rendered.values,
        vec![
            serde_json::json!("sample"),
            serde_json::json!(id()),
            serde_json::json!(tenant()),
            serde_json::json!(3),
        ]
    );
}

#[cfg(feature = "postgres")]
#[test]
fn patch_without_write_guard_omits_the_predicate() {
    let patch = WidgetPatch::new(id(), 3).set_name("sample");
    let rendered = Widget::patch([patch])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered.sql,
        "UPDATE \"widget\" SET \"name\" = $1, \"version\" = \"version\" + 1 WHERE \"id\" = $2 AND \
         \"version\" = $3 RETURNING \"id\", \"version\""
    );
    assert_eq!(
        rendered.values,
        vec![
            serde_json::json!("sample"),
            serde_json::json!(id()),
            serde_json::json!(3),
        ]
    );
}

#[cfg(feature = "postgres")]
#[test]
fn delete_with_write_guard_renders_a_predicate() {
    let key = WidgetDelete {
        id: id(),
        tenant_id: Some(tenant()),
        version: 3,
    };
    let rendered = Widget::delete([key])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered.sql,
        "DELETE FROM \"widget\" WHERE \"id\" = $1 AND \"tenant_id\" = $2 AND \"version\" = $3 \
         RETURNING \"id\""
    );
    assert_eq!(
        rendered.values,
        vec![
            serde_json::json!(id()),
            serde_json::json!(tenant()),
            serde_json::json!(3),
        ]
    );
}

#[cfg(feature = "postgres")]
#[test]
fn delete_without_write_guard_omits_the_predicate() {
    let key = WidgetDelete {
        id: id(),
        tenant_id: None,
        version: 3,
    };
    let rendered = Widget::delete([key])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered.sql,
        "DELETE FROM \"widget\" WHERE \"id\" = $1 AND \"version\" = $2 RETURNING \"id\""
    );
    assert_eq!(
        rendered.values,
        vec![serde_json::json!(id()), serde_json::json!(3)]
    );
}

#[cfg(feature = "postgres")]
#[test]
fn batch_patch_supports_mixed_write_guards() {
    let id1 = WidgetId(Uuid::from_u128(1));
    let id2 = WidgetId(Uuid::from_u128(2));
    let p1 = WidgetPatch::new(id1, 1)
        .set_tenant_id(tenant())
        .set_name("a");
    let p2 = WidgetPatch::new(id2, 2).set_name("b");
    let rendered = Widget::patch([p1, p2])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert!(
        rendered
            .sql
            .contains("(_v.\"wg_0\" IS NULL OR _t.\"tenant_id\" = _v.\"wg_0\")"),
        "{}",
        rendered.sql
    );
}

#[cfg(feature = "postgres")]
#[test]
fn batch_delete_supports_mixed_write_guards() {
    let k1 = WidgetDelete {
        id: WidgetId(Uuid::from_u128(1)),
        tenant_id: Some(tenant()),
        version: 1,
    };
    let k2 = WidgetDelete {
        id: WidgetId(Uuid::from_u128(2)),
        tenant_id: None,
        version: 2,
    };
    let rendered = Widget::delete([k1, k2])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert!(
        rendered
            .sql
            .contains("(_v.\"wg_0\" IS NULL OR _t.\"tenant_id\" = _v.\"wg_0\")"),
        "{}",
        rendered.sql
    );
}

#[cfg(feature = "postgres")]
#[test]
fn a_tenant_primary_key_is_not_rendered_twice() {
    let key = MembershipDelete {
        tenant_id: tenant(),
        key: "sample".to_owned(),
        version: 3,
    };
    let rendered = Membership::delete([key])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered.sql,
        "DELETE FROM \"membership\" WHERE \"tenant_id\" = $1 AND \"key\" = $2 AND \"version\" = \
         $3 RETURNING \"tenant_id\", \"key\""
    );
}

#[cfg(feature = "postgres")]
#[test]
fn a_tenant_primary_key_patch_does_not_repeat_the_predicate() {
    let patch = MembershipPatch::new(tenant(), "sample".to_owned(), 3).set_value("new");
    let rendered = Membership::patch([patch])
        .render(&appframe::db::Postgres)
        .unwrap();

    assert_eq!(
        rendered.sql,
        "UPDATE \"membership\" SET \"value\" = $1, \"version\" = \"version\" + 1 WHERE \
         \"tenant_id\" = $2 AND \"key\" = $3 AND \"version\" = $4 RETURNING \"tenant_id\", \
         \"key\", \"version\""
    );
}

#[payload(skip(PartialEq))]
#[derive(DbModel, DbInsert, DbPatch, DbDelete)]
#[db(table = "personal_note")]
pub struct PersonalNote {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    pub id: WidgetId,

    #[db(write_guard)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    pub tenant_id: TenantId,

    #[db(write_guard)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    pub user_id: Uuid,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub body: String,

    #[db(version)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    #[db(pgdefault = "0")]
    #[db(sqlite_default = "0")]
    pub version: i64,
}

#[cfg(feature = "postgres")]
#[test]
fn composite_write_guards_support_partial_and_full_predicates() {
    let user = Uuid::from_u128(99);
    assert_eq!(
        PersonalNote::meta().write_guards(),
        &["tenant_id", "user_id"]
    );

    let full = PersonalNotePatch::new(id(), 1)
        .set_tenant_id(tenant())
        .set_user_id(user)
        .set_body("hi");
    assert!(full.write_guard("tenant_id").is_some());
    assert!(full.write_guard("user_id").is_some());
    let rendered = PersonalNote::patch([full])
        .render(&appframe::db::Postgres)
        .unwrap();
    assert_eq!(
        rendered.sql,
        "UPDATE \"personal_note\" SET \"body\" = $1, \"version\" = \"version\" + 1 WHERE \"id\" = \
         $2 AND \"tenant_id\" = $3 AND \"user_id\" = $4 AND \"version\" = $5 RETURNING \"id\", \
         \"version\""
    );

    let tenant_only = PersonalNotePatch::new(id(), 1)
        .set_tenant_id(tenant())
        .set_body("hi");
    assert!(tenant_only.write_guard("tenant_id").is_some());
    assert!(tenant_only.write_guard("user_id").is_none());
    let rendered = PersonalNote::patch([tenant_only])
        .render(&appframe::db::Postgres)
        .unwrap();
    assert_eq!(
        rendered.sql,
        "UPDATE \"personal_note\" SET \"body\" = $1, \"version\" = \"version\" + 1 WHERE \"id\" = \
         $2 AND \"tenant_id\" = $3 AND \"version\" = $4 RETURNING \"id\", \"version\""
    );
}

#[payload(skip(PartialEq))]
#[derive(DbModel, DbInsert, DbPatch, appframe::db::DbMerge, DbDelete)]
#[db(table = "scoped_device")]
pub struct ScopedDevice {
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

    #[db(version)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    #[db(pgdefault = "0")]
    #[db(sqlite_default = "0")]
    pub version: i64,
}

#[test]
fn nullable_write_guard_row_returns_none_when_unset() {
    let space = TenantId(Uuid::from_u128(10));
    let insert = ScopedDeviceInsert::new(id(), "sensor").set_space_id(space);
    assert!(insert.write_guard("space_id").is_some());
    assert!(insert.write_guard("estate_id").is_none());

    let model = ScopedDevice {
        id: id(),
        space_id: Some(space),
        estate_id: None,
        name: "sensor".to_owned(),
        version: 1,
    };

    let patch = model.empty_patch().set_name("renamed");
    assert_eq!(patch.space_id, Some(space));
    assert_eq!(patch.estate_id, None);
    assert!(patch.write_guard("space_id").is_some());
    assert!(patch.write_guard("estate_id").is_none());

    let merge = model.to_merge();
    assert_eq!(merge.space_id, Some(space));
    assert_eq!(merge.estate_id, None);
    assert!(merge.write_guard("space_id").is_some());
    assert!(merge.write_guard("estate_id").is_none());

    let delete = model.to_delete();
    assert_eq!(delete.space_id, Some(space));
    assert_eq!(delete.estate_id, None);
    assert!(delete.write_guard("space_id").is_some());
    assert!(delete.write_guard("estate_id").is_none());
}

#[cfg(feature = "postgres")]
#[test]
fn nullable_write_guard_patch_and_delete_render_predicates_when_present() {
    let space = TenantId(Uuid::from_u128(10));
    let p_guarded = ScopedDevicePatch::new(id(), 2)
        .set_space_id(space)
        .set_name("renamed");
    let rendered = ScopedDevice::patch([p_guarded])
        .render(&appframe::db::Postgres)
        .unwrap();
    assert_eq!(
        rendered.sql,
        "UPDATE \"scoped_device\" SET \"name\" = $1, \"version\" = \"version\" + 1 WHERE \"id\" = \
         $2 AND \"space_id\" = $3 AND \"version\" = $4 RETURNING \"id\", \"version\""
    );

    let p_unguarded = ScopedDevicePatch::new(WidgetId(Uuid::from_u128(2)), 2).set_name("other");
    let batch = ScopedDevice::patch([
        ScopedDevicePatch::new(id(), 2)
            .set_space_id(space)
            .set_name("renamed"),
        p_unguarded,
    ])
    .render(&appframe::db::Postgres)
    .unwrap();
    assert!(
        batch
            .sql
            .contains("(_v.\"wg_0\" IS NULL OR _t.\"space_id\" = _v.\"wg_0\")"),
        "{}",
        batch.sql
    );
    assert!(!batch.sql.contains("\"estate_id\""), "{}", batch.sql);

    let d1 = ScopedDeviceDelete {
        id: id(),
        space_id: Some(space),
        estate_id: None,
        version: 2,
    };
    let d2 = ScopedDeviceDelete {
        id: WidgetId(Uuid::from_u128(2)),
        space_id: None,
        estate_id: None,
        version: 2,
    };
    let rendered = ScopedDevice::delete([d1, d2])
        .render(&appframe::db::Postgres)
        .unwrap();
    assert!(
        rendered
            .sql
            .contains("(_v.\"wg_0\" IS NULL OR _t.\"space_id\" = _v.\"wg_0\")"),
        "{}",
        rendered.sql
    );
    assert!(!rendered.sql.contains("\"estate_id\""), "{}", rendered.sql);
}

#[cfg(feature = "sqlite")]
#[test]
fn sqlite_nullable_write_guard_patch_and_delete_render_predicates_when_present() {
    let space = TenantId(Uuid::from_u128(10));
    let patch = ScopedDevicePatch::new(id(), 2)
        .set_space_id(space)
        .set_name("renamed");
    let rendered = ScopedDevice::patch([patch])
        .render(&appframe::db::Sqlite)
        .unwrap();
    assert_eq!(
        rendered[0].sql,
        "UPDATE \"scoped_device\" SET \"name\" = ?, \"version\" = \"version\" + 1 WHERE \"id\" = \
         ? AND \"space_id\" = ? AND \"version\" = ? RETURNING \"id\", \"version\""
    );

    let delete = ScopedDeviceDelete {
        id: id(),
        space_id: None,
        estate_id: Some(space),
        version: 2,
    };
    let rendered = ScopedDevice::delete([delete])
        .render(&appframe::db::Sqlite)
        .unwrap();
    assert_eq!(
        rendered[0].sql,
        "DELETE FROM \"scoped_device\" WHERE \"id\" = ? AND \"estate_id\" = ? AND \"version\" = ? \
         RETURNING \"id\""
    );
}
