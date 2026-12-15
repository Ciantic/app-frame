# Future Transport: WebSockets

How a WebSocket transport (`appframe::ws`) plugs into `appframe::api` alongside `appframe::http`, supporting both **normal HTTP routes called in request -> response style** and **pure WebSocket stream routes** over a single multiplexed connection.

## Overview & Two Route Modes on One Connection

A single WebSocket endpoint (e.g. `GET /ws` with `Upgrade: websocket`) multiplexes two kinds of routes simultaneously:

- **Request/Response routes (HTTP routes + optional WS-only RPC routes)**:
  - Existing `crud::*` and `#[http_route]` routes can be called over WebSocket in request -> response style using their `operation_id`.
  - Reuses the exact same validation, middleware, authorization, and `sdk-ts` `HttpOperation` descriptors.
  - Non-HTTP RPC routes (`http: None`, `ws_rpc: true`) can also be registered for WS-only request/response calls.
- **Pure WebSocket stream routes**:
  - Long-lived server-pushed (and optionally bidirectional) streams that clients subscribe to over the same connection (e.g. live entity updates, notifications, job progress).
  - Participates in `FromState` DI, `HasAuth` / `#[global_permission]` / `#[tenant_permission]` authorization, input validation, and `sdk::ApiSpec` schema generation.

## Module Placement & Acyclic DAG

- Add `crates/appframe/src/ws/` as a leaf transport module alongside `http/` (optionally gated behind a `ws` Cargo feature).
- Preserve the strict acyclic DAG: `ws/` -> `api/`, `state/` (no imports from `api/`, `crud/`, `db/`, or `sdk/` into `ws/`).
- Keep stream handler primitives in `api/` strictly transport-agnostic (using `futures_core::Stream`, `Bytes`, and JSON, never `tungstenite` or `hyper` WebSocket types).
- `ws::CompiledRouter<S>` borrows `&api::Router<S>` (mirroring `http::CompiledRouter::from_router(&router)`), so one `api::Router<S>` backs `http::CompiledRouter`, `ws::CompiledRouter`, and `sdk::ApiSpec` simultaneously.

## Representing Both Route Kinds in `api/`

### Normal HTTP Routes Callable Over WebSocket

- Existing `Route` values already carry `operation_id`, `Handler<S>`, and `RouteMeta` schemas (`query_schema`, `body_schema`, `output_schema`, `errors`).
- Add `pub ws_rpc: bool` (default `true`, mirroring `batchable: bool`) to `RouteMeta` with `.with_ws_rpc(false)` and `#[http_route(..., no_ws)]` opt-out for HTTP-only routes (such as cookie-issuing login/logout, large file downloads, or `/health`).
- Routes with `http: None` and `ws_rpc: true` are automatically skipped by `http::CompiledRouter` and exposed only over `ws::CompiledRouter`.

### Pure WebSocket Stream Routes

- Introduce transport-agnostic stream primitives in `crates/appframe/src/api/`:
  - `StreamEvent`: serialized payload (`Bytes`, JSON/text/binary).
  - `EventStream = Pin<Box<dyn Stream<Item = ApiResult<StreamEvent>> + Send + 'static>>` (using `futures_core::Stream`, already in `crates/appframe/Cargo.toml`).
  - `StreamContext`: carries a cancellation signal (cancelled on `unsubscribe` or disconnect) and an optional client-to-server `mpsc::Receiver<Bytes>` for bidirectional streams.
  - `StreamHandler<S> = Arc<dyn Fn(S, Request, StreamContext) -> BoxFuture<'static, ApiResult<EventStream>> + Send + Sync>`.
- Represent both route kinds in `Route<SOut, SIn>` via `RouteKind<S>` (`RequestResponse(Handler<S>)` vs `Stream(StreamHandler<S>)`):
  - Pure stream routes keep `http: None` so `http::CompiledRouter` automatically skips them.
  - `ws::CompiledRouter` indexes `RequestResponse` routes (where `ws_rpc == true`) and `Stream` routes separately by `operation_id`.
- Add `pub stream: Option<StreamSpec>` to `RouteMeta`:
  - `kind: StreamKind` (`ServerPush` or `Bidirectional`).
  - `event_schema: SchemaExpr` for server-pushed items.
  - `client_message_schema: Option<SchemaExpr>` for bidirectional client messages.
  - Reuse `RouteMeta::body_schema` / `query_schema` for subscribe-time input and `RouteMeta::errors` for subscribe-time rejections.

### Generalizing `Middleware<SOut, SIn>`

- Today `Middleware<SOut, SIn>` only transforms `Handler<SIn> -> Handler<SOut>`.
- All pre-handler middlewares (`identity`, `guard`, `provide_result`, `provide_sync`, `authenticate`, `#[global_permission]`, `#[tenant_permission]`) only transform `(SOut, Request) -> ApiResult<(SIn, Request)>` before the handler runs.
- Extend `Middleware<SOut, SIn>` to wrap both `Handler` and `StreamHandler` (either storing both `apply_rpc` and `apply_stream` populated automatically by all built-in constructors, or separating pre-handler transforms from response-wrapping transforms).
- Result: `Router::with_middleware(authenticate(auth))`, `Router::scope(...)`, `with_after_validation_guard(...)`, and permission macros run identically on pure WS stream routes *at subscribe time*, rejecting unauthorized subscriptions before any stream is spawned.

### Macro Ergonomics (`#[ws_route]`)

- Mirror `#[http_route]` in `crates/appframe-macros/` with `#[ws_route(operation_id = "...")]`:
  - Preserves the Rust function and emits `<fn_name>::route() -> Route<S, S>`.
  - Parses and validates subscribe input into `WithCtx<Validated<Input>, S>`.
  - Reuses `#[http_route_guard]` (aliased or generalized to `#[route_guard]`) so `#[global_permission]` and `#[tenant_permission]` work unchanged.
  - Extracts `FromState` dependencies and wraps the returned `ApiResult<impl Stream<Item = ApiResult<Event>>>` into `EventStream`.

## Multiplexed Wire Protocol

Align JSON field names with `sdk-ts/src/batch.ts` (`kind`, `id`, `operationId`, `params`, `query`, `body`, `status`).

### Client -> Server Frames

- `request` (call an HTTP or WS-only RPC route):
  ```json
  {
    "kind": "request",
    "id": "req-1",
    "operationId": "queryInvoice",
    "params": { "id": "0195..." },
    "query": "q=...",
    "body": { "filters": { "tenant_id": "..." } }
  }
  ```
- `subscribe` (open a pure WS stream route):
  ```json
  {
    "kind": "subscribe",
    "id": "sub-1",
    "operationId": "invoiceEvents",
    "params": {},
    "query": "",
    "body": { "tenant_id": "..." }
  }
  ```
- `unsubscribe` (close an active stream):
  ```json
  { "kind": "unsubscribe", "id": "sub-1" }
  ```
- `stream_message` (send a client message to an active bidirectional stream):
  ```json
  { "kind": "stream_message", "id": "sub-1", "body": { "ack": 42 } }
  ```
- `ping` / `auth` (optional application-level heartbeat and in-band token refresh frames).
- Declarative `batch` / `transaction` payloads (`BatchEntry[]`) run over normal `request` frames targeting the batch route (see [Transaction Batching](#transaction-batching)).

### Server -> Client Frames

- `response` (RPC result; errors use the same `status` + structured error `body` so `sdk-ts` `resolveError` works unchanged):
  ```json
  { "kind": "response", "id": "req-1", "status": 200, "body": [] }
  ```
  ```json
  {
    "kind": "response",
    "id": "req-2",
    "status": 403,
    "body": { "title": "Forbidden", "status": 403 }
  }
  ```
- `subscribed` (explicit ack sent only after subscribe validation and authorization succeed):
  ```json
  { "kind": "subscribed", "id": "sub-1" }
  ```
- `event` (one item emitted by an active stream):
  ```json
  { "kind": "event", "id": "sub-1", "data": { "invoice_id": "0195..." } }
  ```
- `stream_end` (clean server-side stream completion):
  ```json
  { "kind": "stream_end", "id": "sub-1" }
  ```
- `stream_error` (subscribe rejection or mid-stream fatal error; terminates only `sub-1` without closing the WebSocket connection):
  ```json
  {
    "kind": "stream_error",
    "id": "sub-1",
    "status": 403,
    "body": { "title": "Forbidden", "status": 403 }
  }
  ```
- `pong` / `error` (connection-level protocol error for malformed JSON or unknown frame `kind`).

### Correlation IDs

- Client supplies a unique `id` per in-flight `request` or active `subscribe`.
- Duplicate active subscription IDs are rejected with `stream_error` (`409 Conflict`).
- IDs are freed once `response`, `stream_end`, `stream_error`, or `unsubscribe` completes.

## Connection Lifecycle, Concurrency, Backpressure & Cancellation

- **Per-connection state**:
  - Single writer task draining a bounded outbound `tokio::sync::mpsc::Sender<ServerFrame>` into the WebSocket sink.
  - `active_subscriptions: HashMap<String, SubscriptionHandle>` holding each stream's cancellation handle and optional client-to-server `mpsc::Sender<Bytes>`.
  - Bounded concurrency via `tokio::sync::Semaphore` for max in-flight RPCs and a configurable cap on max active subscriptions per connection.
- **RPC dispatch**:
  - Look up `operationId` in the RPC map (or return `response` with `404` if missing / `ws_rpc == false`).
  - Map `params`, `query`, and `body` into `api::Request` and spawn a per-request task so slow DB queries do not block other RPCs or active streams.
- **Stream dispatch**:
  - Run validation and authorization middleware on subscribe before inserting into `active_subscriptions`.
  - On `Ok(stream)`, emit `subscribed` and spawn a forwarding task using `tokio::select!` on cancellation and `stream.next()`.
- **Cleanup**:
  - `unsubscribe` triggers the stream's cancellation token and drops `EventStream` (releasing DB listeners or broadcast receivers).
  - WebSocket disconnect cancels all active subscriptions immediately so no background tasks leak.
- **Backpressure & heartbeats**:
  - Bounded outbound channel (e.g. 256 frames); slow clients hitting a send timeout are disconnected with WebSocket close code `1008` / `1011`.
  - Broadcast-backed streams must handle `RecvError::Lagged` explicitly (emit `stream_error` / resync signal or close the subscription).
  - Protocol-level WebSocket `Ping` / `Pong` frames with an idle timeout detect half-open connections.

## HTTP Upgrade Integration (Serving HTTP + WS on One Port)

- `crates/appframe/src/http/server.rs` currently runs `hyper::server::conn::http1::Builder::new().serve_connection(io, service)`.
- Enable `.with_upgrades()` on the HTTP/1.1 builder and add an optional upgrade hook mounted at a configured path (e.g. `/ws`).
- Keep WebSocket protocol handling (e.g. `hyper-tungstenite` or `tokio-tungstenite` over `hyper::upgrade::on`) inside `ws/` so `http/` stays free of WebSocket dependencies.
- On `GET /ws` with `Upgrade: websocket`, respond with `101 Switching Protocols` and spawn `ws::CompiledRouter`'s connection loop on the upgraded `TokioIo` stream.

## Authentication & Long-Lived Connection Security

Browser `WebSocket` clients automatically send cookies on `Upgrade`, but cannot set custom `Authorization` headers. Support three compatible patterns:

- **Handshake auth with `WithCtx<Auth<Sess>, S>` (recommended for authenticated WS)**:
  - Authenticate once during the HTTP `Upgrade` request using `api::Authenticator<S>`.
  - Reject invalid credentials with HTTP `401` before sending `101 Switching Protocols`.
  - Dispatch against the inner `Router<WithCtx<Auth<Sess>, S>>` with zero per-message auth DB lookups.
- **Forwarded handshake headers (compatible with already-sealed `Router<AppState>`)**:
  - Capture the upgrade `HeaderMap` and attach it to every synthesized `api::Request`.
  - Works out of the box with mixed public/authenticated routers (such as `examples/example-backend/src/router.rs`) and enforces mid-connection revocation immediately (with optional short-TTL caching).
- **In-band `auth` frame (optional)**:
  - Allows non-cookie browser bearer clients or short-lived token refresh without dropping active streams.

Additional security requirements for long-lived sockets:

- Validate the `Origin` header on HTTP `Upgrade` when using cookie auth (Cross-Site WebSocket Hijacking protection).
- Handle session expiry and revocation for active streams (check session expiry timer or subscribe the connection to a revocation signal to terminate active streams and close the socket).
- Enforce tenant permissions at subscribe time via `#[tenant_permission]` / `QueryAuthorizer` so clients cannot subscribe to another tenant's stream.

## Transaction Batching

- **Declarative batch/transaction (recommended)**:
  - Implement batch/transaction execution in `crud/` (which already depends on `db/`, `api/`, and `state/`) as a normal `api::Route` (e.g. `operation_id = "batch"`, `POST /api/batch` for HTTP) so `ws/` never depends on `db/`.
  - Over WebSocket, clients execute `BatchEntry[]` using the normal `request` -> `response` frame (`operationId: "batch"`, `body: BatchEntry[]`), requiring zero extra WS protocol frame kinds.
  - Server validates `route.metadata.batchable` (and `route.metadata.transactional` inside `transaction` entries), acquires a transaction via `Db::transaction` (`crates/appframe/src/db/pool.rs`), swaps the `Db` handle in cloned state via `SetState<Db, DbIdx>`, and runs child routes sequentially. Nested `transaction` blocks map automatically to PostgreSQL `SAVEPOINT` / `RELEASE SAVEPOINT` / `ROLLBACK TO SAVEPOINT`.
  - `sdk-ts` `wsClient.exec(transaction([...]))` and `wsClient.exec(batch([...]))` reuse the exact same `BatchEntry` / `BatchEntryResult` format and `mapBatchResult` logic as `ApiClient`.
- **Why interactive multi-frame transactions (`tx_begin` / `tx_commit` / `tx_rollback`) are not the default**:
  - Holding a PostgreSQL connection and row locks across client network round-trips risks pool exhaustion, lock contention, and deadlocks on stalled or flaky clients.
  - Cases where step 2 depends on step 1's output should instead use client-generated UUIDv7 IDs in a declarative `transaction([...])`, a dedicated `#[http_route(..., transactional)]` endpoint, or future server-side `$ref` result bindings inside declarative batches.

## SDK & TypeScript Client (`sdk/` + `sdk-ts/`)

- **`sdk::ApiSpec`**:
  - Extend `RouteSpec` with `ws_rpc: bool` and include non-HTTP WS RPC routes (`http: None`, `ws_rpc: true`).
  - Add `pub streams: Vec<StreamRouteSpec>` to `ApiSpec` (currently `RouteSpec::of_route` skips `http: None` routes) and register `event_schema` and `client_message_schema` in `SchemaRegistry`.
- **`sdk-ts`**:
  - Reuse existing generated `HttpOperation<TRes, TErr, ...>` descriptors directly over WebSocket via `wsClient.exec(op)` and `wsClient.safeExec(op)` (sharing `encodeOperationBody`, `z.decode(op.responseSchema, ...)`, and `resolveError`).
  - Generate `StreamOperation<TEvent, TInput, TErr>` descriptors for pure WS stream routes, consumed via `wsClient.subscribe(streamOp)` returning a typed `Subscription<TEvent>` / `AsyncIterable<TEvent>` with `.unsubscribe()` and per-event Zod decoding (`z.decode(op.eventSchema, frame.data)`).
  - Support automatic reconnect with backoff and opt-in re-subscription of active streams.

## Adjustments Needed in Existing Modules & Phased Rollout

### Module Adjustments

- **`api/`**: add `ws_rpc` and `stream: Option<StreamSpec>` on `RouteMeta`; add `StreamEvent`, `EventStream`, `StreamContext`, `StreamHandler`, and `RouteKind`; generalize `Middleware<SOut, SIn>` to transform both `Handler` and `StreamHandler`.
- **`crud/`**: update `QueryRoute` to fall back to parsing `req.body` as JSON when `req.query` is empty so WS clients can send structured filter payloads directly without URL-encoding.
- **`http/`**: enable `.with_upgrades()` on `http1::Builder` and wire an optional upgrade hook in `http/server.rs`.
- **`ws/`**: new leaf module implementing `ws::CompiledRouter<S>`, the multiplexed frame codec, per-connection concurrency/backpressure/cancellation, and the upgrade handler.
- **`appframe-macros/`**: add `no_ws` flag to `#[http_route]` and add `#[ws_route]` (reusing `#[http_route_guard]` / `#[route_guard]`).
- **`sdk/` & `sdk-ts/`**: emit `streams` in `ApiSpec` and `ts.rs`, and add `WsClient` supporting `exec`, `safeExec`, and `subscribe`.

### Phased Rollout

- **Phase 1 — Multiplexed WS RPC**: `request`/`response` frames, HTTP upgrade hook, `ws_rpc` opt-out, `QueryRoute` JSON body fallback, and `WsClient.exec`.
- **Phase 2 — Pure WS Server-Push Streams**: `StreamHandler`, `Middleware` generalization, `subscribe`/`subscribed`/`event`/`unsubscribe`/`stream_end`/`stream_error`, `#[ws_route]`, `ApiSpec` stream export, and `WsClient.subscribe`.
- **Phase 3 — Bidirectional & Advanced Features**: `stream_message` frames, session revocation and in-band `auth` refresh on long-lived connections, optional `$ref` result bindings inside declarative `BatchEntry` transactions, and optional `crud` change streams (backed by PostgreSQL `LISTEN/NOTIFY` or an in-process broadcast bus).
