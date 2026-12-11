use dbkit::DbModel;

#[derive(DbModel)]
#[db(table = "bad_array_op")]
struct BadArrayOp {
    #[db(primary_key, pgtype = "uuid")]
    id: uuid::Uuid,

    #[db(pgtype = "text[]")]
    #[db(query_ops(any))]
    tags: Vec<String>,
}

fn main() {}
