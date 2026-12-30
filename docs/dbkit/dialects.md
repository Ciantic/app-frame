# PostgreSQL and SQLite

Appframe enables `postgres` and `sqlite` by default. For a single backend, disable
default features and enable the desired feature. Prefer typed backend handles
(`PgDb`, `SqliteDb`) implementing the sealed `Db` trait — and generic `B: Backend`
in reusable service crates. Use `AnyDb::connect` and `AnyDialect` when the binary
chooses the driver at runtime from `postgres://`, `postgresql://` or `sqlite:`, or
in dual-backend test harnesses. Tests can use `SqliteDb::connect_memory()` for an
isolated database.

The service and example crates forward the same features. Disable defaults on
each direct dependency to keep Cargo from enabling both drivers. For example,
`cargo run -p example-backend --bin example-queries --no-default-features --features sqlite`
uses an in-memory SQLite database unless a database URL is supplied.

## Models

[Service databases](service-schemas.md) bind operations to a backend and a named service schema.
A derived table or subquery with `#[db_backend(Postgres)]` or `#[db_backend(Sqlite)]` can declare
only that engine’s storage, defaults, triggers and SQL. Implement `ColumnStorage<B>` for a backend-specific
newtype. Portable `DbType` implementations supply both storage variants automatically.

Use both storage declarations in `db_model!` when specifying a column or
newtype's SQL type. Put a default inside each declaration or omit both defaults.

```rust
use appframe::db::{db_model, SQLITE_NOW_EXPR, SQLITE_UUIDV7_EXPR};
use chrono::{DateTime, Utc};
use uuid::Uuid;

db_model! {
    pub type EntryId(Uuid) as postgres("uuid" = "uuidv7()") and sqlite("text" = SQLITE_UUIDV7_EXPR);

    pub table Entry("entry") {
        columns: {
            id: EntryId = inherit,
            created_at: DateTime<Utc> as postgres("timestamptz" = "now()") and sqlite("text" = SQLITE_NOW_EXPR),
            version: i64 as postgres("bigint" = "0") and sqlite("integer" = "0"),
        }

        primary_key: id,
    }
}
```

- A field with no `as` uses its Rust type's `DbType`. Use `= inherit` to take
  its defaults too.
- Derives pair `#[db(pgtype = "timestamptz")]` with `#[db(sqlite_type = "text")]`.
  Pair `#[db(pgdefault = "now()")]` with `#[db(sqlite_default = SQLITE_NOW_EXPR)]`.
  Both types are required on a `DbType`. Fields can inherit both types by
  omitting them and both defaults with `#[db(pgdefault = inherit)]`.
- Use [`checks`](annotations.md#check) for named table constraints with a predicate per dialect.
- SQLite schema checks compare triggers, checks and generated expressions
  token by token. Equivalent rewrites can still report drift.
- Use `virtual(postgres: "...", sqlite: "...")` for generated expressions and
  `sql: { postgres: "...", sqlite: "..." }` for a subquery's row source.
- Define triggers in separate `postgres_triggers` and `sqlite_triggers`
  sections. Each entry has its own `timing`, `events` and `body`. Each target
  table needs definitions for both engines. Trigger names and counts can differ.
  See [invoice rows](../../examples/invoice-service/src/db/models/invoice_row.rs).
- Handwritten schemas use `SchemaSource::Handwritten(DialectSql { postgres:
  include_str!("postgres.sql"), sqlite: include_str!("sqlite.sql") })`.
  Use `SCHEMA.apply(&db)` and `SCHEMA.check(&db)` for the connected backend.

## Execution

- Rendering and planning accept a database handle or a standalone dialect
  through `HasDialect`, for example `query.render(&db)` or `query.render(&Sqlite)`.
  `default_dialect()` selects PostgreSQL when enabled and SQLite otherwise.
- For handwritten SQL, `db.dialect()` provides the backend's `SqlDialect`.
  Use `arguments()` for a matching argument buffer, `placeholder(1)` for the
  first parameter and `sql(DialectSql { ... })` for backend-specific statements.
- For patch, delete and merge, `plan_for` and `plan_returning_for` expose the
  write statements. PostgreSQL batches use one statement. SQLite runs one step
  per entry inside a transaction. An unversioned merge tries its update before
  its conditional insert. A single-statement render rejects multi-step plans.
- SQLite transactions start with `BEGIN IMMEDIATE`. Both engines use savepoints
  for nested transactions. SQLite can reread a row inside the transaction
  because `RETURNING` precedes changes made by `AFTER` triggers.
- PostgreSQL uses native arrays and decimals. SQLite uses JSON text for arrays,
  UTC timestamp text, and `decimal_text` for decimals. This SQLite type has text
  affinity and selects the `appframe_decimal` collation. The invoice example
  computes and sums integer cents, then formats the totals as decimal strings.
  Nullable ordering follows PostgreSQL defaults on both engines.
- `SqliteDb::connect` installs the decimal collation. When supplying a pool,
  pass its options through `appframe::db::sqlite::configure` before connecting.
  Other SQL clients also need the collation to use generated decimal schemas.

The PostgreSQL tests use Podman and PostgreSQL 18. SQLite tests use the SQLx
SQLite driver, with JSON functions, `RETURNING` and subsecond date functions.
