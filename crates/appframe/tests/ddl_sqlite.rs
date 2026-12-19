#![cfg(feature = "sqlite")]

use appframe::db::DbModel;
use appframe::db::Model;
use uuid::Uuid;

#[derive(DbModel)]
#[db(table = "sq_item")]
#[db(index(columns = [name]))]
#[db(pg_trigger(
    name = "sq_item_touch", timing = before, events(insert),
    body = "begin new.note := 'touched'; return new; end;"
))]
#[db(sqlite_trigger(
    name = "sq_item_touch",
    timing = after,
    events(insert),
    body = "update \"sq_item\" set \"note\" = 'touched' where \"id\" = new.\"id\";"
))]
#[expect(dead_code, reason = "fields exist to derive table metadata")]
struct SqliteItem {
    #[db(primary_key, pgtype = "uuid", pgdefault = "uuidv7()")]
    id: Uuid,

    #[db(pgtype = "text")]
    #[db(unique)]
    name: String,

    #[db(pgtype = "text")]
    note: Option<String>,
}

#[tokio::test]
async fn sqlite_check_db_matches_generated_schema_and_detects_drift() {
    let models = vec![SqliteItem::meta().into_table()];
    let sql =
        appframe::db::ddl::generate_for(appframe::db::Dialect::Sqlite, &models, &models).unwrap();

    let db = appframe::db::Db::connect_sqlite_memory().await.unwrap();
    db.execute_raw(&sql).await.unwrap();
    let problems = appframe::db::sqlite::schema::check_live_schema_against_models(&db, &models)
        .await
        .unwrap();
    assert!(problems.is_empty(), "{problems:?}");

    let drifted = appframe::db::Db::connect_sqlite_memory().await.unwrap();
    drifted
        .execute_raw(
            r#"
            create table "sq_item" (
                "id" text primary key not null,
                "name" text
            );
            "#,
        )
        .await
        .unwrap();
    let drift = appframe::db::sqlite::schema::check_live_schema_against_models(&drifted, &models)
        .await
        .unwrap();
    assert!(!drift.is_empty(), "expected schema drift to be reported");
    assert!(drift.iter().any(|p| p.contains("note")), "{drift:?}");
    assert!(
        drift.iter().any(|p| p.contains("sq_item_touch")),
        "{drift:?}"
    );
}
