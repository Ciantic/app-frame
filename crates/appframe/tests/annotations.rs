use appframe::db::DbModel;
use appframe::db::DbType;
use appframe::db::Model;
use appframe::db::TableMeta;
use appframe::schema::FilterOperator;
use chrono::DateTime;
use chrono::Utc;
use std::sync::LazyLock;
use uuid::Uuid;

#[derive(DbModel)]
#[db(table = "widget")]
struct Widget {
    #[db(primary_key, pgtype = "uuid", pgdefault = "uuidv7()")]
    #[db(sqlite_type = "text")]
    #[db(sqlite_default = appframe::db::SQLITE_UUIDV7_EXPR)]
    id: Uuid,
    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    #[db(query_ops(eq, neq, like, any))]
    name: String,
    #[db(created_at, pgtype = "timestamptz", pgdefault = "now()")]
    #[db(sqlite_type = "text")]
    #[db(sqlite_default = appframe::db::SQLITE_NOW_EXPR)]
    created_at: DateTime<Utc>,
    #[db(updated_at, pgtype = "timestamptz", pgdefault = "now()")]
    #[db(sqlite_type = "text")]
    #[db(sqlite_default = appframe::db::SQLITE_NOW_EXPR)]
    updated_at: DateTime<Utc>,
    #[db(version, pgtype = "int8", pgdefault = "0")]
    #[db(sqlite_type = "integer")]
    #[db(sqlite_default = "0")]
    version: i64,
}

#[derive(DbModel)]
#[db(table = "membership")]
struct Membership {
    #[db(primary_key, pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    user_id: Uuid,
    #[db(primary_key, pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    team_id: Uuid,
}

/// Proves a model without a version column derives and stays usable.
#[derive(DbModel)]
#[db(table = "widget_log")]
struct WidgetLog {
    #[db(primary_key, pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,
    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    message: String,
    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    note: Option<String>,
}

/// A read-only row source that is a query rather than a table.
#[derive(DbModel)]
#[db(subquery(
    postgres = "SELECT tenant_id, status, total FROM orders WHERE vip",
    sqlite = "SELECT tenant_id, status, total FROM orders WHERE vip"
))]
#[expect(dead_code, reason = "the fields exist only to derive the row metadata")]
struct VipOrders {
    #[db(write_guard)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    #[db(query_ops(eq, any))]
    tenant_id: Uuid,
    #[db(pgtype = "varchar(20)")]
    #[db(sqlite_type = "text")]
    #[db(query_ops(eq))]
    status: String,
    #[db(pgtype = "int8")]
    #[db(sqlite_type = "integer")]
    total: i64,
}

/// A column group embedded in another model rather than a table of its own.
#[derive(DbModel)]
#[db(fragment)]
struct Size {
    #[db(pgtype = "int4")]
    #[db(sqlite_type = "integer")]
    width: i32,
    #[db(pgtype = "int4")]
    #[db(sqlite_type = "integer")]
    height: i32,
}

/// A subquery splices a fragment's columns the same way a table does.
#[derive(DbModel)]
#[db(subquery(
    postgres = "SELECT width, height FROM sizes",
    sqlite = "SELECT width, height FROM sizes"
))]
#[expect(dead_code, reason = "the field exists only to derive the row metadata")]
struct SizeRow {
    #[db(flatten)]
    size: Size,
}

/// A value type that carries its column type and default.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, sqlx::Type, DbType)]
#[db(pgtype = "uuid")]
#[db(sqlite_type = "text")]
#[db(pgdefault = "uuidv7()")]
#[db(sqlite_default = appframe::db::SQLITE_UUIDV7_EXPR)]
#[sqlx(transparent)]
struct GadgetId(Uuid);

#[derive(DbModel)]
#[db(table = "gadget")]
#[expect(
    dead_code,
    reason = "the fields exist only to derive the table metadata"
)]
struct Gadget {
    #[db(primary_key)]
    #[db(pgdefault = inherit)]
    id: GadgetId,
    /// The type's default is not this column's default.
    parent_id: GadgetId,
    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    label: String,
    #[db(pgdefault = inherit)]
    deleted_id: Option<GadgetId>,
}

#[derive(DbModel)]
#[db(table = "frame")]
struct Frame {
    #[db(primary_key, pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,
    #[db(flatten)]
    size: Size,
    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    label: String,
}

#[derive(DbModel, appframe::db::DbInsert, appframe::db::DbPatch)]
#[db(table = "annotated")]
#[db(pg_trigger = "annotated_trigger")]
#[db(unique(columns = [tenant_id, id]))]
#[db(index(columns = [name]))]
#[expect(
    dead_code,
    reason = "the fields exist only to derive the table metadata"
)]
struct Annotated {
    #[db(primary_key, pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,

    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    tenant_id: Uuid,

    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    #[db(foreign_key(
        table = "widget",
        column = "id",
        scope = "tenant_id",
        on_delete = cascade
    ))]
    widget_id: Option<Uuid>,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    #[db(unique)]
    name: String,

    #[db(pgtype = "int8")]
    #[db(sqlite_type = "integer")]
    #[db(generated(postgres = "1", sqlite = "1"))]
    generated: i64,
}

#[derive(DbModel, appframe::db::DbInsert, appframe::db::DbPatch)]
#[db(table = "triggered")]
#[db(sqlite_trigger(name = "triggered_struct", timing = after, events(insert, delete), body = "select 1;"))]
#[db(sqlite_trigger(name = "triggered_total", on = "other", timing = after, events(insert, update, delete), body = "select 1;"))]
#[db(pg_trigger(
    name = "triggered_struct",
    timing = after,
    events(insert, delete),
    level = statement,
    body = "begin return null; end;"
))]
#[expect(
    dead_code,
    reason = "the fields exist only to derive the table metadata"
)]
struct Triggered {
    #[db(primary_key, pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    label: String,

    #[db(pgtype = "int8")]
    #[db(sqlite_type = "integer")]
    #[db(pg_trigger(
        name = "triggered_total",
        on = "other",
        timing = after,
        events(insert, update, delete),
        condition = "old.\"id\" is distinct from new.\"id\"",
        function = "triggered_function",
        language = "plpgsql",
        body = "begin return null; end;"
    ))]
    total: i64,

    #[db(pgtype = "int8")]
    #[db(sqlite_type = "integer")]
    #[db(pg_trigger = "triggered_struct")]
    refilled: i64,
}

/// Flattening a table is a mistake the derive cannot see; `meta()` rejects it.
#[derive(DbModel)]
#[db(table = "wrong_flatten")]
#[expect(
    dead_code,
    reason = "the fields exist only to derive the table metadata"
)]
struct WrongFlatten {
    #[db(primary_key, pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,
    #[db(flatten)]
    widget: Widget,
}

static MODELS: LazyLock<Vec<TableMeta>> = LazyLock::new(|| {
    vec![
        Widget::meta().into_table(),
        WidgetLog::meta().into_table(),
        Frame::meta().into_table(),
    ]
});

#[test]
fn derive_generates_table_metadata() {
    let meta = Widget::meta().into_table();

    assert_eq!(meta.table, "widget");
    assert_eq!(meta.primary_key, ["id"]);
    assert_eq!(meta.version, Some("version"));
    assert_eq!(meta.created_at, Some("created_at"));
    assert_eq!(meta.updated_at, Some("updated_at"));

    let columns: Vec<(&str, bool, &str, Option<&str>)> = meta
        .columns
        .iter()
        .map(|column| {
            (
                column.name,
                column.nullable,
                column.sql_type.postgres,
                column.default_sql.map(|d| d.postgres),
            )
        })
        .collect();

    assert_eq!(
        columns,
        [
            ("id", false, "uuid", Some("uuidv7()")),
            ("name", false, "text", None),
            ("created_at", false, "timestamptz", Some("now()")),
            ("updated_at", false, "timestamptz", Some("now()")),
            ("version", false, "int8", Some("0")),
        ]
    );

    assert_eq!(
        meta.columns[1].query_ops,
        [
            FilterOperator::Eq,
            FilterOperator::Neq,
            FilterOperator::Like,
            FilterOperator::Any,
        ]
    );
    assert!(meta.columns[0].query_ops.is_empty());
}

#[test]
fn derive_inherits_pgtype_and_pgdefault_from_the_field_type() {
    let meta = Gadget::meta().into_table();

    let columns: Vec<(&str, bool, &str, Option<&str>)> = meta
        .columns
        .iter()
        .map(|column| {
            (
                column.name,
                column.nullable,
                column.sql_type.postgres,
                column.default_sql.map(|d| d.postgres),
            )
        })
        .collect();

    assert_eq!(
        columns,
        [
            ("id", false, "uuid", Some("uuidv7()")),
            ("parent_id", false, "uuid", None),
            ("label", false, "text", None),
            ("deleted_id", true, "uuid", Some("uuidv7()")),
        ]
    );
}

#[test]
fn derive_generates_relations_constraints_and_generated_columns() {
    let meta = Annotated::meta().into_table();

    let columns: Vec<&str> = meta.columns.iter().map(|column| column.name).collect();
    assert_eq!(
        columns,
        ["id", "tenant_id", "widget_id", "name", "generated"]
    );

    assert_eq!(meta.foreign_keys.len(), 1);
    let foreign_key = meta.foreign_keys[0];
    assert_eq!(foreign_key.columns, ["tenant_id", "widget_id"]);
    assert_eq!(foreign_key.table, "widget");
    assert_eq!(foreign_key.referenced_columns, ["tenant_id", "id"]);
    assert_eq!(
        foreign_key.on_delete,
        appframe::db::ForeignKeyAction::Cascade
    );
    assert_eq!(
        foreign_key.on_update,
        appframe::db::ForeignKeyAction::NoAction
    );

    assert_eq!(meta.triggers.len(), 1);
    assert_eq!(meta.triggers[0].name, "annotated_trigger");
    assert_eq!(meta.triggers[0].table, "annotated");
    assert!(meta.postgres_trigger_definitions.is_empty());

    assert_eq!(meta.unique_keys.len(), 2);
    assert_eq!(meta.unique_keys[0].columns, ["tenant_id", "id"]);
    assert_eq!(meta.unique_keys[1].columns, ["name"]);

    assert_eq!(meta.indexes.len(), 1);
    assert_eq!(meta.indexes[0].name, "annotated_name_idx");
    assert_eq!(meta.indexes[0].columns, ["name"]);

    assert_eq!(meta.columns[4].generated.map(|sql| sql.postgres), Some("1"));
    assert_eq!(meta.columns[0].generated, None);
}

#[test]
fn derive_generates_trigger_declarations_and_definitions() {
    let meta = Triggered::meta().into_table();

    assert_eq!(
        meta.triggers,
        [
            appframe::db::TriggerRef {
                name: "triggered_struct",
                table: "triggered",
            },
            appframe::db::TriggerRef {
                name: "triggered_total",
                table: "other",
            },
        ]
    );

    assert_eq!(meta.postgres_trigger_definitions.len(), 2);
    let definition = &meta.postgres_trigger_definitions[0];
    assert_eq!(definition.name, "triggered_struct");
    assert_eq!(definition.table, "triggered");
    assert_eq!(definition.timing, appframe::db::TriggerTiming::After);
    assert_eq!(
        definition.events,
        [
            appframe::db::TriggerEvent::Insert,
            appframe::db::TriggerEvent::Delete
        ]
    );
    assert_eq!(definition.level, appframe::db::TriggerLevel::Statement);
    assert_eq!(definition.condition, None);
    assert_eq!(definition.function, "triggered_struct");
    assert_eq!(definition.language, "plpgsql");
    assert_eq!(definition.body, "begin return null; end;");

    let definition = &meta.postgres_trigger_definitions[1];
    assert_eq!(definition.name, "triggered_total");
    assert_eq!(definition.table, "other");
    assert_eq!(
        definition.events,
        [
            appframe::db::TriggerEvent::Insert,
            appframe::db::TriggerEvent::Update,
            appframe::db::TriggerEvent::Delete,
        ]
    );
    assert_eq!(
        definition.condition,
        Some("old.\"id\" is distinct from new.\"id\"")
    );
    assert_eq!(definition.function, "triggered_function");

    let column = |name: &str| {
        meta.columns
            .iter()
            .find(|column| column.name == name)
            .expect("a column")
    };
    assert_eq!(
        column("total").triggers,
        [appframe::db::TriggerRef {
            name: "triggered_total",
            table: "other",
        }]
    );
    assert_eq!(
        column("refilled").triggers,
        [appframe::db::TriggerRef {
            name: "triggered_struct",
            table: "triggered",
        }]
    );
    assert!(column("label").triggers.is_empty());
}

#[test]
fn trigger_maintained_columns_are_absent_from_write_inputs() {
    let insert = TriggeredInsert::new(Uuid::nil(), "sample".to_owned());
    let value = serde_json::to_value(insert).unwrap();
    assert!(value.get("total").is_none(), "{value}");
    assert!(value.get("refilled").is_none(), "{value}");
    assert!(value.get("label").is_some(), "{value}");

    let patch = TriggeredPatch::new(Uuid::nil());
    let value = serde_json::to_value(patch).unwrap();
    assert!(value.get("total").is_none(), "{value}");
    assert!(value.get("refilled").is_none(), "{value}");
}

#[test]
fn generated_and_relation_fields_are_absent_from_write_inputs() {
    let insert = AnnotatedInsert::new(Uuid::nil(), Uuid::nil(), "sample".to_owned());
    let value = serde_json::to_value(insert).unwrap();
    assert!(value.get("generated").is_none(), "{value}");
    assert!(value.get("widget").is_none(), "{value}");
    assert!(value.get("name").is_some(), "{value}");

    let patch = AnnotatedPatch::new(Uuid::nil());
    let value = serde_json::to_value(patch).unwrap();
    assert!(value.get("generated").is_none(), "{value}");
    assert!(value.get("widget").is_none(), "{value}");
}

#[test]
fn derive_splices_flattened_columns_in_place() {
    let meta = Frame::meta();

    let columns: Vec<&str> = meta.columns().iter().map(|column| column.name).collect();
    assert_eq!(columns, ["id", "width", "height", "label"]);
    assert_eq!(&meta.columns()[1..3], Size::meta().columns());
}

/// A fragment is a `Model` too, but describes no table.
#[test]
fn fragment_metadata_has_no_table() {
    let meta = Size::meta();

    assert_eq!(meta.table(), None);
    assert_eq!(
        meta.columns()
            .iter()
            .map(|column| column.name)
            .collect::<Vec<_>>(),
        ["width", "height"]
    );
}

/// A subquery is a `Model` too, but describes no table and carries its SQL.
#[test]
fn subquery_metadata_has_sql_and_no_table() {
    let meta = VipOrders::meta();
    let subquery = meta.subquery().expect("a subquery");

    assert_eq!(meta.table(), None);
    assert_eq!(
        subquery.sql.postgres,
        "SELECT tenant_id, status, total FROM orders WHERE vip"
    );
    assert_eq!(
        meta.columns()
            .iter()
            .map(|column| column.name)
            .collect::<Vec<_>>(),
        ["tenant_id", "status", "total"]
    );
    assert_eq!(meta.write_guards(), &["tenant_id"]);
}

#[test]
fn a_subquery_splices_flattened_columns_in_place() {
    let meta = SizeRow::meta();

    assert_eq!(
        meta.columns()
            .iter()
            .map(|column| column.name)
            .collect::<Vec<_>>(),
        ["width", "height"]
    );
    assert_eq!(meta.columns(), Size::meta().columns());
}

#[test]
fn metadata_is_built_once() {
    let first = Widget::meta().table().expect("a table");
    let second = Widget::meta().table().expect("a table");

    assert!(std::ptr::eq(first, second));
}

#[test]
fn derive_omits_absent_roles_and_marks_optionals() {
    let meta = <WidgetLog as Model>::meta().into_table();

    assert_eq!(meta.table, "widget_log");
    assert_eq!(meta.version, None);
    assert_eq!(meta.created_at, None);
    assert_eq!(meta.updated_at, None);
    assert!(
        meta.columns
            .iter()
            .any(|column| column.name == "note" && column.nullable)
    );
    assert!(
        meta.columns
            .iter()
            .all(|column| column.query_ops.is_empty())
    );
}

#[test]
fn models_lists_every_model() {
    let tables: Vec<&str> = MODELS.iter().map(|meta| meta.table).collect();

    assert_eq!(tables, ["widget", "widget_log", "frame"]);
}

/// Proves the derive runs on a model shape and leaves the struct usable.
#[test]
fn derive_accepts_the_annotations() {
    let now = Utc::now();
    let widget = Widget {
        id: Uuid::from_u128(1),
        name: "Thingie".to_owned(),
        created_at: now,
        updated_at: now,
        version: 0,
    };

    assert_eq!(widget.id, Uuid::from_u128(1));
    assert_eq!(widget.name, "Thingie");
    assert_eq!(widget.created_at, widget.updated_at);
    assert_eq!(widget.version, 0);
}

/// Proves a composite primary key needs no extra ceremony beyond repeating the role.
#[test]
fn derive_accepts_a_composite_primary_key() {
    let membership = Membership {
        user_id: Uuid::from_u128(1),
        team_id: Uuid::from_u128(2),
    };

    assert_eq!(membership.user_id, Uuid::from_u128(1));
    assert_eq!(membership.team_id, Uuid::from_u128(2));
}

/// Proves a model with no version column derives.
#[test]
fn derive_accepts_a_model_without_version() {
    let log = WidgetLog {
        id: Uuid::from_u128(1),
        message: "created".to_owned(),
        note: None,
    };

    assert_eq!(log.id, Uuid::from_u128(1));
    assert_eq!(log.message, "created");
    assert!(log.note.is_none());
}

/// Proves a flattened field stays an ordinary struct field on the row type.
#[test]
fn derive_accepts_a_flattened_field() {
    let frame = Frame {
        id: Uuid::from_u128(1),
        size: Size {
            width: 640,
            height: 480,
        },
        label: "photo".to_owned(),
    };

    assert_eq!(frame.id, Uuid::from_u128(1));
    assert_eq!(frame.size.width, 640);
    assert_eq!(frame.size.height, 480);
    assert_eq!(frame.label, "photo");
}

#[test]
#[should_panic(expected = "flattened fields must be `#[db(fragment)]` structs")]
fn flattening_a_table_panics() {
    let _ = WrongFlatten::meta();
}

#[test]
#[should_panic(expected = "is not a table and cannot be listed in `MODELS`")]
fn listing_a_fragment_in_models_panics() {
    let _ = Size::meta().into_table();
}

#[test]
#[should_panic(expected = "is not a table and cannot be listed in `MODELS`")]
fn listing_a_subquery_in_models_panics() {
    let _ = VipOrders::meta().into_table();
}
