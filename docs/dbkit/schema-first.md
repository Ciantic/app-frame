# SQL-first model annotations

`appframe-build` generates Rust models at build time using `pg_query` and `sqlite3-parser`.
It writes the models and their database implementations to Cargo’s `OUT_DIR` using the same generator as `db_model!` and the individual database derives.
No running database is needed. The PostgreSQL parser builds native code and requires a C toolchain and libclang.

## Single database

Enable the same engine on both crates. For a SQLite application in this workspace, use these
dependency settings alongside the model dependencies in the [example](../../examples/todos-schema-first/Cargo.toml).

```toml
[dependencies]
appframe = { path = "../../crates/appframe", default-features = false, features = ["sqlite"] }

[build-dependencies]
appframe-build = { path = "../../crates/appframe-build", default-features = false, features = ["sqlite"] }
```

Generate from one annotated SQL file in `build.rs`.

```rust
fn main() {
    appframe_build::Schema::sqlite("schema.sql").generate().unwrap();
}
```

Include the result with `include!(concat!(env!("OUT_DIR"), "/models.rs"));`.
For PostgreSQL, change both feature lists to `["postgres"]` and call `Schema::postgres("schema.sql")`.
Neither setup requires `@backend` annotations. The SQLite build skips `pg_query` and its libclang requirement.

## Portable applications

Both crates enable PostgreSQL and SQLite by default. Keep both features for `Schema::portable`.

Run `cargo run -p todos-schema-first` for the [SQLite demo](../../examples/todos-schema-first/src/main.rs).
The [PostgreSQL schema](../../examples/todos-schema-first/todos.postgres.sql) defines the shared API.
The [SQLite schema](../../examples/todos-schema-first/todos.sqlite.sql) defines the corresponding local storage.
Run `cargo nextest run -p todos-schema-first` to exercise both engines with the project's PostgreSQL test server.

Add `appframe-build` as a build dependency and use this in `build.rs`.

```rust
fn main() {
    appframe_build::Schema::portable("todos.postgres.sql", "todos.sqlite.sql")
        .generate_to("todos.rs")
        .unwrap();
}
```

For one engine use `Schema::postgres(path)` or `Schema::sqlite(path)`. For SQLite-led portable generation,
chain `.annotations_in_sqlite()`. Register existing types with `.rust_type("Money", "crate::Money")`
and external keys with `.external_key("tenant.id", "user_service::db::models::TenantId")`.

Include the generated file once in the service's model module.

```rust
include!(concat!(env!("OUT_DIR"), "/todos.rs"));
```

The build script watches the SQL files. Each model lives in a module named after its SQL object,
with model and operation types re-exported alongside the generated newtypes. Use the same dependencies as
the [example](../../examples/todos-schema-first/Cargo.toml) and add the crates used by scalar types
such as `uuid`, `chrono` or `rust_decimal`. Register the models with `service_schema!`. For mixed schemas, apply the selected SQL script
and check the tables registered for that database as in the todos example.

## Shared and backend-specific models

In a portable build, `@model` alone requires matching SQL objects in both files.
For a table or view that belongs to just one database, place `@model` and `@backend` in that database's file.
This works even when the other file supplies the shared annotations.

In `todos.sqlite.sql` the local database tracks tasks waiting for synchronization.

```sql
-- @model(query, insert, delete)
-- @backend(sqlite)
CREATE TABLE sync_queue (
    todo_id INTEGER PRIMARY KEY REFERENCES todo (id),
    -- @newtype(SyncAttempts)
    attempts INTEGER NOT NULL DEFAULT 0
) STRICT;
```

In `todos.postgres.sql` the server records completed tasks.

```sql
-- @model(query, insert)
-- @backend(postgres)
CREATE TABLE completion_log (
    todo_id BIGINT PRIMARY KEY REFERENCES todo (id),
    completed_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
```

Both tables inherit `TodoId` from the shared table. Each receives its own `#[db_backend(...)]`.
Use a typed database handle for backend-specific operations. The example matches on `AnyDb`
to obtain the appropriate handle.

- Declare an exclusive object in only one SQL file. A missing shared object or a mismatched backend fails generation.
- A backend-specific model may reference a shared model. An inverse relation on the shared model would expose an unavailable target on the other backend, so generation rejects it.
- In a single-engine build, all generated models already belong to that engine.

## Independent outputs

Use separate calls when the databases have independent APIs. Each call writes one file under Cargo's
`OUT_DIR`. Choose distinct filenames and include the files in separate Rust modules.
`generate()` defaults to `models.rs`.

```rust
fn main() {
    appframe_build::Schema::postgres("server.sql").generate_to("server.rs").unwrap();
    appframe_build::Schema::sqlite("local.sql").generate_to("local.rs").unwrap();
}
```

```rust
pub mod server {
    include!(concat!(env!("OUT_DIR"), "/server.rs"));
}

pub mod local {
    include!(concat!(env!("OUT_DIR"), "/local.rs"));
}
```

## Choosing the generated API

Put `@model` immediately before a database object. Its arguments are the complete list of operations to generate.

```sql
-- @model(query, insert, patch, delete)
CREATE TABLE invoice (
    -- @newtype(InvoiceId)
    -- @query_ops(eq, any)
    id UUID NOT NULL DEFAULT uuidv7(),

    -- @write_guard
    -- @query_ops(eq, any)
    tenant_id UUID NOT NULL,

    -- @query_ops(eq, any)
    customer_id UUID,

    -- @type(Money)
    -- @readonly
    net_amount NUMERIC(14, 2) NOT NULL DEFAULT 0,

    -- @type(Money)
    -- @readonly
    tax_amount NUMERIC(14, 2) NOT NULL DEFAULT 0,

    -- @type(Money)
    total_amount NUMERIC(14, 2) GENERATED ALWAYS AS (net_amount + tax_amount) VIRTUAL NOT NULL,

    -- @created_at
    -- @orderable
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),

    -- @updated_at
    -- @orderable
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),

    -- @query_ops(is_null, is_not_null)
    deleted_at TIMESTAMPTZ,

    -- @version
    version BIGINT NOT NULL DEFAULT 0,

    PRIMARY KEY (id),
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id) REFERENCES tenant (id),

    -- @relation(customer)
    FOREIGN KEY (tenant_id, customer_id) REFERENCES customer (tenant_id, id)
);
```

This example assumes triggers maintain the two amounts. The invoice API has no merge input.

- No `@model` keeps the object in the SQL schema and available for reference resolution. It generates no Rust API.
- Bare `@model` generates a row with JSON serialization and deserialization, SQLx row decoding and app-frame model metadata.
- `@model(query)` adds query, selection, filter and ordering support.
- `@model(query, insert)` suits an append-only event log.
- `@model(insert)` suits a write-only ingestion API.
- `@model(query, merge)` supports reads and full-record upserts by primary key.
- `@model(query, insert, patch, merge, delete)` enables every current operation.

Each operation independently enables the same API as its Rust derive. Patch updates selected fields. Merge can both insert and replace writable values on conflict, even when the separate insert and patch APIs are absent. Delete generates the key-based delete API. A column named `deleted_at` does not change delete semantics.

There is no `all` shorthand. Adding an operation to app-frame must never expand an existing service's API implicitly. Omitting an operation controls generated Rust APIs only. Database privileges and service authorization remain separate.

Tables use SQL primary keys as required by the current table model. Views and PostgreSQL materialized views accept only bare `@model` or `@model(query)`, including when the database permits writes.

## Names and types

- `@rust_name(SalesInvoice)` overrides the model name. On a column, `@rust_name(invoice_number)` overrides the Rust field name. SQL references in annotations always use database names. Renaming a Rust field preserves the SQL and JSON names.
- `@newtype(InvoiceId)` declares a transparent wrapper around the resolved scalar type. Declare it once per service. Nullability wraps the newtype in `Option`.
- `@type(Money)` refers to a registered Rust type or a generated newtype. `@type(crate::db::primitives::Money)` names an existing type directly. Supply the value type without `Option`.
- `@type` and `@newtype` are mutually exclusive. A foreign key inherits the referenced Rust identity by matching column positions, including within composite keys. Explicit conflicting identities are errors. Defaults, roles and nullability stay local.
- Bind external keys such as `tenant.id` to Rust paths in the build configuration. A service can use `TenantId` without generating another tenant model.

SQL determines storage, constraints, defaults, identity and generated expressions. No annotation repeats these. For example, an ID default on a primary key never makes a referencing column optional on insert.

## Column behavior

- `@write_guard` marks a non-defaulted guard column (nullable or non-nullable). Multiple guards are allowed. It retains app-frame's existing guard semantics and does not guarantee tenant isolation by itself.
- `@version` selects the optimistic locking token.
- `@created_at` and `@updated_at` select the audit timestamps.
- `@readonly` omits a database-maintained value from insert, patch and merge inputs. Use it for trigger outputs. SQL generated columns are already read-only. The database must supply any required value.
- `@query_ops(eq, any)` allows exactly the listed filters. The default is no filters.
- `@orderable` allows user-selected sorting. The default is unsortable.

Roles follow the existing derive checks. Each audit role and version may occur once per table. A guard may also be part of the primary key. Reject `@readonly` on keys and role columns. Views permit guards as query metadata, but no audit, version or write annotations.

Insert and patch retain the existing [insert](insert-builder.md) and [patch](patch-builder.md) contracts. SQL defaults allow omission on insert. For nullable patch fields, omission preserves the value and JSON null clears it.

### Filter operators

Use the same names and type checks as the Rust derives. Reject operators unsupported by a selected backend.

- Equality and membership — `eq`, `neq`, `any`, `not_any`
- Comparisons — `gt`, `gte`, `lt`, `lte`, `between`, `not_between`
- Patterns — `like`, `not_like`, `ilike`, `not_ilike`
- Prefix and suffix — `starts_with`, `not_starts_with`, `ends_with`, `not_ends_with`
- Containment — `contains`, `not_contains`, `overlaps`, `not_overlaps`, `contains_all`, `not_contains_all`
- Nullable values — `is_null`, `is_not_null`

## Views and query policy

```sql
-- @model(query)
-- @tiebreaker(tenant_id, customer_id)
-- @query_permission("invoice:read", "customer:read")
-- @relation(customer, one, customer, local(tenant_id, customer_id), remote(tenant_id, id))
CREATE VIEW customer_invoice_summary AS
SELECT
    -- @write_guard
    -- @query_ops(eq, any)
    i.tenant_id,

    -- @not_null
    -- @query_ops(eq, any)
    i.customer_id,

    -- @type(i64)
    -- @not_null
    -- @query_ops(eq, gt, gte, lt, lte)
    -- @orderable
    COUNT(*) AS invoice_count,

    -- @type(Money)
    -- @not_null
    -- @query_ops(gte, lte, between)
    -- @storage("numeric(14,2)")
    COALESCE(SUM(i.total_amount), 0)::numeric(14, 2) AS total_amount
FROM invoice AS i
WHERE i.deleted_at IS NULL AND i.customer_id IS NOT NULL
GROUP BY i.tenant_id, i.customer_id;
```

Query the named view, preserving its database identity and behavior. Generated read-only models select named columns from the view.

- `@tiebreaker(...)` supplies a stable final ordering for pagination. Tables default to their primary key. Require an explicit unique ordering tuple for queryable views. It is an author assertion, not a database constraint or a writable key.
- `@query_permission(...)` uses app-frame's existing query permission override. Its arguments are quoted permission strings.
- On a view result, `@type(...)` selects the Rust decoder. Infer simple column references when possible. Require explicit types for unresolved expressions.
- `@nullable` and `@not_null` describe view results only. Conservatively allow null when uncertain, including on the nullable side of an outer join. Treat `@not_null` as an assertion that can fail during row decoding.
- `@storage("numeric(14,2)")` supplies backend-local SQL storage metadata for a view expression when the parser and type mapping cannot establish it. It does not cast the SQL expression.

Annotate the outer result list, or the explicit column list in `CREATE VIEW v (...)`. Match explicit names by ordinal. Require named results and expand stars only when their output is unambiguous. For compound queries use an explicit view column list for annotations.

## Relations

Expose relations explicitly. A foreign key alone supplies type information without adding a query edge.

- `@relation(customer)` on a foreign key exposes the forward relation. Infer the target and ordered column pairs from the constraint. Any nullable referencing column makes the relation optional.
- `@inverse(rows, many)` on the same foreign key exposes a reverse edge on the referenced model. For example, put it on the foreign key from invoice rows to invoices. Allow `optional_one` for a unique referencing tuple.
- `@relation(customer, one, customer, local(tenant_id, customer_id), remote(tenant_id, id))` on a model declares an explicit edge for a view or a join without a foreign key. Arguments give the exposed name, cardinality, target SQL object and ordered key lists. Cardinalities are `one`, `optional_one` and `many`.

Declare foreign key annotations on table-level constraints. The model metadata supports single-column references and two-column references with a shared first scope column.

## Separate PostgreSQL and SQLite files

Configure the dialect for each file in the build script. Neither file needs dialect directives. A syntax tree alone cannot establish every view expression's result type or nullability.

For a service targeting both engines, designate one file as the source of shared annotations. Either file can serve this role. For example, with PostgreSQL as the source, this SQLite declaration needs no repeated API annotations.

```sql
CREATE TABLE event (
    id TEXT NOT NULL PRIMARY KEY,
    payload TEXT NOT NULL
);
```

Its PostgreSQL counterpart declares the API once.

```sql
-- @model(query, insert)
CREATE TABLE event (
    -- @newtype(EventId)
    -- @query_ops(eq, any)
    id UUID NOT NULL PRIMARY KEY,
    payload TEXT NOT NULL
);
```

Resolve the logical ID as a UUID wrapper and verify that it has a SQLite text codec. Match models and columns by SQL name, view outputs by exposed name and foreign keys by ordered endpoints. Constraint names and physical column order may differ.

- Read shared annotations from the designated file even in a single-backend build of a portable service. Identical repetitions in the companion file are allowed. Reject conflicting or companion-only shared annotations.
- Column and table `CHECK` constraints in `CREATE TABLE` need no annotation.
  Matching names share one metadata entry with a predicate per dialect.
  Checks may also be unnamed or exist in only one file. The live checker
  matches unnamed checks by expression.
- Read `@storage` independently in each file. Defaults, trigger bodies and generated expressions also belong to their own dialect.
- Reject missing modeled objects, incompatible Rust representations, mismatched key semantics or different required input fields. Allow extra unmodeled backend objects.
- For a service supporting only one database, its sole SQL file carries all annotations.

## Syntax and diagnostics

- One directive per standalone `-- @...` line. Lowercase directive names, comma-separated arguments, no empty parentheses. Use SQL double quotes for unusual SQL identifiers and quoted strings for permission and storage arguments.
- A contiguous leading comment block attaches to the next declaration in the same SQL list or statement scope. Ordinary documentation lines may appear in that block. A blank line ends it. Trailing and orphaned directives are errors.
- Reject unknown directives, invalid placement, duplicate arguments and repeated directives on the same target. Explicit model relations may repeat with distinct names.
- Require `query` on the model exposing filters, ordering, permissions, tiebreakers or relations. Reject directives on objects without `@model`. Both ends of a relation must have generated models.
- Annotation errors include SQL source locations. The shared generator validates field roles and query operators during the build.


## Scope

- Use declarative `CREATE TABLE` and `CREATE VIEW` definitions with unqualified object names. PostgreSQL also supports `CREATE MATERIALIZED VIEW`. Migration history and later `ALTER TABLE` changes are not evaluated.
- Simple projections from one table inherit column types. A sole `*` can expand from a known source. For joins and computed expressions, supply aliases, Rust types and storage where needed.
- The generator preserves the original SQL for deployment through the service. Separate indexes, triggers and database functions run from that SQL. Their bodies are not reconstructed from model metadata.
