//! Tenant-aware `scope:action` permissions, route middlewares, and CRUD authorizers.

use crate::db::models::tenant::TenantId;
use crate::db::models::user::UserId;
use appframe::api::ApiError;
use appframe::api::ApiResult;
use appframe::api::BoxFuture;
use appframe::api::Middleware;
use appframe::api::Request;
use appframe::api::RouteMeta;
use appframe::api::Validated;
use appframe::crud::DeleteAuthorizer;
use appframe::crud::InsertAuthorizer;
use appframe::crud::MergeAuthorizer;
use appframe::crud::PatchAuthorizer;
use appframe::crud::QueryAuthContext;
use appframe::crud::QueryAuthorizer;
use appframe::crud::filter_values;
use appframe::db::Deletable;
use appframe::db::Insertable;
use appframe::db::Mergeable;
use appframe::db::Meta;
use appframe::db::Model;
use appframe::db::Patchable;
use appframe::db::Query;
use appframe::db::QueryGraph;
use appframe::db::Queryable;
use appframe::db::RawFilter;
use appframe::db::RawInclude;
use appframe::db::WriteGuardRow;
use appframe::state::HasAuth;
use appframe::state::WithCtx;
use std::sync::Arc;

/// A session that can answer whether one `scope:action` permission is granted.
pub trait TenantSession {
    fn has_permission(&self, permission: &Permission<'_>) -> bool;
}

/// One permission check: global, tenant-scoped, user-scoped, or tenant+user-scoped.
pub enum Permission<'a> {
    Global {
        scope: &'a str,
        action: &'a str,
    },
    Tenant {
        tenant_id: TenantId,
        scope: &'a str,
        action: &'a str,
    },
    User {
        user_id: UserId,
        scope: &'a str,
        action: &'a str,
    },
    TenantUser {
        tenant_id: TenantId,
        user_id: UserId,
        scope: &'a str,
        action: &'a str,
    },
}

impl<'a> Permission<'a> {
    pub const fn global(scope: &'a str, action: &'a str) -> Self {
        Self::Global { scope, action }
    }

    pub const fn tenant(tenant_id: TenantId, scope: &'a str, action: &'a str) -> Self {
        Self::Tenant {
            tenant_id,
            scope,
            action,
        }
    }

    pub const fn user(user_id: UserId, scope: &'a str, action: &'a str) -> Self {
        Self::User {
            user_id,
            scope,
            action,
        }
    }

    pub const fn tenant_user(
        tenant_id: TenantId,
        user_id: UserId,
        scope: &'a str,
        action: &'a str,
    ) -> Self {
        Self::TenantUser {
            tenant_id,
            user_id,
            scope,
            action,
        }
    }
}

/// Turns a denied permission into `403`.
pub fn authorize<S: TenantSession>(session: &S, permission: &Permission<'_>) -> ApiResult<()> {
    if session.has_permission(permission) {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// What a query's filters say about the tenant scope.
#[derive(Debug, PartialEq, Eq)]
pub enum TenantScope {
    Global,
    Tenants(Vec<TenantId>),
}

/// Reads the tenant scope from the top-level `AND` part of the filter tree.
pub fn tenant_scope(filters: &[RawFilter], tenant_column: &str) -> ApiResult<TenantScope> {
    match filter_values::<TenantId>(filters, tenant_column)? {
        Some(tenants) => Ok(TenantScope::Tenants(tenants)),
        None => Ok(TenantScope::Global),
    }
}

fn push_unique_perm(perms: &mut Vec<(String, String)>, scope: &str, action: &str) {
    if !perms.iter().any(|(s, a)| s == scope && a == action) {
        perms.push((scope.to_owned(), action.to_owned()));
    }
}

fn collect_include_perms(
    graph: &QueryGraph,
    source_name: &str,
    includes: &appframe::db::indexmap::IndexMap<String, RawInclude>,
    default_action: &str,
    perms: &mut Vec<(String, String)>,
) {
    for (rel_name, inc) in includes {
        let Some(rel) = graph.find_relation(source_name, rel_name) else {
            continue;
        };
        let Some(dst) = graph.find_table(rel.dst_table) else {
            continue;
        };
        if dst.query_permissions.is_empty() {
            push_unique_perm(perms, dst.source_name, default_action);
        } else {
            for &override_perm in dst.query_permissions {
                if let Some((s, a)) = override_perm.split_once(':') {
                    push_unique_perm(perms, s, a);
                }
            }
        }
        match inc {
            RawInclude::Ref { includes, .. } => {
                collect_include_perms(graph, dst.source_name, includes, default_action, perms);
            }
            RawInclude::Many(child) => {
                collect_include_perms(
                    graph,
                    dst.source_name,
                    &child.includes,
                    default_action,
                    perms,
                );
            }
        }
    }
}

/// Collects all `(scope, action)` permissions required for `query`: root plus any active `include` targets.
pub fn collect_required_query_permissions<M: Queryable>(
    graph: &QueryGraph,
    query: &Query<M>,
    root_scope: &str,
    root_action: &str,
) -> Vec<(String, String)> {
    let mut perms = Vec::new();
    let meta = M::meta();
    let root_overrides = meta.query_permissions();
    if root_overrides.is_empty() {
        push_unique_perm(&mut perms, root_scope, root_action);
    } else {
        for &override_perm in root_overrides {
            if let Some((s, a)) = override_perm.split_once(':') {
                push_unique_perm(&mut perms, s, a);
            }
        }
    }
    let source_name = match meta {
        Meta::Table(table) => table.table,
        Meta::SubQuery(_) | Meta::Fragment(_) => M::ENTITY_NAME,
    };
    collect_include_perms(
        graph,
        source_name,
        query.includes(),
        root_action,
        &mut perms,
    );
    perms
}

/// Write-guard shape recognized by [`TenantUserAuth`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardScope {
    Global,
    Tenant,
    User,
    TenantUser,
}

impl GuardScope {
    pub fn from_model<M: Model>() -> ApiResult<Self> {
        match M::meta().write_guards() {
            [] => Ok(Self::Global),
            ["tenant_id"] => Ok(Self::Tenant),
            ["user_id"] => Ok(Self::User),
            ["tenant_id", "user_id"] | ["user_id", "tenant_id"] => Ok(Self::TenantUser),
            other => Err(ApiError::internal(std::io::Error::other(format!(
                "TenantUserAuth does not support write_guards {other:?} on `{}`",
                M::ENTITY_NAME
            )))),
        }
    }

    pub const fn is_scoped(self) -> bool {
        !matches!(self, Self::Global)
    }
}

/// Checks the permissions a query selects (root + included targets) according to `guard_scope`.
pub fn authorize_query<M, S>(
    session: &S,
    query: &Query<M>,
    graph: &QueryGraph,
    guard_scope: GuardScope,
    scope: &str,
    action: &str,
) -> ApiResult<()>
where
    M: Queryable,
    S: TenantSession,
{
    let required = collect_required_query_permissions(graph, query, scope, action);

    match guard_scope {
        GuardScope::Global => {
            for (s, a) in &required {
                authorize(session, &Permission::global(s, a))?;
            }
            Ok(())
        }
        GuardScope::Tenant => match filter_values::<TenantId>(query.filter_nodes(), "tenant_id")? {
            Some(tenants) => {
                for tenant in tenants {
                    for (s, a) in &required {
                        authorize(session, &Permission::tenant(tenant, s, a))?;
                    }
                }
                Ok(())
            }
            None => {
                for (s, a) in &required {
                    authorize(session, &Permission::global(s, a))?;
                }
                Ok(())
            }
        },
        GuardScope::User => match filter_values::<UserId>(query.filter_nodes(), "user_id")? {
            Some(users) => {
                for user in users {
                    for (s, a) in &required {
                        authorize(session, &Permission::user(user, s, a))?;
                    }
                }
                Ok(())
            }
            None => {
                for (s, a) in &required {
                    authorize(session, &Permission::global(s, a))?;
                }
                Ok(())
            }
        },
        GuardScope::TenantUser => {
            let tenants = filter_values::<TenantId>(query.filter_nodes(), "tenant_id")?;
            let users = filter_values::<UserId>(query.filter_nodes(), "user_id")?;
            match (tenants, users) {
                (Some(tenants), Some(users)) => {
                    for tenant in &tenants {
                        for user in &users {
                            for (s, a) in &required {
                                authorize(session, &Permission::tenant_user(*tenant, *user, s, a))?;
                            }
                        }
                    }
                    Ok(())
                }
                (Some(tenants), None) => {
                    for tenant in tenants {
                        for (s, a) in &required {
                            authorize(session, &Permission::tenant(tenant, s, a))?;
                        }
                    }
                    Ok(())
                }
                (None, Some(users)) => {
                    for user in users {
                        for (s, a) in &required {
                            authorize(session, &Permission::user(user, s, a))?;
                        }
                    }
                    Ok(())
                }
                (None, None) => {
                    for (s, a) in &required {
                        authorize(session, &Permission::global(s, a))?;
                    }
                    Ok(())
                }
            }
        }
    }
}

/// Checks every insert, patch, merge, or delete input against its write guards according to `guard_scope`.
pub fn authorize_rows<S, R>(
    session: &S,
    rows: &[R],
    guard_scope: GuardScope,
    scope: &str,
    action: &str,
) -> ApiResult<()>
where
    S: TenantSession,
    R: WriteGuardRow,
{
    for row in rows {
        match guard_scope {
            GuardScope::Global => authorize(session, &Permission::global(scope, action))?,
            GuardScope::Tenant => match row.write_guard("tenant_id") {
                Some(value) => {
                    let tenant: TenantId =
                        serde_json::from_value(value.as_json()).map_err(ApiError::internal)?;
                    authorize(session, &Permission::tenant(tenant, scope, action))?;
                }
                None => authorize(session, &Permission::global(scope, action))?,
            },
            GuardScope::User => match row.write_guard("user_id") {
                Some(value) => {
                    let user: UserId =
                        serde_json::from_value(value.as_json()).map_err(ApiError::internal)?;
                    authorize(session, &Permission::user(user, scope, action))?;
                }
                None => authorize(session, &Permission::global(scope, action))?,
            },
            GuardScope::TenantUser => {
                let tenant = row
                    .write_guard("tenant_id")
                    .map(|v| serde_json::from_value::<TenantId>(v.as_json()))
                    .transpose()
                    .map_err(ApiError::internal)?;
                let user = row
                    .write_guard("user_id")
                    .map(|v| serde_json::from_value::<UserId>(v.as_json()))
                    .transpose()
                    .map_err(ApiError::internal)?;
                match (tenant, user) {
                    (Some(tenant), Some(user)) => {
                        authorize(
                            session,
                            &Permission::tenant_user(tenant, user, scope, action),
                        )?;
                    }
                    (Some(tenant), None) => {
                        authorize(session, &Permission::tenant(tenant, scope, action))?;
                    }
                    (None, Some(user)) => {
                        authorize(session, &Permission::user(user, scope, action))?;
                    }
                    (None, None) => authorize(session, &Permission::global(scope, action))?,
                }
            }
        }
    }

    Ok(())
}

/// Returns the default permission scope for model `M` from its table name or `"resource"`.
pub fn default_scope<M: Model>() -> &'static str {
    M::meta()
        .table()
        .map(|table| table.table)
        .unwrap_or("resource")
}

/// Declares `QueryAuthorizer` permission metadata on `meta` for `TenantSession`-backed models.
pub fn add_query_permission_meta<M: Queryable>(
    meta: &mut RouteMeta,
    is_scoped: bool,
    scope: &'static str,
    action: &'static str,
) {
    if M::meta().query_permissions().is_empty() {
        let perm = format!("{scope}:{action}");
        if is_scoped {
            meta.add_scoped_permission(perm);
        } else {
            meta.add_permission(perm);
        }
    } else {
        for perm in M::meta().query_permissions() {
            if is_scoped {
                meta.add_scoped_permission((*perm).to_owned());
            } else {
                meta.add_permission((*perm).to_owned());
            }
        }
    }
}

/// Declares row mutation permission metadata on `meta` for `TenantSession`-backed models.
pub fn add_row_permission_meta(
    meta: &mut RouteMeta,
    is_scoped: bool,
    scope: &'static str,
    action: &'static str,
) {
    let perm = format!("{scope}:{action}");
    if is_scoped {
        meta.add_scoped_permission(perm);
    } else {
        meta.add_permission(perm);
    }
}

/// Builds a middleware requiring global permission `scope:action` on an authenticated state.
pub fn require_permission<S>(scope: &'static str, action: &'static str) -> Middleware<S, S>
where
    S: HasAuth + Clone + Send + Sync + 'static,
    S::Auth: TenantSession,
{
    Middleware::guard(move |state: &S, _req: &Request| {
        let result = authorize(state.auth(), &Permission::global(scope, action));
        async move { result }
    })
    .with_meta(move |mut meta| {
        meta.add_permission(format!("{scope}:{action}"));
        meta
    })
}

/// Extracts owner `TenantId` values from a validated route parameter.
pub trait OwnerTenantIds {
    fn owner_tenant_ids(&self) -> Vec<TenantId>;
}

impl OwnerTenantIds for TenantId {
    fn owner_tenant_ids(&self) -> Vec<TenantId> {
        vec![*self]
    }
}

impl<T: OwnerTenantIds> OwnerTenantIds for Vec<T> {
    fn owner_tenant_ids(&self) -> Vec<TenantId> {
        let mut out = Vec::new();
        for item in self {
            for tid in item.owner_tenant_ids() {
                if !out.contains(&tid) {
                    out.push(tid);
                }
            }
        }
        out
    }
}

impl<T: OwnerTenantIds> OwnerTenantIds for [T] {
    fn owner_tenant_ids(&self) -> Vec<TenantId> {
        let mut out = Vec::new();
        for item in self {
            for tid in item.owner_tenant_ids() {
                if !out.contains(&tid) {
                    out.push(tid);
                }
            }
        }
        out
    }
}

impl<T: OwnerTenantIds> OwnerTenantIds for Option<T> {
    fn owner_tenant_ids(&self) -> Vec<TenantId> {
        match self {
            Some(inner) => inner.owner_tenant_ids(),
            None => Vec::new(),
        }
    }
}

impl<T: OwnerTenantIds + ?Sized> OwnerTenantIds for &T {
    fn owner_tenant_ids(&self) -> Vec<TenantId> {
        (*self).owner_tenant_ids()
    }
}

/// Builds a post-validation middleware checking `scope:action` globally or for every extracted tenant.
pub fn after_tenant_permission<S, I, F>(
    scope: &'static str,
    action: &'static str,
    extract: F,
) -> Middleware<WithCtx<Validated<I>, S>, WithCtx<Validated<I>, S>>
where
    S: HasAuth + Clone + Send + Sync + 'static,
    S::Auth: TenantSession,
    I: Send + Sync + 'static,
    F: Fn(&I) -> Vec<TenantId> + Send + Sync + 'static,
{
    let extract = Arc::new(extract);
    Middleware::guard(move |w: &WithCtx<Validated<I>, S>, _req: &Request| {
        let session = w.inner.auth();
        let allowed = if session.has_permission(&Permission::global(scope, action)) {
            Ok(())
        } else {
            let tenants = extract(&w.ctx.0);
            if tenants.is_empty() {
                Err(ApiError::Forbidden)
            } else {
                tenants.into_iter().try_for_each(|tenant_id| {
                    authorize(session, &Permission::tenant(tenant_id, scope, action))
                })
            }
        };
        async move { allowed }
    })
    .with_meta(move |mut meta| {
        meta.add_scoped_permission(format!("{scope}:{action}"));
        meta
    })
}

/// Wrapper implementing `appframe`'s CRUD authorizer traits for global, tenant, user, and tenant+user write guards.
#[derive(Debug, Clone)]
pub struct TenantUserAuth<Sess>(pub Sess);

impl<Sess: TenantSession> TenantSession for TenantUserAuth<Sess> {
    fn has_permission(&self, permission: &Permission<'_>) -> bool {
        self.0.has_permission(permission)
    }
}

fn require_guard_scope<M: Model>() -> GuardScope {
    GuardScope::from_model::<M>().unwrap_or_else(|err| panic!("{err}"))
}

impl<S, M, Sess> QueryAuthorizer<S, M> for TenantUserAuth<Sess>
where
    S: Sync,
    M: Queryable,
    Sess: TenantSession + Send + Sync,
{
    fn authorize<'a>(
        &'a self,
        _state: &'a S,
        ctx: QueryAuthContext<'a, M>,
    ) -> BoxFuture<'a, ApiResult<()>> {
        let result = GuardScope::from_model::<M>().and_then(|guard_scope| {
            authorize_query(
                self,
                ctx.query,
                ctx.graph,
                guard_scope,
                default_scope::<M>(),
                "read",
            )
        });
        Box::pin(async move { result })
    }

    fn update_meta(meta: &mut RouteMeta, _graph: &QueryGraph) {
        let guard_scope = require_guard_scope::<M>();
        add_query_permission_meta::<M>(meta, guard_scope.is_scoped(), default_scope::<M>(), "read");
    }
}

impl<S, M, Sess> InsertAuthorizer<S, M> for TenantUserAuth<Sess>
where
    S: Sync,
    M: Insertable,
    M::Insert: WriteGuardRow,
    Sess: TenantSession + Send + Sync,
{
    fn authorize<'a>(
        &'a self,
        _state: &'a S,
        entries: &'a [M::Insert],
    ) -> BoxFuture<'a, ApiResult<()>> {
        let result = GuardScope::from_model::<M>().and_then(|guard_scope| {
            authorize_rows(self, entries, guard_scope, default_scope::<M>(), "create")
        });
        Box::pin(async move { result })
    }

    fn update_meta(meta: &mut RouteMeta) {
        let guard_scope = require_guard_scope::<M>();
        add_row_permission_meta(
            meta,
            guard_scope.is_scoped(),
            default_scope::<M>(),
            "create",
        );
    }
}

impl<S, M, Sess> PatchAuthorizer<S, M> for TenantUserAuth<Sess>
where
    S: Sync,
    M: Patchable,
    M::Patch: WriteGuardRow,
    Sess: TenantSession + Send + Sync,
{
    fn authorize<'a>(
        &'a self,
        _state: &'a S,
        entries: &'a [M::Patch],
    ) -> BoxFuture<'a, ApiResult<()>> {
        let result = GuardScope::from_model::<M>().and_then(|guard_scope| {
            authorize_rows(self, entries, guard_scope, default_scope::<M>(), "patch")
        });
        Box::pin(async move { result })
    }

    fn update_meta(meta: &mut RouteMeta) {
        let guard_scope = require_guard_scope::<M>();
        add_row_permission_meta(meta, guard_scope.is_scoped(), default_scope::<M>(), "patch");
    }
}

impl<S, M, Sess> MergeAuthorizer<S, M> for TenantUserAuth<Sess>
where
    S: Sync,
    M: Mergeable,
    M::Merge: WriteGuardRow,
    Sess: TenantSession + Send + Sync,
{
    fn authorize<'a>(
        &'a self,
        _state: &'a S,
        entries: &'a [M::Merge],
    ) -> BoxFuture<'a, ApiResult<()>> {
        let result = GuardScope::from_model::<M>().and_then(|guard_scope| {
            authorize_rows(self, entries, guard_scope, default_scope::<M>(), "merge")
        });
        Box::pin(async move { result })
    }

    fn update_meta(meta: &mut RouteMeta) {
        let guard_scope = require_guard_scope::<M>();
        add_row_permission_meta(meta, guard_scope.is_scoped(), default_scope::<M>(), "merge");
    }
}

impl<S, M, Sess> DeleteAuthorizer<S, M> for TenantUserAuth<Sess>
where
    S: Sync,
    M: Deletable,
    M::DeleteKey: WriteGuardRow,
    Sess: TenantSession + Send + Sync,
{
    fn authorize<'a>(
        &'a self,
        _state: &'a S,
        entries: &'a [M::DeleteKey],
    ) -> BoxFuture<'a, ApiResult<()>> {
        let result = GuardScope::from_model::<M>().and_then(|guard_scope| {
            authorize_rows(self, entries, guard_scope, default_scope::<M>(), "delete")
        });
        Box::pin(async move { result })
    }

    fn update_meta(meta: &mut RouteMeta) {
        let guard_scope = require_guard_scope::<M>();
        add_row_permission_meta(
            meta,
            guard_scope.is_scoped(),
            default_scope::<M>(),
            "delete",
        );
    }
}
