use crate::schema::FilterOperator;

/// A column erased so one model's metadata can hold columns spliced in from another; `<Model>Column` forwards here.
pub trait ErasedColumn: std::fmt::Debug + Send + Sync + 'static {
    /// The column name as the database spells it.
    fn name(&self) -> &'static str;

    /// Whether the column may appear in `ORDER BY`, as declared by `#[db(orderable)]`.
    fn orderable(&self) -> bool;

    /// Canonical semantic value shape of this column.
    fn value_kind(&self) -> crate::db::ValueKind;

    /// The column type as DDL spells it per backend.
    fn sql_type(&self) -> crate::db::DialectSql;

    /// The column default as DDL spells it per backend, or `None` when the column has none.
    fn default_sql(&self) -> Option<crate::db::DialectSql>;

    /// Whether the column is nullable.
    fn nullable(&self) -> bool;

    /// The generated-column expression, or `None` when the column is ordinary.
    fn generated(&self) -> Option<crate::db::DialectSql>;

    /// Operators the column may be queried with, in declaration order.
    fn query_ops(&self) -> &'static [FilterOperator];

    /// Triggers that fill this column, in declaration order.
    fn triggers(&self) -> &'static [TriggerRef];

    /// Target-neutral wire schema for a scalar value of this column.
    fn scalar_schema(&self) -> crate::schema::SchemaExpr {
        crate::schema::SchemaExpr::Unknown
    }

    /// Target-neutral wire schema for an element of an array column, if applicable.
    fn elem_schema(&self) -> Option<crate::schema::SchemaExpr> {
        None
    }

    /// Parses one JSON value into a bound parameter for this column.
    fn decode_json_scalar(
        &self,
        _value: &serde_json::Value,
    ) -> Result<std::sync::Arc<dyn crate::db::query::Bind>, crate::db::query::Error> {
        Err(crate::db::query::Error::UnsupportedType {
            column: self.name(),
            value_type: self.value_kind().as_str(),
        })
    }

    /// Parses a JSON array into a bound list parameter and its element count.
    fn decode_json_list(
        &self,
        _operator: FilterOperator,
        _value: &serde_json::Value,
    ) -> Result<(std::sync::Arc<dyn crate::db::query::BindList>, usize), crate::db::query::Error>
    {
        Err(crate::db::query::Error::UnsupportedType {
            column: self.name(),
            value_type: self.value_kind().as_str(),
        })
    }

    /// Parses one JSON element value for an array column's `contains` / `not_contains`.
    fn decode_json_elem(
        &self,
        _value: &serde_json::Value,
    ) -> Result<std::sync::Arc<dyn crate::db::query::Bind>, crate::db::query::Error> {
        Err(crate::db::query::Error::UnsupportedType {
            column: self.name(),
            value_type: self.value_kind().as_str(),
        })
    }
}

/// Columns compare by name: a table cannot declare one name twice, and a spliced fragment keeps its names.
impl PartialEq for dyn ErasedColumn {
    fn eq(&self, other: &Self) -> bool {
        self.name() == other.name()
    }
}

impl Eq for dyn ErasedColumn {}

/// The cardinality of a relation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cardinality {
    /// The field holds one required related row.
    One,
    /// The field holds an optional related row, typically as `Option<T>`.
    OptionalOne,
    /// The field holds many related rows, typically as `Vec<T>`.
    Many,
}

/// A foreign key declared with `#[db(foreign_key(...))]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForeignKey {
    pub columns: &'static [&'static str],
    pub table: &'static str,
    pub referenced_columns: &'static [&'static str],
    pub on_delete: ForeignKeyAction,
    pub on_update: ForeignKeyAction,
}

/// A foreign key's `on delete` or `on update` action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForeignKeyAction {
    NoAction,
    Restrict,
    Cascade,
    SetNull,
    SetDefault,
}

impl ForeignKeyAction {
    /// The keywords as DDL spells them.
    pub fn as_str(self) -> &'static str {
        match self {
            ForeignKeyAction::NoAction => "no action",
            ForeignKeyAction::Restrict => "restrict",
            ForeignKeyAction::Cascade => "cascade",
            ForeignKeyAction::SetNull => "set null",
            ForeignKeyAction::SetDefault => "set default",
        }
    }
}

/// A unique key declared with `#[db(unique)]` or `#[db(unique(columns = [...]))]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UniqueKey {
    pub columns: &'static [&'static str],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckConstraint {
    pub name: Option<&'static str>,
    /// Schema-first models leave the expression empty for a dialect without this check.
    pub expression: crate::db::DialectSql,
}

/// A non-unique index declared with `#[db(index(columns = [...]))]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Index {
    pub name: &'static str,
    pub sqlite_name: &'static str,
    pub columns: &'static [&'static str],
}

/// When a trigger fires, declared with `timing = before` or `timing = after`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerTiming {
    Before,
    After,
}

impl TriggerTiming {
    /// The keyword as DDL spells it.
    pub fn as_str(self) -> &'static str {
        match self {
            TriggerTiming::Before => "before",
            TriggerTiming::After => "after",
        }
    }
}

/// Whether a trigger fires once per row or once per statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerLevel {
    Row,
    Statement,
}

impl TriggerLevel {
    /// The keyword as DDL spells it.
    pub fn as_str(self) -> &'static str {
        match self {
            TriggerLevel::Row => "row",
            TriggerLevel::Statement => "statement",
        }
    }
}

/// A statement that fires a trigger, declared inside `events(...)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TriggerEvent {
    Insert,
    Update,
    Delete,
    Truncate,
}

impl TriggerEvent {
    /// Every event, in the canonical order the derive records them.
    pub const ALL: &'static [TriggerEvent] = &[
        TriggerEvent::Insert,
        TriggerEvent::Update,
        TriggerEvent::Delete,
        TriggerEvent::Truncate,
    ];

    /// The keyword as DDL spells it.
    pub fn as_str(self) -> &'static str {
        match self {
            TriggerEvent::Insert => "insert",
            TriggerEvent::Update => "update",
            TriggerEvent::Delete => "delete",
            TriggerEvent::Truncate => "truncate",
        }
    }
}

/// A trigger declared by a model, and the table it is installed on; that table may be another model's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TriggerRef {
    pub name: &'static str,
    /// The table the trigger is installed on, from `on = "..."` or the declaring model's table.
    pub table: &'static str,
}

/// The full definition of a trigger, from `#[db(pg_trigger(...))]` with a `body`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PostgresTrigger {
    pub name: &'static str,
    pub table: &'static str,
    pub timing: TriggerTiming,
    pub events: &'static [TriggerEvent],
    pub level: TriggerLevel,
    /// The optional `WHEN` condition, as DDL spells it.
    pub condition: Option<&'static str>,
    /// The function name, defaulting to the trigger name when `function` is omitted.
    pub function: &'static str,
    /// The function's language, defaulting to `plpgsql`.
    pub language: &'static str,
    /// The function body exactly as the annotation spells it.
    pub body: &'static str,
}

/// A full SQLite trigger definition, from `#[db(sqlite_trigger(...))]` or `sqlite_triggers:`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SqliteTrigger {
    pub name: &'static str,
    pub table: &'static str,
    pub timing: TriggerTiming,
    pub events: &'static [TriggerEvent],
    pub update_of: &'static [&'static str],
    pub condition: Option<&'static str>,
    pub body: &'static str,
}

/// Whether a column is an auto-increment column, from `#[db(auto_increment = ...)]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoIncrement {
    ByDefault,
    Always,
}

/// One column's schema metadata as declared on a `#[derive(DbModel)]` struct.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColumnMeta {
    pub name: &'static str,
    pub value_kind: crate::db::ValueKind,
    pub sql_type: crate::db::DialectSql,
    pub default_sql: Option<crate::db::DialectSql>,
    pub nullable: bool,
    pub generated: Option<crate::db::DialectSql>,
    pub auto_increment: Option<AutoIncrement>,
    pub orderable: bool,
    pub query_ops: &'static [FilterOperator],
    pub triggers: &'static [TriggerRef],
}

/// Table-level description generated by `#[derive(DbModel)]` on a `#[db(table = "...")]` struct.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableMeta {
    pub table: &'static str,
    /// Primary key columns in declaration order; never empty.
    pub primary_key: &'static [&'static str],
    pub version: Option<&'static str>,
    pub created_at: Option<&'static str>,
    pub updated_at: Option<&'static str>,
    /// Columns guarding write predicates, declared with `#[db(write_guard)]`.
    pub write_guards: &'static [&'static str],
    /// Every column in declaration order, with the columns of `#[db(flatten)]` fields spliced in place.
    pub columns: &'static [ColumnMeta],
    /// Optional `ORDER BY` tiebreaker columns overriding `primary_key`.
    pub tiebreaker: Option<&'static [&'static str]>,
    /// Optional `scope:action` query permission overrides from `#[db(query_permission(...))]`.
    pub query_permissions: &'static [&'static str],
    /// Foreign keys declared with `#[db(foreign_key)]`, in declaration order.
    pub foreign_keys: &'static [ForeignKey],
    /// Unique keys declared with `#[db(unique)]`, in declaration order.
    pub unique_keys: &'static [UniqueKey],
    pub checks: &'static [CheckConstraint],
    /// Non-unique indexes declared with `#[db(index)]`, in declaration order.
    pub indexes: &'static [Index],
    /// Every trigger declaration in declaration order, including triggers installed on another table.
    pub triggers: &'static [TriggerRef],
    /// Full trigger definitions from `#[db(pg_trigger(...))]` with a `body`, in declaration order.
    pub postgres_trigger_definitions: &'static [PostgresTrigger],
    /// Full SQLite trigger definitions from `#[db(sqlite_trigger(...))]`, in declaration order.
    pub sqlite_trigger_definitions: &'static [SqliteTrigger],
}

impl TableMeta {
    /// The column of that name, or `None` when the table has no such column.
    pub fn column(&self, name: &str) -> Option<&'static ColumnMeta> {
        self.columns.iter().find(|column| column.name == name)
    }
}

/// A fragment's description: a group of columns another model splices in with `#[db(flatten)]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableFragment {
    /// Every column in declaration order.
    pub columns: &'static [ColumnMeta],
}

/// A subquery model's description: read-only rows rendered as `SELECT ... FROM (sql) AS "subquery"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubQuery {
    /// The SQL of the derived table, as the annotation spells it.
    pub sql: crate::db::DialectSql,
    /// Every column the query returns, in declaration order.
    pub columns: &'static [ColumnMeta],
    /// Optional `ORDER BY` tiebreaker columns.
    pub tiebreaker: &'static [&'static str],
    /// Optional `scope:action` query permission overrides from `#[db(query_permission(...))]`.
    pub query_permissions: &'static [&'static str],
    /// Columns declared with `#[db(write_guard)]` on the subquery.
    pub write_guards: &'static [&'static str],
}

/// What a model describes, generated by `#[derive(DbModel)]` and returned by [`Model::meta`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Meta {
    Table(&'static TableMeta),
    SubQuery(&'static SubQuery),
    Fragment(&'static TableFragment),
}

impl Meta {
    /// Columns in declaration order, whatever the model describes.
    pub fn columns(self) -> &'static [ColumnMeta] {
        match self {
            Meta::Table(meta) => meta.columns,
            Meta::SubQuery(subquery) => subquery.columns,
            Meta::Fragment(fragment) => fragment.columns,
        }
    }

    /// The column of that name, or `None` when the model has no such column.
    pub fn column(self, name: &str) -> Option<&'static ColumnMeta> {
        self.columns().iter().find(|column| column.name == name)
    }

    /// The table description, or `None` when the model is a subquery or a fragment.
    pub fn table(self) -> Option<&'static TableMeta> {
        match self {
            Meta::Table(meta) => Some(meta),
            Meta::SubQuery(_) | Meta::Fragment(_) => None,
        }
    }

    /// Columns declared with `#[db(write_guard)]` on the model.
    pub fn write_guards(self) -> &'static [&'static str] {
        match self {
            Meta::Table(meta) => meta.write_guards,
            Meta::SubQuery(subquery) => subquery.write_guards,
            Meta::Fragment(_) => &[],
        }
    }

    /// The subquery description, or `None` when the model is a table or a fragment.
    pub fn subquery(self) -> Option<&'static SubQuery> {
        match self {
            Meta::SubQuery(subquery) => Some(subquery),
            Meta::Table(_) | Meta::Fragment(_) => None,
        }
    }

    /// Owned table description for `MODELS`; panics when the model is a subquery or a fragment.
    pub fn into_table(self) -> TableMeta {
        match self {
            Meta::Table(meta) => *meta,
            Meta::SubQuery(_) => panic!(
                "a `#[db(subquery(...))]` struct is not a table and cannot be listed in `MODELS`"
            ),
            Meta::Fragment(_) => {
                panic!("a `#[db(fragment)]` struct is not a table and cannot be listed in `MODELS`")
            }
        }
    }

    /// Deterministic `ORDER BY` tiebreaker columns (`tiebreaker` override, else `primary_key`).
    pub fn tiebreaker(self) -> &'static [&'static str] {
        match self {
            Meta::Table(meta) => meta.tiebreaker.unwrap_or(meta.primary_key),
            Meta::SubQuery(subquery) => subquery.tiebreaker,
            Meta::Fragment(_) => &[],
        }
    }

    /// Query permission overrides from `#[db(query_permission(...))]`.
    pub fn query_permissions(self) -> &'static [&'static str] {
        match self {
            Meta::Table(meta) => meta.query_permissions,
            Meta::SubQuery(subquery) => subquery.query_permissions,
            Meta::Fragment(_) => &[],
        }
    }
}

/// The database column type of a value type; a field of that type may omit storage annotations.
pub trait DbType {
    /// Column type as DDL spells it per backend.
    const SQL_TYPE: crate::db::DialectSql;

    /// Column default as DDL spells it per backend, or `None` when the type has none.
    const DEFAULT_SQL: Option<crate::db::DialectSql> = None;
}

/// A row type of one table, the rows one query produces, or a group of columns embedded in a table or a subquery.
pub trait Model {
    const ENTITY_NAME: &'static str;

    /// What the model describes, built on first use and cached.
    fn meta() -> Meta;
}

/// Extracts an optional write-guard column value by database column name.
pub trait WriteGuardRow {
    fn write_guard(&self, column: &str) -> Option<&dyn crate::db::query::Bind>;
}

/// A model that can be queried via `#[derive(DbQuery)]`.
pub trait Queryable: Model + Sized + 'static {
    type Column: crate::db::Column<Model = Self>;

    /// The struct a projected row decodes into.
    type Select: crate::db::SelectRow + crate::db::FromDbRow + Send + Unpin;

    /// Type-erased column descriptors for query parsing, rendering, planning, and wire specs.
    fn query_columns() -> &'static [&'static dyn ErasedColumn];

    /// Registers this model's declared includable relations into `graph`.
    fn register_relations(_graph: &mut crate::db::QueryGraph) {}
}

/// A model that accepts batch inserts via `<Model>Insert`.
pub trait Insertable: Model {
    type Insert: crate::db::InsertRow<Model = Self>;
}

/// A model that accepts batch patches via `<Model>Patch`.
pub trait Patchable: Model {
    type Patch: crate::db::PatchRow<Model = Self>;
}

/// A model that accepts batch deletes via `<Model>Delete`.
pub trait Deletable: Model {
    type DeleteKey: crate::db::DeleteKey<Model = Self>;
}

/// A model that accepts batch merges via `<Model>Merge`.
pub trait Mergeable: Model {
    type Merge: crate::db::MergeRow<Model = Self>;
}
