#[cfg(feature = "postgres")]
mod postgres;

use appframe::db::Db;
use appframe::db::DbMerge;
use appframe::db::DbModel;
use appframe::db::MergeAction;
use appframe::db::MergeError;
use appframe::db::Patch;
#[cfg(feature = "postgres")]
use appframe::db::PgDb;
#[cfg(feature = "sqlite")]
use appframe::db::SqliteDb;
use chrono::DateTime;
use chrono::TimeZone;
use chrono::Utc;
#[cfg(feature = "postgres")]
use pgtest_server::PgtestServer;
use uuid::Uuid;

#[derive(Debug, Clone, DbModel, DbMerge, sqlx::FromRow)]
#[db(table = "widget_merge_live")]
struct WidgetLive {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,

    #[db(write_guard)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    tenant_id: Uuid,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    name: String,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    note: Option<String>,

    #[db(pgtype = "text[]")]
    #[db(sqlite_type = "text")]
    tags: Vec<String>,

    #[db(created_at)]
    #[db(pgtype = "timestamptz")]
    #[db(sqlite_type = "text")]
    #[db(pgdefault = "now()")]
    #[db(sqlite_default = appframe::db::SQLITE_NOW_EXPR)]
    created_at: DateTime<Utc>,

    #[db(updated_at)]
    #[db(pgtype = "timestamptz")]
    #[db(sqlite_type = "text")]
    #[db(pgdefault = "now()")]
    #[db(sqlite_default = appframe::db::SQLITE_NOW_EXPR)]
    updated_at: DateTime<Utc>,

    #[db(version)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    #[db(pgdefault = "0")]
    #[db(sqlite_default = "0")]
    version: i64,
}

#[derive(Debug, Clone, DbModel, DbMerge, sqlx::FromRow)]
#[db(table = "translation_merge_live")]
struct TranslationLive {
    #[db(primary_key)]
    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    lang: String,

    #[db(primary_key)]
    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    key: String,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    value: String,
}

#[cfg(feature = "postgres")]
const SCHEMA: &str = r#"
    create table "widget_merge_live" (
        "id" uuid not null,
        "tenant_id" uuid not null,
        "name" text not null,
        "note" text,
        "tags" text[] not null default '{}',
        "created_at" timestamptz not null default now(),
        "updated_at" timestamptz not null default now(),
        "version" bigint not null default 0,
        primary key ("id")
    );
    create unique index "widget_merge_live_name_uq" on "widget_merge_live" ("tenant_id", "name");
    create table "translation_merge_live" (
        "lang" text not null,
        "key" text not null,
        "value" text not null,
        primary key ("lang", "key")
    );
"#;

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn tenant(n: u128) -> Uuid {
    Uuid::from_u128(100 + n)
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
#[tokio::test]
async fn merge_inserts_updates_and_preserves_input_order() {
    let db = database().await;

    let first_insert = WidgetLiveMerge {
        id: id(1),
        tenant_id: tenant(1),
        name: "one".to_owned(),
        note: Some("initial".to_owned()),
        tags: vec!["a".to_owned(), "b,c".to_owned()],
        created_at: Patch::Set(old_time()),
        updated_at: Patch::Set(old_time()),
        version: None,
    };

    let outcomes = WidgetLive::merge([first_insert])
        .execute_returning(&db)
        .await
        .unwrap();
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].action, MergeAction::Inserted);
    assert_eq!(outcomes[0].value.version, 0);
    assert_eq!(outcomes[0].value.created_at, old_time());
    assert_eq!(outcomes[0].value.tags, vec!["a", "b,c"]);

    let mut update_one = outcomes[0].value.to_merge();
    update_one.name = "one updated".to_owned();
    update_one.note = None;
    update_one.tags = vec!["z".to_owned()];
    update_one.created_at = Patch::Set(Utc::now());
    update_one.updated_at = Patch::Absent;

    let second_insert = WidgetLiveMerge {
        id: id(2),
        tenant_id: tenant(1),
        name: "two".to_owned(),
        note: None,
        tags: vec![],
        created_at: Patch::Absent,
        updated_at: Patch::Absent,
        version: None,
    };

    let mixed = WidgetLive::merge([second_insert, update_one])
        .execute_returning(&db)
        .await
        .unwrap();

    assert_eq!(mixed.len(), 2);
    assert_eq!(mixed[0].action, MergeAction::Inserted);
    assert_eq!(mixed[0].value.id, id(2));
    assert_eq!(mixed[0].value.version, 0);

    assert_eq!(mixed[1].action, MergeAction::Updated);
    assert_eq!(mixed[1].value.id, id(1));
    assert_eq!(mixed[1].value.name, "one updated");
    assert_eq!(mixed[1].value.note, None);
    assert_eq!(mixed[1].value.tags, vec!["z"]);
    assert_eq!(mixed[1].value.version, 1);
    assert_eq!(mixed[1].value.created_at, old_time());
    assert!(mixed[1].value.updated_at > old_time());
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn cross_tenant_collision_rolls_back_as_not_found() {
    let db = database().await;

    let seeded = WidgetLiveMerge {
        id: id(1),
        tenant_id: tenant(1),
        name: "tenant1-row".to_owned(),
        note: None,
        tags: vec![],
        created_at: Patch::Absent,
        updated_at: Patch::Absent,
        version: None,
    };
    WidgetLive::merge_one(seeded).execute(&db).await.unwrap();

    let wrong_tenant_update = WidgetLiveMerge {
        id: id(1),
        tenant_id: tenant(2),
        name: "hijack".to_owned(),
        note: None,
        tags: vec![],
        created_at: Patch::Absent,
        updated_at: Patch::Absent,
        version: Some(0),
    };
    let err = WidgetLive::merge_one(wrong_tenant_update)
        .execute(&db)
        .await
        .unwrap_err();
    assert!(matches!(err, MergeError::NotFound { .. }), "{err}");

    let wrong_tenant_insert = WidgetLiveMerge {
        id: id(1),
        tenant_id: tenant(2),
        name: "hijack-insert".to_owned(),
        note: None,
        tags: vec![],
        created_at: Patch::Absent,
        updated_at: Patch::Absent,
        version: None,
    };
    let err = WidgetLive::merge_one(wrong_tenant_insert)
        .execute(&db)
        .await
        .unwrap_err();
    assert!(matches!(err, MergeError::NotFound { .. }), "{err}");
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn version_conflict_and_unique_violation_are_classified() {
    let db = database().await;

    let row1 = WidgetLiveMerge {
        id: id(1),
        tenant_id: tenant(1),
        name: "unique-name".to_owned(),
        note: None,
        tags: vec![],
        created_at: Patch::Absent,
        updated_at: Patch::Absent,
        version: None,
    };
    WidgetLive::merge_one(row1.clone())
        .execute(&db)
        .await
        .unwrap();

    let stale = WidgetLiveMerge {
        version: Some(99),
        ..row1.clone()
    };
    let err = WidgetLive::merge_one(stale).execute(&db).await.unwrap_err();
    assert!(matches!(err, MergeError::VersionConflict { .. }), "{err}");

    let dup_name = WidgetLiveMerge { id: id(2), ..row1 };
    let err = WidgetLive::merge_one(dup_name)
        .execute(&db)
        .await
        .unwrap_err();
    assert!(matches!(err, MergeError::Conflict { .. }), "{err}");
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn unversioned_merge_performs_unconditional_upsert() {
    let db = database().await;

    postgres::record_statements(&db, "translation_merge_live", "insert").await;
    let batch = TranslationLive::merge([
        TranslationLiveMerge {
            lang: "en".to_owned(),
            key: "hello".to_owned(),
            value: "Hello".to_owned(),
        },
        TranslationLiveMerge {
            lang: "sv".to_owned(),
            key: "hello".to_owned(),
            value: "Hej".to_owned(),
        },
    ]);
    let expected = batch.render(&db).unwrap().sql;
    let first = batch.execute(&db).await.unwrap();
    postgres::assert_single_statement(&db, expected).await;
    assert_eq!(first[0].action, MergeAction::Inserted);
    assert_eq!(first[1].action, MergeAction::Inserted);

    let second = TranslationLive::merge([
        TranslationLiveMerge {
            lang: "en".to_owned(),
            key: "hello".to_owned(),
            value: "Hello!".to_owned(),
        },
        TranslationLiveMerge {
            lang: "fi".to_owned(),
            key: "hello".to_owned(),
            value: "Hei".to_owned(),
        },
    ])
    .execute(&db)
    .await
    .unwrap();
    assert_eq!(second[0].action, MergeAction::Updated);
    assert_eq!(second[1].action, MergeAction::Inserted);
}

#[cfg(feature = "sqlite")]
async fn sqlite_database() -> SqliteDb {
    let db = SqliteDb::connect_memory().await.unwrap();
    db.execute_raw(
        r#"
        create table "widget_merge_live" (
            "id" text primary key not null,
            "tenant_id" text not null,
            "name" text not null,
            "note" text,
            "tags" text not null default '[]',
            "created_at" text not null default (strftime('%Y-%m-%dT%H:%M:%f000Z', 'now')),
            "updated_at" text not null default (strftime('%Y-%m-%dT%H:%M:%f000Z', 'now')),
            "version" integer not null default 0
        );
        create unique index "widget_merge_live_name_uq" on "widget_merge_live" ("tenant_id", "name");
        create table "translation_merge_live" (
            "lang" text not null,
            "key" text not null,
            "value" text not null,
            primary key ("lang", "key")
        );
        "#,
    )
    .await
    .unwrap();
    db
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_merge_inserts_updates_conflicts_and_unversioned_upsert() {
    let db = sqlite_database().await;

    let batch = WidgetLive::merge([
        WidgetLiveMerge {
            id: id(1),
            tenant_id: tenant(1),
            name: "one".to_owned(),
            note: Some("initial".to_owned()),
            tags: vec!["a".to_owned()],
            created_at: Patch::Set(old_time()),
            updated_at: Patch::Set(old_time()),
            version: None,
        },
        WidgetLiveMerge {
            id: id(2),
            tenant_id: tenant(1),
            name: "two".to_owned(),
            note: None,
            tags: vec![],
            created_at: Patch::Set(old_time()),
            updated_at: Patch::Set(old_time()),
            version: None,
        },
    ]);
    assert_eq!(batch.render_returning(&db).unwrap().len(), 2);
    let first = batch.execute(&db).await.unwrap();
    assert_eq!(first[0].action, MergeAction::Inserted);
    assert_eq!(first[0].value.version, 0);
    assert_eq!(first[1].action, MergeAction::Inserted);

    let second = WidgetLive::merge([WidgetLiveMerge {
        id: id(1),
        tenant_id: tenant(1),
        name: "one-updated".to_owned(),
        note: None,
        tags: vec!["b".to_owned()],
        created_at: Patch::Set(old_time()),
        updated_at: Patch::Set(old_time()),
        version: Some(0),
    }])
    .execute(&db)
    .await
    .unwrap();
    assert_eq!(second[0].action, MergeAction::Updated);
    assert_eq!(second[0].value.version, 1);

    let conflict = WidgetLive::merge([WidgetLiveMerge {
        id: id(1),
        tenant_id: tenant(1),
        name: "stale".to_owned(),
        note: None,
        tags: vec![],
        created_at: Patch::Set(old_time()),
        updated_at: Patch::Set(old_time()),
        version: Some(99),
    }])
    .execute(&db)
    .await
    .unwrap_err();
    assert!(
        matches!(conflict, MergeError::VersionConflict { .. }),
        "{conflict}"
    );

    let unv1 = TranslationLive::merge([TranslationLiveMerge {
        lang: "en".to_owned(),
        key: "hello".to_owned(),
        value: "Hello".to_owned(),
    }])
    .execute(&db)
    .await
    .unwrap();
    assert_eq!(unv1[0].action, MergeAction::Inserted);

    let unv2 = TranslationLive::merge([
        TranslationLiveMerge {
            lang: "en".to_owned(),
            key: "hello".to_owned(),
            value: "Hello!".to_owned(),
        },
        TranslationLiveMerge {
            lang: "fi".to_owned(),
            key: "hello".to_owned(),
            value: "Hei".to_owned(),
        },
    ])
    .execute(&db)
    .await
    .unwrap();
    assert_eq!(unv2[0].action, MergeAction::Updated);
    assert_eq!(unv2[1].action, MergeAction::Inserted);
}

#[derive(Debug, Clone, DbModel, DbMerge, sqlx::FromRow)]
#[db(table = "device_versioned_live")]
struct DeviceVersionedLive {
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

#[derive(Debug, Clone, DbModel, DbMerge, sqlx::FromRow)]
#[db(table = "device_resource_live")]
struct DeviceResourceLive {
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

    #[db(write_guard)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    building_id: Option<Uuid>,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    name: String,
}

#[cfg(feature = "sqlite")]
#[derive(Debug, Clone, DbModel, DbMerge, sqlx::FromRow)]
#[db(table = "device_trigger_live")]
#[db(sqlite_trigger(
    name = "device_trigger_live_upper",
    timing = after,
    events(insert, update),
    body = r#"UPDATE "device_trigger_live" SET "label" = upper(NEW."name") WHERE "id" = NEW."id";"#
))]
#[db(pg_trigger(
    name = "device_trigger_live_upper",
    timing = before,
    events(insert, update),
    body = "NEW.label := upper(NEW.name); RETURN NEW;"
))]
struct DeviceTriggerLive {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,

    #[db(write_guard)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    space_id: Option<Uuid>,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    name: String,

    #[db(readonly)]
    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    label: String,
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn postgres_nullable_write_guard_merge_versioned_and_unversioned_and_grant_update() {
    let db = PgDb::from(PgtestServer::start().await.database().await);
    db.execute_raw(
        r#"
        create table "device_versioned_live" (
            "id" uuid primary key not null,
            "space_id" uuid,
            "estate_id" uuid,
            "name" text not null,
            "version" bigint not null default 0
        );
        create table "device_resource_live" (
            "id" uuid primary key not null,
            "space_id" uuid,
            "estate_id" uuid,
            "building_id" uuid,
            "name" text not null,
            check (num_nonnulls("space_id", "estate_id", "building_id") <= 1)
        );
        "#,
    )
    .await
    .unwrap();

    let s1 = id(101);
    let e1 = id(102);

    // Versioned batch insert with NULL and non-NULL guard combinations.
    let inserted = DeviceVersionedLive::merge([
        DeviceVersionedLiveMerge {
            id: id(1),
            space_id: Some(s1),
            estate_id: None,
            name: "space-dev".to_owned(),
            version: None,
        },
        DeviceVersionedLiveMerge {
            id: id(2),
            space_id: None,
            estate_id: Some(e1),
            name: "estate-dev".to_owned(),
            version: None,
        },
        DeviceVersionedLiveMerge {
            id: id(3),
            space_id: None,
            estate_id: None,
            name: "unattached-dev".to_owned(),
            version: None,
        },
    ])
    .execute_returning(&db)
    .await
    .unwrap();
    assert_eq!(inserted.len(), 3);
    assert_eq!(inserted[0].action, MergeAction::Inserted);
    assert_eq!(inserted[0].value.space_id, Some(s1));
    assert_eq!(inserted[0].value.estate_id, None);
    assert_eq!(inserted[2].value.space_id, None);
    assert_eq!(inserted[2].value.estate_id, None);

    // Matching NULL guards update cleanly via IS NOT DISTINCT FROM.
    let updated = DeviceVersionedLive::merge([
        DeviceVersionedLiveMerge {
            id: id(1),
            space_id: Some(s1),
            estate_id: None,
            name: "space-dev-v1".to_owned(),
            version: Some(0),
        },
        DeviceVersionedLiveMerge {
            id: id(3),
            space_id: None,
            estate_id: None,
            name: "unattached-dev-v1".to_owned(),
            version: Some(0),
        },
    ])
    .execute_returning(&db)
    .await
    .unwrap();
    assert_eq!(updated[0].action, MergeAction::Updated);
    assert_eq!(updated[0].value.version, 1);
    assert_eq!(updated[1].action, MergeAction::Updated);
    assert_eq!(updated[1].value.version, 1);

    // Guard mismatch returns NotFound (not VersionConflict) for Some->None, None->Some, Some->other.
    for mismatch in [
        DeviceVersionedLiveMerge {
            id: id(1),
            space_id: None,
            estate_id: None,
            name: "wrong".to_owned(),
            version: Some(1),
        },
        DeviceVersionedLiveMerge {
            id: id(1),
            space_id: Some(s1),
            estate_id: Some(e1),
            name: "wrong".to_owned(),
            version: Some(1),
        },
        DeviceVersionedLiveMerge {
            id: id(3),
            space_id: Some(s1),
            estate_id: None,
            name: "wrong".to_owned(),
            version: Some(1),
        },
    ] {
        let err = DeviceVersionedLive::merge([mismatch])
            .execute(&db)
            .await
            .unwrap_err();
        assert!(matches!(err, MergeError::NotFound { .. }), "{err}");
    }

    // Single-row version conflict with NULL guards reports VersionConflict.
    let single_conflict = DeviceVersionedLive::merge([DeviceVersionedLiveMerge {
        id: id(3),
        space_id: None,
        estate_id: None,
        name: "stale".to_owned(),
        version: Some(0),
    }])
    .execute(&db)
    .await
    .unwrap_err();
    assert!(
        matches!(single_conflict, MergeError::VersionConflict { .. }),
        "{single_conflict}"
    );

    // Multi-row version conflict with NULL guards exercises JOIN unnest diagnostic branch.
    let multi_conflict = DeviceVersionedLive::merge([
        DeviceVersionedLiveMerge {
            id: id(1),
            space_id: Some(s1),
            estate_id: None,
            name: "stale-1".to_owned(),
            version: Some(0),
        },
        DeviceVersionedLiveMerge {
            id: id(3),
            space_id: None,
            estate_id: None,
            name: "stale-3".to_owned(),
            version: Some(0),
        },
    ])
    .execute(&db)
    .await
    .unwrap_err();
    assert!(
        matches!(multi_conflict, MergeError::VersionConflict { .. }),
        "{multi_conflict}"
    );

    // Unversioned DeviceResource under column-level GRANT UPDATE (name).
    let role = format!("wg_limited_{}", Uuid::now_v7().simple());
    db.execute_raw(&format!(
        r#"
        do $$
        declare
            s text := current_schema();
        begin
            execute format('create role %I nologin', '{role}');
            execute format('grant usage on schema %I to %I', s, '{role}');
            execute format('grant select, insert, update ("name") on %I.device_resource_live to %I', s, '{role}');
        end
        $$;
        "#
    ))
    .await
    .unwrap();

    let res = db
        .transaction(|tx| {
            let role = role.clone();
            async move {
                tx.execute_raw(&format!(r#"set local role "{role}""#))
                    .await?;

                let first = DeviceResourceLive::merge([
                    DeviceResourceLiveMerge {
                        id: id(10),
                        space_id: Some(s1),
                        estate_id: None,
                        building_id: None,
                        name: "Sensor A".to_owned(),
                    },
                    DeviceResourceLiveMerge {
                        id: id(11),
                        space_id: None,
                        estate_id: None,
                        building_id: None,
                        name: "Sensor B".to_owned(),
                    },
                ])
                .execute_returning(&tx)
                .await
                .unwrap();
                assert_eq!(first[0].action, MergeAction::Inserted);
                assert_eq!(first[1].action, MergeAction::Inserted);

                let second = DeviceResourceLive::merge([
                    DeviceResourceLiveMerge {
                        id: id(10),
                        space_id: Some(s1),
                        estate_id: None,
                        building_id: None,
                        name: "Sensor A Renamed".to_owned(),
                    },
                    DeviceResourceLiveMerge {
                        id: id(11),
                        space_id: None,
                        estate_id: None,
                        building_id: None,
                        name: "Sensor B Renamed".to_owned(),
                    },
                ])
                .execute_returning(&tx)
                .await
                .unwrap();
                assert_eq!(second[0].action, MergeAction::Updated);
                assert_eq!(second[0].value.name, "Sensor A Renamed");
                assert_eq!(second[1].action, MergeAction::Updated);
                assert_eq!(second[1].value.name, "Sensor B Renamed");

                let mismatched = DeviceResourceLive::merge([DeviceResourceLiveMerge {
                    id: id(10),
                    space_id: None,
                    estate_id: Some(e1),
                    building_id: None,
                    name: "Attempted Move".to_owned(),
                }])
                .execute(&tx)
                .await
                .unwrap_err();
                assert!(
                    matches!(mismatched, MergeError::NotFound { .. }),
                    "{mismatched}"
                );

                Ok::<_, sqlx::Error>(())
            }
        })
        .await;
    res.unwrap();
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_nullable_write_guard_merge_versioned_unversioned_and_after_trigger() {
    let db = SqliteDb::connect_memory().await.unwrap();
    db.execute_raw(
        r#"
        create table "device_versioned_live" (
            "id" text primary key not null,
            "space_id" text,
            "estate_id" text,
            "name" text not null,
            "version" integer not null default 0
        );
        create table "device_resource_live" (
            "id" text primary key not null,
            "space_id" text,
            "estate_id" text,
            "building_id" text,
            "name" text not null
        );
        create table "device_trigger_live" (
            "id" text primary key not null,
            "space_id" text,
            "name" text not null,
            "label" text not null default ''
        );
        create trigger "device_trigger_live_upper_ins" after insert on "device_trigger_live"
        begin
            update "device_trigger_live" set "label" = upper(NEW."name") where "id" = NEW."id";
        end;
        create trigger "device_trigger_live_upper_upd" after update on "device_trigger_live"
        begin
            update "device_trigger_live" set "label" = upper(NEW."name") where "id" = NEW."id";
        end;
        "#,
    )
    .await
    .unwrap();

    let s1 = id(101);
    let e1 = id(102);

    let inserted = DeviceVersionedLive::merge([
        DeviceVersionedLiveMerge {
            id: id(1),
            space_id: Some(s1),
            estate_id: None,
            name: "space-dev".to_owned(),
            version: None,
        },
        DeviceVersionedLiveMerge {
            id: id(2),
            space_id: None,
            estate_id: None,
            name: "unattached-dev".to_owned(),
            version: None,
        },
    ])
    .execute_returning(&db)
    .await
    .unwrap();
    assert_eq!(inserted[0].action, MergeAction::Inserted);
    assert_eq!(inserted[1].action, MergeAction::Inserted);

    let updated = DeviceVersionedLive::merge([
        DeviceVersionedLiveMerge {
            id: id(1),
            space_id: Some(s1),
            estate_id: None,
            name: "space-dev-v1".to_owned(),
            version: Some(0),
        },
        DeviceVersionedLiveMerge {
            id: id(2),
            space_id: None,
            estate_id: None,
            name: "unattached-dev-v1".to_owned(),
            version: Some(0),
        },
    ])
    .execute_returning(&db)
    .await
    .unwrap();
    assert_eq!(updated[0].action, MergeAction::Updated);
    assert_eq!(updated[0].value.version, 1);
    assert_eq!(updated[1].action, MergeAction::Updated);
    assert_eq!(updated[1].value.version, 1);

    // Guard mismatch returns NotFound, not VersionConflict.
    let mismatch = DeviceVersionedLive::merge([DeviceVersionedLiveMerge {
        id: id(1),
        space_id: None,
        estate_id: Some(e1),
        name: "wrong".to_owned(),
        version: Some(1),
    }])
    .execute(&db)
    .await
    .unwrap_err();
    assert!(
        matches!(mismatch, MergeError::NotFound { .. }),
        "{mismatch}"
    );

    // Stale version with matching NULL guards returns VersionConflict.
    let conflict = DeviceVersionedLive::merge([DeviceVersionedLiveMerge {
        id: id(2),
        space_id: None,
        estate_id: None,
        name: "stale".to_owned(),
        version: Some(0),
    }])
    .execute(&db)
    .await
    .unwrap_err();
    assert!(
        matches!(conflict, MergeError::VersionConflict { .. }),
        "{conflict}"
    );

    // Unversioned upsert inserts, updates on matching NULL guards, and rejects guard mismatch.
    let res = DeviceResourceLive::merge([DeviceResourceLiveMerge {
        id: id(10),
        space_id: Some(s1),
        estate_id: None,
        building_id: None,
        name: "Sensor".to_owned(),
    }])
    .execute_one(&db)
    .await
    .unwrap();
    assert_eq!(res.action, MergeAction::Inserted);

    let res = DeviceResourceLive::merge([DeviceResourceLiveMerge {
        id: id(10),
        space_id: Some(s1),
        estate_id: None,
        building_id: None,
        name: "Sensor v2".to_owned(),
    }])
    .execute_one_returning(&db)
    .await
    .unwrap();
    assert_eq!(res.action, MergeAction::Updated);
    assert_eq!(res.value.name, "Sensor v2");

    let err = DeviceResourceLive::merge([DeviceResourceLiveMerge {
        id: id(10),
        space_id: None,
        estate_id: Some(e1),
        building_id: None,
        name: "Move".to_owned(),
    }])
    .execute(&db)
    .await
    .unwrap_err();
    assert!(matches!(err, MergeError::NotFound { .. }), "{err}");

    // AFTER trigger refetch succeeds when nullable write guard is NULL.
    let trig = DeviceTriggerLive::merge([DeviceTriggerLiveMerge {
        id: id(20),
        space_id: None,
        name: "hello".to_owned(),
    }])
    .execute_one_returning(&db)
    .await
    .unwrap();
    assert_eq!(trig.action, MergeAction::Inserted);
    assert_eq!(trig.value.label, "HELLO");
}
