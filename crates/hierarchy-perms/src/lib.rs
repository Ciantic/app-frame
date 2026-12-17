//! Typed UUID memberships and PostgreSQL row policies for app-frame models.

mod crud;
mod postgres;
use appframe::db::Model;
use appframe::db::TableMeta;
pub use crud::State;
pub use crud::middleware;
pub use hierarchy_perms_macros::permissions;
use serde::Deserialize;
use serde::Serialize;
use sqlx::AssertSqlSafe;
use sqlx::Encode;
use sqlx::PgConnection;
use sqlx::Postgres;
use sqlx::Type;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Access {
    Read,
    Manage,
}

#[derive(Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct Membership<I> {
    pub user_id: Uuid,
    pub resource_id: I,
    pub manage: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delete {
    Default,
    ManageSelf,
    ManageParent,
    Admin,
    Deny,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub table: TableMeta,
    pub parents: Vec<(&'static str, &'static str)>,
    pub optional: bool,
    pub reveal: bool,
    pub visible: bool,
    pub membership: bool,
    pub insert: &'static [&'static str],
    pub patch: &'static [&'static str],
    pub delete: Delete,
}

pub trait Resource<M: Model> {
    type Id: for<'q> Encode<'q, Postgres> + Type<Postgres> + Sync;
    const INSERT: &'static [&'static str];
    const PATCH: &'static [&'static str];
}
pub trait Grantable<M: Model>: Resource<M> {}

#[allow(async_fn_in_trait)]
pub trait Policy: Sized + Send + Sync + 'static {
    const SCHEMA: &'static str;
    const READ: &'static str;
    const CRUD: &'static str;
    fn nodes() -> Vec<Node>;
    fn ddl() -> Result<String, Vec<String>> {
        postgres::render::<Self>().map_err(|e| vec![e])
    }

    async fn set_admin(db: &mut PgConnection, user: Uuid, enabled: bool) -> sqlx::Result<()> {
        let s = Self::SCHEMA;
        let sql = if enabled {
            format!("INSERT INTO {s}.admin_member VALUES ($1) ON CONFLICT DO NOTHING")
        } else {
            format!("DELETE FROM {s}.admin_member WHERE user_id=$1")
        };
        sqlx::query(AssertSqlSafe(sql))
            .bind(user)
            .execute(db)
            .await?;
        Ok(())
    }

    /// Lists direct memberships using a privileged connection.
    async fn memberships<M: Model>(
        db: &mut PgConnection,
        user: Uuid,
    ) -> sqlx::Result<Vec<Membership<Self::Id>>>
    where
        Self: Grantable<M>,
        Self::Id: for<'r> sqlx::Decode<'r, Postgres> + Send + Unpin,
    {
        let s = Self::SCHEMA;
        let t = M::meta().into_table().table;
        sqlx::query_as(AssertSqlSafe(format!(
            "SELECT user_id,{t}_id AS resource_id,manage FROM {s}.{t}_member WHERE user_id=$1 \
             ORDER BY {t}_id"
        )))
        .bind(user)
        .fetch_all(db)
        .await
    }

    async fn grant<M: Model>(
        db: &mut PgConnection,
        user: Uuid,
        id: &Self::Id,
        access: Access,
    ) -> sqlx::Result<()>
    where
        Self: Grantable<M>,
    {
        let s = Self::SCHEMA;
        let t = M::meta().into_table().table;
        let sql = format!(
            "INSERT INTO {s}.{t}_member (user_id,{t}_id,manage) VALUES ($1,$2,$3)
            ON CONFLICT (user_id,{t}_id) DO UPDATE SET manage=excluded.manage"
        );
        sqlx::query(AssertSqlSafe(sql))
            .bind(user)
            .bind(id)
            .bind(access == Access::Manage)
            .execute(db)
            .await?;
        Ok(())
    }

    async fn revoke<M: Model>(db: &mut PgConnection, user: Uuid, id: &Self::Id) -> sqlx::Result<()>
    where
        Self: Grantable<M>,
    {
        let s = Self::SCHEMA;
        let t = M::meta().into_table().table;
        sqlx::query(AssertSqlSafe(format!(
            "DELETE FROM {s}.{t}_member WHERE user_id=$1 AND {t}_id=$2"
        )))
        .bind(user)
        .bind(id)
        .execute(db)
        .await?;
        Ok(())
    }

    async fn revoke_all(db: &mut PgConnection, user: Uuid) -> sqlx::Result<()> {
        let s = Self::SCHEMA;
        let mut deletes = Vec::new();
        for n in Self::nodes().into_iter().filter(|n| n.membership) {
            let t = n.table.table;
            deletes.push(format!(
                "del_{t} AS (DELETE FROM {s}.{t}_member WHERE user_id=$1)"
            ));
        }
        let sql = format!(
            "WITH {} DELETE FROM {s}.admin_member WHERE user_id=$1",
            deletes.join(", ")
        );
        sqlx::query(AssertSqlSafe(sql))
            .bind(user)
            .execute(db)
            .await?;
        Ok(())
    }

    /// Checks the current transaction's principal, including navigation visibility for reads.
    async fn can<M: Model>(
        db: &mut PgConnection,
        id: &Self::Id,
        access: Access,
    ) -> sqlx::Result<bool>
    where
        Self: Resource<M>,
    {
        let s = Self::SCHEMA;
        let t = M::meta().into_table().table;
        let kind = if access == Access::Manage {
            "managed"
        } else {
            "visible"
        };
        sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT $1 IN (SELECT * FROM {s}.{kind}_{t}_ids())"
        )))
        .bind(id)
        .fetch_one(db)
        .await
    }
}
