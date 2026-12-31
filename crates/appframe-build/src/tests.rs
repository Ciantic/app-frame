use super::*;

fn compile(pg: &str, sq: &str) -> Result<String> {
    let mut schemas = [None, None];
    if !pg.is_empty() {
        schemas[0] = Some(parse::parse("test.pg.sql", pg, true, None)?);
    }
    if !sq.is_empty() {
        schemas[1] = Some(parse::parse(
            "test.sqlite.sql",
            sq,
            false,
            schemas[0].as_ref(),
        )?);
    }
    Schema {
        primary: usize::from(pg.is_empty()),
        ..Default::default()
    }
    .render(schemas)
}

#[cfg(feature = "postgres")]
#[test]
fn operations_and_types() {
    let sql = r#"-- @model(insert)
CREATE TABLE invoice (
    -- @newtype(InvoiceId)
    "id" UUID NOT NULL DEFAULT uuidv7(),
    "customer_id" UUID,
    amount NUMERIC(14, 2) NOT NULL DEFAULT 0,
    total NUMERIC(14, 2) GENERATED ALWAYS AS (amount + amount) VIRTUAL NOT NULL,
    PRIMARY KEY (id),
    FOREIGN KEY (customer_id) REFERENCES customer (id)
);
-- @model
CREATE TABLE customer (
    -- @newtype(CustomerId)
    id UUID PRIMARY KEY
);
CREATE TABLE internal(id bigint);
"#;
    let code = compile(sql, "").unwrap();
    assert!(code.contains("pub customer_id: Option<CustomerId>"));
    assert!(code.contains("pub struct InvoiceInsert"));
    assert!(!code.contains("#[db(") && !code.contains("DbModel") && !code.contains("DbInsert"));
    assert!(
        !code.contains("struct InvoicePatch")
            && !code.contains("enum InvoiceColumn")
            && !code.contains("struct InvoiceMerge")
    );
    assert!(!code.contains("Internal"));
    assert!(code.contains("postgres: \"uuidv7()\""));
    assert!(code.contains("postgres: \"amount + amount\""));
}

#[cfg(feature = "postgres")]
#[test]
fn postgres_view_projections_and_materialized_views() {
    let pg = r#"-- @model(query)
-- @tiebreaker(id)
CREATE MATERIALIZED VIEW report AS
SELECT
    -- @type(i64)
    -- @not_null
    count(*) AS id FROM items;"#;
    let code = compile(pg, "").unwrap();
    assert!(code.contains("pub id: i64"));
    assert!(code.contains("postgres: \"SELECT"));
}

#[cfg(feature = "sqlite")]
#[test]
fn sqlite_view_with_explicit_columns() {
    let sq = r#"-- @model(query)
-- @tiebreaker(id)
CREATE VIEW report (
    -- @type(i64)
    -- @not_null
    id
) AS SELECT count(*) FROM items;"#;
    assert!(compile("", sq).unwrap().contains("sqlite: \"SELECT"));
}

#[cfg(feature = "postgres")]
#[test]
fn postgres_actual_comments_only() {
    let pg = r#"CREATE FUNCTION example() RETURNS text LANGUAGE sql AS $$
-- @ignore_me
SELECT 'ok';
$$;
-- @model
CREATE TABLE item(id bigint PRIMARY KEY, label text DEFAULT '-- @invalid');"#;
    assert!(compile(pg, "").unwrap().contains("pub struct Item"));
}

#[cfg(feature = "sqlite")]
#[test]
fn sqlite_actual_comments_only() {
    let sq = r#"CREATE TABLE log(id INTEGER);
CREATE TRIGGER log_it AFTER INSERT ON log BEGIN
    SELECT '-- @ignore_me';
END;
-- @model
CREATE TABLE item(id INTEGER PRIMARY KEY, label TEXT DEFAULT '-- @invalid');"#;
    assert!(compile("", sq).unwrap().contains("pub struct Item"));
}

#[test]
fn rejects_bad_annotations() {
    for sql in [
        "-- @model(query)\nCREATE TABLE t(\n-- @query_ops(unknown)\nid INTEGER PRIMARY KEY);",
        "-- @model(query)\n-- @tiebreaker(missing)\nCREATE TABLE t(id INTEGER PRIMARY KEY);",
        "-- @model(query, query)\nCREATE TABLE t(id INTEGER PRIMARY KEY);",
        "-- @model(patch)\nCREATE VIEW t AS SELECT 1 AS id;",
        "-- @model\nCREATE TABLE t(\n-- @orderable\nid INTEGER PRIMARY KEY);",
        "-- @model\nCREATE TABLE t(\n-- @write_gaurd\nid INTEGER PRIMARY KEY);",
        "-- @model\n\nCREATE TABLE t(id INTEGER PRIMARY KEY);",
        "CREATE TABLE t(id INTEGER PRIMARY KEY); -- @model",
        "-- @model\nCREATE TABLE t(id INTEGER PRIMARY KEY);\n-- @model",
    ] {
        #[cfg(feature = "postgres")]
        assert!(compile(sql, "").is_err(), "{sql}");
        #[cfg(feature = "sqlite")]
        assert!(compile("", sql).is_err(), "{sql}");
    }
}

#[cfg(all(feature = "postgres", feature = "sqlite"))]
#[test]
fn paired_schema_contract() {
    let pg = "-- @model(query)\nCREATE TABLE t(id BIGINT PRIMARY KEY, label TEXT NOT NULL);";
    let sq = "CREATE TABLE t(label TEXT NOT NULL, id INTEGER PRIMARY KEY);";
    let code = compile(pg, sq).unwrap();
    assert!(code.contains("sqlite: \"integer\""));
    for mismatch in [
        "label TEXT",
        "label INTEGER NOT NULL",
        "other TEXT NOT NULL",
        "label TEXT NOT NULL DEFAULT 'a'",
    ] {
        assert!(compile(pg, &sq.replace("label TEXT NOT NULL", mismatch)).is_err());
    }
    assert!(compile(pg, &format!("-- @model(insert)\n{sq}")).is_err());
}

#[cfg(all(feature = "postgres", feature = "sqlite"))]
#[test]
fn view_star_resolves_forward_references() {
    let sql = "-- @model(query)\n-- @tiebreaker(id)\nCREATE VIEW items AS SELECT * FROM \
               item;\nCREATE TABLE item(id INTEGER PRIMARY KEY, label TEXT);";
    let code = compile(sql, sql).unwrap();
    assert!(code.contains("pub id: i32"));
    assert!(code.contains("pub label: Option<String>"));
}

#[cfg(feature = "postgres")]
#[test]
fn scoped_foreign_key_and_shared_types() {
    let pg = r#"-- @model(query)
CREATE TABLE invoice(
    id UUID PRIMARY KEY,
    -- @write_guard
    tenant_id UUID NOT NULL REFERENCES tenant(id),
    customer_id UUID,
    -- @relation(customer)
    FOREIGN KEY(tenant_id,customer_id) REFERENCES customer(tenant_id,id)
);
-- @model(query)
CREATE TABLE customer(
    -- @newtype(CustomerId)
    id UUID PRIMARY KEY,
    tenant_id UUID NOT NULL REFERENCES tenant(id),
    UNIQUE(tenant_id,id)
);"#;
    let schema = Schema::postgres("example.sql").external_key("tenant.id", "crate::TenantId");
    let objects = parse::parse("example.sql", pg, true, None).unwrap();
    let code = schema.render([Some(objects), None]).unwrap();
    assert!(code.contains("pub tenant_id: crate::TenantId"));
    assert!(code.contains("pub customer_id: Option<CustomerId>"));
    assert!(code.contains("Cardinality::OptionalOne"));
    assert!(
        code.split_whitespace()
            .collect::<String>()
            .contains("&[\"tenant_id\",\"customer_id\"]"),
        "{code}"
    );
}

#[cfg(all(feature = "postgres", feature = "sqlite"))]
#[test]
fn sqlite_annotations_can_drive_portable_generation() {
    let pg = "CREATE TABLE item(id BIGINT PRIMARY KEY);";
    let sq = "-- @model(query)\nCREATE TABLE item(\n-- @newtype(ItemId)\nid INTEGER PRIMARY KEY);";
    assert!(compile(pg, sq).is_err());
    let code = Schema::portable("pg", "sq")
        .annotations_in_sqlite()
        .render([
            Some(parse::parse("pg", pg, true, None).unwrap()),
            Some(parse::parse("sq", sq, false, None).unwrap()),
        ])
        .unwrap();
    assert!(code.contains("pub struct ItemId"));
    assert!(code.contains("pub id: ItemId"));
}

#[cfg(all(feature = "postgres", feature = "sqlite"))]
#[test]
fn reject_mismatched_actions() {
    let sql = "CREATE TABLE t(id INTEGER PRIMARY KEY, owner INTEGER REFERENCES account(id) ON \
               DELETE CASCADE);";
    let pg = format!("-- @model\n{sql}");
    assert!(
        compile(&pg, sql)
            .unwrap()
            .contains("ForeignKeyAction::Cascade")
    );
    assert!(compile(&pg, &sql.replace("CASCADE", "RESTRICT")).is_err());
}

#[cfg(all(feature = "postgres", feature = "sqlite"))]
#[test]
fn mixed_tables_and_views_use_their_own_dialect() {
    let pg = r#"-- @model(query)
CREATE TABLE item(
    -- @newtype(ItemId)
    id BIGINT PRIMARY KEY
);
-- @model(query)
-- @backend(postgres)
-- @tiebreaker(id)
CREATE MATERIALIZED VIEW report AS SELECT id FROM item;"#;
    let sq = r#"CREATE TABLE item(id INTEGER PRIMARY KEY);
-- @model(query, insert)
-- @backend(sqlite)
CREATE TABLE queue(item_id INTEGER PRIMARY KEY REFERENCES item(id));
-- @model(query)
-- @backend(sqlite)
-- @tiebreaker(item_id)
CREATE VIEW pending AS SELECT item_id FROM queue;"#;
    let code = compile(pg, sq).unwrap();
    assert_eq!(
        code.matches("SupportsBackend<::appframe::db::Sqlite>")
            .count(),
        2
    );
    assert_eq!(
        code.matches("SupportsBackend<::appframe::db::Postgres>")
            .count(),
        1
    );
    let report = code
        .split_once("pub mod report")
        .unwrap()
        .1
        .split_once("pub use report")
        .unwrap()
        .0;
    let pending = code
        .split_once("pub mod pending")
        .unwrap()
        .1
        .split_once("pub use pending")
        .unwrap()
        .0;
    assert!(report.contains("postgres: \"SELECT") && report.contains("postgres: \"bigint\""));
    assert!(pending.contains("sqlite: \"SELECT") && pending.contains("sqlite: \"integer\""));
    assert!(pending.contains("pub item_id: ItemId"));
    assert!(!report.contains("sqlite: \"integer\"") && !pending.contains("postgres: \"bigint\""));
}

#[cfg(all(feature = "postgres", feature = "sqlite"))]
#[test]
fn backend_specific_models_require_explicit_ownership() {
    let pg = "-- @model\n-- @backend(postgres)\nCREATE TABLE log(id BIGINT PRIMARY KEY);";
    let sq = "-- @model\n-- @backend(sqlite)\nCREATE TABLE cache(id INTEGER PRIMARY KEY);";
    assert!(compile(pg, sq).is_ok());
    assert!(compile(pg, &sq.replace("sqlite", "postgres")).is_err());
    assert!(compile(&pg.replace("postgres", "both"), sq).is_err());
    assert!(compile(pg, &sq.replace("-- @backend(sqlite)\n", "")).is_err());
    assert!(compile(&pg.replace("-- @backend(postgres)\n", ""), sq).is_err());
    assert!(compile(pg, "CREATE TABLE log(id INTEGER PRIMARY KEY);").is_err());
    assert!(
        compile(
            pg,
            &sq.replace("id INTEGER", "id INTEGER REFERENCES log(id), k INTEGER")
        )
        .is_err()
    );
}

#[cfg(all(feature = "postgres", feature = "sqlite"))]
#[test]
fn portable_models_cannot_expose_backend_specific_relations() {
    let pg = "-- @model(query)\nCREATE TABLE item(id BIGINT PRIMARY KEY);";
    let sq = "CREATE TABLE item(id INTEGER PRIMARY KEY);
-- @model(query)
-- @backend(sqlite)
CREATE TABLE queue(id INTEGER PRIMARY KEY, item_id INTEGER NOT NULL,
-- @inverse(entries, many)
FOREIGN KEY(item_id) REFERENCES item(id));";
    let error = compile(pg, sq).unwrap_err();
    assert!(error.to_string().contains("unavailable backend"), "{error}");
    assert!(
        compile(
            pg,
            &sq.replace("@inverse(entries, many)", "@relation(item)")
        )
        .is_ok()
    );
}

#[test]
fn outputs_are_confined_to_cargo_out_dir() {
    for name in ["", "..", "../models.rs", "/models.rs", "nested/models.rs"] {
        assert!(
            Schema::default()
                .generate_to(name)
                .unwrap_err()
                .to_string()
                .contains("filename")
        );
    }
}

#[cfg(all(feature = "postgres", feature = "sqlite"))]
#[test]
fn sqlite_led_shared_types_are_available_in_postgres_only_tables() {
    let sq = "-- @model(query)\nCREATE TABLE item(\n-- @newtype(ItemId)\nid INTEGER PRIMARY KEY);";
    let pg = "CREATE TABLE item(id BIGINT PRIMARY KEY);
-- @backend(postgres)
-- @model(insert)
CREATE TABLE log(item_id BIGINT PRIMARY KEY REFERENCES item(id));";
    let sqlite = parse::parse("sq", sq, false, None).unwrap();
    let postgres = parse::parse("pg", pg, true, Some(&sqlite)).unwrap();
    let code = Schema::portable("pg", "sq")
        .annotations_in_sqlite()
        .render([Some(postgres), Some(sqlite)])
        .unwrap();
    assert!(code.contains("pub item_id: ItemId"));
    assert_eq!(
        code.matches("SupportsBackend<::appframe::db::Postgres>")
            .count(),
        1
    );
}

#[test]
fn single_backend_newtypes_have_branded_schemas() {
    let sql = "-- @model(query)\nCREATE TABLE task(\n-- @newtype(TaskId)\nid INTEGER PRIMARY KEY);";
    let check = |code: String| {
        let (wrapper, _) = code.split_once("pub struct TaskId").unwrap();
        assert!(wrapper.contains("appframe::payload"));
        assert!(wrapper.contains("schema(brand)"));
        assert!(wrapper.contains("appframe::db::DbCodec"));
    };
    #[cfg(feature = "postgres")]
    check(compile(sql, "").unwrap());
    #[cfg(feature = "sqlite")]
    check(compile("", sql).unwrap());
}

#[cfg(all(feature = "postgres", feature = "sqlite"))]
#[test]
fn preserves_named_and_backend_specific_checks() {
    let pg = r#"-- @model
CREATE TABLE item (
    id BIGINT PRIMARY KEY,
    CONSTRAINT "chk-item" CHECK (greatest(id, 0) > 0)
);"#;
    let sq = r#"CREATE TABLE item (
    id INTEGER PRIMARY KEY CHECK (id != 42) CONSTRAINT Positive CHECK (id > 0),
    CONSTRAINT "chk-item" CHECK (max(id, 0) > 0)
);"#;
    let code = compile(pg, sq).unwrap();
    assert_eq!(code.matches("::CheckConstraint {").count(), 3);
    assert!(code.contains("\"Positive\""));
    for text in [
        "chk-item",
        "id != 42",
        "greatest(id, 0) > 0",
        "max(id, 0) > 0",
    ] {
        assert!(code.contains(text), "{code}");
    }
}

#[cfg(all(feature = "postgres", feature = "sqlite"))]
#[test]
fn nullable_write_guard_generates_for_all_mutations() {
    let pg = r#"-- @model(query, insert, patch, merge, delete)
CREATE TABLE device (
    id UUID PRIMARY KEY,
    -- @write_guard
    space_id UUID,
    -- @write_guard
    estate_id UUID,
    name TEXT NOT NULL
);"#;
    let sq = r#"CREATE TABLE device (
    id TEXT PRIMARY KEY,
    space_id TEXT,
    estate_id TEXT,
    name TEXT NOT NULL
);"#;
    let code = compile(pg, sq).unwrap();
    assert!(code.contains("pub space_id: Option<uuid::Uuid>"), "{code}");
    assert!(
        code.contains("pub struct DeviceInsert")
            && code.contains("pub struct DevicePatch")
            && code.contains("pub struct DeviceMerge")
            && code.contains("pub struct DeviceDelete"),
        "{code}"
    );
}
