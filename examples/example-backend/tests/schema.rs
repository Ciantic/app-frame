use example_backend::schema::SCHEMA;
use pgtest_server::PgtestServer;

#[test]
fn schema_sql_is_generated() {
    assert_eq!(
        SCHEMA.generate().unwrap(),
        include_str!("../src/schema.sql"),
        "regenerate with `cargo run -p example-backend --bin example-backend -- --schema`"
    );
}

#[tokio::test]
async fn models_and_schema_share_columns() {
    let db = appframe::db::Db::from(PgtestServer::start().await.database().await);
    SCHEMA.apply(&db).await.unwrap();
    let mut connection = db.pg_pool().unwrap().acquire().await.unwrap();

    let problems = SCHEMA.check(&mut connection).await.unwrap();

    assert!(
        problems.is_empty(),
        "model/schema mismatch:\n{}",
        problems.join("\n")
    );
}

#[tokio::test]
async fn sqlite_models_and_schema_share_columns() {
    let db = appframe::db::Db::connect_sqlite_memory().await.unwrap();
    SCHEMA.apply(&db).await.unwrap();

    let problems = SCHEMA.check_db(&db).await.unwrap();

    assert!(
        problems.is_empty(),
        "model/schema mismatch:\n{}",
        problems.join("\n")
    );
}
