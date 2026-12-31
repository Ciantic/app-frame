use appframe::db::DbDelete;
use appframe::db::DbInsert;
use appframe::db::DbModel;
use appframe::db::DbPatch;
use appframe::db::DbQuery;
use appframe::db::DbType;
use appframe::payload;
use uuid::Uuid;

#[payload]
#[derive(Copy, Hash, sqlx::Type, DbType)]
#[db(pgtype = "uuid")]
#[db(sqlite_type = "text")]
#[sqlx(transparent)]
pub struct EstateId(pub Uuid);

#[payload]
#[derive(Copy, Hash, sqlx::Type, DbType)]
#[db(pgtype = "uuid")]
#[db(sqlite_type = "text")]
#[sqlx(transparent)]
pub struct BuildingId(pub Uuid);

#[payload(skip(PartialEq))]
#[derive(sqlx::FromRow, DbModel, DbQuery, DbInsert, DbPatch, DbDelete)]
#[db(table = "estate")]
pub struct Estate {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    #[db(query_ops(eq, any))]
    pub id: EstateId,

    #[db(pgtype = "varchar")]
    #[db(sqlite_type = "text")]
    pub name: String,
}

#[payload(skip(PartialEq))]
#[derive(sqlx::FromRow, DbModel, DbQuery, DbInsert, DbPatch, DbDelete)]
#[db(table = "building")]
pub struct Building {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    #[db(query_ops(eq, any))]
    pub id: BuildingId,

    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    #[db(query_ops(eq, any))]
    #[db(foreign_key(table = "estate", column = "id"))]
    pub estate_id: EstateId,

    #[db(pgtype = "varchar")]
    #[db(sqlite_type = "text")]
    pub name: String,
}
