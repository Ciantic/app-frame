# App-Frame Architecture

## Workspace Crates

- `crates/appframe`: core framework library providing `schema`, `state`, `db`, `http`, `crud`, and `sdk` submodules
- `crates/appframe-macros`: proc-macro crate providing `DbModel`, `DbType`, `DbValue`, `DbQuery`, `DbProjection`, `DbInsert`, `DbPatch`, `DbMerge`, `DbDelete`, `Stateful`, and `#[http_route]`
- `crates/pgtest-server`: ephemeral PostgreSQL test server harness for integration tests
- `crates/user-service` and `crates/user-service-macros`: authentication, tenants, roles, and permission services built on `appframe`
- `crates/email-service`: email queue/template models built on `appframe::db`
- `examples/*`: runnable example services (`example-backend`, `http-custom-permissions`, `invoice-service`)

## `appframe/src/` Module Responsibilities

- `schema/`: target-neutral wire/domain schema AST (`SchemaExpr`, `SchemaField`), `Schema` trait and auto-deref `SchemaProbe`, `SchemaRegistry`, `FilterOperator`, and pure-data query metadata descriptors (`QueryRouteSpec`, `QueryEntitySpec`, `QueryFieldSpec`, `QueryRelationSpec`, `QueryRelationCardinality`)
- `state/`: typed dependency injection and request context layering (`FromState`, `SetState`, `Root`, `SelfIdx`, `Here`, `There`, `WithCtx`, `Auth`, `AuthIdx`, `HasAuth`, `Stateful`)
- `db/`: PostgreSQL connection pool (`Db`), model metadata traits (`Model`, `DbType`, `Queryable`, `Insertable`, `Patchable`, `Mergeable`, `Deletable`), query/insert/patch/merge/delete builders, `QueryRouteSpec::build`, and `db::ddl::DdlSchema` for SQL generation and live-DB schema verification
- `http/`: pure HTTP types (`Request`, `Response`, `Method`, `StatusCode`, `Bytes`), `Router`, `Route`, `Validated`, `Middleware`, `RouteMeta`, `Authenticator`, `ApiError`, `ApiResult`, and Hyper server runner
- `crud/`: HTTP-to-DB bridge containing generic CRUD routes (`query_route`, `insert_route`, `patch_route`, `merge_route`, `delete_route`), `crud::ops`, and `From<db::*Error> for http::ApiError` conversions
- `sdk/`: TypeScript and Zod v4 SDK generation (`ApiSpec`, `emit_ts`, `write_ts`) from `http::Router` and `schema` descriptors

## Module Dependency Rules (Acyclic DAG)

Dependencies between top-level directories in `crates/appframe/src/` must remain strictly one-way:

- `schema/` → *(no internal dependencies)*
- `state/` → *(no internal dependencies)*
- `db/` → `schema/`
- `http/` → `schema/`, `state/`
- `crud/` → `db/`, `http/`, `state/`, `schema/`
- `sdk/` → `schema/`, `http/`

## Encapsulation Guidelines

- Never add direct imports between `db/` and `http/`, between `schema/` and `db/`, or from `sdk/` into `db/`
- When a pure-data descriptor or vocabulary is shared across `db/`, `http/`, and `sdk/` (for example `FilterOperator` or `QueryRouteSpec`), define the data types in `schema/` and keep DB-specific builders (such as `QueryRouteSpec::build<M: Queryable>`) in `db/`
- When a `db/` type needs a `schema::Schema` implementation (such as `MergeAction` or `MergeOutcome`), implement the trait inside `db/`, not in `schema/`
- When `http/` and `db/` must be bridged (such as CRUD route handlers, query/mutation ops, or `From<db::*Error> for http::ApiError`), place that glue in `crud/` rather than coupling `http/` to `db/`
- When an `http/` type needs a `state/` trait implementation (such as `HasAuth for WithCtx<Validated<I>, S>`), place that impl in `http/`, not in `state/`
