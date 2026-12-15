use appframe::http::Authenticator;
use appframe::http::Request;
use chrono::Duration;
use chrono::Utc;
use http::header;
use pgtest_server::PgtestServer;
use sha2::Digest;
use sha2::Sha256;
use user_service::auth::SessionAuthenticator;
use user_service::db::schema::SCHEMA;
use user_service::state::AppState;
use uuid::Uuid;

const TOKEN: &str = "secret-session-token";

async fn state() -> (AppState, Uuid) {
    let db = appframe::db::Db::from(PgtestServer::start().await.database().await);
    SCHEMA.apply(&db).await.unwrap();

    let user_id = Uuid::from_u128(1);
    let session_id = Uuid::from_u128(2);
    let hash = hex::encode(Sha256::digest(TOKEN.as_bytes()));

    sqlx::query(r#"INSERT INTO "user" (id, email) VALUES ($1, $2)"#)
        .bind(user_id)
        .bind("sample@example.com")
        .execute(&db)
        .await
        .unwrap();

    sqlx::query(
        r#"INSERT INTO "user_session" (id, user_id, token_hash, expires_at)
           VALUES ($1, $2, $3, $4)"#,
    )
    .bind(session_id)
    .bind(user_id)
    .bind(hash)
    .bind(Utc::now() + Duration::hours(1))
    .execute(&db)
    .await
    .unwrap();

    (AppState::new(db), session_id)
}

#[tokio::test]
async fn reads_the_session_from_a_cookie() {
    let (state, session_id) = state().await;
    let req = Request::get("/").with_header(header::COOKIE, &format!("other=1; session={TOKEN}"));

    let session = SessionAuthenticator
        .authenticate(&state, &req)
        .await
        .unwrap();

    assert_eq!(session.0.id.0, session_id);
}

#[tokio::test]
async fn falls_back_to_a_bearer_token() {
    let (state, session_id) = state().await;
    let req = Request::get("/").with_header(header::AUTHORIZATION, &format!("Bearer {TOKEN}"));

    let session = SessionAuthenticator
        .authenticate(&state, &req)
        .await
        .unwrap();

    assert_eq!(session.0.id.0, session_id);
}

#[tokio::test]
async fn rejects_an_unknown_token() {
    let (state, _) = state().await;
    let req = Request::get("/").with_header(header::COOKIE, "session=wrong");

    assert!(
        SessionAuthenticator
            .authenticate(&state, &req)
            .await
            .is_err()
    );
}
