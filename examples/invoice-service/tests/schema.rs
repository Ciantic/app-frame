use invoice_service::db::schema::SCHEMA;
#[cfg(feature = "postgres")]
use pgtest_server::PgtestServer;

#[cfg(feature = "postgres")]
#[tokio::test]
async fn models_and_schema_share_columns() {
    let db = appframe::db::PgDb::from(PgtestServer::start().await.database().await);
    SCHEMA.apply(&db).await.unwrap();

    let problems = SCHEMA.check(&db).await.unwrap();

    assert!(
        problems.is_empty(),
        "model/schema mismatch:\n{}",
        problems.join("\n")
    );
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_models_and_schema_share_columns() {
    let db = appframe::db::SqliteDb::connect_memory().await.unwrap();
    SCHEMA.apply(&db).await.unwrap();

    let problems = SCHEMA.check(&db).await.unwrap();

    assert!(
        problems.is_empty(),
        "model/schema mismatch:\n{}",
        problems.join("\n")
    );
}
