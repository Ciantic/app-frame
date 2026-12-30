use appframe::api::ApiError;
use appframe::api::ApiResult;
use appframe::api::Authenticator;
use appframe::api::BoxFuture;
use appframe::api::Middleware;
use appframe::api::Request;
use appframe::api::Router;
use appframe::api::StreamContext;
use appframe::api::StreamKind;
use appframe::api::authenticate;
use appframe::api::http_route;
use appframe::api::ws_route;
use appframe::http::CompiledRouter as HttpCompiledRouter;
use appframe::sdk::ApiSpec;
use appframe::state::Auth;
use appframe::state::HasAuth;
use appframe::state::Stateful;
use appframe::state::WithCtx;
use appframe::ws::WsConfig;
use futures_core::Stream;
use futures_util::SinkExt;
use futures_util::StreamExt;
use serde::Deserialize;
use serde::Serialize;
use serde_json::json;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::task::Context;
use std::task::Poll;
use tokio::net::TcpListener;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

#[derive(Clone, Stateful)]
struct TestState {
    prefix: String,
}

#[derive(Clone)]
struct TestSession {
    role: String,
}

#[derive(Clone)]
struct HeaderAuth;

impl Authenticator<TestState> for HeaderAuth {
    type Session = TestSession;

    fn authenticate<'a>(
        &'a self,
        _state: &'a TestState,
        req: &'a Request,
    ) -> BoxFuture<'a, Result<Self::Session, ApiError>> {
        Box::pin(async move {
            let Some(token) = req
                .headers
                .get("x-auth")
                .and_then(|value| value.to_str().ok())
            else {
                return Err(ApiError::Unauthorized);
            };
            Ok(TestSession {
                role: token.to_owned(),
            })
        })
    }
}

fn require_role<S: HasAuth<Auth = TestSession> + Send + Sync + 'static>(
    role: &'static str,
) -> Middleware<S, S> {
    Middleware::guard(move |state: &S, _req: &Request| {
        let ok = state.auth().role == role;
        async move { if ok { Ok(()) } else { Err(ApiError::Forbidden) } }
    })
}

#[derive(Deserialize)]
struct EchoInput {
    text: String,
}

#[derive(Serialize)]
struct EchoOutput {
    text: String,
}

#[http_route(post, "/api/echo")]
async fn echo(#[dep] prefix: String, body: EchoInput) -> EchoOutput {
    EchoOutput {
        text: format!("{prefix}:{}", body.text),
    }
}

#[http_route(text, get, "/health", no_ws)]
fn health() -> &'static str {
    "ok"
}

#[derive(Deserialize)]
struct TickInput {
    count: usize,
}

#[derive(Serialize)]
struct TickEvent {
    seq: usize,
    prefix: String,
}

#[ws_route("tickStream", event = TickEvent)]
async fn tick_stream(
    #[dep] prefix: String,
    input: TickInput,
) -> impl Stream<Item = TickEvent> + Send + 'static {
    let mut seq = 0usize;
    futures_util::stream::poll_fn(move |_cx| {
        if seq >= input.count {
            return Poll::Ready(None);
        }
        let item = TickEvent {
            seq,
            prefix: prefix.clone(),
        };
        seq += 1;
        Poll::Ready(Some(item))
    })
}

struct DropFlagStream {
    dropped: Arc<AtomicBool>,
}

impl Drop for DropFlagStream {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
    }
}

impl Stream for DropFlagStream {
    type Item = serde_json::Value;

    fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Poll::Pending
    }
}

#[derive(Clone, Stateful)]
struct DropState {
    dropped: Arc<AtomicBool>,
}

#[ws_route("watchForever")]
async fn watch_forever(
    #[dep] dropped: Arc<AtomicBool>,
) -> impl Stream<Item = serde_json::Value> + Send + 'static {
    DropFlagStream { dropped }
}

#[ws_route("bidiEcho", bidirectional)]
async fn bidi_echo(
    #[ctx] mut ctx: StreamContext,
) -> ApiResult<impl Stream<Item = serde_json::Value> + Send + 'static> {
    let mut rx = ctx
        .take_incoming()
        .ok_or_else(|| ApiError::internal(std::io::Error::other("missing incoming channel")))?;
    let stream = futures_util::stream::poll_fn(move |cx| match rx.poll_recv(cx) {
        Poll::Pending => Poll::Pending,
        Poll::Ready(None) => Poll::Ready(None),
        Poll::Ready(Some(bytes)) => {
            let value = serde_json::from_slice::<serde_json::Value>(&bytes)
                .unwrap_or(serde_json::Value::Null);
            Poll::Ready(Some(json!({ "echo": value })))
        }
    });
    Ok(stream)
}

#[http_route(get, "/api/admin")]
async fn admin_only() -> &'static str {
    "secret"
}

#[ws_route]
async fn admin_stream() -> impl Stream<Item = serde_json::Value> + Send + 'static {
    futures_util::stream::iter(vec![json!({ "ok": true })])
}

async fn spawn_ws_server<S: Clone + Send + Sync + 'static>(
    router: &Router<S>,
    state: S,
    config: WsConfig,
) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = router.clone();
    let handle = tokio::spawn(async move {
        let _ = appframe::ws::serve(&router, state, listener, "/ws", config).await;
    });
    (addr, handle)
}

async fn recv_json(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> serde_json::Value {
    loop {
        let msg = ws.next().await.unwrap().unwrap();
        if let Message::Text(text) = msg {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

#[tokio::test]
async fn http_routes_over_ws_and_no_ws_opt_out() {
    let router = Router::new()
        .add_route(echo::route())
        .add_route(health::route())
        .add_route(tick_stream::route());
    let state = TestState {
        prefix: "hi".to_owned(),
    };

    // HTTP still serves both HTTP routes and skips stream routes.
    let http_router = HttpCompiledRouter::from_router(&router);
    let http_res = http_router
        .call(
            &state,
            Request::post("/api/echo").with_json(&json!({ "text": "world" })),
        )
        .await;
    assert_eq!(http_res.status, 200);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&http_res.body).unwrap(),
        json!({ "text": "hi:world" })
    );

    let (addr, server) = spawn_ws_server(&router, state, WsConfig::default()).await;
    let (mut ws, _) = connect_async(format!("ws://{addr}/ws")).await.unwrap();

    // Normal HTTP route works over WS request -> response.
    ws.send(Message::Text(
        json!({
            "kind": "request",
            "id": "r1",
            "operationId": "echo",
            "body": { "text": "ws" }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let res = recv_json(&mut ws).await;
    assert_eq!(
        res,
        json!({
            "kind": "response",
            "id": "r1",
            "status": 200,
            "body": { "text": "hi:ws" }
        })
    );

    // `no_ws` route returns 404 over WS.
    ws.send(Message::Text(
        json!({
            "kind": "request",
            "id": "r2",
            "operationId": "health"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let res = recv_json(&mut ws).await;
    assert_eq!(res["kind"], "response");
    assert_eq!(res["id"], "r2");
    assert_eq!(res["status"], 404);

    server.abort();
}

#[tokio::test]
async fn streams_only_config_blocks_http_rpc_and_serves_streams() {
    let router = Router::new()
        .add_route(echo::route())
        .add_route(tick_stream::route());
    let state = TestState {
        prefix: "s".to_owned(),
    };
    let (addr, server) = spawn_ws_server(&router, state, WsConfig::streams_only()).await;
    let (mut ws, _) = connect_async(format!("ws://{addr}/ws")).await.unwrap();

    // HTTP route is blocked in streams_only mode.
    ws.send(Message::Text(
        json!({
            "kind": "request",
            "id": "r1",
            "operationId": "echo",
            "body": { "text": "blocked" }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let res = recv_json(&mut ws).await;
    assert_eq!(res["status"], 404);

    // Stream route works.
    ws.send(Message::Text(
        json!({
            "kind": "subscribe",
            "id": "s1",
            "operationId": "tickStream",
            "body": { "count": 2 }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();

    assert_eq!(
        recv_json(&mut ws).await,
        json!({ "kind": "subscribed", "id": "s1" })
    );
    assert_eq!(
        recv_json(&mut ws).await,
        json!({ "kind": "event", "id": "s1", "data": { "seq": 0, "prefix": "s" } })
    );
    assert_eq!(
        recv_json(&mut ws).await,
        json!({ "kind": "event", "id": "s1", "data": { "seq": 1, "prefix": "s" } })
    );
    assert_eq!(
        recv_json(&mut ws).await,
        json!({ "kind": "stream_end", "id": "s1" })
    );

    server.abort();
}

#[tokio::test]
async fn auth_and_guards_apply_to_both_rpc_and_stream_routes() {
    let router = Router::<WithCtx<Auth<TestSession>, TestState>>::new()
        .add_route(admin_only::route())
        .add_route(admin_stream::route())
        .use_middleware(require_role("admin"))
        .with_middleware(authenticate(HeaderAuth));
    let state = TestState {
        prefix: "a".to_owned(),
    };
    let (addr, server) = spawn_ws_server(&router, state, WsConfig::default()).await;

    // 1. Unauthenticated connection gets 401 on both RPC and stream subscribe.
    let (mut ws_unauth, _) = connect_async(format!("ws://{addr}/ws")).await.unwrap();
    ws_unauth
        .send(Message::Text(
            json!({ "kind": "request", "id": "r1", "operationId": "adminOnly" })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    assert_eq!(recv_json(&mut ws_unauth).await["status"], 401);

    ws_unauth
        .send(Message::Text(
            json!({ "kind": "subscribe", "id": "s1", "operationId": "adminStream" })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let stream_err = recv_json(&mut ws_unauth).await;
    assert_eq!(stream_err["kind"], "stream_error");
    assert_eq!(stream_err["status"], 401);

    // 2. Non-admin role gets 403 before stream opens.
    let mut req = format!("ws://{addr}/ws").into_client_request().unwrap();
    req.headers_mut()
        .insert("x-auth", HeaderValue::from_static("viewer"));
    let (mut ws_viewer, _) = connect_async(req).await.unwrap();
    ws_viewer
        .send(Message::Text(
            json!({ "kind": "subscribe", "id": "s1", "operationId": "adminStream" })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let stream_err = recv_json(&mut ws_viewer).await;
    assert_eq!(stream_err["kind"], "stream_error");
    assert_eq!(stream_err["status"], 403);
    assert_eq!(stream_err["body"]["type"], "/problems/permission-denied");

    // 3. Admin role succeeds on both RPC and stream.
    let mut req = format!("ws://{addr}/ws").into_client_request().unwrap();
    req.headers_mut()
        .insert("x-auth", HeaderValue::from_static("admin"));
    let (mut ws_admin, _) = connect_async(req).await.unwrap();
    ws_admin
        .send(Message::Text(
            json!({ "kind": "request", "id": "r1", "operationId": "adminOnly" })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let rpc_res = recv_json(&mut ws_admin).await;
    assert_eq!(rpc_res["status"], 200);
    assert_eq!(rpc_res["body"], "secret");

    ws_admin
        .send(Message::Text(
            json!({ "kind": "subscribe", "id": "s1", "operationId": "adminStream" })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    assert_eq!(
        recv_json(&mut ws_admin).await,
        json!({ "kind": "subscribed", "id": "s1" })
    );
    assert_eq!(
        recv_json(&mut ws_admin).await,
        json!({ "kind": "event", "id": "s1", "data": { "ok": true } })
    );
    assert_eq!(
        recv_json(&mut ws_admin).await,
        json!({ "kind": "stream_end", "id": "s1" })
    );

    server.abort();
}

#[tokio::test]
async fn unsubscribe_cancels_and_drops_stream() {
    let dropped = Arc::new(AtomicBool::new(false));
    let router = Router::new().add_route(watch_forever::route());
    let state = DropState {
        dropped: dropped.clone(),
    };
    let (addr, server) = spawn_ws_server(&router, state, WsConfig::default()).await;
    let (mut ws, _) = connect_async(format!("ws://{addr}/ws")).await.unwrap();

    ws.send(Message::Text(
        json!({ "kind": "subscribe", "id": "sub-1", "operationId": "watchForever" })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    assert_eq!(
        recv_json(&mut ws).await,
        json!({ "kind": "subscribed", "id": "sub-1" })
    );
    assert!(!dropped.load(Ordering::SeqCst));

    ws.send(Message::Text(
        json!({ "kind": "unsubscribe", "id": "sub-1" })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();

    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !dropped.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    server.abort();
}

#[tokio::test]
async fn bidirectional_stream_receives_client_messages() {
    let router = Router::new().add_route(bidi_echo::route());
    let state = TestState {
        prefix: "b".to_owned(),
    };
    let (addr, server) = spawn_ws_server(&router, state, WsConfig::default()).await;
    let (mut ws, _) = connect_async(format!("ws://{addr}/ws")).await.unwrap();

    ws.send(Message::Text(
        json!({ "kind": "subscribe", "id": "b1", "operationId": "bidiEcho" })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    assert_eq!(
        recv_json(&mut ws).await,
        json!({ "kind": "subscribed", "id": "b1" })
    );

    ws.send(Message::Text(
        json!({ "kind": "stream_message", "id": "b1", "body": { "msg": "hello" } })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    assert_eq!(
        recv_json(&mut ws).await,
        json!({ "kind": "event", "id": "b1", "data": { "echo": { "msg": "hello" } } })
    );

    server.abort();
}

#[tokio::test]
async fn origin_check_rejects_disallowed_origin() {
    let router = Router::new().add_route(tick_stream::route());
    let state = TestState {
        prefix: "o".to_owned(),
    };
    let config = WsConfig::default().allowed_origins(["https://app.example.com"]);
    let (addr, server) = spawn_ws_server(&router, state, config).await;

    let mut req = format!("ws://{addr}/ws").into_client_request().unwrap();
    req.headers_mut().insert(
        "origin",
        HeaderValue::from_static("https://evil.example.com"),
    );
    let err = connect_async(req).await.unwrap_err();
    match err {
        tokio_tungstenite::tungstenite::Error::Http(res) => {
            assert_eq!(res.status(), 403);
        }
        other => panic!("expected HTTP 403 rejection, got {other:?}"),
    }

    server.abort();
}

#[test]
fn api_spec_tracks_ws_rpc_and_streams() {
    let router = Router::<TestState>::new()
        .add_route(echo::route())
        .add_route(health::route())
        .add_route(tick_stream::route())
        .add_route(bidi_echo::route());

    let spec = ApiSpec::from_router(&router).unwrap();
    assert_eq!(spec.routes.len(), 2);
    assert!(
        spec.routes
            .iter()
            .find(|r| r.path == "/api/echo")
            .unwrap()
            .ws_rpc
    );
    assert!(
        !spec
            .routes
            .iter()
            .find(|r| r.path == "/health")
            .unwrap()
            .ws_rpc
    );

    assert_eq!(spec.streams.len(), 2);
    assert_eq!(spec.streams[0].operation_id, "tickStream");
    assert_eq!(spec.streams[0].stream.kind, StreamKind::ServerPush);
    assert_eq!(spec.streams[1].operation_id, "bidiEcho");
    assert_eq!(spec.streams[1].stream.kind, StreamKind::Bidirectional);
}

#[tokio::test]
async fn multiplexes_concurrent_stream_and_rpc_requests() {
    let router = Router::new()
        .add_route(echo::route())
        .add_route(bidi_echo::route());
    let state = TestState {
        prefix: "mux".to_owned(),
    };
    let (addr, server) = spawn_ws_server(&router, state, WsConfig::default()).await;
    let (mut ws, _) = connect_async(format!("ws://{addr}/ws")).await.unwrap();

    ws.send(Message::Text(
        json!({ "kind": "subscribe", "id": "sub-mux", "operationId": "bidiEcho" })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    assert_eq!(
        recv_json(&mut ws).await,
        json!({ "kind": "subscribed", "id": "sub-mux" })
    );

    ws.send(Message::Text(
        json!({
            "kind": "request",
            "id": "rpc-1",
            "operationId": "echo",
            "body": { "text": "ping" }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    assert_eq!(
        recv_json(&mut ws).await,
        json!({
            "kind": "response",
            "id": "rpc-1",
            "status": 200,
            "body": { "text": "mux:ping" }
        })
    );

    ws.send(Message::Text(
        json!({ "kind": "stream_message", "id": "sub-mux", "body": { "n": 1 } })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    assert_eq!(
        recv_json(&mut ws).await,
        json!({ "kind": "event", "id": "sub-mux", "data": { "echo": { "n": 1 } } })
    );

    server.abort();
}

#[tokio::test]
async fn stream_task_forwards_items_errors_and_aborts_on_drop() {
    use appframe::api::stream_task;

    let stream = stream_task(4, |tx| async move {
        let _ = tx.send(1u32).await;
        let _ = tx.send(2u32).await;
        Err(ApiError::bad_request("boom"))
    });
    tokio::pin!(stream);

    assert_eq!(stream.next().await.unwrap().unwrap(), 1);
    assert_eq!(stream.next().await.unwrap().unwrap(), 2);
    let err = stream.next().await.unwrap().unwrap_err();
    assert!(matches!(err, ApiError::BadRequest { .. }));
    assert!(stream.next().await.is_none());

    struct DropFlag(Arc<AtomicBool>);
    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    let aborted = Arc::new(AtomicBool::new(false));
    let flag = DropFlag(aborted.clone());
    let pending = stream_task::<u32, _, _>(1, move |_tx| async move {
        let _flag = flag;
        std::future::pending::<ApiResult<()>>().await
    });
    drop(pending);

    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !aborted.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn stream_context_incoming_json_parses_and_rejects_invalid() {
    let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let (in_tx, in_rx) = tokio::sync::mpsc::channel(4);
    let mut ctx = StreamContext::new(cancel_rx, Some(in_rx));
    let mut incoming = ctx.incoming_json::<EchoInput>().unwrap();
    assert!(ctx.incoming_json::<EchoInput>().is_err());

    in_tx
        .send(bytes::Bytes::from_static(br#"{"text":"hi"}"#))
        .await
        .unwrap();
    in_tx
        .send(bytes::Bytes::from_static(b"not-json"))
        .await
        .unwrap();
    drop(in_tx);

    let first = incoming.recv().await.unwrap().unwrap();
    assert_eq!(first.text, "hi");
    let second = incoming.recv().await;
    assert!(matches!(second, Some(Err(ApiError::BadRequest { .. }))));
    assert!(incoming.recv().await.is_none());
}
