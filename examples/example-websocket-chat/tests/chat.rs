use appframe::db::AnyDb;
#[cfg(feature = "sqlite")]
use appframe::db::SqliteDb;
use example_websocket_chat::ChatState;
use example_websocket_chat::SCHEMA;
use example_websocket_chat::build_router;
use futures_util::SinkExt;
use futures_util::StreamExt;
#[cfg(feature = "postgres")]
use pgtest_server::PgtestServer;
use serde_json::Value;
use serde_json::json;
use tokio::net::TcpListener;
use tokio_tungstenite::MaybeTlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

async fn spawn_server_with(db: AnyDb) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    SCHEMA.apply(&db).await.unwrap();
    let router = build_router();
    let state = ChatState::new(db);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = appframe::ws::serve(
            &router,
            state,
            listener,
            "/ws",
            appframe::ws::WsConfig::default(),
        )
        .await;
    });
    (addr, server)
}

#[cfg(feature = "postgres")]
async fn spawn_server() -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    spawn_server_with(AnyDb::from(PgtestServer::start().await.database().await)).await
}

#[cfg(feature = "sqlite")]
async fn spawn_sqlite_server() -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    spawn_server_with(SqliteDb::connect_memory().await.unwrap().into()).await
}

async fn recv_json(ws: &mut WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>) -> Value {
    loop {
        let msg = ws.next().await.unwrap().unwrap();
        if let Message::Text(text) = msg {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

async fn send_json(ws: &mut WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>, frame: Value) {
    ws.send(Message::Text(frame.to_string().into()))
        .await
        .unwrap();
}

async fn check_broadcast_and_history(
    addr: std::net::SocketAddr,
    server: tokio::task::JoinHandle<()>,
) {
    let (mut alice, _) = connect_async(format!("ws://{addr}/ws")).await.unwrap();
    let (mut bob, _) = connect_async(format!("ws://{addr}/ws")).await.unwrap();

    send_json(
        &mut alice,
        json!({ "kind": "subscribe", "id": "chat", "operationId": "chat" }),
    )
    .await;
    assert_eq!(
        recv_json(&mut alice).await,
        json!({ "kind": "subscribed", "id": "chat" })
    );

    send_json(
        &mut bob,
        json!({ "kind": "subscribe", "id": "chat", "operationId": "chat" }),
    )
    .await;
    assert_eq!(
        recv_json(&mut bob).await,
        json!({ "kind": "subscribed", "id": "chat" })
    );

    send_json(
        &mut alice,
        json!({
            "kind": "stream_message",
            "id": "chat",
            "body": { "user": " alice ", "text": " hello " }
        }),
    )
    .await;

    let first_event = recv_json(&mut alice).await;
    let first_id = first_event["data"]["id"].clone();
    assert_eq!(first_event["kind"], "event");
    assert_eq!(first_event["id"], "chat");
    assert_eq!(first_event["data"]["user"], "alice");
    assert_eq!(first_event["data"]["text"], "hello");
    assert!(first_event["data"]["sent_at"].as_str().is_some());

    let bob_event = recv_json(&mut bob).await;
    assert_eq!(bob_event, first_event);

    send_json(
        &mut bob,
        json!({
            "kind": "stream_message",
            "id": "chat",
            "body": { "user": "bob", "text": "hi alice" }
        }),
    )
    .await;
    let second_event = recv_json(&mut alice).await;
    assert_eq!(second_event["data"]["user"], "bob");
    assert_eq!(second_event["data"]["text"], "hi alice");

    send_json(
        &mut alice,
        json!({ "kind": "subscribe", "id": "history", "operationId": "history" }),
    )
    .await;
    assert_eq!(
        recv_json(&mut alice).await,
        json!({ "kind": "subscribed", "id": "history" })
    );

    let first = recv_json(&mut alice).await;
    assert_eq!(first["kind"], "event");
    assert_eq!(first["data"]["id"], first_id);
    assert_eq!(first["data"]["user"], "alice");
    assert_eq!(first["data"]["text"], "hello");

    let second = recv_json(&mut alice).await;
    assert_eq!(second["kind"], "event");
    assert_eq!(second["data"]["id"], second_event["data"]["id"]);
    assert_eq!(second["data"]["user"], "bob");
    assert_eq!(second["data"]["text"], "hi alice");

    assert_eq!(
        recv_json(&mut alice).await,
        json!({ "kind": "stream_end", "id": "history" })
    );

    server.abort();
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn invalid_chat_message_reports_stream_error() {
    let (addr, server) = spawn_server().await;
    let (mut ws, _) = connect_async(format!("ws://{addr}/ws")).await.unwrap();

    send_json(
        &mut ws,
        json!({ "kind": "subscribe", "id": "chat", "operationId": "chat" }),
    )
    .await;
    assert_eq!(
        recv_json(&mut ws).await,
        json!({ "kind": "subscribed", "id": "chat" })
    );

    send_json(
        &mut ws,
        json!({
            "kind": "stream_message",
            "id": "chat",
            "body": { "user": "", "text": "hello" }
        }),
    )
    .await;

    let error = recv_json(&mut ws).await;
    assert_eq!(error["kind"], "stream_error");
    assert_eq!(error["id"], "chat");
    assert_eq!(error["status"], 400);

    server.abort();
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn broadcast_chat_and_replay_history() {
    let (addr, server) = spawn_server().await;
    check_broadcast_and_history(addr, server).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_broadcast_chat_and_replay_history() {
    let (addr, server) = spawn_sqlite_server().await;
    check_broadcast_and_history(addr, server).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_invalid_chat_message_reports_stream_error() {
    let (addr, server) = spawn_sqlite_server().await;
    let (mut ws, _) = connect_async(format!("ws://{addr}/ws")).await.unwrap();

    send_json(
        &mut ws,
        json!({ "kind": "subscribe", "id": "chat", "operationId": "chat" }),
    )
    .await;
    assert_eq!(
        recv_json(&mut ws).await,
        json!({ "kind": "subscribed", "id": "chat" })
    );

    send_json(
        &mut ws,
        json!({
            "kind": "stream_message",
            "id": "chat",
            "body": { "user": "", "text": "hello" }
        }),
    )
    .await;

    let error = recv_json(&mut ws).await;
    assert_eq!(error["kind"], "stream_error");
    assert_eq!(error["id"], "chat");
    assert_eq!(error["status"], 400);

    server.abort();
}
