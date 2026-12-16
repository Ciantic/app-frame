//! Tenant-aware `scope:action` permissions, route middlewares, and CRUD authorizers.

use crate::db::models::tenant::TenantId;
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

/// One permission check: global, or scoped to a `TenantId`.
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

/// Checks the permissions a query selects (root + included targets): tenant-scoped when it names a tenant, else global.
pub fn authorize_query<M, S>(
    session: &S,
    query: &Query<M>,
    graph: &QueryGraph,
    tenant_column: Option<&str>,
    scope: &str,
    action: &str,
) -> ApiResult<()>
where
    M: Queryable,
    S: TenantSession,
{
    let required = collect_required_query_permissions(graph, query, scope, action);

    let Some(tenant_column) = tenant_column else {
        for (s, a) in &required {
            authorize(session, &Permission::global(s, a))?;
        }
        return Ok(());
    };

    match tenant_scope(query.filter_nodes(), tenant_column)? {
        TenantScope::Global => {
            for (s, a) in &required {
                authorize(session, &Permission::global(s, a))?;
            }
            Ok(())
        }
        TenantScope::Tenants(tenants) => {
            for tenant in tenants {
                for (s, a) in &required {
                    authorize(session, &Permission::tenant(tenant, s, a))?;
                }
            }
            Ok(())
        }
    }
}

/// Returns the sole write-guard column of `M`, or `None` when `M` has zero or multiple write guards.
fn single_write_guard<M: Model>() -> Option<&'static str> {
    match M::meta().write_guards() {
        [col] => Some(col),
        _ => None,
    }
}

/// Checks every insert, patch, merge, or delete input against its write-guard tenant value, else global permission.
pub fn authorize_rows<S, R>(
    session: &S,
    rows: &[R],
    guard_column: Option<&str>,
    scope: &str,
    action: &str,
) -> ApiResult<()>
where
    S: TenantSession,
    R: WriteGuardRow,
{
    for row in rows {
        match guard_column.and_then(|col| row.write_guard(col)) {
            Some(value) => {
                let tenant: TenantId =
                    serde_json::from_value(value.as_json()).map_err(ApiError::internal)?;

                authorize(session, &Permission::tenant(tenant, scope, action))?;
            }
            None => authorize(session, &Permission::global(scope, action))?,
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
    tenant_column: Option<&'static str>,
    scope: &'static str,
    action: &'static str,
) {
    if M::meta().query_permissions().is_empty() {
        let perm = format!("{scope}:{action}");
        if tenant_column.is_some() {
            meta.add_scoped_permission(perm);
        } else {
            meta.add_permission(perm);
        }
    } else {
        for perm in M::meta().query_permissions() {
            if tenant_column.is_some() {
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
    has_tenant: bool,
    scope: &'static str,
    action: &'static str,
) {
    let perm = format!("{scope}:{action}");
    if has_tenant {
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

/// Wrapper implementing `httpkit`'s CRUD authorizer traits for any `TenantSession`.
#[derive(Debug, Clone)]
pub struct TenantAuth<Sess>(pub Sess);

impl<Sess: TenantSession> TenantSession for TenantAuth<Sess> {
    fn has_permission(&self, permission: &Permission<'_>) -> bool {
        self.0.has_permission(permission)
    }
}

impl<S, M, Sess> QueryAuthorizer<S, M> for TenantAuth<Sess>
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
        let result = authorize_query(
            self,
            ctx.query,
            ctx.graph,
            single_write_guard::<M>(),
            default_scope::<M>(),
            "read",
        );
        Box::pin(async move { result })
    }

    fn update_meta(meta: &mut RouteMeta, _graph: &QueryGraph) {
        add_query_permission_meta::<M>(
            meta,
            single_write_guard::<M>(),
            default_scope::<M>(),
            "read",
        );
    }
}

impl<S, M, Sess> InsertAuthorizer<S, M> for TenantAuth<Sess>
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
        let result = authorize_rows(
            self,
            entries,
            single_write_guard::<M>(),
            default_scope::<M>(),
            "create",
        );
        Box::pin(async move { result })
    }

    fn update_meta(meta: &mut RouteMeta) {
        add_row_permission_meta(
            meta,
            single_write_guard::<M>().is_some(),
            default_scope::<M>(),
            "create",
        );
    }
}

impl<S, M, Sess> PatchAuthorizer<S, M> for TenantAuth<Sess>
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
        let result = authorize_rows(
            self,
            entries,
            single_write_guard::<M>(),
            default_scope::<M>(),
            "patch",
        );
        Box::pin(async move { result })
    }

    fn update_meta(meta: &mut RouteMeta) {
        add_row_permission_meta(
            meta,
            single_write_guard::<M>().is_some(),
            default_scope::<M>(),
            "patch",
        );
    }
}

impl<S, M, Sess> MergeAuthorizer<S, M> for TenantAuth<Sess>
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
        let result = authorize_rows(
            self,
            entries,
            single_write_guard::<M>(),
            default_scope::<M>(),
            "merge",
        );
        Box::pin(async move { result })
    }

    fn update_meta(meta: &mut RouteMeta) {
        add_row_permission_meta(
            meta,
            single_write_guard::<M>().is_some(),
            default_scope::<M>(),
            "merge",
        );
    }
}

impl<S, M, Sess> DeleteAuthorizer<S, M> for TenantAuth<Sess>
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
        let result = authorize_rows(
            self,
            entries,
            single_write_guard::<M>(),
            default_scope::<M>(),
            "delete",
        );
        Box::pin(async move { result })
    }

    fn update_meta(meta: &mut RouteMeta) {
        add_row_permission_meta(
            meta,
            single_write_guard::<M>().is_some(),
            default_scope::<M>(),
            "delete",
        );
    }
}
