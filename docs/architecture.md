# App-Frame Architecture

## Workspace Crates

- `crates/appframe`: core framework library providing `schema`, `state`, `validation`, `db`, `api`, `http`, `crud`, `sdk`, and optional `ws` (feature `ws`) submodules
- `crates/appframe-codegen`: shared code generation backend for `appframe` DB model, query, insert, patch, merge, and delete implementations (no proc-macro entry points)
- `crates/appframe-macros`: proc-macro crate providing `db_model!`, `DbModel`, `DbCodec`, `DbType`, `DbJson`, `DbValue`, `DbQuery`, `DbProjection`, `DbInsert`, `DbPatch`, `DbMerge`, `DbDelete`, `Stateful`, `Schema`, `Validate`, `ValidateFields`, `#[payload]`, `#[http_route]`, and `#[ws_route]`
- `crates/appframe-build`: build-script generator that parses annotated PostgreSQL and SQLite SQL schema files into `appframe` model code in `OUT_DIR`
- `crates/pgtest-server`: ephemeral PostgreSQL test server harness for integration tests
- `crates/user-service` and `crates/user-service-macros`: authentication, tenants, roles, and permission services built on `appframe`
- `crates/email-service`: email queue/template models built on `appframe::db`
- `examples/*`: runnable example services (`example-backend`, `example-websocket-chat`, `http-custom-permissions`, `invoice-service`, `todos-schema-first`)

## `appframe/src/` Module Responsibilities

- `schema/`: target-neutral wire/domain schema AST (`SchemaExpr`, `SchemaField`), `Schema` trait and auto-deref `SchemaProbe`, `SchemaRegistry`, `FilterOperator`, and pure-data query metadata descriptors (`QueryRouteSpec`, `QueryEntitySpec`, `QueryFieldSpec`, `QueryRelationSpec`, `QueryRelationCardinality`)
- `state/`: typed dependency injection and request context layering (`FromState`, `SetState`, `Root`, `SelfIdx`, `Here`, `There`, `WithCtx`, `Auth`, `AuthIdx`, `HasAuth`, `HasDb`, `Stateful`)
- `validation/`: structured validation errors (`ValidationError`, `ValidationErrors`), `ValidationContext`, `Validate`/`ValidateFields` traits and derives, autoref `ValidateProbe`, and built-in rules
- `db/`: [PostgreSQL and SQLite](dbkit/dialects.md) database trait (`Db`) with `PgDb`, `SqliteDb`, and runtime-dispatched `AnyDb`, model metadata traits (`Model`, `DbType`, `Queryable`, `Insertable`, `Patchable`, `Mergeable`, `Deletable`), query/insert/patch/merge/delete builders, `QueryRouteSpec::build`, and `db::ddl::DdlSchema` for SQL generation and live-DB schema verification
- `api/`: transport-agnostic routing (`Router`, `Route`, `RouteKind`, `HttpEndpoint`, `Validated`, `Middleware`, `RouteMeta`, `StreamSpec`, `StreamKind`), request/response/stream types (`Request`, `Response`, `Handler`, `StreamEvent`, `EventStream`, `StreamContext`, `StreamHandler`, `Method`, `StatusCode`, `Bytes`), `Authenticator`, `#[http_route]`, `#[ws_route]`, and `ApiError`/`ApiResult`
- `http/`: HTTP transport adapter (`CompiledRouter`, `UpgradeHandler`, `serve`, `CompiledRouter::serve_with_upgrade`, and RFC 9457 `error_to_response` on `hyper` and `matchit`)
- `ws/` *(optional `ws` Cargo feature)*: WebSocket transport adapter (`CompiledRouter`, `WsConfig`, `ClientFrame`, `ServerFrame`, `upgrade_handler`, `serve` on `tokio-tungstenite`) supporting multiplexed RPC (opt-out via `WsConfig::streams_only()` or `no_ws`) and pure stream routes
- `crud/`: API-to-DB bridge containing generic CRUD routes (`query_route`, `insert_route`, `patch_route`, `merge_route`, `delete_route`), `crud::ops`, and `From<db::*Error> for api::ApiError` conversions
- `sdk/`: TypeScript and Zod v4 SDK generation (`ApiSpec`, `RouteSpec`, `StreamRouteSpec`, `emit_ts`, `write_ts`) from `api::Router` and `schema` descriptors

## Module Dependency Rules (Acyclic DAG)

Dependencies between top-level directories in `crates/appframe/src/` must remain strictly one-way:

- `schema/` → *(no internal dependencies)*
- `state/` → *(no internal dependencies)*
- `validation/` → `schema/`
- `db/` → `schema/`, `validation/`
- `api/` → `schema/`, `state/`, `validation/`
- `http/` → `api/`, `state/`, `validation/`
- `ws/` → `api/`, `state/`, `http/`, `validation/`
- `crud/` → `db/`, `api/`, `state/`, `schema/`, `validation/`
- `sdk/` → `schema/`, `api/`

## Encapsulation Guidelines

- Never add direct imports between `db/` and `api/`, `http/`, or `ws/`, between `schema/` and `db/`, from `api/` into `http/` or `ws/`, from `crud/` into `http/` or `ws/`, or from `sdk/` into `db/`, `http/`, or `ws/`
- When a pure-data descriptor or vocabulary is shared across `db/`, `api/`, and `sdk/` (for example `FilterOperator` or `QueryRouteSpec`), define the data types in `schema/` and keep DB-specific builders (such as `QueryRouteSpec::build<M: Queryable>`) in `db/`
- When a `db/` type needs a `schema::Schema` implementation (such as `MergeAction` or `MergeOutcome`), implement the trait inside `db/`, not in `schema/`
- When `api/` and `db/` must be bridged (such as CRUD route handlers, query/mutation ops, or `From<db::*Error> for api::ApiError`), place that glue in `crud/` rather than coupling `api/` to `db/`
- When an `api/` type needs a `state/` trait implementation (such as `HasAuth for WithCtx<Validated<I>, S>`), place that impl in `api/`, not in `state/`
