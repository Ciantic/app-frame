#[cfg(feature = "postgres")]
mod postgres;

use appframe::db::Db;
use appframe::db::DbModel;
use appframe::db::DbPatch;
use appframe::db::HasDialect;
use appframe::db::Patch;
use appframe::db::PatchError;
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

#[derive(Debug, Clone, DbModel, DbPatch, sqlx::FromRow)]
#[db(table = "widget_live")]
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

#[cfg(feature = "postgres")]
const SCHEMA: &str = r#"
    create table "widget_live" (
        "id" uuid not null,
        "name" text not null,
        "note" text,
        "updated_at" timestamptz not null,
        "version" bigint not null default 0,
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

    for (number, name, note) in [(1, "one", None::<&str>), (2, "two", Some("keep"))] {
        let mut args = db.dialect().arguments();
        appframe::db::DbCodec::bind_db(&id(number), &mut args).unwrap();
        appframe::db::DbCodec::bind_db(&name.to_owned(), &mut args).unwrap();
        appframe::db::DbCodec::bind_db(&note.map(str::to_owned), &mut args).unwrap();
        appframe::db::DbCodec::bind_db(&old_time(), &mut args).unwrap();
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

    db
}

async fn row(db: &impl Db, id: Uuid) -> WidgetLive {
    let mut args = db.dialect().arguments();
    appframe::db::DbCodec::bind_db(&id, &mut args).unwrap();
    let sql = db.dialect().sql(appframe::db::DialectSql {
        postgres: r#"select * from "widget_live" where "id" = $1"#,
        sqlite: r#"select * from "widget_live" where "id" = ?"#,
    });
    let row = db.fetch_one_raw(sql.to_owned(), args).await.unwrap();
    appframe::db::FromDbRow::from_db_row(&row).unwrap()
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn a_batch_updates_every_row() {
    let db = seeded().await;

    let first = WidgetLivePatch {
        id: id(1),
        name: Patch::Set("one updated".to_owned()),
        note: Patch::Absent,
        updated_at: Patch::Absent,
        version: 0,
    };
    let second = WidgetLivePatch {
        id: id(2),
        name: Patch::Absent,
        note: Patch::Null,
        updated_at: Patch::Absent,
        version: 0,
    };

    postgres::record_statements(&db, "widget_live", "update").await;
    let batch = WidgetLive::patch([first, second]);
    let expected = batch.render(&db).unwrap().sql;
    let results = batch.execute(&db).await.unwrap();
    postgres::assert_single_statement(&db, expected).await;
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].id, id(1));
    assert_eq!(results[0].version, 1);
    assert_eq!(results[1].id, id(2));
    assert_eq!(results[1].version, 1);

    let first = row(&db, id(1)).await;
    let second = row(&db, id(2)).await;

    assert_eq!(first.name, "one updated");
    assert_eq!(first.note, None);
    assert_eq!(first.version, 1);
    assert!(first.updated_at > old_time());

    assert_eq!(second.name, "two");
    assert_eq!(second.note, None, "the patch cleared it");
    assert_eq!(second.version, 1);
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn a_stale_version_takes_precedence_over_a_missing_row_in_either_order() {
    let db = seeded().await;
    for ids in [[3, 1], [1, 3]] {
        let batch = WidgetLive::patch(ids.map(|number| WidgetLivePatch {
            id: id(number),
            name: Patch::Set("changed".to_owned()),
            note: Patch::Absent,
            updated_at: Patch::Absent,
            version: 99,
        }));
        let error = batch.execute(&db).await.unwrap_err();
        let PatchError::VersionConflict { detail } = error else {
            panic!("{error}");
        };
        for number in ids {
            assert!(detail.contains(&id(number).to_string()), "{detail}");
        }
    }
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn a_stale_version_rolls_back_the_earlier_entries() {
    let db = seeded().await;

    let first = WidgetLivePatch {
        id: id(1),
        name: Patch::Set("one updated".to_owned()),
        note: Patch::Absent,
        updated_at: Patch::Absent,
        version: 0,
    };
    let second = WidgetLivePatch {
        id: id(2),
        name: Patch::Set("two updated".to_owned()),
        note: Patch::Absent,
        updated_at: Patch::Absent,
        version: 99,
    };

    let error = WidgetLive::patch([first, second])
        .execute(&db)
        .await
        .unwrap_err();

    assert!(
        matches!(error, PatchError::VersionConflict { .. }),
        "{error}"
    );

    let first = row(&db, id(1)).await;
    let second = row(&db, id(2)).await;

    assert_eq!(first.name, "one");
    assert_eq!(first.version, 0);
    assert_eq!(second.name, "two");
    assert_eq!(second.version, 0);
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn a_nested_batch_uses_a_savepoint() {
    let db = seeded().await;

    let outcome: Result<(), PatchError> = db
        .transaction(|tx| async move {
            let applied = WidgetLivePatch {
                id: id(1),
                name: Patch::Set("one updated".to_owned()),
                note: Patch::Absent,
                updated_at: Patch::Absent,
                version: 0,
            };
            let stale = WidgetLivePatch {
                id: id(2),
                name: Patch::Set("two updated".to_owned()),
                note: Patch::Absent,
                updated_at: Patch::Absent,
                version: 99,
            };

            WidgetLive::patch([applied]).execute(&tx).await.unwrap();

            let error = WidgetLive::patch([stale]).execute(&tx).await.unwrap_err();
            assert!(
                matches!(error, PatchError::VersionConflict { .. }),
                "{error}"
            );

            let within = row(&tx, id(1)).await;
            assert_eq!(within.name, "one updated");
            assert_eq!(within.version, 1);

            Err(PatchError::NotATable)
        })
        .await;
    assert!(matches!(outcome, Err(PatchError::NotATable)));

    let after = row(&db, id(1)).await;
    assert_eq!(after.name, "one");
    assert_eq!(after.version, 0);
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn a_deleted_row_is_not_updated() {
    let db = seeded().await;

    let mut args = db.dialect().arguments();
    appframe::db::DbCodec::bind_db(&id(2), &mut args).unwrap();
    let sql = db.dialect().sql(appframe::db::DialectSql {
        postgres: r#"delete from "widget_live" where "id" = $1"#,
        sqlite: r#"delete from "widget_live" where "id" = ?"#,
    });
    db.execute_with(sql.to_owned(), args).await.unwrap();

    let patch = WidgetLivePatch {
        id: id(2),
        name: Patch::Set("two updated".to_owned()),
        note: Patch::Absent,
        updated_at: Patch::Absent,
        version: 0,
    };

    let error = WidgetLive::patch([patch]).execute(&db).await.unwrap_err();

    assert!(matches!(error, PatchError::NotFound { .. }), "{error}");
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn an_empty_batch_is_rejected() {
    let db = seeded().await;

    let error = WidgetLive::patch([]).execute(&db).await.unwrap_err();
    assert!(matches!(error, PatchError::EmptyBatch), "{error}");
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn empty_patch_and_execute_returning_preserve_input_order() {
    let db = seeded().await;
    let row1 = row(&db, id(1)).await;
    let row2 = row(&db, id(2)).await;

    let mut p2 = row2.empty_patch();
    p2.name = Patch::Set("two returning".to_owned());
    let mut p1 = row1.empty_patch();
    p1.note = Patch::Set("added".to_owned());

    let returned = WidgetLive::patch([p2, p1])
        .execute_returning(&db)
        .await
        .unwrap();
    assert_eq!(returned.len(), 2);
    assert_eq!(returned[0].id, id(2));
    assert_eq!(returned[0].name, "two returning");
    assert_eq!(returned[0].version, 1);
    assert_eq!(returned[1].id, id(1));
    assert_eq!(returned[1].note.as_deref(), Some("added"));
    assert_eq!(returned[1].version, 1);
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
        )
        "#,
    )
    .await
    .unwrap();
    for (number, name, note) in [(1, "one", None::<&str>), (2, "two", Some("keep"))] {
        let mut args = db.dialect().arguments();
        appframe::db::DbCodec::bind_db(&id(number), &mut args).unwrap();
        appframe::db::DbCodec::bind_db(&name.to_owned(), &mut args).unwrap();
        appframe::db::DbCodec::bind_db(&note.map(str::to_owned), &mut args).unwrap();
        appframe::db::DbCodec::bind_db(&old_time(), &mut args).unwrap();
        db.execute_with(
            r#"insert into "widget_live" ("id", "name", "note", "updated_at", "version")
               values (?, ?, ?, ?, 0)"#
                .to_owned(),
            args,
        )
        .await
        .unwrap();
    }
    db
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_batch_patch_conflict_savepoint_not_found_and_order() {
    let db = sqlite_seeded().await;

    let first = WidgetLivePatch {
        id: id(1),
        name: Patch::Set("one updated".to_owned()),
        note: Patch::Absent,
        updated_at: Patch::Absent,
        version: 0,
    };
    let stale = WidgetLivePatch {
        id: id(2),
        name: Patch::Set("stale".to_owned()),
        note: Patch::Absent,
        updated_at: Patch::Absent,
        version: 99,
    };
    let batch = WidgetLive::patch([first, stale]);
    assert_eq!(batch.render_returning(&db).unwrap().len(), 2);
    let err = batch.execute(&db).await.unwrap_err();
    assert!(matches!(err, PatchError::VersionConflict { .. }), "{err}");
    assert_eq!(row(&db, id(1)).await.name, "one");

    let missing = WidgetLive::patch([WidgetLivePatch {
        id: id(999),
        name: Patch::Set("missing".to_owned()),
        note: Patch::Absent,
        updated_at: Patch::Absent,
        version: 0,
    }])
    .execute(&db)
    .await
    .unwrap_err();
    assert!(matches!(missing, PatchError::NotFound { .. }), "{missing}");

    let row1 = row(&db, id(1)).await;
    let row2 = row(&db, id(2)).await;
    let mut p2 = row2.empty_patch();
    p2.note = Patch::Null;
    let mut p1 = row1.empty_patch();
    p1.name = Patch::Set("one updated".to_owned());

    let returned = WidgetLive::patch([p2, p1])
        .execute_returning(&db)
        .await
        .unwrap();
    assert_eq!(returned[0].id, id(2));
    assert_eq!(returned[0].note, None);
    assert_eq!(returned[0].version, 1);
    assert_eq!(returned[1].id, id(1));
    assert_eq!(returned[1].name, "one updated");
    assert_eq!(returned[1].version, 1);
    assert!(returned[1].updated_at > old_time());
}

#[derive(Debug, Clone, DbModel, DbPatch, sqlx::FromRow)]
#[db(table = "device_patch_live")]
struct DevicePatchLive {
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

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    name: String,

    #[db(version)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    #[db(pgdefault = "0")]
    #[db(sqlite_default = "0")]
    version: i64,
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn postgres_nullable_write_guard_patch_single_and_mixed_batch() {
    let db = PgDb::from(PgtestServer::start().await.database().await);
    db.execute_raw(
        r#"
        create table "device_patch_live" (
            "id" uuid primary key not null,
            "space_id" uuid,
            "estate_id" uuid,
            "name" text not null,
            "version" bigint not null default 0
        )
        "#,
    )
    .await
    .unwrap();

    let s1 = id(101);
    let s2 = id(102);
    for (row_id, space, name) in [(id(1), Some(s1), "one"), (id(2), None, "two")] {
        let mut args = db.dialect().arguments();
        appframe::db::DbCodec::bind_db(&row_id, &mut args).unwrap();
        appframe::db::DbCodec::bind_db(&space, &mut args).unwrap();
        appframe::db::DbCodec::bind_db(&name.to_owned(), &mut args).unwrap();
        db.execute_with(
            r#"insert into "device_patch_live" ("id", "space_id", "name", "version") values ($1, $2, $3, 0)"#
                .to_owned(),
            args,
        )
        .await
        .unwrap();
    }

    // Passing Some(s1) on a NULL row fails with NotFound.
    let err = DevicePatchLive::patch([DevicePatchLivePatch::new(id(2), 0)
        .set_space_id(s1)
        .set_name("nope")])
    .execute(&db)
    .await
    .unwrap_err();
    assert!(matches!(err, PatchError::NotFound { .. }), "{err}");

    // Passing wrong guard Some(s2) fails with NotFound, not VersionConflict.
    let err = DevicePatchLive::patch([DevicePatchLivePatch::new(id(1), 99)
        .set_space_id(s2)
        .set_name("nope")])
    .execute(&db)
    .await
    .unwrap_err();
    assert!(matches!(err, PatchError::NotFound { .. }), "{err}");

    // Stale version with matching guard reports VersionConflict.
    let err = DevicePatchLive::patch([DevicePatchLivePatch::new(id(1), 99)
        .set_space_id(s1)
        .set_name("stale")])
    .execute(&db)
    .await
    .unwrap_err();
    assert!(matches!(err, PatchError::VersionConflict { .. }), "{err}");

    // Mixed batch: guarded row + unguarded NULL row both succeed.
    let rows = DevicePatchLive::patch([
        DevicePatchLivePatch::new(id(1), 0)
            .set_space_id(s1)
            .set_name("one-v1"),
        DevicePatchLivePatch::new(id(2), 0).set_name("two-v1"),
    ])
    .execute_returning(&db)
    .await
    .unwrap();
    assert_eq!(rows[0].name, "one-v1");
    assert_eq!(rows[0].version, 1);
    assert_eq!(rows[1].name, "two-v1");
    assert_eq!(rows[1].version, 1);
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_nullable_write_guard_patch_single_and_batch() {
    let db = SqliteDb::connect_memory().await.unwrap();
    db.execute_raw(
        r#"
        create table "device_patch_live" (
            "id" text primary key not null,
            "space_id" text,
            "estate_id" text,
            "name" text not null,
            "version" integer not null default 0
        )
        "#,
    )
    .await
    .unwrap();

    let s1 = id(101);
    for (row_id, space, name) in [(id(1), Some(s1), "one"), (id(2), None, "two")] {
        let mut args = db.dialect().arguments();
        appframe::db::DbCodec::bind_db(&row_id, &mut args).unwrap();
        appframe::db::DbCodec::bind_db(&space, &mut args).unwrap();
        appframe::db::DbCodec::bind_db(&name.to_owned(), &mut args).unwrap();
        db.execute_with(
            r#"insert into "device_patch_live" ("id", "space_id", "name", "version") values (?, ?, ?, 0)"#
                .to_owned(),
            args,
        )
        .await
        .unwrap();
    }

    let err = DevicePatchLive::patch([DevicePatchLivePatch::new(id(2), 0)
        .set_space_id(s1)
        .set_name("nope")])
    .execute(&db)
    .await
    .unwrap_err();
    assert!(matches!(err, PatchError::NotFound { .. }), "{err}");

    let err = DevicePatchLive::patch([DevicePatchLivePatch::new(id(1), 99)
        .set_space_id(s1)
        .set_name("stale")])
    .execute(&db)
    .await
    .unwrap_err();
    assert!(matches!(err, PatchError::VersionConflict { .. }), "{err}");

    let rows = DevicePatchLive::patch([
        DevicePatchLivePatch::new(id(1), 0)
            .set_space_id(s1)
            .set_name("one-v1"),
        DevicePatchLivePatch::new(id(2), 0).set_name("two-v1"),
    ])
    .execute_returning(&db)
    .await
    .unwrap();
    assert_eq!(rows[0].name, "one-v1");
    assert_eq!(rows[1].name, "two-v1");
}
