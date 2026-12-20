use appframe::db::Cardinality;
use appframe::db::Db;
use appframe::db::DbCodec;
use appframe::db::DbInsert;
use appframe::db::DbModel;
use appframe::db::DbProjection;
use appframe::db::DbQuery;
use appframe::db::InsertExecutor;
#[cfg(feature = "postgres")]
use appframe::db::PgDb;
use appframe::db::QueryLimits;
use appframe::db::SqlDialect;
#[cfg(feature = "sqlite")]
use appframe::db::SqliteDb;
use appframe::db::query::Relation;
#[cfg(feature = "postgres")]
use pgtest_server::PgtestServer;
use uuid::Uuid;

#[derive(
    Debug, Clone, serde::Serialize, serde::Deserialize, sqlx::FromRow, DbModel, DbInsert, DbQuery,
)]
#[db(table = "db_parent")]
struct DbParent {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    name: String,
}

#[derive(
    Debug, Clone, serde::Serialize, serde::Deserialize, sqlx::FromRow, DbModel, DbInsert, DbQuery,
)]
#[db(table = "db_child")]
struct DbChild {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,

    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    parent_id: Uuid,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    label: String,
}

const PARENT_CHILDREN: Relation<DbParent, DbChild> =
    Relation::new("children", Cardinality::Many, &["id"], &["parent_id"]);

#[derive(Debug, Clone, serde::Serialize, DbProjection)]
#[db(model = DbChild)]
struct ChildDto {
    id: Uuid,
    label: String,
}

#[derive(Debug, Clone, serde::Serialize, DbProjection)]
#[db(model = DbParent)]
struct ParentWithChildrenDto {
    id: Uuid,
    name: String,

    #[db(relation = PARENT_CHILDREN)]
    children: Vec<ChildDto>,
}

#[cfg(feature = "postgres")]
const SCHEMA: &str = r#"
    create table "db_parent" (
        "id" uuid primary key,
        "name" text not null
    );
    create table "db_child" (
        "id" uuid primary key,
        "parent_id" uuid not null references "db_parent"("id"),
        "label" text not null
    );
"#;

#[derive(Debug)]
struct TestErr;

impl From<sqlx::Error> for TestErr {
    fn from(_: sqlx::Error) -> Self {
        Self
    }
}

impl From<appframe::db::InsertError> for TestErr {
    fn from(_: appframe::db::InsertError) -> Self {
        Self
    }
}

impl From<appframe::db::query::Error> for TestErr {
    fn from(_: appframe::db::query::Error) -> Self {
        Self
    }
}

#[cfg(feature = "postgres")]
async fn database() -> PgDb {
    let db = PgDb::from(PgtestServer::start().await.database().await);
    db.execute_raw(SCHEMA).await.unwrap();
    db
}

async fn parent_count(db: &impl Db) -> i64 {
    let row = db
        .fetch_one_raw(
            r#"select count(*) as "count" from "db_parent""#.to_owned(),
            db.dialect().arguments(),
        )
        .await
        .unwrap();
    i64::decode_db(&row, "count").unwrap()
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn transaction_commits_on_ok_and_rolls_back_on_err() {
    check_transaction_commits_on_ok_and_rolls_back_on_err(database().await).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_transaction_commits_on_ok_and_rolls_back_on_err() {
    check_transaction_commits_on_ok_and_rolls_back_on_err(sqlite_database().await).await;
}

async fn check_transaction_commits_on_ok_and_rolls_back_on_err(
    db: impl InsertExecutor<DbParentInsert>,
) {
    assert!(!db.in_transaction());

    db.transaction(|tx| async move {
        assert!(tx.in_transaction());
        DbParent::insert([DbParent {
            id: Uuid::from_u128(1),
            name: "committed".to_owned(),
        }])
        .execute(&tx)
        .await?;
        Ok::<_, TestErr>(())
    })
    .await
    .unwrap();
    assert_eq!(parent_count(&db).await, 1);

    let err = db
        .transaction(|tx| async move {
            DbParent::insert([DbParent {
                id: Uuid::from_u128(2),
                name: "rolled back".to_owned(),
            }])
            .execute(&tx)
            .await?;
            Err::<(), TestErr>(TestErr)
        })
        .await;
    assert!(err.is_err());
    assert_eq!(parent_count(&db).await, 1);
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn nested_transactions_use_savepoints_and_recover_from_inner_err() {
    check_nested_transactions_use_savepoints_and_recover_from_inner_err(database().await).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_nested_transactions_use_savepoints_and_recover_from_inner_err() {
    check_nested_transactions_use_savepoints_and_recover_from_inner_err(sqlite_database().await)
        .await;
}

async fn check_nested_transactions_use_savepoints_and_recover_from_inner_err(
    db: impl InsertExecutor<DbParentInsert>,
) {
    db.transaction(|tx| async move {
        DbParent::insert([DbParent {
            id: Uuid::from_u128(1),
            name: "outer".to_owned(),
        }])
        .execute(&tx)
        .await?;

        tx.transaction(|inner| async move {
            DbParent::insert([DbParent {
                id: Uuid::from_u128(2),
                name: "inner-ok".to_owned(),
            }])
            .execute(&inner)
            .await?;
            Ok::<_, TestErr>(())
        })
        .await?;

        let inner_err = tx
            .transaction(|inner| async move {
                DbParent::insert([DbParent {
                    id: Uuid::from_u128(3),
                    name: "inner-err".to_owned(),
                }])
                .execute(&inner)
                .await?;
                Err::<(), TestErr>(TestErr)
            })
            .await;
        assert!(inner_err.is_err());

        assert_eq!(parent_count(&tx).await, 2);
        Ok::<_, TestErr>(())
    })
    .await
    .unwrap();

    assert_eq!(parent_count(&db).await, 2);
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn three_level_nested_transaction_recovers_at_middle() {
    check_three_level_nested_transaction_recovers_at_middle(database().await).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_three_level_nested_transaction_recovers_at_middle() {
    check_three_level_nested_transaction_recovers_at_middle(sqlite_database().await).await;
}

async fn check_three_level_nested_transaction_recovers_at_middle(
    db: impl InsertExecutor<DbParentInsert>,
) {
    db.transaction(|l1| async move {
        DbParent::insert([DbParent {
            id: Uuid::from_u128(1),
            name: "level-1".to_owned(),
        }])
        .execute(&l1)
        .await?;

        l1.transaction(|l2| async move {
            DbParent::insert([DbParent {
                id: Uuid::from_u128(2),
                name: "level-2".to_owned(),
            }])
            .execute(&l2)
            .await?;

            let l3_res = l2
                .transaction(|l3| async move {
                    DbParent::insert([DbParent {
                        id: Uuid::from_u128(3),
                        name: "level-3".to_owned(),
                    }])
                    .execute(&l3)
                    .await?;
                    Err::<(), TestErr>(TestErr)
                })
                .await;
            assert!(l3_res.is_err());

            Ok::<_, TestErr>(())
        })
        .await?;

        assert_eq!(parent_count(&l1).await, 2);
        Ok::<_, TestErr>(())
    })
    .await
    .unwrap();

    assert_eq!(parent_count(&db).await, 2);
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn query_plan_with_includes_runs_inside_transaction_and_rolls_back() {
    check_query_plan_with_includes_runs_inside_transaction_and_rolls_back(database().await).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_query_plan_with_includes_runs_inside_transaction_and_rolls_back() {
    check_query_plan_with_includes_runs_inside_transaction_and_rolls_back(sqlite_database().await)
        .await;
}

async fn check_query_plan_with_includes_runs_inside_transaction_and_rolls_back(
    db: impl InsertExecutor<DbParentInsert>
    + InsertExecutor<DbChildInsert>
    + appframe::db::QueryExecutor,
) {
    let parent_id = Uuid::from_u128(10);
    let child_id = Uuid::from_u128(11);

    let res = db
        .transaction(|tx| async move {
            DbParent::insert([DbParent {
                id: parent_id,
                name: "p".to_owned(),
            }])
            .execute(&tx)
            .await?;
            DbChild::insert([DbChild {
                id: child_id,
                parent_id,
                label: "c".to_owned(),
            }])
            .execute(&tx)
            .await?;

            let rows: Vec<ParentWithChildrenDto> = DbParent::query()
                .plan_into(&tx, &QueryLimits::default())?
                .execute(&tx)
                .await?;
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].children.len(), 1);
            assert_eq!(rows[0].children[0].label, "c");

            Err::<(), TestErr>(TestErr)
        })
        .await;
    assert!(res.is_err());
    assert_eq!(parent_count(&db).await, 0);
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn smuggled_tx_handle_errors_after_transaction_finishes() {
    check_smuggled_tx_handle_errors_after_transaction_finishes(database().await).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_smuggled_tx_handle_errors_after_transaction_finishes() {
    check_smuggled_tx_handle_errors_after_transaction_finishes(sqlite_database().await).await;
}

async fn check_smuggled_tx_handle_errors_after_transaction_finishes<D: Db>(db: D) {
    let smuggled = db
        .transaction(|tx| async move { Ok::<D, TestErr>(tx) })
        .await
        .unwrap();

    assert!(smuggled.in_transaction());

    let query_err = smuggled.execute_raw("select 1").await;
    assert!(query_err.is_err());

    let tx_err = smuggled
        .transaction(|_| async { Ok::<(), TestErr>(()) })
        .await;
    assert!(tx_err.is_err());
}

#[cfg(feature = "sqlite")]
async fn sqlite_database() -> SqliteDb {
    let db = SqliteDb::connect_memory().await.unwrap();
    db.execute_raw(
        r#"
        create table "db_parent" (
            "id" text primary key not null,
            "name" text not null
        );
        create table "db_child" (
            "id" text primary key not null,
            "parent_id" text not null references "db_parent"("id"),
            "label" text not null
        );
        "#,
    )
    .await
    .unwrap();
    db
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_transactions_savepoints_and_fk_enforcement() {
    let db = sqlite_database().await;
    assert!(!db.in_transaction());

    db.transaction(|tx| async move {
        assert!(tx.in_transaction());
        DbParent::insert([DbParent {
            id: Uuid::from_u128(1),
            name: "outer".to_owned(),
        }])
        .execute(&tx)
        .await?;

        let inner_err = tx
            .transaction(|inner| async move {
                DbParent::insert([DbParent {
                    id: Uuid::from_u128(2),
                    name: "inner-rolled-back".to_owned(),
                }])
                .execute(&inner)
                .await?;
                Err::<(), TestErr>(TestErr)
            })
            .await;
        assert!(inner_err.is_err());
        assert_eq!(parent_count(&tx).await, 1);

        DbChild::insert([DbChild {
            id: Uuid::from_u128(10),
            parent_id: Uuid::from_u128(1),
            label: "child".to_owned(),
        }])
        .execute(&tx)
        .await?;

        let fk_err = DbChild::insert([DbChild {
            id: Uuid::from_u128(11),
            parent_id: Uuid::from_u128(999),
            label: "orphan".to_owned(),
        }])
        .execute(&tx)
        .await;
        assert!(fk_err.is_err(), "foreign_keys pragma must be enabled");

        Ok::<_, TestErr>(())
    })
    .await
    .unwrap();
    assert_eq!(parent_count(&db).await, 1);

    let err = db
        .transaction(|tx| async move {
            DbParent::insert([DbParent {
                id: Uuid::from_u128(3),
                name: "rolled-back".to_owned(),
            }])
            .execute(&tx)
            .await?;
            Err::<(), TestErr>(TestErr)
        })
        .await;
    assert!(err.is_err());
    assert_eq!(parent_count(&db).await, 1);

    let smuggled = db
        .transaction(|tx| async move { Ok::<SqliteDb, TestErr>(tx) })
        .await
        .unwrap();
    assert!(smuggled.execute_raw("select 1").await.is_err());
    assert!(
        smuggled
            .transaction(|_| async { Ok::<(), TestErr>(()) })
            .await
            .is_err()
    );
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn any_db_connects_sqlite_memory_and_exposes_pool_outside_tx() {
    let db = appframe::db::AnyDb::connect("sqlite::memory:")
        .await
        .unwrap();
    assert!(db.as_sqlite().is_some());
    assert!(db.as_sqlite().unwrap().pool().is_some());
    db.transaction(|tx| async move {
        assert!(tx.in_transaction());
        assert!(tx.as_sqlite().unwrap().pool().is_none());
        Ok::<(), sqlx::Error>(())
    })
    .await
    .unwrap();
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn pg_pool_accessor_and_check_db_inside_transaction() {
    use appframe::db::Model;
    let db = PgDb::from(PgtestServer::start().await.database().await);
    assert!(db.pool().is_some());
    db.execute_raw(r#"create table "db_parent" ("id" uuid primary key, "name" text not null);"#)
        .await
        .unwrap();
    static MODELS: std::sync::LazyLock<Vec<appframe::db::TableMeta>> =
        std::sync::LazyLock::new(|| vec![DbParent::meta().into_table()]);
    let schema = appframe::db::ddl::DdlSchema {
        name: "db_tx_check",
        models: &MODELS,
        dependencies: &[],
        source: appframe::db::ddl::SchemaSource::Generated,
    };
    db.transaction(|tx| {
        let schema = &schema;
        async move {
            assert!(tx.pool().is_none());
            let problems = schema.check(&tx).await?;
            assert!(problems.is_empty(), "{problems:?}");
            Ok::<(), sqlx::Error>(())
        }
    })
    .await
    .unwrap();
}
