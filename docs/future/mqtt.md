# Future Transport: MQTT

How an MQTT transport (`appframe::mqtt`) plugs into `appframe::api` alongside `appframe::http`.

## Module Placement & DAG

- Add `crates/appframe/src/mqtt/` as a leaf transport module alongside `http/`.
- Dependencies follow the existing acyclic DAG: `mqtt/` → `api/`, `state/`.
- `mqtt::CompiledRouter<S>` borrows `&api::Router<S>` (just like `http::CompiledRouter::from_router(&router)`), allowing one `api::Router<S>` to back HTTP, MQTT, and `sdk::ApiSpec`.

## Topic Binding & Dispatch

- Mirror `pub http: Option<HttpEndpoint>` on `api::Route` with `pub mqtt: Option<MqttEndpoint>`:
  - `topic`: MQTT topic pattern (supporting named wildcards or MQTT `+`/`#` filters, e.g. `devices/{device_id}/telemetry`)
  - `qos`: target QoS level
- Add `.with_mqtt(topic, qos)` (and `Route::mqtt(...)`) on `api::Route`, plus optional `.mqtt(...)` on `crud` builders if CRUD routes are exposed over MQTT.
- `mqtt::CompiledRouter::from_router(&router)` skips routes where `route.mqtt` is `None`, subscribes the MQTT client to each bound topic filter, and matches incoming `PUBLISH` packets to the route's `Handler<S>`.
- Incoming `PUBLISH` packets map to `api::Request`:
  - `req.body`: raw MQTT payload bytes
  - `req.path_params`: wildcard segments extracted from the topic
  - `req.headers`: optional MQTT v5 user properties mapped to header entries

## Request/Response vs. Fire-and-Forget

- **Request/Response (MQTT v5)**:
  - When the incoming `PUBLISH` includes `Response Topic` (and `Correlation Data`), publish the handler's `Ok(Response)` body back to `Response Topic` with the same `Correlation Data`.
  - When the handler returns `Err(ApiError)`, serialize the un-flattened `ApiError` into a JSON error payload on `Response Topic` (with an MQTT v5 user property or status field indicating failure).
- **Fire-and-Forget (MQTT v3.1.1 / v5 without `Response Topic`)**:
  - Invoke `handler(state.clone(), req).await` and ignore `Ok(Response)` body.
  - On `Err(ApiError)`, log the error via `tracing` (or forward to an optional dead-letter topic / hook).

## Authentication

- **Connection-level identity**:
  - MQTT clients typically authenticate at `CONNECT` (client ID, username/password, or mTLS) against the broker or an embedded broker hook.
  - Attach the resolved session once via `WithCtx::new(Auth(session), state)` and dispatch into `Router<WithCtx<Auth<Sess>, S>>`, keeping all `HasAuth` permission checks intact.
- **Per-message auth**:
  - If per-message tokens are passed in MQTT v5 user properties, copy them into `req.headers` so `api::authenticate` works without changes.

## Small `api/` / `crud/` Adjustments Needed

- **`api::Route`**: add `pub mqtt: Option<MqttEndpoint>` and `.with_mqtt(...)` alongside `pub http: Option<HttpEndpoint>`.
- **`crud::QueryRoute`**: fall back to parsing `req.body` as JSON when `req.query` is empty.
- **Route macro**: add a transport-agnostic `#[route]` (or `#[mqtt_route]`) attribute in `appframe-macros` when MQTT-only handlers (`http: None`) become common, rather than requiring dummy HTTP paths on `#[http_route]`.
