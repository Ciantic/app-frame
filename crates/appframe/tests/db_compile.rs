//! Compile-time capability, type-safety, and projection checks without spawning nested `cargo` builds.

use appframe::db::ArrayElement;
use appframe::db::Cardinality;
use appframe::db::ColumnRef;
use appframe::db::DbCodec;
use appframe::db::DbJson;
use appframe::db::DbModel;
use appframe::db::DbProjection;
use appframe::db::DbQuery;
use appframe::db::DbType;
use appframe::db::HasBetween;
use appframe::db::HasContains;
use appframe::db::HasEq;
use appframe::db::HasGte;
use appframe::db::HasLike;
use appframe::db::HasLt;
use appframe::db::HasOrder;
use appframe::db::Json;
use appframe::db::QueryProjection;
use appframe::db::Relation;
use appframe::db::ScalarKind;
use appframe::db::ValueKind;
use appframe::schema::Schema;
use appframe::validation::Validate;
use chrono::DateTime;
use chrono::Utc;
use std::collections::BTreeMap;
use uuid::Uuid;

macro_rules! assert_not_impl {
    ($ty:ty: $($trait:path),+ $(,)?) => {
        $(
            const _: () = {
                trait Ambiguous<A> {
                    fn item() {}
                }
                impl<T: ?Sized> Ambiguous<()> for T {}
                struct Marker;
                impl<T: ?Sized + $trait> Ambiguous<Marker> for T {}
                fn check<T: ?Sized>() {
                    <T as Ambiguous<_>>::item();
                }
                let _ = check::<$ty>;
            };
        )+
    };
}

macro_rules! assert_impl {
    ($ty:ty: $($trait:path),+ $(,)?) => {
        const _: () = {
            fn check<T: ?Sized $(+ $trait)+>() {}
            let _ = check::<$ty>;
        };
    };
}

#[derive(DbModel, DbQuery)]
#[db(table = "orders")]
pub struct Order {
    #[db(primary_key, pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    pub id: Uuid,

    #[db(pgtype = "varchar(20)")]
    #[db(sqlite_type = "text")]
    #[db(query_ops(eq, any))]
    #[db(orderable)]
    pub status: String,

    #[db(pgtype = "int8")]
    #[db(sqlite_type = "integer")]
    #[db(query_ops(gte, lt))]
    pub total: i64,

    #[db(pgtype = "bool")]
    #[db(sqlite_type = "integer")]
    #[db(query_ops(eq))]
    pub vip: bool,

    #[db(pgtype = "text[]")]
    #[db(sqlite_type = "text")]
    #[db(query_ops(contains))]
    pub tags: Vec<String>,

    #[db(pgtype = "timestamptz")]
    #[db(sqlite_type = "text")]
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, DbType)]
#[db(pgtype = "uuid")]
#[db(sqlite_type = "text")]
pub struct WidgetId(pub Uuid);

#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Schema, Validate, DbJson,
)]
pub struct JsonPayload {
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Schema, DbJson)]
#[db(pgtype = "json")]
#[db(default_sql(
    postgres = "'{\"kind\":\"idle\"}'::json",
    sqlite = "'{\"kind\":\"idle\"}'"
))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JsonStatus {
    Idle,
    Active { step: i32 },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, DbJson)]
pub struct GenericJson<T> {
    pub inner: T,
}

#[derive(DbModel, DbQuery)]
#[db(table = "json_compile_items")]
pub struct JsonCompileItem {
    #[db(primary_key, pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    pub id: Uuid,

    #[db(query_ops(eq, any))]
    pub payload: JsonPayload,

    pub status: JsonStatus,

    pub metadata: Json<BTreeMap<String, String>>,
}

assert_impl!(JsonPayload: DbType, DbCodec, ArrayElement, Schema, Validate);
assert_impl!(JsonStatus: DbType, DbCodec, ArrayElement, Schema);
assert_impl!(GenericJson<String>: DbType, DbCodec, ArrayElement);
assert_impl!(Json<JsonPayload>: DbType, DbCodec, ArrayElement, Schema, Validate);
assert_impl!(Json<BTreeMap<String, String>>: DbType, DbCodec, ArrayElement, Schema);
assert_impl!(JsonCompileItemPayloadTag: HasEq<JsonCompileItemColumn>);
assert_not_impl!(
    JsonCompileItemPayloadTag:
    HasGte<JsonCompileItemColumn>,
    HasLike<JsonCompileItemColumn>,
    HasBetween<JsonCompileItemColumn>,
    HasOrder<JsonCompileItemColumn>,
);

#[test]
fn db_json_type_metadata_and_overrides() {
    assert_eq!(JsonPayload::SQL_TYPE.postgres, "jsonb");
    assert_eq!(JsonPayload::SQL_TYPE.sqlite, "text");
    assert_eq!(JsonPayload::DEFAULT_SQL, None);
    assert_eq!(JsonPayload::VALUE_KIND, ValueKind::Scalar(ScalarKind::Json));

    assert_eq!(JsonStatus::SQL_TYPE.postgres, "json");
    assert_eq!(JsonStatus::SQL_TYPE.sqlite, "text");
    assert_eq!(
        JsonStatus::DEFAULT_SQL.map(|d| d.postgres),
        Some("'{\"kind\":\"idle\"}'::json")
    );
    assert_eq!(
        JsonStatus::DEFAULT_SQL.map(|d| d.sqlite),
        Some("'{\"kind\":\"idle\"}'")
    );

    assert_eq!(
        <Json<BTreeMap<String, String>> as DbType>::SQL_TYPE.postgres,
        "jsonb"
    );
    assert_eq!(
        <Json<BTreeMap<String, String>> as DbType>::SQL_TYPE.sqlite,
        "text"
    );
    assert_eq!(
        <Json<BTreeMap<String, String>> as DbType>::DEFAULT_SQL,
        None
    );
}

#[derive(DbModel, DbQuery)]
#[db(table = "order_items")]
pub struct OrderItem {
    #[db(primary_key, pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    pub id: Uuid,

    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    pub order_id: Uuid,
}

const ORDER_ITEMS: Relation<Order, OrderItem> =
    Relation::new("items", Cardinality::Many, &["id"], &["order_id"]);

#[derive(DbProjection)]
#[allow(dead_code)]
#[db(model = OrderItem)]
struct OrderItemDto {
    id: Uuid,
}

#[derive(DbProjection)]
#[allow(dead_code)]
#[db(model = Order)]
struct OrderDto {
    id: Uuid,
    #[db(relation = ORDER_ITEMS)]
    items: Vec<OrderItemDto>,
}

assert_not_impl!(
    OrderTotalTag:
    HasBetween<OrderColumn>,
    HasLike<OrderColumn>,
    HasOrder<OrderColumn>,
);
assert_not_impl!(OrderTagsTag: HasEq<OrderColumn>);

assert_impl!(OrderTotalTag: HasGte<OrderColumn>, HasLt<OrderColumn>);
assert_impl!(OrderTagsTag: HasContains<OrderColumn>);
assert_impl!(OrderStatusTag: HasOrder<OrderColumn>);

#[test]
fn column_handles_and_projections_enforce_capabilities_and_types() {
    let c = Order::columns();
    let _: ColumnRef<OrderTotalTag, OrderColumn, i64> = c.total;
    assert_eq!(WidgetId::DEFAULT_SQL, None);
    assert_eq!(ORDER_ITEMS.cardinality, Cardinality::Many);
    assert_eq!(<OrderDto as QueryProjection<Order>>::select_cols(), &["id"]);
    assert_eq!(
        <OrderDto as QueryProjection<Order>>::relation_names(),
        &["items"]
    );
}

#[cfg(feature = "sqlite")]
const _: () = {
    use appframe::db::DeleteKey;
    use appframe::db::DeleteQuery;
    use appframe::db::MergeQuery;
    use appframe::db::MergeRow;
    use appframe::db::PatchQuery;
    use appframe::db::PatchRow;
    use appframe::db::SqliteDb;

    #[expect(dead_code, reason = "compile-time check for dual-backend builds")]
    async fn sqlite_needs_only_generic_rows<P: PatchRow, M: MergeRow, K: DeleteKey>(
        db: &SqliteDb,
        patch: PatchQuery<P>,
        merge: MergeQuery<M>,
        delete: DeleteQuery<K>,
    ) where
        P::Model: appframe::db::Table<appframe::db::Sqlite>,
        M::Model: appframe::db::Table<appframe::db::Sqlite>,
        K::Model: appframe::db::Table<appframe::db::Sqlite>,
    {
        let _ = patch.execute(db).await;
        let _ = merge.execute(db).await;
        let _ = delete.execute(db).await;
    }
};
