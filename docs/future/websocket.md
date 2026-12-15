# Future Transport: WebSockets

How a WebSocket transport (`appframe::ws`) plugs into `appframe::api` alongside `appframe::http`.

## Module Placement & DAG

- Add `crates/appframe/src/ws/` as a leaf transport module alongside `http/`.
- Dependencies follow the existing acyclic DAG: `ws/` → `api/`, `state/`.
- `ws::CompiledRouter<S>` borrows `&api::Router<S>` (just like `http::CompiledRouter::from_router(&router)`), so the same `api::Router<S>` can serve HTTP, WebSocket, and `sdk::ApiSpec` simultaneously.

## Route Indexing & Dispatch

- `ws::CompiledRouter::from_router(&router)` indexes routes into a `HashMap<String, api::Handler<S>>` keyed by `route.metadata.operation_id`.
- Routes without an `operation_id` are skipped (all `#[http_route]` and `crud::*` routes set `operation_id` by default, and `Route::of_handler(...).with_operation_id(...)` covers non-HTTP RPC routes).
- Dispatching a message looks up `op` in the map and calls `handler(state.clone(), req).await`.

## Message Envelope & Error Rendering

- Each incoming text/binary WebSocket frame carries a JSON RPC envelope:
  - `id`: correlation ID echoed back in the response frame
  - `op`: target `operation_id`
  - `params`: optional key/value map populated into `req.path_params`
  - `query`: optional query string (or JSON object serialized to `req.query` / `req.body`)
  - `body`: optional JSON payload serialized into `req.body`
- The handler returns `ApiResult<Response>` without HTTP `problem+json` formatting:
  - `Ok(res)` → send `{ "id": ..., "ok": true, "status": res.status.as_u16(), "body": ... }`
  - `Err(err)` → render `ApiError` directly into a WebSocket error frame `{ "id": ..., "ok": false, "error": { "code": ..., "detail": ... } }`
- Unknown `op` returns an error frame mapped from `ApiError::NotFound`.

## Authentication

- **Handshake auth (recommended for stateful WS connections)**:
  - Authenticate once during the HTTP `Upgrade` request using `api::Authenticator` (reading cookies or `Authorization` headers).
  - Wrap the root state in `WithCtx::new(Auth(session), state)` and compile the inner `Router<WithCtx<Auth<Sess>, S>>` for WebSocket dispatch.
  - Existing `#[global_permission]`, `#[tenant_permission]`, and `crud` authorizers work unchanged because they only depend on `state::HasAuth`.
- **Per-message auth**:
  - If frames carry credentials in envelope metadata, map them into `req.headers` and reuse a router already wrapped with `api::authenticate(...)`.

## Serving Alongside HTTP

- Extend `http/` (or a shared server entry point) with an upgrade hook on a configured path (e.g. `/ws`) that hands the upgraded stream to `ws::CompiledRouter<S>`.
- Non-HTTP routes (`http: None`) registered on the shared `api::Router<S>` are automatically skipped by `http::CompiledRouter` and exposed only over `ws::CompiledRouter`.

## Small `api/` / `crud/` Adjustments Needed

- **`crud::QueryRoute`**: currently parses `ListParams` from URL-encoded `req.query`; add a fallback to parse `req.body` when `req.query` is empty so WS clients can send JSON filter payloads directly.
- **Push / subscriptions (optional, later)**: `RouteMeta` or an optional `ws: Option<WsEndpoint>` on `api::Route` is only needed if server-pushed event streams are added beyond request/response RPC.
