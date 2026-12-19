use appframe::db::DbModel;
use appframe::db::DbQuery;
use appframe::db::DbType;
use appframe::db::Selected;
use chrono::DateTime;
use chrono::Utc;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, sqlx::Type, DbType)]
#[sqlx(transparent)]
#[db(pgtype = "uuid")]
#[db(sqlite_type = "text")]
struct OrderId(pub Uuid);

#[derive(DbModel, DbQuery)]
#[expect(dead_code, reason = "the fields exist only to derive the metadata")]
#[db(table = "orders")]
struct Order {
    #[db(primary_key)]
    id: OrderId,

    #[db(pgtype = "varchar(20)")]
    #[db(sqlite_type = "text")]
    status: String,

    #[db(pgtype = "int8")]
    #[db(sqlite_type = "integer")]
    total: i64,

    #[db(pgtype = "bool")]
    #[db(sqlite_type = "integer")]
    vip: bool,

    #[db(pgtype = "text[]")]
    #[db(sqlite_type = "text")]
    tags: Vec<String>,

    #[db(pgtype = "timestamptz")]
    #[db(sqlite_type = "text")]
    deleted_at: Option<DateTime<Utc>>,

    #[db(created_at, pgtype = "timestamptz", pgdefault = "now()")]
    #[db(sqlite_type = "text")]
    #[db(sqlite_default = appframe::db::SQLITE_NOW_EXPR)]
    created_at: DateTime<Utc>,
}

#[test]
fn every_column_becomes_a_selected_field() {
    let row = OrderSelect {
        id: Selected::Set(OrderId(Uuid::nil())),
        status: Selected::Absent,
        total: Selected::Set(7),
        vip: Selected::Absent,
        tags: Selected::Absent,
        deleted_at: Selected::Set(None),
        created_at: Selected::Absent,
        included: appframe::db::IncludedMap::new(),
    };

    assert_eq!(
        serde_json::to_string(&row).unwrap(),
        r#"{"id":"00000000-0000-0000-0000-000000000000","total":7,"deleted_at":null}"#
    );
}

#[test]
fn a_selected_null_is_not_an_absent_column() {
    let cleared = OrderSelect {
        id: Selected::Absent,
        status: Selected::Absent,
        total: Selected::Absent,
        vip: Selected::Absent,
        tags: Selected::Absent,
        deleted_at: Selected::Set(None),
        created_at: Selected::Absent,
        included: appframe::db::IncludedMap::new(),
    };
    let unselected = OrderSelect {
        deleted_at: Selected::Absent,
        ..OrderSelect {
            id: Selected::Absent,
            status: Selected::Absent,
            total: Selected::Absent,
            vip: Selected::Absent,
            tags: Selected::Absent,
            deleted_at: Selected::Absent,
            created_at: Selected::Absent,
            included: appframe::db::IncludedMap::new(),
        }
    };

    assert_eq!(
        serde_json::to_string(&cleared).unwrap(),
        r#"{"deleted_at":null}"#
    );
    assert_eq!(serde_json::to_string(&unselected).unwrap(), "{}");
}

#[derive(DbModel, DbQuery)]
#[expect(dead_code, reason = "the fields exist only to derive the metadata")]
#[db(fragment)]
struct Size {
    #[db(pgtype = "int4")]
    #[db(sqlite_type = "integer")]
    width: i32,

    #[db(pgtype = "int4")]
    #[db(sqlite_type = "integer")]
    height: i32,
}

#[derive(DbModel, DbQuery)]
#[expect(dead_code, reason = "the fields exist only to derive the metadata")]
#[db(table = "frame")]
struct Frame {
    #[db(primary_key, pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,

    #[db(flatten)]
    size: Size,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    label: String,
}

#[test]
fn a_row_round_trips_and_missing_keys_are_absent() {
    let json = r#"{"id":"00000000-0000-0000-0000-000000000000","total":7,"deleted_at":null}"#;
    let row: OrderSelect = serde_json::from_str(json).unwrap();

    assert_eq!(row.total, Selected::Set(7));
    assert_eq!(row.deleted_at, Selected::Set(None));
    assert!(row.status.is_absent());
    assert_eq!(serde_json::to_string(&row).unwrap(), json);
}

#[test]
fn an_empty_projection_reads_as_an_empty_row() {
    let row: OrderSelect = serde_json::from_str("{}").unwrap();

    assert!(::appframe::db::SelectRow::is_empty(&row));
    assert!(row.id.is_absent());
}

#[test]
fn a_null_for_a_non_nullable_column_is_rejected() {
    // The column cannot hold `NULL`, so neither can the decoded row.
    assert!(serde_json::from_str::<OrderSelect>(r#"{"total":null}"#).is_err());
}

#[test]
fn an_unselected_fragment_writes_nothing() {
    let row: FrameSelect = serde_json::from_str(r#"{"label":"frame"}"#).unwrap();

    assert!(::appframe::db::SelectRow::is_empty(&row.size));
    assert_eq!(serde_json::to_string(&row).unwrap(), r#"{"label":"frame"}"#);
}

#[test]
fn a_flattened_field_nests_its_select_type() {
    let row = FrameSelect {
        id: Selected::Absent,
        size: SizeSelect {
            width: Selected::Set(3),
            height: Selected::Absent,
            included: appframe::db::IncludedMap::new(),
        },
        label: Selected::Set("frame".to_owned()),
        included: appframe::db::IncludedMap::new(),
    };

    assert_eq!(
        serde_json::to_string(&row).unwrap(),
        r#"{"size":{"width":3},"label":"frame"}"#
    );
}
