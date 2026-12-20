use appframe::db::Db;
use appframe::db::DbArguments;
use appframe::db::DbCodec;
use appframe::db::DbRow;
use appframe::db::Dialect;
use appframe::db::FromDbRow;
use appframe::db::Model;
#[cfg(feature = "postgres")]
use appframe::db::PgDb;
#[cfg(feature = "sqlite")]
use appframe::db::SqliteDb;
use email_service::db::models::MODELS;
use email_service::db::models::email::Email;
use email_service::db::models::email::EmailId;
use email_service::db::schema::SCHEMA;
#[cfg(feature = "postgres")]
use pgtest_server::PgtestServer;
use uuid::Uuid;

type Decode = fn(&DbRow) -> Result<(), String>;
type Insert = fn(Dialect) -> (String, DbArguments);

struct Fixture {
    meta: fn() -> appframe::db::Meta,
    insert: Insert,
    decode: Decode,
}

const FIXTURES: &[Fixture] = &[Fixture {
    meta: Email::meta,
    insert: |dialect| {
        let email = Email {
            id: EmailId(Uuid::from_u128(1)),
            from: "sender@example.com".to_owned(),
            to: "recipient@example.com".to_owned(),
            subject: "Sample".to_owned(),
            body: "Hello".to_owned(),
            sent_at: None,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            version: 0,
        };

        let mut args = DbArguments::for_dialect(dialect);
        email.id.bind_db(&mut args).unwrap();
        email.from.bind_db(&mut args).unwrap();
        email.to.bind_db(&mut args).unwrap();
        email.subject.bind_db(&mut args).unwrap();
        email.body.bind_db(&mut args).unwrap();
        email.sent_at.bind_db(&mut args).unwrap();
        email.created_at.bind_db(&mut args).unwrap();
        email.updated_at.bind_db(&mut args).unwrap();
        email.version.bind_db(&mut args).unwrap();

        let sql = if dialect.is_sqlite() {
            r#"INSERT INTO "email"
               (id, "from", "to", subject, body, sent_at, created_at, updated_at, version)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING *"#
        } else {
            r#"INSERT INTO "email"
               (id, "from", "to", subject, body, sent_at, created_at, updated_at, version)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING *"#
        };
        (sql.to_owned(), args)
    },
    decode: |row| {
        Email::from_db_row(row)
            .map(drop)
            .map_err(|error| error.to_string())
    },
}];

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
    let problems = SCHEMA.check_db(&db).await.unwrap();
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
        let (sql, args) = (fixture.insert)(db.dialect());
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
        let (sql, args) = (fixture.insert)(db.dialect());
        db.execute_with(sql, args)
            .await
            .unwrap_or_else(|error| panic!("{}: insert failed: {error}", meta.table));
        let sql = format!("SELECT * FROM \"{}\"", meta.table);
        let row = db
            .fetch_one_raw(sql, DbArguments::for_dialect(db.dialect()))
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
