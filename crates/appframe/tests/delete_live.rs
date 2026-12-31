#[cfg(feature = "postgres")]
mod postgres;

use appframe::db::Db;
use appframe::db::DbCodec;
use appframe::db::DbDelete;
use appframe::db::DbModel;
use appframe::db::DeleteError;
use appframe::db::HasDialect;
#[cfg(feature = "postgres")]
use appframe::db::PgDb;
use appframe::db::SqlDialect;
#[cfg(feature = "sqlite")]
use appframe::db::SqliteDb;
use chrono::DateTime;
use chrono::TimeZone;
use chrono::Utc;
#[cfg(feature = "postgres")]
use pgtest_server::PgtestServer;
use uuid::Uuid;

#[derive(Debug, Clone, DbModel, DbDelete, sqlx::FromRow)]
#[db(table = "widget_live")]
#[expect(dead_code, reason = "the fields exist to derive the table metadata")]
struct WidgetLive {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    name: String,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    note: Option<String>,

    #[db(updated_at)]
    #[db(pgtype = "timestamptz")]
    #[db(sqlite_type = "text")]
    updated_at: DateTime<Utc>,

    #[db(version)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    version: i64,
}

#[derive(Debug, Clone, DbModel, DbDelete, sqlx::FromRow)]
#[db(table = "note_live")]
#[expect(dead_code, reason = "the fields exist to derive the table metadata")]
struct NoteLive {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    body: String,
}

#[cfg(feature = "postgres")]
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

#[cfg(feature = "postgres")]
async fn database() -> PgDb {
    let db = PgDb::from(PgtestServer::start().await.database().await);

    db.execute_raw(SCHEMA).await.unwrap();

    db
}

#[cfg(feature = "postgres")]
async fn seeded() -> PgDb {
    let db = database().await;
    let ph = |n| db.dialect().placeholder(n);

    for (number, name, note) in [
        (1, "one", None::<&str>),
        (2, "two", Some("keep")),
        (3, "three", None::<&str>),
    ] {
        let mut args = db.dialect().arguments();
        id(number).bind_db(&mut args).unwrap();
        name.to_owned().bind_db(&mut args).unwrap();
        note.map(str::to_owned).bind_db(&mut args).unwrap();
        old_time().bind_db(&mut args).unwrap();
        db.execute_with(
            format!(
                r#"insert into "widget_live" ("id", "name", "note", "updated_at", "version")
                   values ({}, {}, {}, {}, 0)"#,
                ph(1),
                ph(2),
                ph(3),
                ph(4)
            ),
            args,
        )
        .await
        .unwrap();
    }

    for (number, body) in [(1, "first"), (2, "second")] {
        let mut args = db.dialect().arguments();
        id(number).bind_db(&mut args).unwrap();
        body.to_owned().bind_db(&mut args).unwrap();
        db.execute_with(
            format!(
                r#"insert into "note_live" ("id", "body") values ({}, {})"#,
                ph(1),
                ph(2)
            ),
            args,
        )
        .await
        .unwrap();
    }

    db
}

async fn count(db: &impl Db) -> i64 {
    let row = db
        .fetch_one_raw(
            r#"select count(*) as "count" from "widget_live""#.to_owned(),
            db.dialect().arguments(),
        )
        .await
        .unwrap();
    i64::decode_db(&row, "count").unwrap()
}

async fn note_count(db: &impl Db) -> i64 {
    let row = db
        .fetch_one_raw(
            r#"select count(*) as "count" from "note_live""#.to_owned(),
            db.dialect().arguments(),
        )
        .await
        .unwrap();
    i64::decode_db(&row, "count").unwrap()
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn a_batch_deletes_every_row() {
    let db = seeded().await;

    postgres::record_statements(&db, "widget_live", "delete").await;
    let batch = WidgetLive::delete([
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
    ]);
    let expected = batch.render(&db).unwrap().sql;
    let deleted = batch.execute(&db).await.unwrap();
    postgres::assert_single_statement(&db, expected).await;
    assert_eq!(deleted.len(), 3);
    assert_eq!(deleted[0].id, id(3));
    assert_eq!(deleted[1].id, id(1));
    assert_eq!(deleted[2].id, id(2));
    assert_eq!(count(&db).await, 0);
}

#[cfg(feature = "postgres")]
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

#[cfg(feature = "postgres")]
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

#[cfg(feature = "postgres")]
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

#[cfg(feature = "postgres")]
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

            let within = count(&tx).await;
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

#[cfg(feature = "postgres")]
#[tokio::test]
async fn an_unversioned_model_deletes_by_key() {
    let db = seeded().await;

    NoteLive::delete([NoteLiveDelete { id: id(1) }])
        .execute(&db)
        .await
        .unwrap();

    assert_eq!(note_count(&db).await, 1);
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn an_empty_batch_is_rejected() {
    let db = seeded().await;

    let error = WidgetLive::delete([]).execute(&db).await.unwrap_err();
    assert!(matches!(error, DeleteError::EmptyBatch), "{error}");
    assert_eq!(count(&db).await, 3);
}

#[cfg(feature = "postgres")]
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

#[cfg(feature = "sqlite")]
async fn sqlite_seeded() -> SqliteDb {
    let db = SqliteDb::connect_memory().await.unwrap();
    db.execute_raw(
        r#"
        create table "widget_live" (
            "id" text primary key not null,
            "name" text not null,
            "note" text,
            "updated_at" text not null,
            "version" integer not null default 0
        );
        create table "note_live" (
            "id" text primary key not null,
            "body" text not null
        );
        "#,
    )
    .await
    .unwrap();
    for (number, name, note) in [
        (1, "one", None::<&str>),
        (2, "two", Some("keep")),
        (3, "three", None::<&str>),
    ] {
        let mut args = db.dialect().arguments();
        id(number).bind_db(&mut args).unwrap();
        name.to_owned().bind_db(&mut args).unwrap();
        note.map(str::to_owned).bind_db(&mut args).unwrap();
        old_time().bind_db(&mut args).unwrap();
        db.execute_with(
            r#"insert into "widget_live" ("id", "name", "note", "updated_at", "version")
               values (?, ?, ?, ?, 0)"#
                .to_owned(),
            args,
        )
        .await
        .unwrap();
    }
    for (number, body) in [(1, "first"), (2, "second")] {
        let mut args = db.dialect().arguments();
        id(number).bind_db(&mut args).unwrap();
        body.to_owned().bind_db(&mut args).unwrap();
        db.execute_with(
            r#"insert into "note_live" ("id", "body") values (?, ?)"#.to_owned(),
            args,
        )
        .await
        .unwrap();
    }
    db
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_delete_conflict_not_found_rollback_and_order() {
    let db = sqlite_seeded().await;

    let batch = WidgetLive::delete([
        WidgetLiveDelete {
            id: id(1),
            version: 0,
        },
        WidgetLiveDelete {
            id: id(2),
            version: 99,
        },
    ]);
    assert_eq!(batch.render_returning(&db).unwrap().len(), 2);
    let conflict = batch.execute(&db).await.unwrap_err();
    assert!(
        matches!(conflict, DeleteError::VersionConflict { .. }),
        "{conflict}"
    );
    assert_eq!(count(&db).await, 3);

    let missing = WidgetLive::delete([WidgetLiveDelete {
        id: id(999),
        version: 0,
    }])
    .execute(&db)
    .await
    .unwrap_err();
    assert!(matches!(missing, DeleteError::NotFound { .. }), "{missing}");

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
    assert_eq!(deleted[0].id, id(2));
    assert_eq!(deleted[1].id, id(1));
    assert_eq!(count(&db).await, 1);

    NoteLive::delete([NoteLiveDelete { id: id(1) }])
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(note_count(&db).await, 1);
}

#[derive(Debug, Clone, DbModel, DbDelete, sqlx::FromRow)]
#[db(table = "device_delete_live")]
struct DeviceDeleteLive {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,

    #[db(write_guard)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    space_id: Option<Uuid>,

    #[db(write_guard)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    estate_id: Option<Uuid>,

    #[db(version)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    #[db(pgdefault = "0")]
    #[db(sqlite_default = "0")]
    version: i64,
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn postgres_nullable_write_guard_delete_single_and_mixed_batch() {
    let db = PgDb::from(PgtestServer::start().await.database().await);
    db.execute_raw(
        r#"
        create table "device_delete_live" (
            "id" uuid primary key not null,
            "space_id" uuid,
            "estate_id" uuid,
            "version" bigint not null default 0
        )
        "#,
    )
    .await
    .unwrap();

    let s1 = id(101);
    for (row_id, space) in [(id(1), Some(s1)), (id(2), None)] {
        let mut args = db.dialect().arguments();
        row_id.bind_db(&mut args).unwrap();
        space.bind_db(&mut args).unwrap();
        db.execute_with(
            r#"insert into "device_delete_live" ("id", "space_id", "version") values ($1, $2, 0)"#
                .to_owned(),
            args,
        )
        .await
        .unwrap();
    }

    let err = DeviceDeleteLive::delete([DeviceDeleteLiveDelete {
        id: id(2),
        space_id: Some(s1),
        estate_id: None,
        version: 0,
    }])
    .execute(&db)
    .await
    .unwrap_err();
    assert!(matches!(err, DeleteError::NotFound { .. }), "{err}");

    let err = DeviceDeleteLive::delete([DeviceDeleteLiveDelete {
        id: id(1),
        space_id: Some(s1),
        estate_id: None,
        version: 99,
    }])
    .execute(&db)
    .await
    .unwrap_err();
    assert!(matches!(err, DeleteError::VersionConflict { .. }), "{err}");

    let deleted = DeviceDeleteLive::delete([
        DeviceDeleteLiveDelete {
            id: id(1),
            space_id: Some(s1),
            estate_id: None,
            version: 0,
        },
        DeviceDeleteLiveDelete {
            id: id(2),
            space_id: None,
            estate_id: None,
            version: 0,
        },
    ])
    .execute_returning(&db)
    .await
    .unwrap();
    assert_eq!(deleted.len(), 2);
    assert_eq!(deleted[0].space_id, Some(s1));
    assert_eq!(deleted[1].space_id, None);
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_nullable_write_guard_delete_single_and_batch() {
    let db = SqliteDb::connect_memory().await.unwrap();
    db.execute_raw(
        r#"
        create table "device_delete_live" (
            "id" text primary key not null,
            "space_id" text,
            "estate_id" text,
            "version" integer not null default 0
        )
        "#,
    )
    .await
    .unwrap();

    let s1 = id(101);
    for (row_id, space) in [(id(1), Some(s1)), (id(2), None)] {
        let mut args = db.dialect().arguments();
        row_id.bind_db(&mut args).unwrap();
        space.bind_db(&mut args).unwrap();
        db.execute_with(
            r#"insert into "device_delete_live" ("id", "space_id", "version") values (?, ?, 0)"#
                .to_owned(),
            args,
        )
        .await
        .unwrap();
    }

    let err = DeviceDeleteLive::delete([DeviceDeleteLiveDelete {
        id: id(2),
        space_id: Some(s1),
        estate_id: None,
        version: 0,
    }])
    .execute(&db)
    .await
    .unwrap_err();
    assert!(matches!(err, DeleteError::NotFound { .. }), "{err}");

    let err = DeviceDeleteLive::delete([DeviceDeleteLiveDelete {
        id: id(1),
        space_id: Some(s1),
        estate_id: None,
        version: 99,
    }])
    .execute(&db)
    .await
    .unwrap_err();
    assert!(matches!(err, DeleteError::VersionConflict { .. }), "{err}");

    let deleted = DeviceDeleteLive::delete([
        DeviceDeleteLiveDelete {
            id: id(1),
            space_id: Some(s1),
            estate_id: None,
            version: 0,
        },
        DeviceDeleteLiveDelete {
            id: id(2),
            space_id: None,
            estate_id: None,
            version: 0,
        },
    ])
    .execute_returning(&db)
    .await
    .unwrap();
    assert_eq!(deleted.len(), 2);
    assert_eq!(deleted[0].space_id, Some(s1));
    assert_eq!(deleted[1].space_id, None);
}
