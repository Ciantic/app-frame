use dbkit::Cardinality;
use dbkit::DbModel;
use dbkit::DbProjection;
use dbkit::Relation;

#[derive(DbModel)]
#[db(table = "proj_orders")]
struct ProjOrder {
    #[db(primary_key, pgtype = "uuid")]
    id: uuid::Uuid,
}

#[derive(DbModel)]
#[db(table = "proj_items")]
struct ProjItem {
    #[db(primary_key, pgtype = "uuid")]
    id: uuid::Uuid,
    #[db(pgtype = "uuid")]
    order_id: uuid::Uuid,
}

const ORDER_ITEMS: Relation<ProjOrder, ProjItem> =
    Relation::new("items", Cardinality::Many, &["id"], &["order_id"]);

#[derive(DbProjection)]
#[db(model = ProjItem)]
struct ItemDto {
    id: uuid::Uuid,
}

#[derive(DbProjection)]
#[db(model = ProjOrder)]
struct BadCardDto {
    id: uuid::Uuid,
    #[db(relation = ORDER_ITEMS)]
    items: ItemDto,
}

fn main() {}
