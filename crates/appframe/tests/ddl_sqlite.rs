#![cfg(feature = "sqlite")]

use appframe::db::Db;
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
    #[db(sqlite_type = "text")]
    #[db(sqlite_default = appframe::db::SQLITE_UUIDV7_EXPR)]
    id: Uuid,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    #[db(unique)]
    name: String,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    note: Option<String>,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    #[db(generated(postgres = "lower(name)", sqlite = "coalesce(lower(name), 'a, b')"))]
    normalized: String,
}

#[tokio::test]
async fn sqlite_check_db_matches_generated_schema_and_detects_drift() {
    let models = vec![SqliteItem::meta().into_table()];
    let sql = appframe::db::ddl::generate(&appframe::db::Sqlite, &models, &models).unwrap();

    let db = appframe::db::SqliteDb::connect_memory().await.unwrap();
    db.execute_raw(&sql).await.unwrap();
    let problems = appframe::db::sqlite::schema::check_live_schema_against_models(&db, &models)
        .await
        .unwrap();
    assert!(problems.is_empty(), "{problems:?}");

    let altered = appframe::db::SqliteDb::connect_memory().await.unwrap();
    altered
        .execute_raw(
            &sql.replace("'touched'", "'TOUCHED'")
                .replace("'a, b'", "'a,  b'"),
        )
        .await
        .unwrap();
    let changes = appframe::db::sqlite::schema::check_live_schema_against_models(&altered, &models)
        .await
        .unwrap();
    assert_eq!(changes.len(), 2, "{changes:?}");
    assert!(changes.iter().any(|p| p.contains("sq_item_touch")));
    assert!(changes.iter().any(|p| p.contains("normalized")));

    let drifted = appframe::db::SqliteDb::connect_memory().await.unwrap();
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

appframe::db::db_model! {
    pub table InventoryDevice("inventory.device") {
        columns: {
            id: i64 as postgres("bigint") and sqlite("integer"),
            name: String as postgres("text") and sqlite("text"),
        }
        primary_key: id,
        indexes: [(name), inventory_explicit: (id, name)]
    }

    pub table ResourceDevice("resources.device") {
        columns: {
            id: i64 as postgres("bigint") and sqlite("integer"),
            name: String as postgres("text") and sqlite("text"),
        }
        primary_key: id,
        indexes: [(name)]
    }
}

#[tokio::test]
async fn dotted_table_names_keep_distinct_sqlite_indexes() {
    let models = [
        InventoryDevice::meta().into_table(),
        ResourceDevice::meta().into_table(),
    ];
    let sql = appframe::db::ddl::generate(&appframe::db::Sqlite, &models, &models).unwrap();
    assert!(sql.contains(r#""inventory.device_name_idx""#));
    assert!(sql.contains(r#""resources.device_name_idx""#));
    assert!(sql.contains(r#""inventory_explicit""#));
    let db = appframe::db::SqliteDb::connect_memory().await.unwrap();
    db.execute_raw(&sql).await.unwrap();
    let problems = db.check_schema(&models).await.unwrap();
    assert!(problems.is_empty(), "{problems:?}");
}
