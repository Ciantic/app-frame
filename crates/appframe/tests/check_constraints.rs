use appframe::db::Db;
use appframe::db::Model;
use appframe::db::db_model;

db_model! {
    pub table Device("device") {
        columns: {
            id: i64 as postgres("bigint") and sqlite("integer"),
            space_id: Option<i64> as postgres("bigint") and sqlite("integer"),
            estate_id: Option<i64> as postgres("bigint") and sqlite("integer"),
            building_id: Option<i64> as postgres("bigint") and sqlite("integer"),
            floor_id: Option<i64> as postgres("bigint") and sqlite("integer"),
            state: serde_json::Value as postgres("jsonb") and sqlite("text"),
        }

        primary_key: id,

        checks: [
            "chk-device-location": {
                postgres: "num_nonnulls(space_id, estate_id, building_id, floor_id) <= 1",
                sqlite: "(space_id is not null) + (estate_id is not null) +
                         (building_id is not null) + (floor_id is not null) <= 1",
            },
            "chk-device-state": {
                postgres: "jsonb_typeof(state) = 'object'",
                sqlite: "json_type(state) = 'object'",
            },
        ]
    }
}

async fn verify_checks(db: &impl Db) {
    let sample = [Sample::meta().into_table()];
    let sql = appframe::db::ddl::generate(db, &sample, &sample).unwrap();
    db.execute_raw(&sql).await.unwrap();
    let problems = db.check_schema(&sample).await.unwrap();
    assert!(problems.is_empty(), "{problems:?}");
    db.execute_raw("drop table sample").await.unwrap();

    let models = [Device::meta().into_table()];
    assert_eq!(models[0].checks[0].name, Some("chk-device-location"));
    let sql = appframe::db::ddl::generate(db, &models, &models).unwrap();
    db.execute_raw(&sql).await.unwrap();
    let problems = db.check_schema(&models).await.unwrap();
    assert!(problems.is_empty(), "{problems:?}");

    db.execute_raw("insert into device (id, space_id, state) values (1, 2, '{}')")
        .await
        .unwrap();
    for (values, name) in [
        ("2, 1, 2, '{}'", "chk-device-location"),
        ("3, null, null, '[]'", "chk-device-state"),
    ] {
        let insert =
            format!("insert into device (id, space_id, floor_id, state) values ({values})");
        let error = db.execute_raw(&insert).await.unwrap_err();
        assert!(error.to_string().contains(name), "{error}");
    }

    db.execute_raw("drop table device").await.unwrap();
    db.execute_raw(
        &sql.replace("chk-device-location", "other-location")
            .replace("'object'", "'array'"),
    )
    .await
    .unwrap();
    let problems = db.check_schema(&models).await.unwrap();
    assert_eq!(problems.len(), 3, "{problems:?}");
    for name in ["chk-device-location", "other-location", "chk-device-state"] {
        assert!(
            problems.iter().any(|message| message.contains(name)),
            "{problems:?}"
        );
    }
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn postgres_checks() {
    let pool = pgtest_server::PgtestServer::start().await.database().await;
    verify_checks(&appframe::db::PgDb::from(pool)).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_checks() {
    verify_checks(&appframe::db::SqliteDb::connect_memory().await.unwrap()).await;
}

#[derive(appframe::db::DbModel)]
#[db(table = "sample")]
#[db(check(
    name = "Positive",
    postgres = "id > 0 -- positive",
    sqlite = "id > 0 -- positive"
))]
#[expect(dead_code, reason = "only table metadata is used")]
struct Sample {
    #[db(primary_key)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    id: i64,
}

#[cfg(feature = "postgres")]
#[test]
fn postgres_rejects_check_names_reserved_by_keys() {
    db_model! {
        pub table Node("node") {
            columns: {
                id: i64 as postgres("bigint") and sqlite("integer"),
                parent: Option<i64> as postgres("bigint") and sqlite("integer"),
            }

            primary_key: id,
            unique: [(parent)]
            foreign_keys: { parent -> node(id) }
            checks: [
                node_pkey: { postgres: "id > 0", sqlite: "id > 0" },
                node_parent_key: { postgres: "parent > 0", sqlite: "parent > 0" },
                node_parent_fkey: { postgres: "parent <> id", sqlite: "parent <> id" },
            ]
        }
    }

    let models = [Node::meta().into_table()];
    let problems =
        appframe::db::ddl::generate(&appframe::db::Postgres, &models, &models).unwrap_err();
    for name in ["node_pkey", "node_parent_key", "node_parent_fkey"] {
        assert!(problems.iter().any(|p| p.contains(name)), "{problems:?}");
    }
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_preserves_unquoted_check_names() {
    let db = appframe::db::SqliteDb::connect_memory().await.unwrap();
    db.execute_raw(
        "CREATE TABLE sample (id INTEGER PRIMARY KEY, CONSTRAINT Positive CHECK (id > 0))",
    )
    .await
    .unwrap();
    let problems = db
        .check_schema(&[Sample::meta().into_table()])
        .await
        .unwrap();
    assert!(problems.is_empty(), "{problems:?}");
}
