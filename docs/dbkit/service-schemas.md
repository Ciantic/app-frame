# Service databases

A service operation takes a handle for its own schema. The application decides which services share a pool.
Both database specifications below satisfy the same operation.

```rust
use appframe::db::{Database, DbFor, DbModel, Sqlite, database, service_schema};

#[derive(DbModel)]
#[db_backend(Sqlite)]
#[db(table = "event")]
struct Event {
    #[db(primary_key)]
    #[db(sqlite_type = "integer")]
    id: i64,
}

service_schema! { Events<Sqlite> { tables: [Event] } }
service_schema! { Users<B> { tables: [] } }
database! { Small: Sqlite { Events } }
database! { Business: Sqlite { Users, Events } }

fn record(db: DbFor<Events, Sqlite>) {
    let connection = db.db();
}

fn use_both(small: &Database<Small>, business: &Database<Business>) {
    record(small.for_schema());
    record(business.for_schema());
}
```

The service name is its identity. Two services with identical tables still have distinct bindings.
Rust rejects a projection when the database omits the requested service.

```compile_fail,E0277
use appframe::db::{Database, DbFor, Sqlite, database, service_schema};
service_schema! { Events<B> { tables: [] } }
service_schema! { Users<B> { tables: [] } }
database! { Small: Sqlite { Users } }
fn wrong(db: &Database<Small>) {
    let _: DbFor<Events, Sqlite> = db.for_schema();
}
```

A generic service requires its models to support the selected backend. A fixed service only implements
`ServiceSchema` for its declared backend.

```compile_fail,E0277
use appframe::db::{Postgres, Sqlite, database, service_schema};
service_schema! { Reports<Postgres> { tables: [] } }
database! { Local: Sqlite { Reports } }
```

The backend also constrains individual model implementations.

```compile_fail,E0277
use appframe::db::{DbModel, Sqlite, database, service_schema};
#[derive(DbModel)]
#[db_backend(Postgres)]
#[db(table = "event")]
struct Event {
    #[db(primary_key)]
    #[db(pgtype = "bigint")]
    id: i64,
}
service_schema! { Events<B> { tables: [Event] } }
database! { Local: Sqlite { Events } }
```

A handler that requires PostgreSQL cannot be mounted on a SQLite binding, even for a portable service.

```compile_fail,E0277
use appframe::api::{Router, StatusCode, http_route};
use appframe::db::{Database, DbFor, Postgres, Sqlite, database, service_schema};
use appframe::state::Stateful;
service_schema! { Users<B> { tables: [] } }
database! { Local: Sqlite { Users } }
#[derive(Clone, Stateful)]
struct State {
    #[state(services(Users))]
    db: Database<Local>,
}
#[http_route(get, "/users")]
fn users(#[database] _db: DbFor<Users, Postgres>) -> StatusCode {
    StatusCode::OK
}
fn main() {
    let _ = Router::<State>::new().add_route(users::route());
}
```

## State and routing

Wrap the pool with `Database::<Business>::new(db)`. This checks duplicate tables, foreign key targets and declared
subquery dependencies. Use `Business::schema()` or `Business::ddl(&Sqlite)` through `DatabaseSpec` for offline checks.
A declaration such as `subqueries: [EventTotals => [Event]]` lists the tables read by a subquery.
Only tables contribute DDL. SQL text is not parsed for dependencies.

- Place `#[state(services(Users, Events))]` on a `business: Database<Business>` field of a `Stateful` struct.
  List each exposed service once. Duplicate bindings conflict at compile time.
- Use `#[database] db: DbFor<Events, Sqlite>` in an HTTP operation. A type alias works too.
  Registration requires the state to provide that service and backend.
- Select a service on CRUD routes with `.service::<Events>()`. Registration checks models and reachable
  includes against the complete database. Invalid route configuration panics during router construction.
- Use `CompiledRouter::call_transaction` for an in-process group of HTTP requests. It checks all slots before
  dispatch. Handler errors and unsuccessful response statuses roll back the group. Database-backed authenticators
  declare `DATABASE_SLOT`. Other middleware can record dependencies in `RouteMeta::database_slots`.
- Keep reusable service handlers generic over `B: Backend` (e.g. `DbFor<Events, B>`)
  so PostgreSQL-only, SQLite-only, and runtime-selected apps can all mount the same route.
- Use `AnyDialect` and `AnyDb` at the application boundary for a runtime-selected pool
  with portable models or in dual-backend tests. A fixed-backend operation needs a typed pool.

The handle selects the current session. Database permissions and live schema checks still apply.
