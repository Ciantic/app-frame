use appframe::crud::filter_values;
use appframe::crud::parse_query;
use appframe::db::DbModel;
use appframe::db::Filter;
use serde::Deserialize;
use serde::Serialize;
use uuid::Uuid;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, appframe::db::DbCodec,
)]
#[sqlx(transparent)]
pub struct WidgetId(pub Uuid);

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, appframe::db::DbCodec,
)]
#[sqlx(transparent)]
pub struct OwnerId(pub Uuid);

#[derive(Debug, Clone, Serialize, Deserialize, DbModel, appframe::db::DbQuery)]
#[db(table = "widget")]
pub struct Widget {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    #[db(query_ops(eq, any))]
    pub id: WidgetId,

    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    #[db(query_ops(eq, any))]
    pub owner_id: OwnerId,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    #[db(query_ops(eq))]
    pub name: String,
}

fn owner(value: u128) -> OwnerId {
    OwnerId(Uuid::from_u128(value))
}

fn widget() -> WidgetId {
    WidgetId(Uuid::from_u128(99))
}

#[test]
fn missing_filter_returns_none() {
    let query = Widget::query().filters([Widget::columns().name.eq("sample")]);

    assert_eq!(
        filter_values::<OwnerId>(query.filter_nodes(), "owner_id").unwrap(),
        None
    );
}

#[test]
fn eq_filter_returns_single_value() {
    let query = Widget::query().filters([Widget::columns().owner_id.eq(owner(1))]);

    assert_eq!(
        filter_values::<OwnerId>(query.filter_nodes(), "owner_id").unwrap(),
        Some(vec![owner(1)])
    );
}

#[test]
fn any_filter_returns_all_values() {
    let query = Widget::query().filters([Widget::columns().owner_id.any([owner(1), owner(2)])]);

    assert_eq!(
        filter_values::<OwnerId>(query.filter_nodes(), "owner_id").unwrap(),
        Some(vec![owner(1), owner(2)])
    );
}

#[test]
fn filter_under_or_is_rejected() {
    let query = Widget::query().filters([Filter::or([
        Widget::columns().owner_id.eq(owner(1)),
        Widget::columns().id.eq(widget()),
    ])]);

    assert!(filter_values::<OwnerId>(query.filter_nodes(), "owner_id").is_err());
}

#[test]
fn non_scope_operator_is_rejected() {
    let query = Widget::query().filters([Widget::columns().owner_id.is_null()]);

    assert!(filter_values::<OwnerId>(query.filter_nodes(), "owner_id").is_err());
}

#[test]
fn empty_any_filter_is_rejected() {
    let query = Widget::query().filters([Widget::columns().owner_id.any(Vec::<OwnerId>::new())]);

    assert!(filter_values::<OwnerId>(query.filter_nodes(), "owner_id").is_err());
}

#[test]
fn a_query_gets_the_default_limit() {
    let query = parse_query::<Widget>(None).unwrap();

    assert_eq!(query.limit_val(), Some(appframe::crud::DEFAULT_LIMIT));
}

#[test]
fn a_projection_is_accepted() {
    let query = parse_query::<Widget>(Some(r#"{"select":["id"]}"#)).unwrap();

    assert_eq!(query.select_cols(), Some(&["id".to_owned()][..]));
}

#[test]
fn base64_and_base64url_q_param_decode_to_json() {
    let raw = r#"{"select":["id"],"limit":5}"#;
    let b64 = "eyJzZWxlY3QiOlsiaWQiXSwibGltaXQiOjV9";
    let parsed = parse_query::<Widget>(Some(b64)).unwrap();
    assert_eq!(parsed, parse_query::<Widget>(Some(raw)).unwrap());

    let b64url = "eyJzZWxlY3QiOiBbImlkIl0sICJsaW1pdCI6IDV9";
    let parsed_url = parse_query::<Widget>(Some(b64url)).unwrap();
    assert_eq!(parsed_url.limit_val(), Some(5));
}
