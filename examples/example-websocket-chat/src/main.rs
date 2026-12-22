use appframe::db::AnyDb;
use appframe::ws::WsConfig;
use example_websocket_chat::ChatState;
use example_websocket_chat::SCHEMA;
use example_websocket_chat::build_router;
#[cfg(feature = "postgres")]
use pgtest_server::PgtestServer;
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if std::env::args().any(|arg| arg == "--schema") {
        #[cfg(feature = "postgres")]
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/schema.sql");
        #[cfg(not(feature = "postgres"))]
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/sqlite.sql");
        SCHEMA
            .write(&appframe::db::default_dialect(), path)
            .map_err(|problems| problems.join("\n"))?;
        println!("Wrote schema SQL to {path}");
        return Ok(());
    }

    let db = match std::env::var("DATABASE_URL") {
        Ok(url) => AnyDb::connect(&url).await?,
        #[cfg(feature = "postgres")]
        Err(_) => AnyDb::from(PgtestServer::start().await.database().await),
        #[cfg(not(feature = "postgres"))]
        Err(_) => AnyDb::from(appframe::db::SqliteDb::connect_memory().await?),
    };
    SCHEMA.apply(&db).await?;

    let listen_addr = std::env::var("LISTEN_ADDR").unwrap_or_else(|_| "127.0.0.1:3000".to_owned());
    let listener = TcpListener::bind(&listen_addr).await?;
    let addr = listener.local_addr()?;

    println!("Listening on ws://{addr}/ws");
    println!("  > {{\"kind\":\"subscribe\",\"id\":\"chat\",\"operationId\":\"chat\"}}");
    println!(
        "  > {{\"kind\":\"stream_message\",\"id\":\"chat\",\"body\":{{\"user\":\"alice\",\"text\":\
         \"hello\"}}}}"
    );
    println!("  > {{\"kind\":\"subscribe\",\"id\":\"history\",\"operationId\":\"history\"}}");
    println!("  > {{\"kind\":\"unsubscribe\",\"id\":\"chat\"}}");

    appframe::ws::serve(
        &build_router(),
        ChatState::new(db),
        listener,
        "/ws",
        WsConfig::default(),
    )
    .await?;
    Ok(())
}
