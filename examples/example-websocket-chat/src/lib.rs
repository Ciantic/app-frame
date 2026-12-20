use appframe::api::ApiError;
use appframe::api::ApiResult;
use appframe::api::Router;
use appframe::api::StreamContext;
use appframe::api::TaskStream;
use appframe::api::stream_task;
use appframe::api::ws_route;
use appframe::db::AnyDb;
use appframe::db::DbInsert;
use appframe::db::DbModel;
use appframe::db::DbQuery;
use appframe::db::Model;
use appframe::db::TableMeta;
use appframe::db::ddl::DdlSchema;
use appframe::db::ddl::SchemaSource;
use appframe::schema::Schema;
use appframe::state::Stateful;
use chrono::DateTime;
use chrono::Utc;
use futures_core::Stream;
use futures_util::stream;
use serde::Deserialize;
use serde::Serialize;
use std::sync::LazyLock;
use tokio::sync::broadcast;
use uuid::Uuid;

const HISTORY_LIMIT: u32 = 50;
const BROADCAST_CAPACITY: usize = 64;

#[derive(
    Debug, Clone, Serialize, Deserialize, sqlx::FromRow, DbModel, DbQuery, DbInsert, Schema,
)]
#[db(table = "chat_message")]
pub struct ChatMessage {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    #[db(pgdefault = "uuidv7()")]
    #[db(sqlite_default = appframe::db::SQLITE_UUIDV7_EXPR)]
    #[db(orderable)]
    pub id: Uuid,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub user: String,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub text: String,

    #[db(pgtype = "timestamptz")]
    #[db(sqlite_type = "text")]
    #[db(pgdefault = "now()")]
    #[db(sqlite_default = appframe::db::SQLITE_NOW_EXPR)]
    #[db(orderable)]
    pub sent_at: DateTime<Utc>,
}

pub static MODELS: LazyLock<Vec<TableMeta>> =
    LazyLock::new(|| vec![ChatMessage::meta().into_table()]);

pub static SCHEMA: DdlSchema = DdlSchema {
    name: "example-websocket-chat",
    models: &MODELS,
    dependencies: &[],
    source: SchemaSource::Generated,
};

#[derive(Debug, Clone, Deserialize, Schema)]
pub struct ChatInput {
    pub user: String,
    pub text: String,
}

impl ChatInput {
    fn into_message(self) -> ApiResult<ChatMessage> {
        let user = self.user.trim();
        let text = self.text.trim();
        if user.is_empty() {
            return Err(ApiError::bad_request("message `user` must not be empty"));
        }
        if text.is_empty() {
            return Err(ApiError::bad_request("message `text` must not be empty"));
        }
        Ok(ChatMessage {
            id: Uuid::now_v7(),
            user: user.to_owned(),
            text: text.to_owned(),
            sent_at: Utc::now(),
        })
    }
}

#[derive(Clone, Stateful)]
pub struct ChatState {
    #[state(db)]
    pub db: AnyDb,
    pub broadcast: broadcast::Sender<ChatMessage>,
}

impl ChatState {
    pub fn new(db: AnyDb) -> Self {
        let (broadcast, _) = broadcast::channel(BROADCAST_CAPACITY);
        Self { db, broadcast }
    }
}

#[ws_route("chat", bidirectional, event = ChatMessage, client_message = ChatInput)]
pub async fn chat(
    #[dep] db: AnyDb,
    #[dep] broadcast: broadcast::Sender<ChatMessage>,
    #[ctx] mut ctx: StreamContext,
) -> ApiResult<TaskStream<ChatMessage>> {
    let mut incoming = ctx.incoming_json::<ChatInput>()?;
    let mut receiver = broadcast.subscribe();

    Ok(stream_task(BROADCAST_CAPACITY, move |tx| async move {
        loop {
            tokio::select! {
                msg = incoming.recv() => {
                    let Some(input) = msg else { break };
                    let message = input?.into_message()?;
                    ChatMessage::insert([message.clone()]).execute(&db).await?;
                    let _ = broadcast.send(message);
                }
                msg = receiver.recv() => match msg {
                    Ok(message) => if tx.send(message).await.is_err() { break },
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            }
        }
        Ok(())
    }))
}

#[ws_route("history", event = ChatMessage)]
pub async fn history(
    #[dep] db: AnyDb,
) -> ApiResult<impl Stream<Item = ChatMessage> + Send + 'static> {
    let columns = ChatMessage::columns();
    let mut messages = ChatMessage::query()
        .order_by([columns.sent_at.desc(), columns.id.desc()])
        .limit(HISTORY_LIMIT)
        .fetch_all(&db)
        .await?;
    messages.reverse();
    Ok(stream::iter(messages))
}

pub fn build_router() -> Router<ChatState> {
    Router::new()
        .add_route(chat::route())
        .add_route(history::route())
}
