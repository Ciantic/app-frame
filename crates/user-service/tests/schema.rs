use appframe::db::Db;
use appframe::db::DbArguments;
use appframe::db::DbCodec;
use appframe::db::DbRow;
use appframe::db::FromDbRow;
use appframe::db::Model;
#[cfg(feature = "postgres")]
use appframe::db::PgDb;
use appframe::db::SqlDialect;
#[cfg(feature = "sqlite")]
use appframe::db::SqliteDb;
use appframe::schema::Schema;
use appframe::schema::SchemaExpr;
use chrono::Utc;
#[cfg(feature = "postgres")]
use pgtest_server::PgtestServer;
use user_service::db::models::MODELS;
use user_service::db::models::tenant::Tenant;
use user_service::db::models::tenant::TenantId;
use user_service::db::models::user::User;
use user_service::db::models::user::UserId;
use user_service::db::models::user_session::UserSession;
use user_service::db::models::user_session::UserSessionId;
use user_service::db::primitives::email::Email;
use user_service::db::primitives::session_token::SessionToken;
use user_service::db::schema::SCHEMA;
use uuid::Uuid;

// Fixed ids, so the session can reference the user without a round trip.
const USER_ID: Uuid = Uuid::from_u128(1);

type Decode = fn(&DbRow) -> Result<(), String>;
type Insert = fn(DbArguments) -> (String, DbArguments);

struct Fixture {
    meta: fn() -> appframe::db::Meta,
    insert: Insert,
    decode: Decode,
}

const FIXTURES: &[Fixture] = &[
    Fixture {
        meta: Tenant::meta,
        insert: |mut args| {
            let tenant = Tenant {
                id: TenantId(Uuid::from_u128(3)),
                name: "sample".to_owned(),
            };
            tenant.id.bind_db(&mut args).unwrap();
            tenant.name.bind_db(&mut args).unwrap();
            let sql = args.dialect().sql(appframe::db::DialectSql {
                postgres: r#"INSERT INTO "tenant" (id, name) VALUES ($1, $2) RETURNING *"#,
                sqlite: r#"INSERT INTO "tenant" (id, name) VALUES (?, ?) RETURNING *"#,
            });
            (sql.to_owned(), args)
        },
        decode: |row| {
            Tenant::from_db_row(row)
                .map(drop)
                .map_err(|error| error.to_string())
        },
    },
    Fixture {
        meta: User::meta,
        insert: |mut args| {
            let user = User {
                id: UserId(USER_ID),
                email: Email("sample@example.com".to_owned()),
                email_verified_at: None,
                created_at: Utc::now(),
                updated_at: Utc::now(),
                deleted_at: None,
                version: 0,
            };
            user.id.bind_db(&mut args).unwrap();
            user.email.bind_db(&mut args).unwrap();
            user.email_verified_at.bind_db(&mut args).unwrap();
            user.created_at.bind_db(&mut args).unwrap();
            user.updated_at.bind_db(&mut args).unwrap();
            user.deleted_at.bind_db(&mut args).unwrap();
            user.version.bind_db(&mut args).unwrap();
            let sql = args.dialect().sql(appframe::db::DialectSql {
                postgres: r#"INSERT INTO "user"
                   (id, email, email_verified_at, created_at, updated_at, deleted_at, version)
                   VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING *"#,
                sqlite: r#"INSERT INTO "user"
                   (id, email, email_verified_at, created_at, updated_at, deleted_at, version)
                   VALUES (?, ?, ?, ?, ?, ?, ?) RETURNING *"#,
            });
            (sql.to_owned(), args)
        },
        decode: |row| {
            User::from_db_row(row)
                .map(drop)
                .map_err(|error| error.to_string())
        },
    },
    Fixture {
        meta: UserSession::meta,
        insert: |mut args| {
            let session = UserSession {
                id: UserSessionId(Uuid::from_u128(2)),
                user_id: UserId(USER_ID),
                token_hash: SessionToken("sample".to_owned()),
                expires_at: Utc::now(),
                revoked_at: None,
                created_at: Utc::now(),
                updated_at: Utc::now(),
                version: 0,
            };
            session.id.bind_db(&mut args).unwrap();
            session.user_id.bind_db(&mut args).unwrap();
            session.token_hash.bind_db(&mut args).unwrap();
            session.expires_at.bind_db(&mut args).unwrap();
            session.revoked_at.bind_db(&mut args).unwrap();
            session.created_at.bind_db(&mut args).unwrap();
            session.updated_at.bind_db(&mut args).unwrap();
            session.version.bind_db(&mut args).unwrap();
            let sql = args.dialect().sql(appframe::db::DialectSql {
                postgres: r#"INSERT INTO "user_session"
                   (id, user_id, token_hash, expires_at, revoked_at, created_at, updated_at, version)
                   VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING *"#,
                sqlite: r#"INSERT INTO "user_session"
                   (id, user_id, token_hash, expires_at, revoked_at, created_at, updated_at, version)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?) RETURNING *"#,
            });
            (sql.to_owned(), args)
        },
        decode: |row| {
            UserSession::from_db_row(row)
                .map(drop)
                .map_err(|error| error.to_string())
        },
    },
];

#[test]
fn user_payload_round_trips_without_absent_timestamps() {
    let now = Utc::now();
    let value = serde_json::json!({
        "id": USER_ID,
        "email": "sample@example.com",
        "created_at": now,
        "updated_at": now,
        "version": 0,
    });
    let user: User = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(user).unwrap(), value);
    assert_eq!(Email::schema(), SchemaExpr::Email);
    let schema = User::schema();
    let SchemaExpr::Object { fields, .. } = schema.unwrap_nominal() else {
        panic!("expected a user object");
    };
    for name in ["email_verified_at", "deleted_at"] {
        let field = fields.iter().find(|field| field.name == name).unwrap();
        assert!(matches!(field.schema, SchemaExpr::ExactOptional(_)));
    }
}

#[test]
fn every_model_has_an_insert_fixture() {
    for meta in MODELS.iter() {
        assert!(
            FIXTURES
                .iter()
                .any(|fixture| (fixture.meta)().into_table().table == meta.table),
            "no insert fixture for table \"{}\"",
            meta.table
        );
    }
}

async fn check_models_and_schema(db: impl Db) {
    SCHEMA.apply(&db).await.unwrap();
    let problems = SCHEMA.check(&db).await.unwrap();
    assert!(
        problems.is_empty(),
        "model/schema mismatch:\n{}",
        problems.join("\n")
    );
}

async fn check_models_insert(db: impl Db) {
    SCHEMA.apply(&db).await.unwrap();
    for fixture in FIXTURES {
        let meta = (fixture.meta)().into_table();
        let (sql, args) = (fixture.insert)(db.dialect().arguments());
        let row = db
            .fetch_one_raw(sql, args)
            .await
            .unwrap_or_else(|error| panic!("{}: insert failed: {error}", meta.table));
        (fixture.decode)(&row).unwrap_or_else(|error| {
            panic!("{}: inserted row does not decode: {error}", meta.table)
        });
    }
}

async fn check_models_select(db: impl Db) {
    SCHEMA.apply(&db).await.unwrap();
    for fixture in FIXTURES {
        let meta = (fixture.meta)().into_table();
        let (sql, args) = (fixture.insert)(db.dialect().arguments());
        db.execute_with(sql, args)
            .await
            .unwrap_or_else(|error| panic!("{}: insert failed: {error}", meta.table));
        let sql = format!("SELECT * FROM \"{}\"", meta.table);
        let row = db
            .fetch_one_raw(sql, db.dialect().arguments())
            .await
            .unwrap_or_else(|error| panic!("{}: select failed: {error}", meta.table));
        (fixture.decode)(&row).unwrap_or_else(|error| {
            panic!("{}: selected row does not decode: {error}", meta.table)
        });
    }
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn models_and_schema_share_columns() {
    let db = PgDb::from(PgtestServer::start().await.database().await);
    check_models_and_schema(db).await;
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn models_insert() {
    let db = PgDb::from(PgtestServer::start().await.database().await);
    check_models_insert(db).await;
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn models_select() {
    let db = PgDb::from(PgtestServer::start().await.database().await);
    check_models_select(db).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_models_and_schema_share_columns() {
    let db = SqliteDb::connect_memory().await.unwrap();
    check_models_and_schema(db).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_models_insert() {
    let db = SqliteDb::connect_memory().await.unwrap();
    check_models_insert(db).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_models_select() {
    let db = SqliteDb::connect_memory().await.unwrap();
    check_models_select(db).await;
}
