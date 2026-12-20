use appframe::db::AnyDb;
use appframe::db::Dialect;
use appframe::sdk::TsOptions;
use appframe::ws::WsConfig;
use clap::Parser;
use example_backend::auth::dev_authenticator;
use example_backend::mockdata;
use example_backend::router::AppState;
use example_backend::router::build_router;
use example_backend::schema::SCHEMA;
#[cfg(feature = "postgres")]
use pgtest_server::PgtestServer;
use std::path::PathBuf;
use tokio::net::TcpListener;
use user_service::db::models::tenant::TenantId;
use uuid::Uuid;

const SCHEMA_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src/schema.sql");

#[derive(Parser)]
#[command(name = "example-backend")]
struct Cli {
    #[arg(long)]
    schema: bool,

    #[arg(long)]
    schema_out: Option<PathBuf>,

    #[arg(long, default_value = Dialect::default_compiled().as_str())]
    schema_dialect: String,

    #[arg(long)]
    sdk_ts: bool,

    #[arg(long, default_value = "sdk-ts/src/generated")]
    sdk_out: PathBuf,

    #[arg(long)]
    wire_types: bool,

    #[arg(long)]
    serve: bool,

    #[arg(long)]
    ws: bool,

    #[arg(long)]
    ws_streams_only: bool,

    #[arg(long, env = "LISTEN_ADDR", default_value = "127.0.0.1:3000")]
    addr: String,

    #[arg(long, env = "DATABASE_URL")]
    database_url: Option<String>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let cli = Cli::parse();

    let parse_dialect = |name: &str| -> Result<Dialect, String> {
        match name.to_ascii_lowercase().as_str() {
            #[cfg(feature = "postgres")]
            "postgres" | "pg" => Ok(Dialect::Postgres),
            #[cfg(feature = "sqlite")]
            "sqlite" => Ok(Dialect::Sqlite),
            other => Err(format!("unknown or disabled schema dialect `{other}`")),
        }
    };

    if let Some(path) = cli.schema_out {
        let dialect = parse_dialect(&cli.schema_dialect)?;
        SCHEMA
            .write_for(dialect, &path)
            .map_err(|problems| problems.join("\n"))?;
        println!("Wrote {dialect:?} schema SQL to {}", path.display());
        return Ok(());
    }

    if cli.schema {
        let dialect = parse_dialect(&cli.schema_dialect)?;
        SCHEMA
            .write_for(dialect, SCHEMA_PATH)
            .map_err(|problems| problems.join("\n"))?;
        println!("Wrote {dialect:?} schema SQL to {SCHEMA_PATH}");
        return Ok(());
    }

    if cli.sdk_ts {
        let router = build_router(dev_authenticator(TenantId(Uuid::nil())));
        let mut opts = TsOptions::default();
        opts.zod.emit_wire_types = cli.wire_types;
        appframe::sdk::write_ts(&router, &cli.sdk_out, &opts)?;
        println!("Wrote TypeScript SDK files to {}", cli.sdk_out.display());
        return Ok(());
    }

    let _ = cli.serve;
    let db = match cli.database_url {
        Some(url) => AnyDb::connect(&url).await?,
        #[cfg(feature = "postgres")]
        None => AnyDb::from(PgtestServer::start().await.database().await),
        #[cfg(not(feature = "postgres"))]
        None => AnyDb::from(appframe::db::SqliteDb::connect_memory().await?),
    };

    let ids = mockdata::setup_db(&db).await?;
    let auth = dev_authenticator(ids.tenant_id);
    let router = build_router(auth);

    let listener = TcpListener::bind(&cli.addr).await?;
    let addr = listener.local_addr()?;
    println!("Listening on http://{addr}");
    println!("  curl http://{addr}/health");
    println!("  curl -H 'X-User: alice' 'http://{addr}/api/invoices'");
    println!(
        "  curl -H 'X-User: bob' --get --data-urlencode 'q={{\"filters\":{{\"tenant_id\":\"{}\"}}}}' 'http://{addr}/api/invoices'",
        ids.tenant_id.0
    );
    println!("  curl -H 'X-User: alice' 'http://{addr}/api/customers'");
    println!("  curl -H 'X-User: alice' 'http://{addr}/api/invoice-rows'");
    println!("  curl -H 'X-User: alice' 'http://{addr}/api/sellers'");
    println!("  curl -H 'X-User: alice' 'http://{addr}/api/customer-invoice-summaries'");

    if cli.ws || cli.ws_streams_only {
        let config = if cli.ws_streams_only {
            WsConfig::streams_only()
        } else {
            WsConfig::default()
        };
        println!("WebSocket enabled on ws://{addr}/ws");
        println!("  websocat -H='X-User: alice' ws://{addr}/ws");
        if !cli.ws_streams_only {
            println!(
                "  > {{\"kind\":\"request\",\"id\":\"1\",\"operationId\":\"queryInvoice\",\"body\"\
                 :{{\"limit\":5}}}}"
            );
        }
        println!("  > {{\"kind\":\"subscribe\",\"id\":\"s1\",\"operationId\":\"clock\"}}");
        println!("  > {{\"kind\":\"unsubscribe\",\"id\":\"s1\"}}");
        appframe::ws::serve(&router, AppState { db }, listener, "/ws", config).await?;
    } else {
        appframe::http::serve(&router, AppState { db }, listener).await?;
    }
    Ok(())
}
