//! Session permissions and the tenant scope derived from a query payload.

use crate::ApiError;
use crate::ApiResult;
use crate::RouteMeta;
use dbkit::Combinator;
use dbkit::FilterOperator;
use dbkit::Meta;
use dbkit::Model;
use dbkit::Operand;
use dbkit::Query;
use dbkit::QueryGraph;
use dbkit::Queryable;
use dbkit::RawFilter;
use dbkit::RawInclude;
use dbkit::TenantRow;
use serde::de::DeserializeOwned;

/// A session that can answer whether one permission is granted.
pub trait Session {
    type TenantId;

    fn has_permission(&self, permission: &Permission<Self::TenantId>) -> bool;
}

/// One permission check: global, or scoped to a tenant.
pub enum Permission<'a, T> {
    Global {
        scope: &'a str,
        action: &'a str,
    },
    Tenant {
        tenant_id: T,
        scope: &'a str,
        action: &'a str,
    },
}

impl<'a, T> Permission<'a, T> {
    pub const fn global(scope: &'a str, action: &'a str) -> Self {
        Self::Global { scope, action }
    }

    pub const fn tenant(tenant_id: T, scope: &'a str, action: &'a str) -> Self {
        Self::Tenant {
            tenant_id,
            scope,
            action,
        }
    }
}

/// Turns a denied permission into `403`.
pub fn authorize<S: Session>(
    session: &S,
    permission: &Permission<'_, S::TenantId>,
) -> ApiResult<()> {
    if session.has_permission(permission) {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// What a query's filters say about the tenant scope.
#[derive(Debug, PartialEq, Eq)]
pub enum TenantScope<T> {
    Global,
    Tenants(Vec<T>),
}

/// Reads the tenant scope from the top-level `AND` part of the filter tree.
pub fn tenant_scope<T: DeserializeOwned>(
    filters: &[RawFilter],
    tenant_column: &str,
) -> ApiResult<TenantScope<T>> {
    match filter_values(filters, tenant_column)? {
        Some(tenants) => Ok(TenantScope::Tenants(tenants)),
        None => Ok(TenantScope::Global),
    }
}

/// Reads `eq` and `any` filter values for `column` from the top-level `AND` part of the filter tree.
pub fn filter_values<T: DeserializeOwned>(
    filters: &[RawFilter],
    column: &str,
) -> ApiResult<Option<Vec<T>>> {
    let mut values = Vec::new();
    let mut found = false;

    collect_column_values(filters, column, false, &mut values, &mut found)?;

    if found && values.is_empty() {
        return Err(ApiError::bad_request(format!(
            "filter on `{column}` has no value"
        )));
    }

    if found { Ok(Some(values)) } else { Ok(None) }
}

fn collect_column_values<T: DeserializeOwned>(
    filters: &[RawFilter],
    column: &str,
    under_or: bool,
    values: &mut Vec<T>,
    found: &mut bool,
) -> ApiResult<()> {
    for filter in filters {
        match filter {
            RawFilter::Leaf(leaf) => {
                if leaf.column != column {
                    continue;
                }
                if under_or {
                    return Err(ApiError::bad_request(format!(
                        "filter on `{column}` cannot appear under `or`"
                    )));
                }

                *found = true;

                match leaf.operator {
                    FilterOperator::Eq => {
                        let value = leaf.operand.value().ok_or_else(|| {
                            ApiError::bad_request(format!("filter on `{column}` has no value"))
                        })?;

                        values.push(deserialize(value.as_json())?);
                    }
                    FilterOperator::Any => {
                        let raw_values = match &leaf.operand {
                            Operand::List { values, .. } => values.as_json(),
                            _ => {
                                return Err(ApiError::bad_request(format!(
                                    "`any` filter on `{column}` needs a list"
                                )));
                            }
                        };
                        let raw_values = raw_values.as_array().ok_or_else(|| {
                            ApiError::bad_request(format!(
                                "`any` filter on `{column}` needs a list"
                            ))
                        })?;

                        for value in raw_values {
                            values.push(deserialize(value.clone())?);
                        }
                    }
                    _ => {
                        return Err(ApiError::bad_request(format!(
                            "filter on `{column}` must use `eq` or `any`"
                        )));
                    }
                }
            }
            RawFilter::Group(group) => {
                let under_or = under_or || group.combinator == Combinator::Or;

                collect_column_values(&group.filters, column, under_or, values, found)?;
            }
        }
    }

    Ok(())
}

fn deserialize<T: DeserializeOwned>(value: serde_json::Value) -> ApiResult<T> {
    serde_json::from_value(value)
        .map_err(|error| ApiError::bad_request(format!("invalid tenant filter value: {error}")))
}

fn push_unique_perm(perms: &mut Vec<(String, String)>, scope: &str, action: &str) {
    if !perms.iter().any(|(s, a)| s == scope && a == action) {
        perms.push((scope.to_owned(), action.to_owned()));
    }
}

fn collect_include_perms(
    graph: &QueryGraph,
    source_name: &str,
    includes: &dbkit::indexmap::IndexMap<String, RawInclude>,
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
    S: Session,
    S::TenantId: Clone + DeserializeOwned,
{
    let required = collect_required_query_permissions(graph, query, scope, action);

    let Some(tenant_column) = tenant_column else {
        for (s, a) in &required {
            authorize(session, &Permission::global(s, a))?;
        }
        return Ok(());
    };

    match tenant_scope::<S::TenantId>(query.filter_nodes(), tenant_column)? {
        TenantScope::Global => {
            for (s, a) in &required {
                authorize(session, &Permission::global(s, a))?;
            }
            Ok(())
        }
        TenantScope::Tenants(tenants) => {
            for tenant in tenants {
                for (s, a) in &required {
                    authorize(session, &Permission::tenant(tenant.clone(), s, a))?;
                }
            }
            Ok(())
        }
    }
}

/// Checks every insert, patch or delete input against the tenant it carries.
pub fn authorize_rows<S, R>(session: &S, rows: &[R], scope: &str, action: &str) -> ApiResult<()>
where
    S: Session,
    S::TenantId: DeserializeOwned,
    R: TenantRow,
{
    for row in rows {
        match row.tenant() {
            Some(value) => {
                let tenant: S::TenantId =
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

/// Declares `QueryAuthorizer` permission metadata on `meta` for `Session`-backed models.
pub fn add_query_permission_meta<M: Queryable>(
    meta: &mut RouteMeta,
    tenant_column: Option<&'static str>,
    scope: &'static str,
    action: &'static str,
) {
    if M::meta().query_permissions().is_empty() {
        let perm = format!("{scope}:{action}");
        if tenant_column.is_some() {
            meta.add_tenant_permission(perm);
        } else {
            meta.add_permission(perm);
        }
    } else {
        for perm in M::meta().query_permissions() {
            if tenant_column.is_some() {
                meta.add_tenant_permission((*perm).to_owned());
            } else {
                meta.add_permission((*perm).to_owned());
            }
        }
    }
}

/// Declares row mutation permission metadata on `meta` for `Session`-backed models.
pub fn add_row_permission_meta(
    meta: &mut RouteMeta,
    has_tenant: bool,
    scope: &'static str,
    action: &'static str,
) {
    let perm = format!("{scope}:{action}");
    if has_tenant {
        meta.add_tenant_permission(perm);
    } else {
        meta.add_permission(perm);
    }
}
