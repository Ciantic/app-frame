use appframe::api::Authenticator;
use appframe::api::Request;
use appframe::db::Db;
#[cfg(feature = "postgres")]
use appframe::db::PgDb;
#[cfg(feature = "sqlite")]
use appframe::db::SqliteDb;
use chrono::Duration;
use chrono::Utc;
use http::header;
#[cfg(feature = "postgres")]
use pgtest_server::PgtestServer;
use sha2::Digest;
use sha2::Sha256;
use user_service::auth::SessionAuthenticator;
use user_service::db::schema::SCHEMA;
use user_service::state::AppState;
use uuid::Uuid;

const TOKEN: &str = "secret-session-token";

async fn state_for<D: Db>(db: D) -> (AppState<D>, Uuid) {
    SCHEMA.apply(&db).await.unwrap();

    let user_id = Uuid::from_u128(1);
    let session_id = Uuid::from_u128(2);
    let hash = hex::encode(Sha256::digest(TOKEN.as_bytes()));

    let ph = |n| {
        if db.dialect().is_sqlite() {
            "?".to_owned()
        } else {
            format!("${n}")
        }
    };

    let mut args = appframe::db::DbArguments::for_dialect(db.dialect());
    appframe::db::DbCodec::bind_db(&user_id, &mut args).unwrap();
    appframe::db::DbCodec::bind_db(&"sample@example.com".to_owned(), &mut args).unwrap();
    db.execute_with(
        format!(
            r#"INSERT INTO "user" (id, email) VALUES ({}, {})"#,
            ph(1),
            ph(2)
        ),
        args,
    )
    .await
    .unwrap();

    let mut args = appframe::db::DbArguments::for_dialect(db.dialect());
    appframe::db::DbCodec::bind_db(&session_id, &mut args).unwrap();
    appframe::db::DbCodec::bind_db(&user_id, &mut args).unwrap();
    appframe::db::DbCodec::bind_db(&hash, &mut args).unwrap();
    appframe::db::DbCodec::bind_db(&(Utc::now() + Duration::hours(1)), &mut args).unwrap();
    db.execute_with(
        format!(
            r#"INSERT INTO "user_session" (id, user_id, token_hash, expires_at)
               VALUES ({}, {}, {}, {})"#,
            ph(1),
            ph(2),
            ph(3),
            ph(4)
        ),
        args,
    )
    .await
    .unwrap();

    (AppState::new(db), session_id)
}

#[cfg(feature = "postgres")]
async fn state() -> (AppState<PgDb>, Uuid) {
    state_for(PgDb::from(PgtestServer::start().await.database().await)).await
}

#[cfg(feature = "sqlite")]
async fn sqlite_state() -> (AppState<SqliteDb>, Uuid) {
    state_for(SqliteDb::connect_memory().await.unwrap()).await
}

async fn check_cookie_session<D: Db>(state: AppState<D>, session_id: Uuid) {
    let req = Request::get("/").with_header(header::COOKIE, &format!("other=1; session={TOKEN}"));
    let session = SessionAuthenticator
        .authenticate(&state, &req)
        .await
        .unwrap();
    assert_eq!(session.0.id.0, session_id);
}

async fn check_bearer_session<D: Db>(state: AppState<D>, session_id: Uuid) {
    let req = Request::get("/").with_header(header::AUTHORIZATION, &format!("Bearer {TOKEN}"));
    let session = SessionAuthenticator
        .authenticate(&state, &req)
        .await
        .unwrap();
    assert_eq!(session.0.id.0, session_id);
}

async fn check_unknown_token<D: Db>(state: AppState<D>) {
    let req = Request::get("/").with_header(header::COOKIE, "session=wrong");
    assert!(
        SessionAuthenticator
            .authenticate(&state, &req)
            .await
            .is_err()
    );
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn reads_the_session_from_a_cookie() {
    let (state, session_id) = state().await;
    check_cookie_session(state, session_id).await;
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn falls_back_to_a_bearer_token() {
    let (state, session_id) = state().await;
    check_bearer_session(state, session_id).await;
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn rejects_an_unknown_token() {
    let (state, _) = state().await;
    check_unknown_token(state).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_reads_the_session_from_a_cookie() {
    let (state, session_id) = sqlite_state().await;
    check_cookie_session(state, session_id).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_falls_back_to_a_bearer_token() {
    let (state, session_id) = sqlite_state().await;
    check_bearer_session(state, session_id).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_rejects_an_unknown_token() {
    let (state, _) = sqlite_state().await;
    check_unknown_token(state).await;
}
