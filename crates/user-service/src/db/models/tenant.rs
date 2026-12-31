use appframe::db::DbModel;
use appframe::db::DbType;
use appframe::payload;
use uuid::Uuid;

#[payload]
#[derive(Copy, Hash, sqlx::Type, DbType)]
#[db(pgtype = "uuid")]
#[db(sqlite_type = "text")]
#[db(pgdefault = "uuidv7()")]
#[db(sqlite_default = appframe::db::SQLITE_UUIDV7_EXPR)]
#[sqlx(transparent)]
pub struct TenantId(pub Uuid);

#[payload(skip(PartialEq))]
#[derive(sqlx::FromRow, DbModel)]
#[db(table = "tenant")]
pub struct Tenant {
    #[db(primary_key)]
    #[db(pgdefault = inherit)]
    #[db(query_ops(eq, any))]
    pub id: TenantId,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub name: String,
}
