#![cfg(feature = "sqlite")]

use appframe::api::ApiError;
use appframe::api::ApiResult;
use appframe::api::Authenticator;
use appframe::api::BoxFuture;
use appframe::api::Request;
use appframe::api::Router;
use appframe::api::StatusCode;
use appframe::api::authenticate;
use appframe::api::http_route;
use appframe::db::AnyDb;
use appframe::db::AnyDialect;
use appframe::db::Backend;
use appframe::db::ColumnStorage;
use appframe::db::Database;
use appframe::db::DatabaseSpec;
use appframe::db::Db;
use appframe::db::DbCodec;
use appframe::db::DbFor;
use appframe::db::DbModel;
use appframe::db::DbQuery;
use appframe::db::SqlDialect;
use appframe::db::Sqlite;
use appframe::db::SqliteDb;
use appframe::db::database;
use appframe::db::service_schema;
use appframe::http::CompiledRouter;
use appframe::state::Stateful;

#[derive(DbModel)]
#[db(table = "event")]
#[db_backend(Sqlite)]
struct Event {
    #[db(primary_key)]
    #[db(sqlite_type = "integer")]
    id: i64,
}

#[derive(DbModel, DbQuery)]
#[db_backend(Sqlite)]
#[db(subquery(sqlite = "SELECT COUNT(*) AS total FROM event"))]
struct EventCount {
    #[db(sqlite_type = "integer")]
    total: i64,
}

#[derive(DbCodec)]
struct Label(String);

impl ColumnStorage<Sqlite> for Label {
    const DEFAULT_SQL: Option<&'static str> = Some("'default'");
    const SQL_TYPE: &'static str = "text";
}

#[derive(DbModel)]
#[db_backend(Sqlite)]
#[db(table = "event_label")]
#[expect(dead_code, reason = "only the storage metadata is used")]
struct EventLabel {
    #[db(primary_key)]
    #[db(sqlite_type = "integer")]
    id: i64,

    #[db(sqlite_type = "integer")]
    #[db(foreign_key(table = "event", column = "id"))]
    event_id: i64,

    #[db(pgdefault = inherit)]
    label: Label,
}

service_schema! { Labels<Sqlite> { tables: [EventLabel] } }
service_schema! { Events<Sqlite> { tables: [Event] } }
service_schema! { Reports<B> { tables: [], subqueries: [EventCount => [Event]] } }
service_schema! { Cache<Sqlite> { tables: [] } }
database! { Business: Sqlite { Events, Reports } }
database! { Small: Sqlite { Events } }
database! { Other: Sqlite { Cache } }

#[derive(Clone, Stateful)]
struct State {
    #[state(services(Events, Reports))]
    business: Database<Business>,

    #[state(services(Cache))]
    cache: Database<Other>,
}

type EventDb = DbFor<Events, Sqlite>;

#[http_route(post, "/add")]
async fn add(#[database] db: EventDb) -> ApiResult<StatusCode> {
    assert!(db.db().in_transaction());
    db.db()
        .execute_raw("INSERT INTO event DEFAULT VALUES")
        .await?;
    Ok(StatusCode::CREATED)
}

#[http_route(get, "/report")]
async fn report(#[database] db: DbFor<Reports, Sqlite>) -> ApiResult<StatusCode> {
    assert!(db.db().in_transaction());
    assert_eq!(EventCount::query().fetch_one(db.db()).await?.total, 1);
    Ok(StatusCode::OK)
}

#[http_route(post, "/fail")]
async fn fail(#[database] _db: EventDb) -> ApiResult<StatusCode> {
    Err(ApiError::Forbidden)
}

#[http_route(post, "/cache")]
async fn cache(#[database] _db: DbFor<Cache, Sqlite>) -> ApiResult<StatusCode> {
    panic!("cross-slot transaction should fail before dispatch")
}

async fn count(db: &SqliteDb) -> usize {
    db.fetch_all_raw("SELECT id FROM event".into(), Sqlite.arguments())
        .await
        .unwrap()
        .len()
}

#[derive(Clone)]
struct CacheAuth;

impl Authenticator<State> for CacheAuth {
    type Session = ();

    const DATABASE_SLOT: Option<&'static str> =
        Some(<State as appframe::state::HasDb<Cache>>::SLOT);

    fn authenticate<'a>(
        &'a self,
        _: &'a State,
        _: &'a Request,
    ) -> BoxFuture<'a, Result<(), ApiError>> {
        panic!("authentication must not run before slot validation")
    }
}

#[tokio::test]
async fn service_projection_survives_composition_and_batching() {
    let db = SqliteDb::connect_memory().await.unwrap();
    db.execute_raw(&Business::ddl(&Sqlite).unwrap())
        .await
        .unwrap();
    let small = Database::<Small>::new(db.clone()).unwrap();
    let state = State {
        business: Database::new(db.clone()).unwrap(),
        cache: Database::new(SqliteDb::connect_memory().await.unwrap()).unwrap(),
    };
    let _: EventDb = small.for_schema();
    let _: EventDb = state.business.for_schema();
    let protected = Router::new()
        .add_route(add::route())
        .with_middleware(authenticate(CacheAuth));
    let protected = CompiledRouter::from_router(&protected);
    let result = protected
        .call_transaction(&state, vec![Request::post("/add")])
        .await;
    assert!(matches!(result, Err(ApiError::BadRequest { .. })));

    let router = Router::<State>::new()
        .add_route(add::route())
        .add_route(report::route())
        .add_route(fail::route())
        .add_route(cache::route());
    let router = CompiledRouter::from_router(&router);
    let result = router
        .call_transaction(&state, vec![Request::post("/add"), Request::post("/cache")])
        .await;
    assert!(matches!(result, Err(ApiError::BadRequest { .. })));
    let result = router
        .call_transaction(
            &state,
            vec![
                Request::post("/add"),
                Request::get("/report"),
                Request::post("/fail"),
            ],
        )
        .await;
    assert!(matches!(result, Err(ApiError::Forbidden)));
    assert_eq!(count(&db).await, 0);
    let responses = router
        .call_transaction(&state, vec![Request::post("/add"), Request::get("/report")])
        .await
        .unwrap();
    assert_eq!(responses.len(), 2);
    assert_eq!(count(&db).await, 1);
    assert!(!state.business.db().in_transaction());
}

service_schema! { Portable<B> { tables: [] } }
database! { PortableSqlite: Sqlite { Portable } }
database! { PortableAny: AnyDialect { Portable } }

#[http_route(get, "/portable")]
async fn portable<B: Backend>(#[database] db: DbFor<Portable, B>) -> ApiResult<StatusCode> {
    let _ = db.db().in_transaction();
    Ok(StatusCode::OK)
}

#[tokio::test]
async fn generic_backend_route_mounts_on_typed_and_any_databases() {
    #[derive(Clone, Stateful)]
    struct SqliteState {
        #[state(services(Portable))]
        db: Database<PortableSqlite>,
    }

    #[derive(Clone, Stateful)]
    struct AnyState {
        #[state(services(Portable))]
        db: Database<PortableAny>,
    }

    let sqlite_state = SqliteState {
        db: Database::new(SqliteDb::connect_memory().await.unwrap()).unwrap(),
    };
    let any_state = AnyState {
        db: Database::new(AnyDb::from(SqliteDb::connect_memory().await.unwrap())).unwrap(),
    };
    let sqlite_router =
        CompiledRouter::from_router(&Router::<SqliteState>::new().add_route(portable::route()));
    let any_router =
        CompiledRouter::from_router(&Router::<AnyState>::new().add_route(portable::route()));
    assert_eq!(
        sqlite_router
            .call(&sqlite_state, Request::get("/portable"))
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        any_router
            .call(&any_state, Request::get("/portable"))
            .await
            .status,
        StatusCode::OK
    );
}

#[test]
fn rejects_duplicate_tables() {
    service_schema! { Duplicate<Sqlite> { tables: [Event] } }
    database! { Invalid: Sqlite { Events, Duplicate } }
    assert!(matches!(Invalid::schema(), Err(error) if error.contains("duplicate table event")));
}

#[test]
fn dependencies_are_checked_after_composition() {
    database! { MissingTable: Sqlite { Labels } }
    database! { MissingRead: Sqlite { Reports } }
    database! { Complete: Sqlite { Events, Labels, Reports } }
    assert!(
        matches!(MissingTable::schema(), Err(error) if error.contains("references missing table event"))
    );
    assert!(
        matches!(MissingRead::schema(), Err(error) if error.contains("reads missing table event"))
    );
    let definition = Complete::schema().unwrap();
    assert!(definition.contains::<EventCount>());
    assert_eq!(definition.tables.len(), 2);
    assert_eq!(definition.subqueries[0].reads, ["event"]);
    assert!(Complete::ddl(&Sqlite).unwrap().contains("'default'"));
}
