use appframe::db::Db;
use appframe::db::DbDelete;
use appframe::db::DbModel;
use appframe::db::DeleteError;
use chrono::DateTime;
use chrono::TimeZone;
use chrono::Utc;
use pgtest_server::PgtestServer;
use sqlx::AssertSqlSafe;
use uuid::Uuid;

#[derive(Debug, Clone, DbModel, DbDelete, sqlx::FromRow)]
#[db(table = "widget_live")]
#[expect(dead_code, reason = "the fields exist to derive the table metadata")]
struct WidgetLive {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    id: Uuid,

    #[db(pgtype = "text")]
    name: String,

    #[db(pgtype = "text")]
    note: Option<String>,

    #[db(updated_at)]
    #[db(pgtype = "timestamptz")]
    updated_at: DateTime<Utc>,

    #[db(version)]
    #[db(pgtype = "bigint")]
    version: i64,
}

#[derive(Debug, Clone, DbModel, DbDelete, sqlx::FromRow)]
#[db(table = "note_live")]
#[expect(dead_code, reason = "the fields exist to derive the table metadata")]
struct NoteLive {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    id: Uuid,

    #[db(pgtype = "text")]
    body: String,
}

const SCHEMA: &str = r#"
    create table "widget_live" (
        "id" uuid not null,
        "name" text not null,
        "note" text,
        "updated_at" timestamptz not null,
        "version" bigint not null default 0,
        primary key ("id")
    );

    create table "note_live" (
        "id" uuid not null,
        "body" text not null,
        primary key ("id")
    )
"#;

fn id(number: u128) -> Uuid {
    Uuid::from_u128(number)
}

fn old_time() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap()
}

async fn database() -> Db {
    let db = Db::from(PgtestServer::start().await.database().await);

    sqlx::raw_sql(AssertSqlSafe(SCHEMA.to_owned()))
        .execute(&db)
        .await
        .unwrap();

    db
}

async fn seeded() -> Db {
    let db = database().await;

    for (number, name, note) in [
        (1, "one", None),
        (2, "two", Some("keep")),
        (3, "three", None),
    ] {
        sqlx::query(
            r#"insert into "widget_live" ("id", "name", "note", "updated_at", "version")
               values ($1, $2, $3, $4, 0)"#,
        )
        .bind(id(number))
        .bind(name)
        .bind(note)
        .bind(old_time())
        .execute(&db)
        .await
        .unwrap();
    }

    for (number, body) in [(1, "first"), (2, "second")] {
        sqlx::query(r#"insert into "note_live" ("id", "body") values ($1, $2)"#)
            .bind(id(number))
            .bind(body)
            .execute(&db)
            .await
            .unwrap();
    }

    db
}

async fn count(db: &Db) -> i64 {
    sqlx::query_scalar(r#"select count(*) from "widget_live""#)
        .fetch_one(db)
        .await
        .unwrap()
}

async fn note_count(db: &Db) -> i64 {
    sqlx::query_scalar(r#"select count(*) from "note_live""#)
        .fetch_one(db)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_batch_deletes_every_row() {
    let db = seeded().await;

    let deleted = WidgetLive::delete([
        WidgetLiveDelete {
            id: id(3),
            version: 0,
        },
        WidgetLiveDelete {
            id: id(1),
            version: 0,
        },
        WidgetLiveDelete {
            id: id(2),
            version: 0,
        },
    ])
    .execute(&db)
    .await
    .unwrap();

    assert_eq!(deleted.len(), 3);
    assert_eq!(deleted[0].id, id(3));
    assert_eq!(deleted[1].id, id(1));
    assert_eq!(deleted[2].id, id(2));
    assert_eq!(count(&db).await, 0);
}

#[tokio::test]
async fn a_missing_row_rolls_back_the_earlier_deletes() {
    let db = seeded().await;

    let error = WidgetLive::delete([
        WidgetLiveDelete {
            id: id(1),
            version: 0,
        },
        WidgetLiveDelete {
            id: id(2),
            version: 0,
        },
        WidgetLiveDelete {
            id: id(3),
            version: 0,
        },
        WidgetLiveDelete {
            id: id(4),
            version: 0,
        },
    ])
    .execute(&db)
    .await
    .unwrap_err();

    assert!(matches!(error, DeleteError::NotFound { .. }), "{error}");
    assert_eq!(
        count(&db).await,
        3,
        "the three earlier deletes were rolled back"
    );
}

#[tokio::test]
async fn a_stale_version_rolls_back_the_earlier_deletes() {
    let db = seeded().await;

    let error = WidgetLive::delete([
        WidgetLiveDelete {
            id: id(1),
            version: 0,
        },
        WidgetLiveDelete {
            id: id(2),
            version: 99,
        },
    ])
    .execute(&db)
    .await
    .unwrap_err();

    assert!(
        matches!(error, DeleteError::VersionConflict { .. }),
        "{error}"
    );
    assert_eq!(count(&db).await, 3);
}

#[tokio::test]
async fn a_duplicate_key_rolls_back_the_batch() {
    let db = seeded().await;

    let error = WidgetLive::delete([
        WidgetLiveDelete {
            id: id(1),
            version: 0,
        },
        WidgetLiveDelete {
            id: id(1),
            version: 0,
        },
    ])
    .execute(&db)
    .await
    .unwrap_err();

    assert!(matches!(error, DeleteError::DuplicateKey { .. }), "{error}");
    assert_eq!(count(&db).await, 3);
}

#[tokio::test]
async fn a_nested_batch_uses_a_savepoint() {
    let db = seeded().await;

    let outcome: Result<(), DeleteError> = db
        .transaction(|tx| async move {
            WidgetLive::delete([WidgetLiveDelete {
                id: id(1),
                version: 0,
            }])
            .execute(&tx)
            .await
            .unwrap();

            let error = WidgetLive::delete([WidgetLiveDelete {
                id: id(2),
                version: 99,
            }])
            .execute(&tx)
            .await
            .unwrap_err();
            assert!(
                matches!(error, DeleteError::VersionConflict { .. }),
                "{error}"
            );

            let within: i64 = sqlx::query_scalar(r#"select count(*) from "widget_live""#)
                .fetch_one(&tx)
                .await
                .unwrap();
            assert_eq!(
                within, 2,
                "the first delete survived the savepoint rollback"
            );

            Err(DeleteError::NotATable)
        })
        .await;
    assert!(matches!(outcome, Err(DeleteError::NotATable)));

    assert_eq!(count(&db).await, 3);
}

#[tokio::test]
async fn an_unversioned_model_deletes_by_key() {
    let db = seeded().await;

    NoteLive::delete([NoteLiveDelete { id: id(1) }])
        .execute(&db)
        .await
        .unwrap();

    assert_eq!(note_count(&db).await, 1);
}

#[tokio::test]
async fn an_empty_batch_is_rejected() {
    let db = seeded().await;

    let error = WidgetLive::delete([]).execute(&db).await.unwrap_err();
    assert!(matches!(error, DeleteError::EmptyBatch), "{error}");
    assert_eq!(count(&db).await, 3);
}

#[tokio::test]
async fn execute_returning_returns_deleted_rows_in_input_order() {
    let db = seeded().await;

    let deleted = WidgetLive::delete([
        WidgetLiveDelete {
            id: id(2),
            version: 0,
        },
        WidgetLiveDelete {
            id: id(1),
            version: 0,
        },
    ])
    .execute_returning(&db)
    .await
    .unwrap();

    assert_eq!(deleted.len(), 2);
    assert_eq!(deleted[0].id, id(2));
    assert_eq!(deleted[1].id, id(1));
    assert_eq!(count(&db).await, 1);
}
