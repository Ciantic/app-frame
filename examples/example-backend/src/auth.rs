use crate::router::AppState;
use appframe::api::ApiError;
use appframe::api::Authenticator;
use appframe::api::BoxFuture;
use appframe::api::HeaderName;
use appframe::api::Request;
use std::collections::HashMap;
use std::sync::Arc;
use user_service::db::models::tenant::TenantId;
use user_service::permissions::Permission;
use user_service::permissions::TenantSession;
use user_service::permissions::TenantUserAuth;

static X_USER: HeaderName = HeaderName::from_static("x-user");

#[derive(Debug, Clone)]
pub struct DevSession {
    pub user: String,
    pub global_permissions: Vec<(String, String)>,
    pub tenant_permissions: Vec<(TenantId, String, String)>,
}

impl TenantSession for DevSession {
    fn has_permission(&self, permission: &Permission<'_>) -> bool {
        match permission {
            Permission::Global { scope, action } => self
                .global_permissions
                .iter()
                .any(|(s, a)| s == scope && a == action),
            Permission::Tenant {
                tenant_id,
                scope,
                action,
            } => {
                self.global_permissions
                    .iter()
                    .any(|(s, a)| s == scope && a == action)
                    || self
                        .tenant_permissions
                        .iter()
                        .any(|(t, s, a)| t == tenant_id && s == scope && a == action)
            }
            Permission::User { scope, action, .. } => self
                .global_permissions
                .iter()
                .any(|(s, a)| s == scope && a == action),
            Permission::TenantUser {
                tenant_id,
                scope,
                action,
                ..
            } => {
                self.global_permissions
                    .iter()
                    .any(|(s, a)| s == scope && a == action)
                    || self
                        .tenant_permissions
                        .iter()
                        .any(|(t, s, a)| t == tenant_id && s == scope && a == action)
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct DevHeaderAuthenticator {
    users: Arc<HashMap<String, DevSession>>,
}

impl Authenticator<AppState> for DevHeaderAuthenticator {
    type Session = TenantUserAuth<DevSession>;

    fn authenticate<'a>(
        &'a self,
        _state: &'a AppState,
        req: &'a Request,
    ) -> BoxFuture<'a, Result<Self::Session, ApiError>> {
        Box::pin(async move {
            let user = req.header(&X_USER).ok_or(ApiError::Unauthorized)?;
            self.users
                .get(user)
                .cloned()
                .map(TenantUserAuth)
                .ok_or(ApiError::Unauthorized)
        })
    }
}

pub fn dev_authenticator(tenant_id: TenantId) -> DevHeaderAuthenticator {
    let scopes = ["invoice", "customer", "invoice_row", "seller"];
    let actions = ["read", "create", "patch", "merge", "delete"];

    let mut all_perms = Vec::new();
    for scope in scopes {
        for action in actions {
            all_perms.push((scope.to_owned(), action.to_owned()));
        }
    }
    all_perms.push(("invoice".to_owned(), "send".to_owned()));

    let alice = DevSession {
        user: "alice".to_owned(),
        global_permissions: all_perms.clone(),
        tenant_permissions: Vec::new(),
    };

    let bob = DevSession {
        user: "bob".to_owned(),
        global_permissions: Vec::new(),
        tenant_permissions: all_perms
            .into_iter()
            .map(|(scope, action)| (tenant_id, scope, action))
            .collect(),
    };

    let mut users = HashMap::new();
    users.insert("alice".to_owned(), alice);
    users.insert("bob".to_owned(), bob);

    DevHeaderAuthenticator {
        users: Arc::new(users),
    }
}
