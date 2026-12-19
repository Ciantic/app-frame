use appframe::db::DbDelete;
use appframe::db::DbInsert;
use appframe::db::DbModel;
use appframe::db::DbPatch;
use appframe::db::DbQuery;
use appframe::db::DbType;
use serde::Deserialize;
use serde::Serialize;
use uuid::Uuid;

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    sqlx::Type,
    garde::Validate,
    DbType,
)]
#[db(pgtype = "uuid")]
#[db(sqlite_type = "text")]
#[sqlx(transparent)]
pub struct EstateId(#[garde(skip)] pub Uuid);

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    sqlx::Type,
    garde::Validate,
    DbType,
)]
#[db(pgtype = "uuid")]
#[db(sqlite_type = "text")]
#[sqlx(transparent)]
pub struct BuildingId(#[garde(skip)] pub Uuid);

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    sqlx::FromRow,
    DbModel,
    DbQuery,
    DbInsert,
    DbPatch,
    DbDelete,
)]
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

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    sqlx::FromRow,
    DbModel,
    DbQuery,
    DbInsert,
    DbPatch,
    DbDelete,
)]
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
