# httpkit

How `httpkit` and `httpkit-macros` generate axum routes for the dbkit query,
insert, patch and delete builders. Implemented in `crates/httpkit`,
`crates/httpkit-macros` and the dbkit tenant support.

See [next steps](httpkit/next-steps.md) for the remaining work before exposing
routes.

## Scope

- One read endpoint per entity: a query endpoint that uses `appframe::db::Query`.
- One insert, one patch and one delete endpoint per entity.
- No separate list/get endpoints: a client filters by primary key with `eq` for
  one row and `any` for a batch.
- Permission checks go through `UserSession::has_permission`, which takes a
  `user_service::permissions::Permission` and handles both global and tenant cases.
- `httpkit` stays independent of `user-service` and tenancy; `user-service`
  supplies `TenantSession`, `TenantAuth`, and the permission attributes.

## Routes

Every entity uses one path and exposes only the operations declared in
`crud!`:

- `GET /{entity}?q=<query json>` returns `200 Vec<Model>`.
- `POST /{entity}` takes `Vec<ModelInsert>` and returns `201 Vec<ModelPK>`.
- `PATCH /{entity}` takes `Vec<ModelPatch>` and returns `204`.
- `DELETE /{entity}` takes `Vec<ModelPKV>` and returns `204`.

Delete has no item route: one `DELETE` with a vector of keys. Batching matches
the dbkit builders and avoids a second path shape.

## Query endpoint

- Input is one URL parameter holding the dbkit query JSON:
  `GET /widgets?q={"filters":{"tenant_id":"...","id":"..."},"limit":20}`.
- `httpkit` parses it with `Query::<ModelColumn>::parse`.
- A missing `q` means no filters, ordering or paging.
- Apply `appframe::http::DEFAULT_LIMIT` (1000) when `limit` is absent; `MAX_LIMIT`
  already rejects a larger explicit limit.
- Reject `select` in the first version and return full rows. Projections need
  `DbSelect` and a response type decision, so they are separate work.
- Return `Vec<Model>`, not a page envelope. Total count is not part of the
  query builder.

Primary keys get `#[db(query_ops(eq, any))]`; on the example model that is
`Widget.id`. One endpoint then covers both single-row and batch reads:

- `{"filters":{"id":"018f..."}}` reads one row.
- `{"filters":{"id__any":["018f...","0190..."]}}` reads several.

## Permission model

Permission depends on the request, not just the route. The query handler runs:

1. Extract `CurrentSession`; a missing or expired session is `401`.
2. Parse `q`; malformed input is `400`.
3. Derive the tenant scope from the filters.
4. Call `has_permission`; denial is `403`.
5. Build and execute the query.

The tenant rule:

- A tenant filter in the query means tenant-specific permission.
- No tenant filter means global permission.
- A tenant filter under `or` is rejected: `{"or":[{"tenant_id":"a"},{"id":"b"}]}`
  would otherwise return rows outside tenant `a` while only checking `a`.
- Only `eq` and `any` on the tenant column count as a scope. `neq`, `is_null`,
  `between` and the rest are rejected as tenant selectors.
- `any` may name several tenants; every tenant must pass `has_permission` with
  its tenant permission.
- A model without a tenant column cannot produce a tenant scope, so its query
  is global.

`appframe::http::filter_values` walks the public filter tree generically, and `user-service`
builds `tenant_scope` on top of it:

```rust
enum TenantScope {
    Global,
    Tenants(Vec<TenantId>),
}

fn tenant_scope(
    filters: &[RawFilter],
    tenant_column: &str,
) -> ApiResult<TenantScope>;
```

Values are read through `Operand::One` and `Operand::List` using
`Bind::as_json()` and deserialized into `TenantId`.

## Tenant-owned models

A table that belongs to a tenant marks its ownership column with a dbkit role:

```rust
#[db(tenant)]
#[db(pgtype = "uuid")]
#[db(sqlite_type = "text")]
pub tenant_id: TenantId,
```

The role is legal on one table column, not on a fragment or subquery. The
tenant column must be non-null and must not have a default, so every write
states its tenant explicitly; the derive rejects a nullable or defaulted
tenant column. The column may also be `#[db(primary_key)]`; the predicate is
then already in the key and is not rendered a second time.
`#[db(tenant_owned)]` is an acceptable alternative name, but `#[db(tenant)]`
fits the existing role annotations.

`#[derive(DbModel)]` records the column as `TableMeta.tenant:
Option<&'static str>` and generates `impl appframe::db::TenantOwned for Widget` with
the tenant column. The input derives use it:

- `<Model>Insert` keeps the tenant column as a required plain field and exposes
  it through `TenantRow`.
- `<Model>Patch` makes the tenant column a required plain field, like the
  primary key and version. It is not a `Patch<T>`, so it cannot be changed. The
  patch renderer adds `AND "tenant_id" = $n` to `WHERE`.
- `<Model>PKV` includes the tenant column beside the primary key, unless the
  key already contains it. The delete renderer adds it to `WHERE`.
- `<Model>PK` stays the primary key returned by insert; the caller already
  supplied the tenant.

`TenantRow` exposes the tenant value an input carries, without making the
macro branch on whether the model is tenant-owned:

```rust
pub trait TenantRow {
    fn tenant(&self) -> Option<&dyn Bind>;
}
```

`InsertRow`, `PatchRow` and `DeleteKey` require `TenantRow`. Every generated
insert, patch and key type implements it: a tenant-owned model returns
`Some(&self.tenant_id)`, a model without `#[db(tenant)]` returns `None`. The
renderers append the tenant predicate whenever `tenant()` is `Some`, and the
`user-service` permission helper parses the value into `TenantId` through
`Bind::as_json()`.

This keeps `#[db(tenant)]` as the single source of truth. The macro cannot see
the model's derives or annotations, so a runtime `Option` is what lets one
generated wrapper work for both tenant-owned and global models.

The generated patch SQL becomes:

```sql
UPDATE "widget"
SET "name" = $1, "version" = "version" + 1, "updated_at" = now()
WHERE "id" = $2 AND "tenant_id" = $3 AND "version" = $4
```

Checking a tenant id from the request body is not sufficient by itself. If the
tenant is not part of the row predicate, a caller authorized for tenant A can
claim A in the request and still target tenant B's row by primary key. The
predicate makes that write affect zero rows, which becomes `409 Conflict`.

## Writes and tenancy

`user-service` checks a write batch through one helper:

```rust
fn authorize_rows<S: TenantSession, R: TenantRow>(
    session: &S,
    rows: &[R],
    scope: &str,
    action: &str,
) -> ApiResult<()>;
```

For each row it reads `TenantRow::tenant()`:

- `Some(value)` checks a tenant permission after deserializing the value into
  `TenantId`;
- `None` checks a global permission.

Then:

- Insert: check entries before the insert.
- Patch: check entries before the update; the tenant predicate makes the
  update affect only a row of that tenant.
- Delete: check keys before the delete; the tenant predicate does the same for
  delete.
- Query: derive `tenant_column` from `TableMeta.tenant` instead of repeating it
  in `crud!`.

A batch may span tenants. Every entry or key must pass its own permission
check; one denial rejects the whole batch before any SQL runs.

## Session and permissions

`httpkit` exposes generic `*Authorizer` traits (`QueryAuthorizer`, `InsertAuthorizer`,
`PatchAuthorizer`, `MergeAuthorizer`, `DeleteAuthorizer`) and `HasAuth` without knowing
about `TenantId` or `scope:action` permissions.

`user-service` defines the `TenantSession` contract and `TenantAuth<Sess>` wrapper:

```rust
pub trait TenantSession {
    fn has_permission(&self, permission: &Permission<'_>) -> bool;
}

pub enum Permission<'a> {
    Global { scope: &'a str, action: &'a str },
    Tenant { tenant_id: TenantId, scope: &'a str, action: &'a str },
}

pub fn authorize<S: TenantSession>(
    session: &S,
    permission: &Permission<'_>,
) -> ApiResult<()>;
```

One method is enough because the enum already separates global from tenant
permission. `authorize` becomes a thin mapping from `false` to `403`, and a new
permission variant later does not grow the session trait.

`user-service` owns the authenticator and implements `TenantSession` for `UserSession`:

- `pub type CurrentSession = TenantAuth<UserSession>;` implements `httpkit`'s
  `*Authorizer` traits generically.
- `SessionAuthenticator` reads `Cookie: session=...` first and falls back to
  `Authorization: Bearer ...`.
- It hashes the raw token with SHA-256 and compares the lowercase hex against
  `user_session.token_hash`, then rejects revoked or expired sessions.
- `UserSession::has_permission` matches the enum and applies the global or
  tenant rule.
- `UserSession::token_hash` carries `#[db(query_ops(eq))]` for the lookup.

```rust
impl crate::permissions::TenantSession for UserSession {
    fn has_permission(&self, permission: &crate::permissions::Permission<'_>) -> bool {
        match permission {
            crate::permissions::Permission::Global { scope, action } => {
                self.has_global_permissions(scope, action)
            }
            crate::permissions::Permission::Tenant {
                tenant_id,
                scope,
                action,
            } => self.has_tenant_permissions(*tenant_id, scope, action),
        }
    }
}
```

The two named methods above are implementation details of `UserSession`, not
part of the `TenantSession` contract; they can also be inlined into `has_permission`.
The public session API is the single enum-based method.

The sketch currently returns `true`; the real checks must land before any route
is exposed.

## Runtime API

`httpkit` owns the operation logic as generic functions; the macro generates
only wiring.

```rust
pub async fn query<S, C>(state: &S, query: Query<C>)
    -> ApiResult<Json<Vec<C::Model>>>;
pub async fn insert<S, P>(state: &S, entries: Vec<P>)
    -> ApiResult<(StatusCode, Json<Vec<P::Key>>)>;
pub async fn patch<S, P>(state: &S, entries: Vec<P>) -> ApiResult<StatusCode>;
pub async fn delete<S, K>(state: &S, keys: Vec<K>) -> ApiResult<StatusCode>;
```

The generated handler names the concrete column, insert, patch and key types.
The functions are not constrained by per-model capability traits: the same
model may be mounted by several `crud!` invocations, and each generated trait
impl would collide.

`S` implements a small `DbState` trait that returns the `PgPool`; this avoids
depending on a particular application state struct.

Validation runs before the builders. dbkit itself does not validate patch or
insert inputs.

## Macro

`httpkit-macros` provides a service-level macro rather than a derive on the
model. The same model may be mounted at different paths, with different
guards, in different binaries.

The examples use a made-up `Widget` model with an `id` primary key and a
`tenant_id` column. `model` is the model's path; the generated insert, patch,
key and column types are found by suffixing its last segment in the same
module, so pass a qualified path when the model is imported from elsewhere.

```rust
appframe::http::crud! {
    model = Widget,
    path = "/widgets",
    state = AppState,
    session = crate::auth::CurrentSession,

    query  { scope = "widget", action = "read" },
    insert { scope = "widget", action = "create" },
    patch  { scope = "widget", action = "update" },
    delete { scope = "widget", action = "delete" },
}
```

`Widget` is tenant-owned. The macro calls `authorize_rows` for every write
batch; each entry or key decides through `TenantRow` whether it carries a
tenant. A model without `#[db(tenant)]` returns `None` and falls back to global
permission. `TableMeta.tenant` supplies the query column, so `tenant_column` is
only a query-side override; tenant-owned writes require the annotation.

Operations are opt-in. A block that is absent generates no route, no handler
and no trait impl, so a model can expose a subset:

```rust
appframe::http::crud! {
    model = Widget,
    path = "/widgets",
    state = AppState,
    session = crate::auth::CurrentSession,

    query  { scope = "widget", action = "read" },
    insert { scope = "widget", action = "create" },
}
```

This mounts `GET` and `POST` only; `PATCH` and `DELETE` are not exposed. The
model needs `DbInsert` for the insert block, but does not need `DbPatch` or
`DbDelete`. At least one operation block is required. A declared block whose
derived type is missing, such as `insert` without `DbInsert`, fails at the
missing `WidgetInsert`; the macro only sees the model name, not its derives.

The macro expands to a module named from the path, for example
`httpkit_routes_widgets`, containing:

- Handler wrappers only for the declared operations, naming `WidgetColumn`,
  `WidgetInsert`, `WidgetPatch` or `WidgetPKV` as needed.
- `routes(state) -> Router`, which registers one method router on the path.

A model may be mounted repeatedly at different paths because the macro does
not generate per-model trait impls.

The query wrapper checks permission after parsing, because the tenant scope is
inside the query payload. Write wrappers check each entry or key after parsing
the body and before the database call; if pre-body authorization matters, a
`Can<...>` extractor can run before `Json`.

## Route trait

No handler or guard fields on `Route`. Handlers have different extractor
types, and the query permission depends on parsed data, so neither fits a
uniform field. Keep routing as plain axum:

- each generated route is a concrete `MethodRouter<S>`;
- `Route<S>` may remain a thin metadata struct with method, path and router, or
  be omitted entirely;
- an object-safe trait with `fn into_router(self: Box<Self>)` is only needed
  for a runtime registry or OpenAPI generation later.

## Errors

HTTP errors use `application/problem+json`. WebSocket errors carry the same
problem object in `body`. Clients can branch on these stable `type` values.

- `/problems/permission-denied` (403) covers application permission checks,
  missing database grants and row-level security rejections.
- `/problems/unique-violation` (409) indicates a duplicate value.
- `/problems/foreign-key-violation` (409) indicates an invalid reference.
- `/problems/version-conflict` (409) indicates a stale version.
- `/problems/check-violation` (422) indicates a failed check constraint.
- `/problems/not-null-violation` (422) indicates a missing required value.

These problems have predefined `title` and `detail` strings. Database messages,
constraint names and rejected values stay out of the response.

The TypeScript SDK exposes these failures as `ProblemError` through both
`exec` and `safeExec`. Its `code` equals the full `body.type` path.

```ts
const result = await client.safeExec(operation);
if (!result.ok && result.error instanceof ProblemError) {
  if (result.error.code === "/problems/version-conflict") {
    await reloadRecord();
  }
}
```

Other framework problems use `about:blank`. Invalid query input and empty
batches return 400, missing authentication returns 401, and missing records
return 404. Validation failures return 422 with structured `errors`.
Internal errors are logged and return 500 without a detail message.

## Security notes

- Do not expose `user_session` through `crud!` without column restrictions;
  `token_hash` would become readable.
- Writes are tenant-isolated by the tenant predicate. Query isolation still
  depends on the tenant-filter rule above.
- A missing tenant filter with global permission reads every tenant's rows, by
  design.
- Tenant filters under `or` must be rejected; otherwise the scope is not a
  bound on the result.

## Decisions

- Default query limit is `appframe::http::DEFAULT_LIMIT` = 1000.
- Errors use `application/problem+json`.
- `CurrentSession` reads `Cookie: session=...`, then falls back to
  `Authorization: Bearer ...`, and compares a SHA-256 hex hash.
- `#[db(tenant)]` may share a column with `#[db(primary_key)]`; the tenant
  predicate is skipped when the primary key already contains it.
- Patch and delete order predicates as primary key, tenant, version.

## Implemented

- dbkit has `#[db(tenant)]`, `TableMeta.tenant`, `TenantOwned`, `TenantRow`,
  tenant-aware keys and tenant predicates in patch and delete.
- `Tenant` exists in `user-service` with `id: TenantId` and `name: String`.
- Primary keys carry `#[db(query_ops(eq, any))]`; `token_hash` carries
  `#[db(query_ops(eq))]`.
- `httpkit` has `ApiError`, `HasAuth`, `filter_values`, the `*Authorizer` traits,
  the generic operations, and `#[http_route]` / `#[http_route_guard]`.
- `user-service` has `AppState`, `CurrentSession` (`TenantAuth<UserSession>`),
  `TenantSession`, `Permission`, `tenant_scope`, `authorize_query`, `authorize_rows`,
  and `user-service-macros` (`#[global_permission]`, `#[tenant_permission]`, `#[derive(OwnerTenantIds)]`).
- `httpkit-macros` provides `crud!`, including opt-in operations.

## Remaining work

- Replace the placeholder permission methods with real authorization.
- Decide whether a tenant model may expose writes that are deliberately global.
- Add end-to-end HTTP tests once login exists; current tests cover dbkit
  rendering, permission helpers and router construction.
