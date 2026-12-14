//! Compile-time capability, type-safety, and projection checks without spawning nested `cargo` builds.

use chrono::DateTime;
use chrono::Utc;
use dbkit::Cardinality;
use dbkit::ColumnRef;
use dbkit::DbModel;
use dbkit::DbProjection;
use dbkit::DbQuery;
use dbkit::DbType;
use dbkit::HasBetween;
use dbkit::HasContains;
use dbkit::HasEq;
use dbkit::HasGte;
use dbkit::HasLike;
use dbkit::HasLt;
use dbkit::HasOrder;
use dbkit::QueryProjection;
use dbkit::Relation;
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
    pub id: Uuid,

    #[db(pgtype = "varchar(20)")]
    #[db(query_ops(eq, any))]
    #[db(orderable)]
    pub status: String,

    #[db(pgtype = "int8")]
    #[db(query_ops(gte, lt))]
    pub total: i64,

    #[db(pgtype = "bool")]
    #[db(query_ops(eq))]
    pub vip: bool,

    #[db(pgtype = "text[]")]
    #[db(query_ops(contains))]
    pub tags: Vec<String>,

    #[db(pgtype = "timestamptz")]
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, DbType)]
#[db(pgtype = "uuid")]
pub struct WidgetId(pub Uuid);

#[derive(DbModel, DbQuery)]
#[db(table = "order_items")]
pub struct OrderItem {
    #[db(primary_key, pgtype = "uuid")]
    pub id: Uuid,

    #[db(pgtype = "uuid")]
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
    assert_eq!(WidgetId::PG_DEFAULT, None);
    assert_eq!(ORDER_ITEMS.cardinality, Cardinality::Many);
    assert_eq!(<OrderDto as QueryProjection<Order>>::select_cols(), &["id"]);
    assert_eq!(
        <OrderDto as QueryProjection<Order>>::relation_names(),
        &["items"]
    );
}
