use super::tenant::TenantId;
use super::user::UserId;
use crate::db::primitives::session_token::SessionToken;
use appframe::db::DbModel;
use appframe::db::DbPatch;
use appframe::db::DbQuery;
use appframe::db::DbType;
use chrono::DateTime;
use chrono::Utc;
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
#[db(pgdefault = "uuidv7()")]
#[db(sqlite_default = appframe::db::SQLITE_UUIDV7_EXPR)]
#[sqlx(transparent)]
pub struct UserSessionId(#[garde(skip)] pub Uuid);

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow, DbModel, DbQuery, DbPatch)]
#[db(table = "user_session")]
pub struct UserSession {
    #[db(primary_key)]
    #[db(pgdefault = inherit)]
    #[db(query_ops(eq, any))]
    pub id: UserSessionId,

    #[db(foreign_key(table = "user", column = "id"))]
    pub user_id: UserId,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    #[db(query_ops(eq))]
    #[db(unique)]
    pub token_hash: SessionToken,

    #[db(pgtype = "timestamptz")]
    #[db(sqlite_type = "text")]
    pub expires_at: DateTime<Utc>,

    #[db(pgtype = "timestamptz")]
    #[db(sqlite_type = "text")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<DateTime<Utc>>,

    #[db(created_at)]
    #[db(pgtype = "timestamptz")]
    #[db(sqlite_type = "text")]
    #[db(pgdefault = "now()")]
    #[db(sqlite_default = appframe::db::SQLITE_NOW_EXPR)]
    pub created_at: DateTime<Utc>,

    #[db(updated_at)]
    #[db(pgtype = "timestamptz")]
    #[db(sqlite_type = "text")]
    #[db(pgdefault = "now()")]
    #[db(sqlite_default = appframe::db::SQLITE_NOW_EXPR)]
    pub updated_at: DateTime<Utc>,

    #[db(version)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    #[db(pgdefault = "0")]
    #[db(sqlite_default = "0")]
    pub version: i64,
}

impl UserSession {
    pub fn has_global_permissions(&self, _scope: &str, _action: &str) -> bool {
        // Out of scope for now, but can be used to check global permissions
        true
    }

    pub fn has_tenant_permissions(
        &self,
        _tenant_id: TenantId,
        _scope: &str,
        _action: &str,
    ) -> bool {
        // Out of scope for now, but can be used to check tenant-specific permissions
        true
    }

    pub fn has_user_permissions(&self, user_id: UserId, _scope: &str, _action: &str) -> bool {
        self.user_id == user_id
    }

    pub fn has_tenant_user_permissions(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        scope: &str,
        action: &str,
    ) -> bool {
        self.user_id == user_id && self.has_tenant_permissions(tenant_id, scope, action)
    }

    pub fn has_permission(&self, permission: &crate::permissions::Permission<'_>) -> bool {
        match permission {
            crate::permissions::Permission::Global { scope, action } => {
                self.has_global_permissions(scope, action)
            }
            crate::permissions::Permission::Tenant {
                tenant_id,
                scope,
                action,
            } => self.has_tenant_permissions(*tenant_id, scope, action),
            crate::permissions::Permission::User {
                user_id,
                scope,
                action,
            } => self.has_user_permissions(*user_id, scope, action),
            crate::permissions::Permission::TenantUser {
                tenant_id,
                user_id,
                scope,
                action,
            } => self.has_tenant_user_permissions(*tenant_id, *user_id, scope, action),
        }
    }
}

impl crate::permissions::TenantSession for UserSession {
    fn has_permission(&self, permission: &crate::permissions::Permission<'_>) -> bool {
        UserSession::has_permission(self, permission)
    }
}
