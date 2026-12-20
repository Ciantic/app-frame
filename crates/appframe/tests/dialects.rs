use appframe::db::Db;
use appframe::db::DbModel;
use appframe::db::DbQuery;
#[cfg(feature = "postgres")]
use appframe::db::PgDb;
use appframe::db::QueryExecutor;
#[cfg(feature = "sqlite")]
use appframe::db::SqliteDb;
use rust_decimal::Decimal;

#[derive(DbModel, DbQuery, sqlx::FromRow)]
#[db(table = "amounts")]
struct Amount {
    #[db(primary_key)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    id: i64,

    #[db(pgtype = "numeric")]
    #[db(sqlite_type = "decimal_text")]
    #[db(query_ops(eq, any, gt, between))]
    #[db(orderable)]
    amount: Option<Decimal>,
}

async fn check_amounts(db: impl QueryExecutor) {
    use appframe::db::Model;
    let tables = [Amount::meta().into_table()];
    db.execute_raw(&appframe::db::ddl::generate(&db, &tables, &tables).unwrap())
        .await
        .unwrap();
    db.execute_raw(
        "INSERT INTO amounts VALUES (1, '31.50'), (2, NULL), (3, '9007199254740993'), (4, \
         '9007199254740992'), (5, '-10')",
    )
    .await
    .unwrap();
    let value = Decimal::new(315, 1);
    let col = Amount::columns().amount;
    for filter in [col.eq(value), col.any([value]), col.between(value, value)] {
        let rows = Amount::query()
            .filters([filter])
            .fetch_all(&db)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].amount, Some(value));
    }
    let rows = Amount::query()
        .filters([col.gt(Decimal::from(9007199254740992i64))])
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), [3]);
    for (order, expected) in [(col.asc(), [5, 1, 4, 3, 2]), (col.desc(), [2, 3, 4, 1, 5])] {
        let rows = Amount::query()
            .order_by([order])
            .fetch_all(&db)
            .await
            .unwrap();
        assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), expected);
    }
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn postgres_decimal_and_null_ordering() {
    check_amounts(PgDb::from(
        pgtest_server::PgtestServer::start().await.database().await,
    ))
    .await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_decimal_and_null_ordering() {
    check_amounts(SqliteDb::connect_memory().await.unwrap()).await;
}

#[derive(DbModel, DbQuery, sqlx::FromRow)]
#[db(subquery(postgres = "SELECT 17::bigint AS value", sqlite = "SELECT 29 AS value"))]
struct EngineValue {
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    value: i64,
}

#[tokio::test]
async fn subqueries_select_the_active_dialect() {
    #[cfg(feature = "postgres")]
    {
        let db = PgDb::from(pgtest_server::PgtestServer::start().await.database().await);
        assert_eq!(EngineValue::query().fetch_one(&db).await.unwrap().value, 17);
    }
    #[cfg(feature = "sqlite")]
    {
        let db = SqliteDb::connect_memory().await.unwrap();
        assert_eq!(EngineValue::query().fetch_one(&db).await.unwrap().value, 29);
    }
}

#[derive(Debug, Clone, DbModel, appframe::db::DbMerge, sqlx::FromRow)]
#[db(table = "payload")]
struct Payload {
    #[db(primary_key)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    id: i64,

    #[db(pgtype = "bytea")]
    #[db(sqlite_type = "blob")]
    bytes: Vec<u8>,

    #[db(pgtype = "text[]")]
    #[db(sqlite_type = "text")]
    tags: Vec<String>,
}

#[tokio::test]
async fn merge_batches_distinguish_binary_values_from_arrays() {
    use appframe::db::AnyDb;
    use appframe::db::Model;

    let tables = [Payload::meta().into_table()];
    assert_eq!(
        tables[0].column("id").unwrap().value_kind,
        appframe::db::ValueKind::Scalar(appframe::db::ScalarKind::Int64)
    );
    assert_eq!(
        tables[0].column("bytes").unwrap().value_kind,
        appframe::db::ValueKind::Scalar(appframe::db::ScalarKind::Bytes)
    );
    assert_eq!(
        tables[0].column("tags").unwrap().value_kind,
        appframe::db::ValueKind::Array(appframe::db::ScalarKind::Text)
    );
    for db in [
        #[cfg(feature = "postgres")]
        AnyDb::from(pgtest_server::PgtestServer::start().await.database().await),
        #[cfg(feature = "sqlite")]
        AnyDb::from(SqliteDb::connect_memory().await.unwrap()),
    ] {
        db.execute_raw(&appframe::db::ddl::generate(&db, &tables, &tables).unwrap())
            .await
            .unwrap();
        let outcomes = Payload::merge([
            PayloadMerge {
                id: 2,
                bytes: vec![0, 255, 1],
                tags: vec!["a,b".into(), "NULL".into()],
            },
            PayloadMerge {
                id: 1,
                bytes: vec![],
                tags: vec![],
            },
        ])
        .execute_returning(&db)
        .await
        .unwrap();
        assert_eq!(outcomes[0].value.id, 2);
        assert_eq!(outcomes[0].value.bytes, [0, 255, 1]);
        assert_eq!(outcomes[0].value.tags, ["a,b", "NULL"]);
        assert_eq!(outcomes[1].value.id, 1);
        assert!(outcomes[1].value.bytes.is_empty());
        assert!(outcomes[1].value.tags.is_empty());
    }
}
