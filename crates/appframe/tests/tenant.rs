use appframe::db::DbDelete;
use appframe::db::DbInsert;
use appframe::db::DbModel;
use appframe::db::DbPatch;
use appframe::db::Model;
use appframe::db::WriteGuardRow;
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

#[derive(Debug, Clone, Serialize, Deserialize, DbModel, DbInsert, DbPatch, DbDelete)]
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

#[derive(Debug, Clone, Serialize, Deserialize, DbModel, DbPatch, DbDelete)]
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

#[derive(Debug, Clone, Serialize, Deserialize, DbModel, DbInsert, DbPatch, DbDelete)]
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
