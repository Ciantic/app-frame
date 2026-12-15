# App-Frame Architecture

## Workspace Crates

- `crates/appframe`: core framework library providing `schema`, `state`, `db`, `api`, `http`, `crud`, and `sdk` submodules
- `crates/appframe-macros`: proc-macro crate providing `DbModel`, `DbType`, `DbValue`, `DbQuery`, `DbProjection`, `DbInsert`, `DbPatch`, `DbMerge`, `DbDelete`, `Stateful`, and `#[http_route]`
- `crates/pgtest-server`: ephemeral PostgreSQL test server harness for integration tests
- `crates/user-service` and `crates/user-service-macros`: authentication, tenants, roles, and permission services built on `appframe`
- `crates/email-service`: email queue/template models built on `appframe::db`
- `examples/*`: runnable example services (`example-backend`, `http-custom-permissions`, `invoice-service`)

## `appframe/src/` Module Responsibilities

- `schema/`: target-neutral wire/domain schema AST (`SchemaExpr`, `SchemaField`), `Schema` trait and auto-deref `SchemaProbe`, `SchemaRegistry`, `FilterOperator`, and pure-data query metadata descriptors (`QueryRouteSpec`, `QueryEntitySpec`, `QueryFieldSpec`, `QueryRelationSpec`, `QueryRelationCardinality`)
- `state/`: typed dependency injection and request context layering (`FromState`, `SetState`, `Root`, `SelfIdx`, `Here`, `There`, `WithCtx`, `Auth`, `AuthIdx`, `HasAuth`, `Stateful`)
- `db/`: PostgreSQL connection pool (`Db`), model metadata traits (`Model`, `DbType`, `Queryable`, `Insertable`, `Patchable`, `Mergeable`, `Deletable`), query/insert/patch/merge/delete builders, `QueryRouteSpec::build`, and `db::ddl::DdlSchema` for SQL generation and live-DB schema verification
- `api/`: transport-agnostic routing (`Router`, `Route`, `HttpEndpoint`, `Validated`, `Middleware`, `RouteMeta`), request/response types (`Request`, `Response`, `Handler`, `Method`, `StatusCode`, `Bytes`), `Authenticator`, and `ApiError`/`ApiResult`
- `http/`: HTTP transport adapter (`CompiledRouter`, `serve`, and RFC 9457 `error_to_response` on `hyper` and `matchit`)
- `crud/`: API-to-DB bridge containing generic CRUD routes (`query_route`, `insert_route`, `patch_route`, `merge_route`, `delete_route`), `crud::ops`, and `From<db::*Error> for api::ApiError` conversions
- `sdk/`: TypeScript and Zod v4 SDK generation (`ApiSpec`, `emit_ts`, `write_ts`) from `api::Router` and `schema` descriptors

## Module Dependency Rules (Acyclic DAG)

Dependencies between top-level directories in `crates/appframe/src/` must remain strictly one-way:

- `schema/` → *(no internal dependencies)*
- `state/` → *(no internal dependencies)*
- `db/` → `schema/`
- `api/` → `schema/`, `state/`
- `http/` → `api/`, `state/`
- `crud/` → `db/`, `api/`, `state/`, `schema/`
- `sdk/` → `schema/`, `api/`

## Encapsulation Guidelines

- Never add direct imports between `db/` and `api/` or `http/`, between `schema/` and `db/`, from `api/` into `http/`, from `crud/` into `http/`, or from `sdk/` into `db/` or `http/`
- When a pure-data descriptor or vocabulary is shared across `db/`, `api/`, and `sdk/` (for example `FilterOperator` or `QueryRouteSpec`), define the data types in `schema/` and keep DB-specific builders (such as `QueryRouteSpec::build<M: Queryable>`) in `db/`
- When a `db/` type needs a `schema::Schema` implementation (such as `MergeAction` or `MergeOutcome`), implement the trait inside `db/`, not in `schema/`
- When `api/` and `db/` must be bridged (such as CRUD route handlers, query/mutation ops, or `From<db::*Error> for api::ApiError`), place that glue in `crud/` rather than coupling `api/` to `db/`
- When an `api/` type needs a `state/` trait implementation (such as `HasAuth for WithCtx<Validated<I>, S>`), place that impl in `api/`, not in `state/`
