use dbkit::DbModel;
use dbkit::DbProjection;

#[derive(DbModel)]
#[db(table = "proj_orders")]
struct ProjOrder {
    #[db(primary_key, pgtype = "uuid")]
    id: uuid::Uuid,

    #[db(pgtype = "int8")]
    total: i64,
}

#[derive(DbProjection)]
#[db(model = ProjOrder)]
struct BadOrderDto {
    id: uuid::Uuid,
    missing_field: String,
}

fn main() {}
