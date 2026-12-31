//! Parsing and validation of the `#[db(...)]` annotations.

use syn::Attribute;
use syn::Data;
use syn::DeriveInput;
use syn::Field;
use syn::Fields;
use syn::Ident;
use syn::LitStr;
use syn::Type;
use syn::spanned::Spanned;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    PrimaryKey,
    Version,
    CreatedAt,
    UpdatedAt,
    WriteGuard,
}

/// A `appframe::schema::FilterOperator` variant, known to the macro by its annotation name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterOperator {
    Eq,
    Neq,
    Gt,
    Gte,
    Lt,
    Lte,
    Like,
    ILike,
    NotLike,
    NotILike,
    StartsWith,
    EndsWith,
    NotStartsWith,
    NotEndsWith,
    Any,
    NotAny,
    Contains,
    NotContains,
    Overlaps,
    NotOverlaps,
    ContainsAll,
    NotContainsAll,
    IsNull,
    IsNotNull,
    Between,
    NotBetween,
}

impl FilterOperator {
    /// The `appframe::schema::FilterOperator` variant this operator emits.
    pub fn variant(self) -> &'static str {
        match self {
            FilterOperator::Eq => "Eq",
            FilterOperator::Neq => "Neq",
            FilterOperator::Gt => "Gt",
            FilterOperator::Gte => "Gte",
            FilterOperator::Lt => "Lt",
            FilterOperator::Lte => "Lte",
            FilterOperator::Like => "Like",
            FilterOperator::ILike => "ILike",
            FilterOperator::NotLike => "NotLike",
            FilterOperator::NotILike => "NotILike",
            FilterOperator::StartsWith => "StartsWith",
            FilterOperator::EndsWith => "EndsWith",
            FilterOperator::NotStartsWith => "NotStartsWith",
            FilterOperator::NotEndsWith => "NotEndsWith",
            FilterOperator::Any => "Any",
            FilterOperator::NotAny => "NotAny",
            FilterOperator::Contains => "Contains",
            FilterOperator::NotContains => "NotContains",
            FilterOperator::Overlaps => "Overlaps",
            FilterOperator::NotOverlaps => "NotOverlaps",
            FilterOperator::ContainsAll => "ContainsAll",
            FilterOperator::NotContainsAll => "NotContainsAll",
            FilterOperator::IsNull => "IsNull",
            FilterOperator::IsNotNull => "IsNotNull",
            FilterOperator::Between => "Between",
            FilterOperator::NotBetween => "NotBetween",
        }
    }
}

/// What the struct describes: a table row, a query's rows, or columns another model embeds with `#[db(flatten)]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shape {
    Table(String),
    SubQuery([String; 2]),
    Fragment,
}

#[derive(Debug)]
pub struct Annotations {
    pub backend: Option<Ident>,
    pub shape: Shape,
    /// Primary key columns in declaration order; never empty for a table.
    pub primary_key: Vec<Ident>,
    pub version: Option<Ident>,
    pub created_at: Option<Ident>,
    pub updated_at: Option<Ident>,
    pub write_guards: Vec<Ident>,
    /// Every column in declaration order.
    pub columns: Vec<Column>,
    /// Foreign keys in declaration order, declared with `#[db(foreign_key)]`.
    pub foreign_keys: Vec<ResolvedForeignKey>,
    /// Trigger declarations in declaration order, from `#[db(pg_trigger)]`.
    pub triggers: Vec<TriggerRef>,
    /// Full trigger definitions in declaration order, from `#[db(pg_trigger(...))]` with a `body`.
    pub postgres_trigger_definitions: Vec<PostgresTriggerDefinition>,
    /// Full SQLite trigger definitions in declaration order, from `#[db(sqlite_trigger(...))]`.
    pub sqlite_trigger_definitions: Vec<SqliteTriggerDefinition>,
    /// Unique keys in declaration order, from `#[db(unique)]`.
    pub unique_keys: Vec<Vec<String>>,
    pub checks: Vec<CheckAnnotation>,
    /// Non-unique indexes in declaration order, from `#[db(index)]`.
    pub indexes: Vec<IndexAnnotation>,
    /// Optional `ORDER BY` tiebreaker columns, from `#[db(tiebreaker = [...])]`.
    pub tiebreaker: Option<Vec<String>>,
    /// Optional `scope:action` query permission overrides, from `#[db(query_permission(...))]`.
    pub query_permissions: Vec<String>,
    /// Relation declarations in declaration order, from `#[db(relation(...))]`.
    pub relations: Vec<RelationAnnotation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelationCardinality {
    One,
    OptionalOne,
    Many,
}

#[derive(Clone, Debug)]
pub enum RelationKeys {
    Explicit {
        local_key: Vec<String>,
        target_key: Vec<String>,
    },
    Inverse(syn::ExprPath),
}

#[derive(Clone, Debug)]
pub struct RelationAnnotation {
    pub name: String,
    pub target: syn::TypePath,
    pub cardinality: RelationCardinality,
    pub keys: RelationKeys,
    pub includable: bool,
    pub span: proc_macro2::Span,
}

/// When a trigger fires, from `timing = before` or `timing = after`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerTiming {
    Before,
    After,
}

/// Whether a trigger fires once per row or once per statement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TriggerLevel {
    Row,
    Statement,
}

/// A statement that fires a trigger, from `events(...)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TriggerEvent {
    Insert,
    Update,
    Delete,
    Truncate,
}

/// A trigger declaration after the declaring model's table fills in its default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TriggerRef {
    pub name: String,
    pub table: String,
}

/// A full trigger definition after the declaring model's table fills in its default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PostgresTriggerDefinition {
    pub name: String,
    pub table: String,
    pub timing: TriggerTiming,
    pub events: Vec<TriggerEvent>,
    pub level: TriggerLevel,
    pub condition: Option<String>,
    pub function: String,
    pub language: String,
    pub body: String,
}

/// A full SQLite trigger definition after the declaring model's table fills in its default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SqliteTriggerDefinition {
    pub name: String,
    pub table: String,
    pub timing: TriggerTiming,
    pub events: Vec<TriggerEvent>,
    pub update_of: Vec<String>,
    pub condition: Option<String>,
    pub body: String,
}

#[derive(Debug)]
pub struct SqliteTriggerInput {
    name: String,
    table: Option<String>,
    timing: TriggerTiming,
    events: Vec<TriggerEvent>,
    update_of: Vec<String>,
    condition: Option<String>,
    body: String,
}

#[derive(Debug)]
pub struct TriggerInput {
    name: String,
    table: Option<String>,
    definition: Option<TriggerDefinitionInput>,
    span: proc_macro2::Span,
}

#[derive(Debug)]
struct TriggerDefinitionInput {
    timing: TriggerTiming,
    events: Vec<TriggerEvent>,
    level: TriggerLevel,
    condition: Option<String>,
    function: Option<String>,
    language: String,
    body: String,
}

#[derive(Debug, Clone)]
pub struct ForeignKeyAnnotation {
    pub table: String,
    pub column: String,
    pub scope: Option<String>,
    pub on_delete: ForeignKeyAction,
    pub on_update: ForeignKeyAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForeignKeyAction {
    NoAction,
    Restrict,
    Cascade,
    SetNull,
    SetDefault,
}

#[derive(Debug, Clone)]
pub struct ResolvedForeignKey {
    pub columns: Vec<String>,
    pub table: String,
    pub referenced_columns: Vec<String>,
    pub on_delete: ForeignKeyAction,
    pub on_update: ForeignKeyAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexAnnotation {
    pub name: String,
    pub sqlite_name: String,
    pub columns: Vec<String>,
}

#[derive(Debug)]
pub struct CheckAnnotation {
    pub name: Option<LitStr>,
    pub expression: [String; 2],
}

#[derive(Debug)]
pub struct IndexInput {
    pub name: Option<String>,
    pub columns: Vec<String>,
    pub span: proc_macro2::Span,
}

#[derive(Debug)]
pub enum Column {
    Scalar {
        name: Ident,
        sql_name: String,
        ty: Type,
        nullable: bool,
        sql_type: ColumnType,
        /// Column default as DDL spells it per backend, e.g. `now()`, `0`.
        default_sql: ColumnDefault,
        /// Operators the column may be filtered with, in declaration order.
        query_ops: Vec<FilterOperator>,
        /// Whether the column may be ordered by, from `#[db(orderable)]`.
        orderable: bool,
        /// The generated-column expression from `#[db(generated(postgres = "...", sqlite = "..."))]`.
        generated: Option<[String; 2]>,
        readonly: bool,
        /// Auto-increment column mode from `#[db(auto_increment = ...)]`.
        auto_increment: Option<AutoIncrement>,
        /// Triggers that fill this column, from `#[db(pg_trigger)]`.
        triggers: Vec<TriggerRef>,
    },
    /// A `#[db(flatten)]` field, contributing the columns of its type.
    Flattened { name: Ident, ty: Type },
}

/// Where a column type comes from.
#[derive(Debug)]
pub enum ColumnType {
    /// PostgreSQL and SQLite types declared on the field.
    Declared(String, String),
    /// Taken from the field type's `appframe::db::DbType` implementation.
    Inherited,
}

/// Where a column default comes from.
#[derive(Debug)]
pub enum ColumnDefault {
    /// PostgreSQL and SQLite defaults declared on the field.
    Declared(String, syn::Expr),
    /// The field declares no default by omitting `pgdefault`.
    None,
    /// Taken from the field type's `appframe::db::DbType` implementation with `#[db(pgdefault = inherit)]`.
    Inherited,
}

/// What the field's `pgdefault` annotation says, before a `ColumnDefault` is produced.
#[derive(Debug)]
pub enum FieldDefault {
    Inherit,
    Declared(String),
}

/// Auto-increment column mode from `#[db(auto_increment = ...)]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoIncrement {
    ByDefault,
    Always,
}

#[derive(Debug, Default)]
pub struct FieldAnnotations {
    pub column: Option<String>,
    pub roles: Vec<Role>,
    pub flatten: bool,
    pub pg_type: Option<String>,
    pub sqlite_type: Option<String>,
    pub pg_default: Option<FieldDefault>,
    pub sqlite_default: Option<syn::Expr>,
    pub query_ops: Vec<FilterOperator>,
    pub orderable: bool,
    pub foreign_key: Option<ForeignKeyAnnotation>,
    pub generated: Option<[String; 2]>,
    pub readonly: bool,
    pub auto_increment: Option<AutoIncrement>,
    pub triggers: Vec<TriggerInput>,
    pub unique: bool,
}

const ROLES: &[(&str, Role)] = &[
    ("primary_key", Role::PrimaryKey),
    ("version", Role::Version),
    ("created_at", Role::CreatedAt),
    ("updated_at", Role::UpdatedAt),
    ("write_guard", Role::WriteGuard),
];

const FILTER_OPERATORS: &[(&str, FilterOperator)] = &[
    ("eq", FilterOperator::Eq),
    ("neq", FilterOperator::Neq),
    ("gt", FilterOperator::Gt),
    ("gte", FilterOperator::Gte),
    ("lt", FilterOperator::Lt),
    ("lte", FilterOperator::Lte),
    ("like", FilterOperator::Like),
    ("ilike", FilterOperator::ILike),
    ("not_like", FilterOperator::NotLike),
    ("not_ilike", FilterOperator::NotILike),
    ("starts_with", FilterOperator::StartsWith),
    ("ends_with", FilterOperator::EndsWith),
    ("not_starts_with", FilterOperator::NotStartsWith),
    ("not_ends_with", FilterOperator::NotEndsWith),
    ("any", FilterOperator::Any),
    ("not_any", FilterOperator::NotAny),
    ("contains", FilterOperator::Contains),
    ("not_contains", FilterOperator::NotContains),
    ("overlaps", FilterOperator::Overlaps),
    ("not_overlaps", FilterOperator::NotOverlaps),
    ("contains_all", FilterOperator::ContainsAll),
    ("not_contains_all", FilterOperator::NotContainsAll),
    ("is_null", FilterOperator::IsNull),
    ("is_not_null", FilterOperator::IsNotNull),
    ("between", FilterOperator::Between),
    ("not_between", FilterOperator::NotBetween),
];

#[derive(Default)]
pub struct ModelInput {
    pub backend: Option<Ident>,
    pub shape: Option<Shape>,
    pub fields: Vec<FieldAnnotations>,
    pub triggers: Vec<TriggerInput>,
    pub sqlite_triggers: Vec<SqliteTriggerInput>,
    pub unique_keys: Vec<Vec<String>>,
    pub checks: Vec<CheckAnnotation>,
    pub indexes: Vec<IndexInput>,
    pub tiebreaker: Option<Vec<String>>,
    pub query_permissions: Vec<String>,
    pub relations: Vec<RelationAnnotation>,
}

pub fn parse(input: &DeriveInput) -> syn::Result<Annotations> {
    resolve(input, ModelInput::default())
}

pub(crate) fn resolve(input: &DeriveInput, mut model: ModelInput) -> syn::Result<Annotations> {
    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new(
            input.span(),
            "`DbModel` can only be derived for structs",
        ));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(syn::Error::new(
            data.fields.span(),
            "`DbModel` requires named fields",
        ));
    };

    let mut errors = Vec::new();

    for attr in input
        .attrs
        .iter()
        .filter(|a| a.path().is_ident("db_backend"))
    {
        let ident = attr.parse_args::<Ident>()?;
        if ident != "Postgres" && ident != "Sqlite" {
            return Err(syn::Error::new(ident.span(), "expected Postgres or Sqlite"));
        }
        if model.backend.replace(ident).is_some() {
            return Err(syn::Error::new(attr.span(), "duplicate db_backend"));
        }
    }
    let engine = model.backend.as_ref().map(Ident::to_string);
    let engine = engine.as_deref();
    model_attributes(&mut model, engine, &input.attrs, input.span(), &mut errors);
    let ModelInput {
        backend,
        shape,
        fields: mut metadata,
        unique_keys: struct_unique_keys,
        checks,
        indexes: index_inputs,
        tiebreaker,
        query_permissions,
        relations,
        triggers: trigger_inputs,
        sqlite_triggers: sqlite_trigger_inputs,
    } = model;
    let fragment = matches!(shape, Some(Shape::Fragment));
    let subquery = matches!(shape, Some(Shape::SubQuery(_)));
    let table = matches!(shape, Some(Shape::Table(_)));
    let model_table = match &shape {
        Some(Shape::Table(table)) => table.as_str(),
        Some(Shape::SubQuery(_)) | Some(Shape::Fragment) | None => "",
    };
    let mut triggers = Vec::new();
    let mut postgres_trigger_definitions = Vec::new();
    resolve_triggers(
        trigger_inputs,
        model_table,
        &mut triggers,
        &mut postgres_trigger_definitions,
        &mut errors,
    );
    let sqlite_trigger_definitions: Vec<SqliteTriggerDefinition> = sqlite_trigger_inputs
        .into_iter()
        .map(|input| SqliteTriggerDefinition {
            name: input.name,
            table: input.table.unwrap_or_else(|| model_table.to_owned()),
            timing: input.timing,
            events: input.events,
            update_of: input.update_of,
            condition: input.condition,
            body: input.body,
        })
        .collect();

    if !fragment && !input.generics.params.is_empty() {
        errors.push(syn::Error::new(
            input.generics.span(),
            "`DbModel` on a table or a subquery cannot have generic parameters; the metadata \
             cache is one static per type",
        ));
    }

    let mut roles = Vec::new();
    let mut columns = Vec::new();
    let mut foreign_key_fields = Vec::new();
    let mut field_unique_keys = Vec::new();
    if metadata.is_empty() {
        metadata.resize_with(fields.named.len(), FieldAnnotations::default);
    }
    if metadata.len() != fields.named.len() {
        return Err(syn::Error::new(
            input.span(),
            "expected metadata for each field",
        ));
    }
    for (field, mut annotations) in fields.named.iter().zip(metadata) {
        let name = field.ident.clone().expect("named field");
        field_annotations(field, engine, &mut annotations, &mut errors);

        let mut nonempty = |key: &str, value: &str| {
            if value.trim().is_empty() {
                errors.push(syn::Error::new(
                    field.span(),
                    format!("`{key}` must not be empty"),
                ));
            }
        };
        if let Some(pg) = &annotations.pg_type {
            nonempty("pgtype", pg);
        }
        if let Some(sq) = &annotations.sqlite_type {
            nonempty("sqlite_type", sq);
        }
        if let Some(FieldDefault::Declared(default)) = &annotations.pg_default {
            nonempty("pgdefault", default);
        }
        if let Some([pg, sq]) = &annotations.generated {
            if engine != Some("Sqlite") {
                nonempty("generated", pg);
            }
            if engine != Some("Postgres") {
                nonempty("generated", sq);
            }
        }
        if let Some(fk) = &annotations.foreign_key {
            nonempty("table", &fk.table);
            nonempty("column", &fk.column);
            if let Some(scope) = &fk.scope {
                nonempty("scope", scope);
            }
        }
        if let Some(sql) = &annotations.sqlite_default
            && let Err(error) = validate_sqlite_default(sql)
        {
            errors.push(error);
        }

        if annotations.readonly
            && (annotations.flatten
                || !annotations.roles.is_empty()
                || annotations.auto_increment.is_some()
                || !matches!(shape, Some(Shape::Table(_))))
        {
            errors.push(syn::Error::new(
                field.span(),
                "`readonly` requires an ordinary table column",
            ));
        }
        if annotations.flatten {
            if annotations.column.is_some() {
                errors.push(syn::Error::new(
                    field.span(),
                    "`column` cannot be combined with `flatten`",
                ));
            }
            if fragment {
                errors.push(syn::Error::new(
                    field.span(),
                    "a fragment cannot `#[db(flatten)]` another struct",
                ));
            }
            if !annotations.roles.is_empty() {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(flatten)]` cannot be combined with a role",
                ));
            }
            if annotations.pg_type.is_some() || annotations.sqlite_type.is_some() {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(flatten)]` cannot be combined with `pgtype` or `sqlite_type`",
                ));
            }
            if annotations.pg_default.is_some() || annotations.sqlite_default.is_some() {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(flatten)]` cannot be combined with `pgdefault` or `sqlite_default`",
                ));
            }
            if !annotations.query_ops.is_empty() {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(flatten)]` cannot be combined with `query_ops`",
                ));
            }
            if annotations.orderable {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(flatten)]` cannot be combined with `orderable`",
                ));
            }
            if annotations.foreign_key.is_some() {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(flatten)]` cannot be combined with `foreign_key`",
                ));
            }
            if annotations.generated.is_some() {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(flatten)]` cannot be combined with `generated`",
                ));
            }
            if annotations.auto_increment.is_some() {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(flatten)]` cannot be combined with `auto_increment`",
                ));
            }
            if !annotations.triggers.is_empty() {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(flatten)]` cannot be combined with `pg_trigger`",
                ));
            }
            if annotations.unique {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(flatten)]` cannot be combined with `unique`",
                ));
            }
            if is(&field.ty, "Option") {
                errors.push(syn::Error::new(
                    field.ty.span(),
                    "`#[db(flatten)]` field must not be `Option`",
                ));
            }

            columns.push(Column::Flattened {
                name,
                ty: field.ty.clone(),
            });
            continue;
        }

        let field_roles = &annotations.roles;
        let primary_key_and_write_guard = field_roles.len() == 2
            && field_roles.contains(&Role::PrimaryKey)
            && field_roles.contains(&Role::WriteGuard);
        if field_roles.len() > 1 && !primary_key_and_write_guard {
            errors.push(syn::Error::new(
                field.span(),
                "a field can carry at most one `#[db(...)]` role, except `primary_key` and \
                 `write_guard` together",
            ));
        }
        if fragment && !field_roles.is_empty() {
            errors.push(syn::Error::new(
                field.span(),
                "a fragment cannot carry `#[db(...)]` roles",
            ));
        }
        let only_write_guard_role = field_roles.len() == 1 && field_roles[0] == Role::WriteGuard;
        if subquery && !field_roles.is_empty() && !only_write_guard_role {
            errors.push(syn::Error::new(
                field.span(),
                "a subquery can carry only the `write_guard` role, because its rows are read-only",
            ));
        }
        if field_roles.contains(&Role::WriteGuard)
            && (annotations.pg_default.is_some() || annotations.sqlite_default.is_some())
        {
            errors.push(syn::Error::new(
                field.span(),
                "`#[db(write_guard)]` field must not have a default",
            ));
        }
        if fragment || subquery {
            if annotations.generated.is_some() {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(generated)]` is only legal on a table row",
                ));
            }
            if annotations.auto_increment.is_some() {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(auto_increment)]` is only legal on a table row",
                ));
            }
            if annotations.foreign_key.is_some() {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(foreign_key)]` is only legal on a table row",
                ));
            }
            if annotations.unique {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(unique)]` is only legal on a table row",
                ));
            }
        }
        if annotations.generated.is_some() {
            if !field_roles.is_empty() {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(generated)]` cannot be combined with a role",
                ));
            }
            if annotations.pg_default.is_some() {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(generated)]` cannot be combined with `pgdefault`",
                ));
            }
        }
        if !annotations.triggers.is_empty() {
            if annotations.generated.is_some() {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(pg_trigger)]` cannot be combined with `generated`",
                ));
            }
            if annotations.auto_increment.is_some() {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(pg_trigger)]` cannot be combined with `auto_increment`",
                ));
            }
            if !field_roles.is_empty() {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(pg_trigger)]` cannot be combined with a role",
                ));
            }
        }
        let nullable = is(&field.ty, "Option");
        if annotations.auto_increment.is_some() {
            if annotations.pg_default.is_some() {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(auto_increment)]` cannot be combined with `pgdefault`",
                ));
            }
            if annotations.generated.is_some() {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(auto_increment)]` cannot be combined with `generated`",
                ));
            }
            if nullable {
                errors.push(syn::Error::new(
                    field.ty.span(),
                    "`#[db(auto_increment)]` field must not be `Option`; auto-increment columns \
                     are always `NOT NULL`",
                ));
            }
            if field_roles.iter().any(|r| *r != Role::PrimaryKey) {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(auto_increment)]` can only be combined with `primary_key`",
                ));
            }
        }
        let field_triggers = resolve_triggers(
            std::mem::take(&mut annotations.triggers),
            model_table,
            &mut triggers,
            &mut postgres_trigger_definitions,
            &mut errors,
        );
        if let Some(foreign_key) = annotations.foreign_key.take() {
            foreign_key_fields.push((name.clone(), foreign_key));
        }
        if annotations.unique {
            if field_roles.contains(&Role::PrimaryKey) {
                errors.push(syn::Error::new(
                    field.span(),
                    "`#[db(unique)]` is redundant on a primary-key field",
                ));
            }
            field_unique_keys.push(vec![
                annotations
                    .column
                    .clone()
                    .unwrap_or_else(|| plain_name(&name)),
            ]);
        }

        for &role in field_roles {
            check_field_type(role, field, &mut errors);
            roles.push((role, name.clone(), field.ty.clone()));
        }

        let sql_type = match (annotations.pg_type, annotations.sqlite_type) {
            (Some(pg), Some(sq)) => ColumnType::Declared(pg, sq),
            (Some(pg), None) if engine == Some("Postgres") => {
                ColumnType::Declared(pg, String::new())
            }
            (None, Some(sq)) if engine == Some("Sqlite") => ColumnType::Declared(String::new(), sq),
            (None, None) => ColumnType::Inherited,
            _ => {
                errors.push(syn::Error::new(
                    field.span(),
                    "declare both `pgtype` and `sqlite_type`",
                ));
                continue;
            }
        };
        let default_sql = match (annotations.pg_default, annotations.sqlite_default) {
            (Some(FieldDefault::Inherit), None) => ColumnDefault::Inherited,
            (Some(FieldDefault::Declared(pg)), Some(sq)) => ColumnDefault::Declared(pg, sq),
            (Some(FieldDefault::Declared(pg)), None) if engine == Some("Postgres") => {
                ColumnDefault::Declared(pg, syn::parse_quote!(""))
            }
            (None, Some(sq)) if engine == Some("Sqlite") => {
                ColumnDefault::Declared(String::new(), sq)
            }
            (None, None) => ColumnDefault::None,
            _ => {
                errors.push(syn::Error::new(
                    field.span(),
                    "declare both `pgdefault` and `sqlite_default` or inherit both defaults",
                ));
                continue;
            }
        };
        validate_query_ops(
            &name,
            &annotations.query_ops,
            &field.ty,
            nullable,
            &mut errors,
        );

        let sql_name = annotations.column.unwrap_or_else(|| plain_name(&name));
        if is_scalar_column(&columns, &sql_name) {
            errors.push(syn::Error::new(
                field.span(),
                format!("duplicate column `{sql_name}`"),
            ));
        }
        columns.push(Column::Scalar {
            sql_name,
            name,
            ty: field.ty.clone(),
            nullable,
            sql_type,
            default_sql,
            query_ops: annotations.query_ops.clone(),
            orderable: annotations.orderable,
            generated: annotations.generated.clone(),
            readonly: annotations.readonly,
            auto_increment: annotations.auto_increment,
            triggers: field_triggers,
        });
    }

    let primary_key: Vec<Ident> = roles
        .iter()
        .filter(|(role, _, _)| *role == Role::PrimaryKey)
        .map(|(_, name, _)| name.clone())
        .collect();
    let version = unique(&roles, Role::Version, &mut errors);
    let created_at = unique(&roles, Role::CreatedAt, &mut errors);
    let updated_at = unique(&roles, Role::UpdatedAt, &mut errors);
    let write_guards: Vec<Ident> = roles
        .iter()
        .filter(|(role, _, _)| *role == Role::WriteGuard)
        .map(|(_, name, _)| name.clone())
        .collect();

    if matches!(shape, Some(Shape::Table(_)))
        && !roles.iter().any(|(role, _, _)| *role == Role::PrimaryKey)
    {
        errors.push(syn::Error::new(
            input.span(),
            "missing `#[db(primary_key)]`",
        ));
    }

    let mut foreign_keys = Vec::new();
    for (field, foreign_key) in foreign_key_fields {
        let ForeignKeyAnnotation {
            table,
            column,
            scope,
            on_delete,
            on_update,
        } = foreign_key;
        let field_name = sql_name(&columns, &field);
        let (columns, referenced_columns) = match scope {
            Some(scope) => {
                if scope == field_name {
                    errors.push(syn::Error::new(
                        field.span(),
                        "`scope` must name another scalar column, not the annotated field",
                    ));
                }
                if !is_scalar_column(&columns, &scope) {
                    errors.push(syn::Error::new(
                        field.span(),
                        format!("`scope` `{scope}` is not a scalar column"),
                    ));
                }
                (vec![scope.clone(), field_name], vec![scope, column])
            }
            None => (vec![field_name], vec![column]),
        };

        foreign_keys.push(ResolvedForeignKey {
            columns,
            table,
            referenced_columns,
            on_delete,
            on_update,
        });
    }

    if !table && !triggers.is_empty() {
        errors.push(syn::Error::new(
            input.span(),
            "`#[db(pg_trigger)]` is only legal on a table row",
        ));
    }
    if !table && !sqlite_trigger_definitions.is_empty() {
        errors.push(syn::Error::new(
            input.span(),
            "`#[db(sqlite_trigger)]` is only legal on a table row",
        ));
    }

    let mut unique_keys = struct_unique_keys;
    unique_keys.extend(field_unique_keys);
    if !table && !unique_keys.is_empty() {
        errors.push(syn::Error::new(
            input.span(),
            "`#[db(unique)]` is only legal on a table row",
        ));
    }
    let primary_key_names: Vec<String> = primary_key.iter().map(plain_name).collect();
    let mut seen_unique_keys: Vec<Vec<String>> = Vec::new();
    for key in &unique_keys {
        if key.is_empty() {
            errors.push(syn::Error::new(
                input.span(),
                "`#[db(unique(columns = [...]))]` needs at least one column",
            ));
        }
        let mut seen = Vec::new();
        for column in key {
            if !is_scalar_column(&columns, column) {
                errors.push(syn::Error::new(
                    input.span(),
                    format!("`unique` column `{column}` is not a scalar column"),
                ));
            }
            if seen.contains(column) {
                errors.push(syn::Error::new(
                    input.span(),
                    format!("`unique` key repeats column `{column}`"),
                ));
            }
            seen.push(column.clone());
        }

        let mut sorted = key.clone();
        sorted.sort();
        let mut primary = primary_key_names.clone();
        primary.sort();
        if !sorted.is_empty() && sorted == primary {
            errors.push(syn::Error::new(
                input.span(),
                "a `unique` key cannot repeat the primary key",
            ));
        }
        if seen_unique_keys.contains(&sorted) {
            errors.push(syn::Error::new(input.span(), "duplicate `unique` key"));
        }
        seen_unique_keys.push(sorted);
    }

    if !table && !checks.is_empty() {
        errors.push(syn::Error::new(
            input.span(),
            "`#[db(check)]` is only legal on a table row",
        ));
    }
    let mut check_names = std::collections::HashSet::new();
    for check in &checks {
        let Some(name) = &check.name else { continue };
        if name.value().trim().is_empty() {
            errors.push(syn::Error::new(
                name.span(),
                "`check` name must not be empty",
            ));
        } else if !check_names.insert(name.value()) {
            errors.push(syn::Error::new(name.span(), "duplicate `check` name"));
        }
    }

    let indexes = resolve_indexes(index_inputs, model_table, &columns, &mut errors);
    if !table && !indexes.is_empty() {
        errors.push(syn::Error::new(
            input.span(),
            "`#[db(index)]` is only legal on a table row",
        ));
    }

    if fragment && tiebreaker.is_some() {
        errors.push(syn::Error::new(
            input.span(),
            "`#[db(tiebreaker)]` is not legal on a fragment",
        ));
    }
    if fragment && !query_permissions.is_empty() {
        errors.push(syn::Error::new(
            input.span(),
            "`#[db(query_permission)]` is not legal on a fragment",
        ));
    }
    if fragment && !relations.is_empty() {
        errors.push(syn::Error::new(
            input.span(),
            "`#[db(relation)]` is not legal on a fragment",
        ));
    }
    let mut seen_relations = Vec::new();
    for relation in &relations {
        if !is_snake_case_name(&relation.name) {
            errors.push(syn::Error::new(
                relation.span,
                format!(
                    "invalid `relation` `name` `{}`; expected lowercase ASCII snake_case",
                    relation.name
                ),
            ));
        }
        if let RelationKeys::Explicit {
            local_key,
            target_key,
        } = &relation.keys
            && (local_key.is_empty() || local_key.len() != target_key.len())
        {
            errors.push(syn::Error::new(
                relation.span,
                "`relation` `local_key` and `target_key` must have the same number of columns",
            ));
        }
        if seen_relations.contains(&relation.name) {
            errors.push(syn::Error::new(
                relation.span,
                format!("duplicate `relation` `{}`", relation.name),
            ));
        } else {
            seen_relations.push(relation.name.clone());
        }
        if let RelationKeys::Explicit { local_key, .. } = &relation.keys {
            for column in local_key {
                if !is_scalar_column(&columns, column) {
                    errors.push(syn::Error::new(
                        relation.span,
                        format!(
                            "`relation` `{}` `local_key` column `{column}` is not a scalar column",
                            relation.name
                        ),
                    ));
                }
            }
        }
    }
    if let Some(tb) = &tiebreaker {
        let mut seen = Vec::new();
        for column in tb {
            if !is_scalar_column(&columns, column) {
                errors.push(syn::Error::new(
                    input.span(),
                    format!("`tiebreaker` column `{column}` is not a scalar column"),
                ));
            }
            if seen.contains(column) {
                errors.push(syn::Error::new(
                    input.span(),
                    format!("`tiebreaker` repeats column `{column}`"),
                ));
            }
            seen.push(column.clone());
        }
    }

    for trigger in &postgres_trigger_definitions {
        if engine != Some("Postgres")
            && !sqlite_trigger_definitions
                .iter()
                .any(|other| other.table == trigger.table)
        {
            errors.push(syn::Error::new(
                input.span(),
                format!("missing SQLite trigger SQL for table `{}`", trigger.table),
            ));
        }
    }
    for trigger in &sqlite_trigger_definitions {
        if engine != Some("Sqlite")
            && !postgres_trigger_definitions
                .iter()
                .any(|other| other.table == trigger.table)
        {
            errors.push(syn::Error::new(
                input.span(),
                format!(
                    "missing PostgreSQL trigger SQL for table `{}`",
                    trigger.table
                ),
            ));
        }
    }

    combine(errors)?;

    let Some(shape) = shape else {
        unreachable!("missing required annotations are reported as errors");
    };

    Ok(Annotations {
        backend,
        shape,
        primary_key,
        version,
        created_at,
        updated_at,
        write_guards,
        columns,
        foreign_keys,
        triggers,
        postgres_trigger_definitions,
        sqlite_trigger_definitions,
        unique_keys,
        checks,
        indexes,
        tiebreaker,
        query_permissions,
        relations,
    })
}

/// Metadata declared by `#[derive(DbType)]` on a value type.
#[derive(Debug)]
pub struct TypeAnnotations {
    pub pg_type: String,
    pub sqlite_type: String,
    pub pg_default: Option<String>,
    pub sqlite_default: Option<syn::Expr>,
}

/// Parses the struct annotations of a `#[derive(DbType)]` type definition.
pub fn parse_type(input: &DeriveInput) -> syn::Result<TypeAnnotations> {
    let mut errors = Vec::new();

    if !matches!(&input.data, Data::Struct(_)) {
        errors.push(syn::Error::new(
            input.span(),
            "`DbType` can only be derived for structs",
        ));
    }
    if let Data::Struct(data) = &input.data {
        for field in &data.fields {
            for attr in field.attrs.iter().filter(|attr| attr.path().is_ident("db")) {
                errors.push(syn::Error::new(
                    attr.span(),
                    "`DbType` takes its annotations on the struct, not on a field",
                ));
            }
        }
    }

    let mut pg_type = None;
    let mut sqlite_type = None;
    let mut pg_default = None;
    let mut sqlite_default = None;
    for attr in input.attrs.iter().filter(|attr| attr.path().is_ident("db")) {
        let result = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("pgtype") {
                let value: LitStr = meta.value()?.parse()?;
                if value.value().trim().is_empty() {
                    return Err(meta.error("`pgtype` must not be empty"));
                }
                if pg_type.replace(value.value()).is_some() {
                    return Err(meta.error("duplicate `pgtype`"));
                }
            } else if meta.path.is_ident("sqlite_type") {
                let value: LitStr = meta.value()?.parse()?;
                if value.value().trim().is_empty() {
                    return Err(meta.error("`sqlite_type` must not be empty"));
                }
                if sqlite_type.replace(value.value()).is_some() {
                    return Err(meta.error("duplicate `sqlite_type`"));
                }
            } else if meta.path.is_ident("pgdefault") {
                let value: LitStr = meta.value()?.parse()?;
                if value.value().trim().is_empty() {
                    return Err(meta.error("`pgdefault` must not be empty"));
                }

                if pg_default.replace(value.value()).is_some() {
                    return Err(meta.error("duplicate `pgdefault`"));
                }
            } else if meta.path.is_ident("sqlite_default") {
                if sqlite_default
                    .replace(parse_sqlite_default(&meta)?)
                    .is_some()
                {
                    return Err(meta.error("duplicate `sqlite_default`"));
                }
            } else if meta.path.is_ident("default_sql") {
                let (pg, sq) = parse_default_sql(&meta)?;
                if sqlite_default.replace(sq).is_some() {
                    return Err(meta.error("duplicate `sqlite_default`"));
                }
                if pg_default.replace(pg).is_some() {
                    return Err(meta.error("duplicate `pgdefault`"));
                }
            } else {
                return Err(meta.error(
                    "unknown attribute; the struct accepts `pgtype`, `sqlite_type`, `pgdefault`, \
                     `sqlite_default` or `default_sql`",
                ));
            }

            Ok(())
        });

        if let Err(error) = result {
            errors.push(error);
        }
    }

    if pg_type.is_none() {
        errors.push(syn::Error::new(
            input.span(),
            "missing `#[db(pgtype = \"...\")]`",
        ));
    }

    if sqlite_type.is_none() {
        errors.push(syn::Error::new(input.span(), "missing `sqlite_type`"));
    }
    if pg_default.is_some() != sqlite_default.is_some() {
        errors.push(syn::Error::new(
            input.span(),
            "declare both `pgdefault` and `sqlite_default`",
        ));
    }
    combine(errors)?;

    Ok(TypeAnnotations {
        sqlite_type: sqlite_type.unwrap(),
        pg_type: pg_type.expect("a missing `pgtype` is reported as an error"),
        pg_default,
        sqlite_default,
    })
}

/// Parses optional storage overrides on a `#[derive(DbJson)]` struct or enum.
pub fn parse_json_type(input: &DeriveInput) -> syn::Result<TypeAnnotations> {
    let mut errors = Vec::new();

    match &input.data {
        Data::Struct(data) => {
            for field in &data.fields {
                for attr in field.attrs.iter().filter(|attr| attr.path().is_ident("db")) {
                    errors.push(syn::Error::new(
                        attr.span(),
                        "`DbJson` takes its annotations on the type, not on a field",
                    ));
                }
            }
        }
        Data::Enum(data) => {
            for variant in &data.variants {
                for attr in variant
                    .attrs
                    .iter()
                    .filter(|attr| attr.path().is_ident("db"))
                {
                    errors.push(syn::Error::new(
                        attr.span(),
                        "`DbJson` takes its annotations on the type, not on a variant",
                    ));
                }
                for field in &variant.fields {
                    for attr in field.attrs.iter().filter(|attr| attr.path().is_ident("db")) {
                        errors.push(syn::Error::new(
                            attr.span(),
                            "`DbJson` takes its annotations on the type, not on a field",
                        ));
                    }
                }
            }
        }
        Data::Union(_) => {
            errors.push(syn::Error::new(
                input.span(),
                "`DbJson` can only be derived for structs and enums",
            ));
        }
    }

    let mut pg_type = None;
    let mut sqlite_type = None;
    let mut pg_default = None;
    let mut sqlite_default = None;
    for attr in input.attrs.iter().filter(|attr| attr.path().is_ident("db")) {
        let result = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("pgtype") {
                let value: LitStr = meta.value()?.parse()?;
                if value.value().trim().is_empty() {
                    return Err(meta.error("`pgtype` must not be empty"));
                }
                if pg_type.replace(value.value()).is_some() {
                    return Err(meta.error("duplicate `pgtype`"));
                }
            } else if meta.path.is_ident("sqlite_type") {
                let value: LitStr = meta.value()?.parse()?;
                if value.value().trim().is_empty() {
                    return Err(meta.error("`sqlite_type` must not be empty"));
                }
                if sqlite_type.replace(value.value()).is_some() {
                    return Err(meta.error("duplicate `sqlite_type`"));
                }
            } else if meta.path.is_ident("pgdefault") {
                let value: LitStr = meta.value()?.parse()?;
                if value.value().trim().is_empty() {
                    return Err(meta.error("`pgdefault` must not be empty"));
                }
                if pg_default.replace(value.value()).is_some() {
                    return Err(meta.error("duplicate `pgdefault`"));
                }
            } else if meta.path.is_ident("sqlite_default") {
                if sqlite_default
                    .replace(parse_sqlite_default(&meta)?)
                    .is_some()
                {
                    return Err(meta.error("duplicate `sqlite_default`"));
                }
            } else if meta.path.is_ident("default_sql") {
                let (pg, sq) = parse_default_sql(&meta)?;
                if sqlite_default.replace(sq).is_some() {
                    return Err(meta.error("duplicate `sqlite_default`"));
                }
                if pg_default.replace(pg).is_some() {
                    return Err(meta.error("duplicate `pgdefault`"));
                }
            } else {
                return Err(meta.error(
                    "unknown attribute; `DbJson` accepts `pgtype`, `sqlite_type`, `pgdefault`, \
                     `sqlite_default`, or `default_sql`",
                ));
            }

            Ok(())
        });

        if let Err(error) = result {
            errors.push(error);
        }
    }

    if pg_default.is_some() != sqlite_default.is_some() {
        errors.push(syn::Error::new(
            input.span(),
            "declare both `pgdefault` and `sqlite_default`",
        ));
    }
    combine(errors)?;

    Ok(TypeAnnotations {
        pg_type: pg_type.unwrap_or_else(|| "jsonb".to_owned()),
        sqlite_type: sqlite_type.unwrap_or_else(|| "text".to_owned()),
        pg_default,
        sqlite_default,
    })
}

pub fn add_permission(query_permissions: &mut Vec<String>, item: &LitStr) -> syn::Result<()> {
    let perm = item.value();
    let valid = !perm.chars().any(char::is_whitespace)
        && perm == perm.to_lowercase()
        && match perm.split_once(':') {
            Some((scope, action)) => {
                !scope.is_empty() && !action.is_empty() && !action.contains(':')
            }
            None => false,
        };
    if !valid {
        return Err(syn::Error::new(
            item.span(),
            format!(
                "invalid `query_permission` `{perm}`; expected lowercase `scope:action` with no \
                 whitespace"
            ),
        ));
    }
    if query_permissions.contains(&perm) {
        return Err(syn::Error::new(
            item.span(),
            format!("duplicate `query_permission` `{perm}`"),
        ));
    }
    query_permissions.push(perm);
    Ok(())
}

fn model_attributes(
    model: &mut ModelInput,
    engine: Option<&str>,
    attrs: &[Attribute],
    span: proc_macro2::Span,
    errors: &mut Vec<syn::Error>,
) {
    let ModelInput {
        shape,
        triggers,
        sqlite_triggers,
        unique_keys,
        checks,
        indexes,
        tiebreaker,
        query_permissions,
        relations,
        ..
    } = model;
    for attr in attrs.iter().filter(|attr| attr.path().is_ident("db")) {
        let result = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("table") {
                let value: LitStr = meta.value()?.parse()?;
                if shape.is_some() {
                    return Err(meta.error(shape_conflict(shape, "table")));
                }
                *shape = Some(Shape::Table(value.value()));
            } else if meta.path.is_ident("subquery") {
                let sql = parse_dialect_sql(&meta, engine, "subquery", None)?;
                if shape.is_some() {
                    return Err(meta.error(shape_conflict(shape, "subquery")));
                }
                *shape = Some(Shape::SubQuery(sql));
            } else if meta.path.is_ident("fragment") {
                if shape.is_some() {
                    return Err(meta.error(shape_conflict(shape, "fragment")));
                }
                *shape = Some(Shape::Fragment);
            } else if meta.path.is_ident("pg_trigger") {
                triggers.push(TriggerSpec::parse(meta, false)?.postgres()?);
            } else if meta.path.is_ident("sqlite_trigger") {
                sqlite_triggers.push(TriggerSpec::parse(meta, true)?.sqlite()?);
            } else if meta.path.is_ident("unique") {
                let mut columns = None;
                meta.parse_nested_meta(|option| {
                    if !option.path.is_ident("columns") {
                        return Err(option.error(
                            "unknown `unique` option; the struct form accepts `columns = [...]`",
                        ));
                    }
                    if columns.is_some() {
                        return Err(option.error("duplicate `unique` columns"));
                    }
                    columns = Some(parse_key_list(option.value()?)?);
                    Ok(())
                })?;
                let Some(columns) = columns else {
                    return Err(
                        meta.error("the struct form of `unique` requires `columns = [...]`")
                    );
                };
                unique_keys.push(columns);
            } else if meta.path.is_ident("check") {
                let mut name = None;
                let expression = parse_dialect_sql(&meta, engine, "check", Some(&mut name))?;
                let name = name.ok_or_else(|| meta.error("`check` requires `name`"))?;
                checks.push(CheckAnnotation {
                    name: Some(name),
                    expression,
                });
            } else if meta.path.is_ident("index") {
                indexes.push(parse_index(meta)?);
            } else if meta.path.is_ident("tiebreaker") {
                if tiebreaker.is_some() {
                    return Err(meta.error("duplicate `tiebreaker`"));
                }
                *tiebreaker = Some(parse_key_list(meta.value()?)?);
            } else if meta.path.is_ident("query_permission") {
                let content;
                syn::parenthesized!(content in meta.input);
                let items =
                    syn::punctuated::Punctuated::<LitStr, syn::Token![,]>::parse_terminated(
                        &content,
                    )?;
                if items.is_empty() {
                    return Err(meta.error("`query_permission` requires at least one permission"));
                }
                for item in items {
                    add_permission(query_permissions, &item)?;
                }
            } else if meta.path.is_ident("relation") {
                relations.push(parse_relation(meta)?);
            } else {
                return Err(meta.error(
                    "unknown attribute; the struct accepts `table`, `subquery`, `fragment`, \
                     `pg_trigger`, `unique`, `check`, `index`, `tiebreaker`, `query_permission` \
                     or `relation`",
                ));
            }

            Ok(())
        });

        if let Err(error) = result {
            errors.push(error);
        }
    }

    if let Some(Shape::Table(name)) = shape
        && name.trim().is_empty()
    {
        errors.push(syn::Error::new(span, "`table` must not be empty"));
    }
    if let Some(Shape::Table(name)) = shape
        && engine != Some("Sqlite")
        && let Some((schema, table)) = name.split_once('.')
        && (schema.trim().is_empty() || table.trim().is_empty() || table.contains('.'))
    {
        errors.push(syn::Error::new(span, "expected `table` or `schema.table`"));
    }
    if let Some(Shape::SubQuery(sql)) = shape {
        if (engine != Some("Sqlite") && sql[0].trim().is_empty())
            || (engine != Some("Postgres") && sql[1].trim().is_empty())
        {
            errors.push(syn::Error::new(span, "`subquery` must not be empty"));
        }
        if sql.iter().any(|q| q.trim_end().ends_with(';')) {
            errors.push(syn::Error::new(
                span,
                "`subquery` must not end with a semicolon",
            ));
        }
    }
    if shape.is_none() {
        errors.push(syn::Error::new(
            span,
            "missing `#[db(table = \"...\")]`, `#[db(subquery(...))]` or `#[db(fragment)]`",
        ));
    }
}

/// The error for a repeated or a conflicting shape annotation.
fn shape_conflict(shape: &Option<Shape>, attribute: &str) -> String {
    match (shape, attribute) {
        (Some(Shape::Table(_)), "table") => "duplicate `table`".to_owned(),
        (Some(Shape::SubQuery(_)), "subquery") => "duplicate `subquery`".to_owned(),
        (Some(Shape::Fragment), "fragment") => "duplicate `#[db(fragment)]`".to_owned(),
        _ => "`table`, `subquery` and `fragment` are mutually exclusive".to_owned(),
    }
}

impl FieldAnnotations {
    pub fn add_operator(&mut self, operator: &syn::Path) -> syn::Result<()> {
        let Some((_, filter)) = FILTER_OPERATORS
            .iter()
            .find(|(name, _)| operator.is_ident(name))
        else {
            return Err(syn::Error::new_spanned(
                operator,
                "unknown query operator; expected `eq`, `neq`, `gt`, `gte`, `lt`, `lte`, `like`, \
                 `ilike`, `not_like`, `not_ilike`, `starts_with`, `ends_with`, `not_starts_with`, \
                 `not_ends_with`, `any`, `not_any`, `contains`, `not_contains`, `overlaps`, \
                 `not_overlaps`, `contains_all`, `not_contains_all`, `is_null`, `is_not_null`, \
                 `between` or `not_between`",
            ));
        };

        if self.query_ops.contains(filter) {
            return Err(syn::Error::new_spanned(
                operator,
                "duplicate query operator",
            ));
        }

        self.query_ops.push(*filter);

        Ok(())
    }
}

fn field_annotations(
    field: &Field,
    engine: Option<&str>,
    annotations: &mut FieldAnnotations,
    errors: &mut Vec<syn::Error>,
) {
    for attr in field.attrs.iter().filter(|attr| attr.path().is_ident("db")) {
        let mut seen = 0;

        let result = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("pgtype") {
                let value: LitStr = meta.value()?.parse()?;
                if annotations.pg_type.replace(value.value()).is_some() {
                    return Err(meta.error("duplicate `pgtype`"));
                }
            } else if meta.path.is_ident("sqlite_type") {
                let value: LitStr = meta.value()?.parse()?;
                if annotations.sqlite_type.replace(value.value()).is_some() {
                    return Err(meta.error("duplicate `sqlite_type`"));
                }
            } else if meta.path.is_ident("sqlite_default") {
                if annotations
                    .sqlite_default
                    .replace(parse_sqlite_default(&meta)?)
                    .is_some()
                {
                    return Err(meta.error("duplicate `sqlite_default`"));
                }
            } else if meta.path.is_ident("default_sql") {
                let (pg, sq) = parse_default_sql(&meta)?;
                if annotations.sqlite_default.replace(sq).is_some() {
                    return Err(meta.error("duplicate `sqlite_default`"));
                }
                if annotations
                    .pg_default
                    .replace(FieldDefault::Declared(pg))
                    .is_some()
                {
                    return Err(meta.error("duplicate `pgdefault`"));
                }
            } else if meta.path.is_ident("pgdefault") {
                if annotations.pg_default.is_some() {
                    return Err(meta.error("duplicate `pgdefault`"));
                }
                if !meta.input.peek(syn::Token![=]) {
                    return Err(meta.error(
                        "bare `pgdefault` is not supported; omit it for no default or use \
                         `pgdefault = inherit`",
                    ));
                }

                let input = meta.value()?;
                if input.peek(LitStr) {
                    let value: LitStr = input.parse()?;

                    annotations.pg_default = Some(FieldDefault::Declared(value.value()));
                } else {
                    let value: Ident = input.parse().map_err(|_| {
                        input.error("expected `inherit` or a string literal after `pgdefault =`")
                    })?;
                    if value == "inherit" {
                        annotations.pg_default = Some(FieldDefault::Inherit);
                    } else {
                        return Err(syn::Error::new(
                            value.span(),
                            "expected `inherit` or a string literal after `pgdefault =`",
                        ));
                    }
                }
            } else if meta.path.is_ident("query_ops") {
                meta.parse_nested_meta(|operator| {
                    annotations.add_operator(&operator.path)?;
                    Ok(())
                })?;
            } else if meta.path.is_ident("flatten") {
                if annotations.flatten {
                    return Err(meta.error("duplicate `flatten`"));
                }
                annotations.flatten = true;
            } else if meta.path.is_ident("orderable") {
                if annotations.orderable {
                    return Err(meta.error("duplicate `orderable`"));
                }
                annotations.orderable = true;
            } else if meta.path.is_ident("generated") {
                if annotations
                    .generated
                    .replace(parse_dialect_sql(&meta, engine, "generated", None)?)
                    .is_some()
                {
                    return Err(meta.error("duplicate `generated`"));
                }
            } else if meta.path.is_ident("auto_increment") {
                if annotations.auto_increment.is_some() {
                    return Err(meta.error("duplicate `auto_increment`"));
                }
                if !meta.input.peek(syn::Token![=]) {
                    return Err(meta.error(
                        "bare `auto_increment` is not supported; use `auto_increment = \
                         by_default` or `auto_increment = always`",
                    ));
                }

                let input = meta.value()?;
                let value: Ident = input.parse().map_err(|_| {
                    input.error("expected `by_default` or `always` after `auto_increment =`")
                })?;
                if value == "by_default" {
                    annotations.auto_increment = Some(AutoIncrement::ByDefault);
                } else if value == "always" {
                    annotations.auto_increment = Some(AutoIncrement::Always);
                } else {
                    return Err(syn::Error::new(
                        value.span(),
                        "expected `by_default` or `always` after `auto_increment =`",
                    ));
                }
            } else if meta.path.is_ident("unique") {
                if annotations.unique {
                    return Err(meta.error("duplicate `unique`"));
                }
                annotations.unique = true;
            } else if meta.path.is_ident("foreign_key") {
                if annotations.foreign_key.is_some() {
                    return Err(meta.error("duplicate `foreign_key`"));
                }
                let mut table = None;
                let mut column = None;
                let mut scope = None;
                let mut on_delete = None;
                let mut on_update = None;
                meta.parse_nested_meta(|option| {
                    if option.path.is_ident("table") {
                        let value: LitStr = option.value()?.parse()?;
                        if table.replace(value.value()).is_some() {
                            return Err(option.error("duplicate `table`"));
                        }
                    } else if option.path.is_ident("column") {
                        let value: LitStr = option.value()?.parse()?;
                        if column.replace(value.value()).is_some() {
                            return Err(option.error("duplicate `column`"));
                        }
                    } else if option.path.is_ident("scope") {
                        let value: LitStr = option.value()?.parse()?;
                        if scope.replace(value.value()).is_some() {
                            return Err(option.error("duplicate `scope`"));
                        }
                    } else if option.path.is_ident("on_delete") {
                        let value: Ident = option.value()?.parse()?;
                        let action = parse_foreign_key_action(&value)?;
                        if on_delete.replace(action).is_some() {
                            return Err(option.error("duplicate `on_delete`"));
                        }
                    } else if option.path.is_ident("on_update") {
                        let value: Ident = option.value()?.parse()?;
                        let action = parse_foreign_key_action(&value)?;
                        if on_update.replace(action).is_some() {
                            return Err(option.error("duplicate `on_update`"));
                        }
                    } else {
                        return Err(option.error(
                            "unknown `foreign_key` option; expected `table`, `column`, `scope`, \
                             `on_delete` or `on_update`",
                        ));
                    }

                    Ok(())
                })?;

                let Some(table) = table else {
                    return Err(meta.error("`foreign_key` requires `table = \"...\"`"));
                };
                let Some(column) = column else {
                    return Err(meta.error("`foreign_key` requires `column = \"...\"`"));
                };
                annotations.foreign_key = Some(ForeignKeyAnnotation {
                    table,
                    column,
                    scope,
                    on_delete: on_delete.unwrap_or(ForeignKeyAction::NoAction),
                    on_update: on_update.unwrap_or(ForeignKeyAction::NoAction),
                });
            } else if meta.path.is_ident("column") {
                let value: LitStr = meta.value()?.parse()?;
                if value.value().is_empty() || annotations.column.replace(value.value()).is_some() {
                    return Err(meta.error("expected a single nonempty column name"));
                }
            } else if meta.path.is_ident("readonly") {
                if annotations.readonly {
                    return Err(meta.error("duplicate `readonly`"));
                }
                annotations.readonly = true;
            } else if meta.path.is_ident("pg_trigger") {
                annotations
                    .triggers
                    .push(TriggerSpec::parse(meta, false)?.postgres()?);
            } else {
                let Some((_, role)) = ROLES.iter().find(|(name, _)| meta.path.is_ident(name))
                else {
                    return Err(meta.error(
                        "unknown attribute; expected `primary_key`, `version`, `created_at`, \
                         `updated_at`, `write_guard`, `flatten`, `pgtype`, `sqlite_type`, \
                         `pgdefault`, `sqlite_default`, `default_sql`, `auto_increment`, \
                         `query_ops`, `orderable`, `readonly`, `column` or `pg_trigger`",
                    ));
                };

                annotations.roles.push(*role);
            }

            seen += 1;

            Ok(())
        });

        match result {
            Ok(()) if seen == 0 => {
                errors.push(syn::Error::new(attr.span(), "empty `#[db]` attribute"))
            }
            Ok(()) => {}
            Err(error) => errors.push(error),
        }
    }
}

fn parse_sqlite_default(meta: &syn::meta::ParseNestedMeta<'_>) -> syn::Result<syn::Expr> {
    let sql: syn::Expr = meta.value()?.parse()?;
    validate_sqlite_default(&sql)?;
    Ok(sql)
}

fn validate_sqlite_default(sql: &syn::Expr) -> syn::Result<()> {
    match sql {
        syn::Expr::Path(_) => Ok(()),
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(s),
            ..
        }) if !s.value().trim().is_empty() => Ok(()),
        _ => Err(syn::Error::new_spanned(
            sql,
            "expected a SQLite default string or constant",
        )),
    }
}

fn parse_default_sql(meta: &syn::meta::ParseNestedMeta<'_>) -> syn::Result<(String, syn::Expr)> {
    let mut postgres = None;
    let mut sqlite = None;
    meta.parse_nested_meta(|option| {
        if option.path.is_ident("postgres") {
            let sql: LitStr = option.value()?.parse()?;
            if sql.value().trim().is_empty() || postgres.replace(sql.value()).is_some() {
                return Err(option.error("expected one non-empty PostgreSQL default"));
            }
        } else if option.path.is_ident("sqlite") {
            let sql = parse_sqlite_default(&option)?;
            if sqlite.replace(sql).is_some() {
                return Err(option.error("duplicate SQLite default"));
            }
        } else {
            return Err(option.error("expected `postgres` or `sqlite`"));
        }
        Ok(())
    })?;
    match (postgres, sqlite) {
        (Some(pg), Some(sq)) => Ok((pg, sq)),
        _ => Err(meta.error("`default_sql` requires both `postgres` and `sqlite`")),
    }
}

fn parse_dialect_sql(
    meta: &syn::meta::ParseNestedMeta<'_>,
    engine: Option<&str>,
    kind: &str,
    mut name: Option<&mut Option<LitStr>>,
) -> syn::Result<[String; 2]> {
    let mut postgres = None;
    let mut sqlite = None;
    meta.parse_nested_meta(|option| {
        if option.path.is_ident("name")
            && let Some(slot) = name.as_deref_mut()
        {
            if slot.replace(option.value()?.parse()?).is_some() {
                return Err(option.error("duplicate `name`"));
            }
            return Ok(());
        }
        let slot = if option.path.is_ident("postgres") {
            &mut postgres
        } else if option.path.is_ident("sqlite") {
            &mut sqlite
        } else {
            return Err(option.error("expected `postgres` or `sqlite`"));
        };
        let sql: LitStr = option.value()?.parse()?;
        if sql.value().trim().is_empty() {
            return Err(option.error(format!("`{kind}` must not be empty")));
        }
        if slot.replace(sql.value()).is_some() {
            return Err(option.error("duplicate SQL dialect"));
        }
        Ok(())
    })?;
    match (postgres, sqlite) {
        (Some(pg), Some(sq)) => Ok([pg, sq]),
        (Some(pg), None) if engine == Some("Postgres") => Ok([pg, String::new()]),
        (None, Some(sq)) if engine == Some("Sqlite") => Ok([String::new(), sq]),
        _ => Err(meta.error(format!("`{kind}` requires both `postgres` and `sqlite`"))),
    }
}

#[derive(Default)]
pub struct TriggerSpec {
    pub name: Option<LitStr>,
    pub table: Option<LitStr>,
    pub timing: Option<Ident>,
    pub events: Option<Vec<Ident>>,
    pub level: Option<Ident>,
    pub update_of: Option<Vec<String>>,
    pub condition: Option<LitStr>,
    pub function: Option<LitStr>,
    pub language: Option<LitStr>,
    pub body: Option<LitStr>,
}

impl TriggerSpec {
    fn parse(meta: syn::meta::ParseNestedMeta<'_>, sqlite: bool) -> syn::Result<Self> {
        let mut spec = Self::default();
        if !sqlite && meta.input.peek(syn::Token![=]) {
            spec.name = Some(meta.value()?.parse()?);
            return Ok(spec);
        }
        meta.parse_nested_meta(|option| {
            let key = option.path.require_ident()?.to_string();
            let duplicate = match key.as_str() {
                "name" => spec.name.replace(option.value()?.parse()?).is_some(),
                "on" => spec.table.replace(option.value()?.parse()?).is_some(),
                "timing" => spec.timing.replace(option.value()?.parse()?).is_some(),
                "events" => {
                    let mut events = Vec::new();
                    option.parse_nested_meta(|event| {
                        events.push(event.path.require_ident()?.clone());
                        Ok(())
                    })?;
                    spec.events.replace(events).is_some()
                }
                "condition" => spec.condition.replace(option.value()?.parse()?).is_some(),
                "body" => spec.body.replace(option.value()?.parse()?).is_some(),
                "update_of" if sqlite => spec
                    .update_of
                    .replace(parse_key_list(option.value()?)?)
                    .is_some(),
                "level" if !sqlite => spec.level.replace(option.value()?.parse()?).is_some(),
                "function" if !sqlite => spec.function.replace(option.value()?.parse()?).is_some(),
                "language" if !sqlite => spec.language.replace(option.value()?.parse()?).is_some(),
                _ => return Err(option.error(format!("unknown trigger option `{key}`"))),
            };
            if duplicate {
                return Err(option.error(format!("duplicate `{key}`")));
            }
            Ok(())
        })?;
        Ok(spec)
    }

    fn validate(&self, sqlite: bool) -> syn::Result<(TriggerTiming, Vec<TriggerEvent>, String)> {
        let span = self.name.span();
        let timing = match &self.timing {
            Some(t) if t == "before" => TriggerTiming::Before,
            Some(t) if t == "after" => TriggerTiming::After,
            _ => {
                return Err(syn::Error::new(
                    span,
                    "trigger requires `timing = before` or `timing = after`",
                ));
            }
        };
        let mut events = Vec::new();
        for event in self.events.iter().flatten() {
            let parsed = match event.to_string().as_str() {
                "insert" => TriggerEvent::Insert,
                "update" => TriggerEvent::Update,
                "delete" => TriggerEvent::Delete,
                "truncate" if !sqlite => TriggerEvent::Truncate,
                _ => return Err(syn::Error::new(event.span(), "unknown trigger event")),
            };
            if events.contains(&parsed) {
                return Err(syn::Error::new(event.span(), "duplicate trigger event"));
            }
            events.push(parsed);
        }
        if events.is_empty() {
            return Err(syn::Error::new(span, "trigger requires `events(...)`"));
        }
        events.sort();
        let body = self
            .body
            .as_ref()
            .map(|value| dedent_body(&value.value()))
            .unwrap_or_default();
        if body.is_empty() {
            return Err(syn::Error::new(span, "trigger requires a nonempty `body`"));
        }
        Ok((timing, events, body))
    }

    pub fn sqlite(self) -> syn::Result<SqliteTriggerInput> {
        let (timing, events, body) = self.validate(true)?;
        Ok(SqliteTriggerInput {
            name: trigger_string(self.name, "name")?.ok_or_else(|| {
                syn::Error::new(proc_macro2::Span::call_site(), "missing trigger name")
            })?,
            table: trigger_string(self.table, "on")?,
            timing,
            events,
            body,
            condition: trigger_string(self.condition, "condition")?,
            update_of: self.update_of.unwrap_or_default(),
        })
    }

    pub fn postgres(self) -> syn::Result<TriggerInput> {
        let span = self.name.span();
        let definition = if self.body.is_some() {
            let (timing, events, body) = self.validate(false)?;
            let level = match &self.level {
                None => TriggerLevel::Row,
                Some(t) if t == "row" => TriggerLevel::Row,
                Some(t) if t == "statement" => TriggerLevel::Statement,
                Some(t) => {
                    return Err(syn::Error::new(
                        t.span(),
                        "expected `row` or `statement` after `level =`",
                    ));
                }
            };
            if level == TriggerLevel::Statement && self.condition.is_some() {
                return Err(syn::Error::new(
                    span,
                    "`condition` is only legal on a row-level trigger",
                ));
            }
            if events.contains(&TriggerEvent::Truncate) && level == TriggerLevel::Row {
                return Err(syn::Error::new(
                    span,
                    "`truncate` requires `level = statement`",
                ));
            }
            Some(TriggerDefinitionInput {
                timing,
                events,
                level,
                body,
                condition: trigger_string(self.condition, "condition")?,
                function: trigger_string(self.function, "function")?,
                language: trigger_string(self.language, "language")?
                    .unwrap_or_else(|| "plpgsql".to_owned()),
            })
        } else {
            if self.timing.is_some()
                || self.events.is_some()
                || self.level.is_some()
                || self.condition.is_some()
                || self.function.is_some()
                || self.language.is_some()
            {
                return Err(syn::Error::new(
                    span,
                    "a `pg_trigger` without `body` is a reference; it accepts only `name` and `on`",
                ));
            }
            None
        };
        Ok(TriggerInput {
            name: trigger_string(self.name, "name")?
                .ok_or_else(|| syn::Error::new(span, "missing trigger name"))?,
            table: trigger_string(self.table, "on")?,
            definition,
            span,
        })
    }
}

fn trigger_string(value: Option<LitStr>, key: &str) -> syn::Result<Option<String>> {
    if let Some(value) = value {
        if value.value().is_empty() {
            return Err(syn::Error::new(
                value.span(),
                format!("`{key}` must not be empty"),
            ));
        }
        return Ok(Some(value.value()));
    }
    Ok(None)
}

fn resolve_triggers(
    inputs: Vec<TriggerInput>,
    model_table: &str,
    triggers: &mut Vec<TriggerRef>,
    definitions: &mut Vec<PostgresTriggerDefinition>,
    errors: &mut Vec<syn::Error>,
) -> Vec<TriggerRef> {
    let mut field_refs = Vec::new();

    for input in inputs {
        let TriggerInput {
            name,
            table,
            definition,
            span,
        } = input;
        let table = table.unwrap_or_else(|| model_table.to_owned());
        let reference = TriggerRef {
            name: name.clone(),
            table: table.clone(),
        };

        if !triggers
            .iter()
            .any(|existing| existing.name == reference.name && existing.table == reference.table)
        {
            triggers.push(reference.clone());
        }
        if !field_refs.iter().any(|existing: &TriggerRef| {
            existing.name == reference.name && existing.table == reference.table
        }) {
            field_refs.push(reference);
        }

        let Some(definition) = definition else {
            continue;
        };
        let resolved = PostgresTriggerDefinition {
            function: definition.function.unwrap_or_else(|| name.clone()),
            name,
            table,
            timing: definition.timing,
            events: definition.events,
            level: definition.level,
            condition: definition.condition,
            language: definition.language,
            body: definition.body,
        };

        match definitions
            .iter()
            .find(|existing| existing.name == resolved.name && existing.table == resolved.table)
        {
            Some(existing) if existing != &resolved => errors.push(syn::Error::new(
                span,
                format!(
                    "conflicting `pg_trigger` definitions for `{}` on table `{}`",
                    resolved.name, resolved.table,
                ),
            )),
            Some(_) => {}
            None => definitions.push(resolved),
        }
    }

    field_refs
}

pub fn parse_foreign_key_action(value: &Ident) -> syn::Result<ForeignKeyAction> {
    match value.to_string().as_str() {
        "no_action" => Ok(ForeignKeyAction::NoAction),
        "restrict" => Ok(ForeignKeyAction::Restrict),
        "cascade" => Ok(ForeignKeyAction::Cascade),
        "set_null" => Ok(ForeignKeyAction::SetNull),
        "set_default" => Ok(ForeignKeyAction::SetDefault),
        _ => Err(syn::Error::new(
            value.span(),
            "expected `no_action`, `restrict`, `cascade`, `set_null` or `set_default`",
        )),
    }
}

fn parse_index(meta: syn::meta::ParseNestedMeta<'_>) -> syn::Result<IndexInput> {
    let span = meta.path.span();
    let mut name = None;
    let mut columns = None;

    meta.parse_nested_meta(|option| {
        if option.path.is_ident("columns") {
            if columns.is_some() {
                return Err(option.error("duplicate `columns`"));
            }
            columns = Some(parse_key_list(option.value()?)?);
        } else if option.path.is_ident("name") {
            let value: LitStr = option.value()?.parse()?;
            let value = value.value();
            if value.is_empty() {
                return Err(option.error("`name` must not be empty"));
            }
            if name.replace(value).is_some() {
                return Err(option.error("duplicate `name`"));
            }
        } else {
            return Err(option.error("unknown `index` option; expected `columns` or `name`"));
        }

        Ok(())
    })?;

    let Some(columns) = columns else {
        return Err(meta.error("`index` requires `columns = [...]`"));
    };

    Ok(IndexInput {
        name,
        columns,
        span,
    })
}

fn resolve_indexes(
    inputs: Vec<IndexInput>,
    model_table: &str,
    columns: &[Column],
    errors: &mut Vec<syn::Error>,
) -> Vec<IndexAnnotation> {
    let mut indexes: Vec<IndexAnnotation> = Vec::new();

    for input in inputs {
        let IndexInput {
            name,
            columns: index_columns,
            span,
        } = input;
        if name.as_deref() == Some("") {
            errors.push(syn::Error::new(span, "`name` must not be empty"));
        }
        let mut seen = Vec::new();
        for column in &index_columns {
            if !is_scalar_column(columns, column) {
                errors.push(syn::Error::new(
                    span,
                    format!("`index` column `{column}` is not a scalar column"),
                ));
            }
            if seen.contains(column) {
                errors.push(syn::Error::new(
                    span,
                    format!("`index` repeats column `{column}`"),
                ));
            }
            seen.push(column.clone());
        }

        let (name, sqlite_name) = match name {
            Some(name) => (name.clone(), name),
            None => {
                let table = model_table.rsplit('.').next().unwrap();
                let suffix = index_columns.join("_");
                (
                    format!("{table}_{suffix}_idx"),
                    format!("{model_table}_{suffix}_idx"),
                )
            }
        };
        if indexes
            .iter()
            .any(|existing| existing.name == name || existing.columns == index_columns)
        {
            errors.push(syn::Error::new(span, "duplicate `index`"));
        }

        indexes.push(IndexAnnotation {
            name,
            sqlite_name,
            columns: index_columns,
        });
    }

    indexes
}

fn check_field_type(role: Role, field: &Field, errors: &mut Vec<syn::Error>) {
    let name = match role {
        Role::PrimaryKey => "primary_key",
        Role::Version => "version",
        Role::CreatedAt => "created_at",
        Role::UpdatedAt => "updated_at",
        Role::WriteGuard => "write_guard",
    };

    if role != Role::WriteGuard && is(&field.ty, "Option") {
        errors.push(syn::Error::new(
            field.ty.span(),
            format!("`#[db({name})]` field must not be `Option`"),
        ));
    }

    match role {
        Role::Version if !is(&field.ty, "i64") => errors.push(syn::Error::new(
            field.ty.span(),
            "`#[db(version)]` field must be `i64`",
        )),
        Role::CreatedAt | Role::UpdatedAt if !is(&field.ty, "DateTime") => {
            errors.push(syn::Error::new(
                field.ty.span(),
                format!("`#[db({name})]` field must be a `DateTime`"),
            ));
        }
        _ => {}
    }
}

/// Returns the single field with `role`, reporting every extra occurrence.
fn unique(
    roles: &[(Role, Ident, Type)],
    role: Role,
    errors: &mut Vec<syn::Error>,
) -> Option<Ident> {
    let mut found = roles.iter().filter(|(found, _, _)| *found == role);
    let first = found.next()?.1.clone();

    for (_, duplicate, _) in found {
        errors.push(syn::Error::new(
            duplicate.span(),
            "duplicate `#[db(...)]` role",
        ));
    }

    Some(first)
}

fn is(ty: &Type, name: &str) -> bool {
    let Type::Path(path) = ty else {
        return false;
    };
    let Some(segment) = path.path.segments.last() else {
        return false;
    };

    segment.ident == name
}

/// A field or column name without a raw-identifier prefix.
pub fn plain_name(name: &Ident) -> String {
    name.to_string().trim_start_matches("r#").to_owned()
}

fn is_snake_case_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn parse_relation(meta: syn::meta::ParseNestedMeta<'_>) -> syn::Result<RelationAnnotation> {
    let span = meta.path.span();
    let mut name: Option<String> = None;
    let mut target: Option<syn::TypePath> = None;
    let mut cardinality: Option<RelationCardinality> = None;
    let mut local_key: Option<Vec<String>> = None;
    let mut target_key: Option<Vec<String>> = None;
    let mut inverse: Option<syn::ExprPath> = None;
    let mut includable: Option<bool> = None;

    meta.parse_nested_meta(|option| {
        if option.path.is_ident("name") {
            if name.is_some() {
                return Err(option.error("duplicate `relation` `name`"));
            }
            let value: LitStr = option.value()?.parse()?;
            let s = value.value();
            name = Some(s);
        } else if option.path.is_ident("target") {
            if target.is_some() {
                return Err(option.error("duplicate `relation` `target`"));
            }
            target = Some(option.value()?.parse()?);
        } else if option.path.is_ident("cardinality") {
            if cardinality.is_some() {
                return Err(option.error("duplicate `relation` `cardinality`"));
            }
            let ident: Ident = option.value()?.parse()?;
            let parsed = match ident.to_string().as_str() {
                "one" => RelationCardinality::One,
                "optional_one" => RelationCardinality::OptionalOne,
                "many" => RelationCardinality::Many,
                other => {
                    return Err(syn::Error::new(
                        ident.span(),
                        format!(
                            "invalid `relation` `cardinality` `{other}`; expected `one`, \
                             `optional_one` or `many`"
                        ),
                    ));
                }
            };
            cardinality = Some(parsed);
        } else if option.path.is_ident("local_key") {
            if local_key.is_some() {
                return Err(option.error("duplicate `relation` `local_key`"));
            }
            local_key = Some(parse_key_list(option.value()?)?);
        } else if option.path.is_ident("target_key") {
            if target_key.is_some() {
                return Err(option.error("duplicate `relation` `target_key`"));
            }
            target_key = Some(parse_key_list(option.value()?)?);
        } else if option.path.is_ident("inverse") {
            if inverse.is_some() {
                return Err(option.error("duplicate `relation` `inverse`"));
            }
            inverse = Some(option.value()?.parse()?);
        } else if option.path.is_ident("includable") {
            if includable.is_some() {
                return Err(option.error("duplicate `relation` `includable`"));
            }
            let value: syn::LitBool = option.value()?.parse()?;
            includable = Some(value.value);
        } else {
            return Err(option.error(
                "unknown `relation` option; expected `name`, `target`, `cardinality`, \
                 `local_key`, `target_key`, `inverse` or `includable`",
            ));
        }
        Ok(())
    })?;

    let name = name.ok_or_else(|| meta.error("`relation` requires `name = \"...\"`"))?;
    let target = target.ok_or_else(|| meta.error("`relation` requires `target = ...`"))?;
    let cardinality =
        cardinality.ok_or_else(|| meta.error("`relation` requires `cardinality = ...`"))?;

    let keys = match (inverse, local_key, target_key) {
        (Some(_), Some(_), _) | (Some(_), _, Some(_)) => {
            return Err(
                meta.error("`relation` cannot combine `inverse` with `local_key` or `target_key`")
            );
        }
        (Some(path), None, None) => RelationKeys::Inverse(path),
        (None, Some(local), Some(target_cols)) => RelationKeys::Explicit {
            local_key: local,
            target_key: target_cols,
        },
        (None, Some(_), None) | (None, None, Some(_)) => {
            return Err(meta.error("`relation` requires both `local_key` and `target_key`"));
        }
        (None, None, None) => {
            return Err(meta.error(
                "`relation` requires either `inverse = ...` or both `local_key` and `target_key`",
            ));
        }
    };

    Ok(RelationAnnotation {
        name,
        target,
        cardinality,
        keys,
        includable: includable.unwrap_or(true),
        span,
    })
}

fn sql_name(columns: &[Column], field: &Ident) -> String {
    columns
        .iter()
        .find_map(|column| match column {
            Column::Scalar { name, sql_name, .. } if name == field => Some(sql_name.clone()),
            _ => None,
        })
        .unwrap_or_else(|| plain_name(field))
}

impl Annotations {
    pub fn sql_name(&self, field: &Ident) -> String {
        sql_name(&self.columns, field)
    }
}

fn is_scalar_column(columns: &[Column], name: &str) -> bool {
    columns.iter().any(|column| match column {
        Column::Scalar { sql_name, .. } => sql_name == name,
        Column::Flattened { .. } => false,
    })
}

/// One identifier or a bracketed, comma-separated identifier list, as used by relation keys and unique keys.
fn parse_key_list(input: syn::parse::ParseStream) -> syn::Result<Vec<String>> {
    let mut keys = Vec::new();

    if input.peek(syn::token::Bracket) {
        let content;
        syn::bracketed!(content in input);
        while !content.is_empty() {
            let key: Ident = content.parse()?;
            keys.push(plain_name(&key));
            if content.peek(syn::Token![,]) {
                content.parse::<syn::Token![,]>()?;
            } else {
                break;
            }
        }
    } else {
        let key: Ident = input.parse()?;
        keys.push(plain_name(&key));
    }

    if keys.is_empty() {
        return Err(input.error("expected at least one column name"));
    }

    Ok(keys)
}

/// The type inside an `Option`, or the type itself.
pub fn underlying(ty: &Type) -> &Type {
    let Type::Path(path) = ty else {
        return ty;
    };
    let Some(segment) = path.path.segments.last() else {
        return ty;
    };
    if segment.ident != "Option" {
        return ty;
    }
    let syn::PathArguments::AngleBracketed(arguments) = &segment.arguments else {
        return ty;
    };

    arguments
        .args
        .iter()
        .find_map(|argument| match argument {
            syn::GenericArgument::Type(ty) => Some(ty),
            _ => None,
        })
        .unwrap_or(ty)
}

fn validate_query_ops(
    field: &Ident,
    query_ops: &[FilterOperator],
    ty: &Type,
    nullable: bool,
    errors: &mut Vec<syn::Error>,
) {
    let inner = underlying(ty);
    let known = match inner {
        Type::Path(path) => path.path.segments.last().and_then(|seg| {
            let ident = seg.ident.to_string();
            match ident.as_str() {
                "String" => Some((false, true, true)),
                "bool" | "Value" => Some((false, false, false)),
                "i16" | "i32" | "i64" | "f32" | "f64" | "Uuid" | "Decimal" | "DateTime"
                | "NaiveDate" => Some((false, false, true)),
                "Vec" => {
                    let is_bytes = match &seg.arguments {
                        syn::PathArguments::AngleBracketed(args) => {
                            matches!(
                                args.args.first(),
                                Some(syn::GenericArgument::Type(Type::Path(elem)))
                                    if elem.path.is_ident("u8")
                            )
                        }
                        _ => false,
                    };
                    if is_bytes {
                        Some((false, false, false))
                    } else {
                        Some((true, false, false))
                    }
                }
                _ => None,
            }
        }),
        _ => None,
    };

    for &op in query_ops {
        if matches!(op, FilterOperator::IsNull | FilterOperator::IsNotNull) && !nullable {
            errors.push(syn::Error::new(
                field.span(),
                "nullary `query_ops` (`is_null`/`is_not_null`) require a nullable column",
            ));
            continue;
        }
        let Some((is_array, is_text, is_orderable)) = known else {
            continue;
        };
        let message = match op {
            FilterOperator::Like
            | FilterOperator::ILike
            | FilterOperator::NotLike
            | FilterOperator::NotILike
            | FilterOperator::StartsWith
            | FilterOperator::EndsWith
            | FilterOperator::NotStartsWith
            | FilterOperator::NotEndsWith
                if !is_text =>
            {
                Some("pattern `query_ops` require a text column")
            }
            FilterOperator::Contains | FilterOperator::NotContains if !is_text && !is_array => {
                Some("`contains`/`not_contains` require a text or array column")
            }
            FilterOperator::Overlaps
            | FilterOperator::NotOverlaps
            | FilterOperator::ContainsAll
            | FilterOperator::NotContainsAll
                if !is_array =>
            {
                Some("array `query_ops` (`overlaps`/`contains_all`) require an array column")
            }
            FilterOperator::Any | FilterOperator::NotAny if is_array => {
                Some("`any`/`not_any` cannot be used on an array column")
            }
            FilterOperator::Gt
            | FilterOperator::Gte
            | FilterOperator::Lt
            | FilterOperator::Lte
            | FilterOperator::Between
            | FilterOperator::NotBetween
                if !is_orderable =>
            {
                Some("range/comparison `query_ops` are not supported on this column type")
            }
            _ => None,
        };
        if let Some(msg) = message {
            errors.push(syn::Error::new(field.span(), msg));
        }
    }
}

/// Strips common leading whitespace (indoc-style) from a trigger body and trims blank edge lines.
fn dedent_body(body: &str) -> String {
    let inline_first = body
        .lines()
        .next()
        .is_some_and(|line| !line.trim().is_empty());
    let mut lines: Vec<&str> = body
        .lines()
        .skip_while(|line| line.trim().is_empty())
        .collect();
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }

    let skip = usize::from(inline_first);
    let indent = lines
        .iter()
        .skip(skip)
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start_matches([' ', '\t']).len())
        .min()
        .unwrap_or(0);

    lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            if index < skip {
                *line
            } else if line.trim().is_empty() {
                ""
            } else {
                &line[indent..]
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn combine(errors: Vec<syn::Error>) -> syn::Result<()> {
    let mut errors = errors.into_iter();
    let Some(mut combined) = errors.next() else {
        return Ok(());
    };

    for error in errors {
        combined.combine(error);
    }

    Err(combined)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_model(source: &str) -> syn::Result<Annotations> {
        parse(&syn::parse_str::<DeriveInput>(source).unwrap())
    }

    fn error(source: &str) -> String {
        parse_model(source).unwrap_err().to_string()
    }

    #[test]
    fn rejects_malformed_qualified_tables() {
        for table in [".device", "resources.", "db.resources.device"] {
            let message = error(&format!(
                r#"#[db(table = "{table}")] struct Device {{ #[db(primary_key)] id: i64 }}"#
            ));
            assert!(
                message.contains("expected `table` or `schema.table`"),
                "{message}"
            );
        }
    }

    fn names(idents: &[Ident]) -> Vec<String> {
        idents.iter().map(ToString::to_string).collect()
    }

    struct Scalar<'a> {
        name: &'a Ident,
        nullable: bool,
        sql_type: &'a ColumnType,
        default_sql: &'a ColumnDefault,
        query_ops: &'a [FilterOperator],
        orderable: bool,
    }

    impl ColumnType {
        /// The declared type, or `None` when inherited from the field type.
        fn declared(&self) -> Option<&str> {
            match self {
                ColumnType::Declared(pg_type, _) => Some(pg_type),
                ColumnType::Inherited => None,
            }
        }
    }

    impl ColumnDefault {
        /// The field's own default: `Some(None)` for none declared, `None` when inherited from the type.
        fn declared(&self) -> Option<Option<&str>> {
            match self {
                ColumnDefault::Declared(pg_default, _) => Some(Some(pg_default)),
                ColumnDefault::None => Some(None),
                ColumnDefault::Inherited => None,
            }
        }
    }

    fn scalar(column: &Column) -> Scalar<'_> {
        let Column::Scalar {
            name,
            nullable,
            sql_type,
            default_sql,
            query_ops,
            orderable,
            ..
        } = column
        else {
            panic!("expected a scalar column");
        };

        Scalar {
            name,
            nullable: *nullable,
            sql_type,
            default_sql,
            query_ops,
            orderable: *orderable,
        }
    }

    const VALID: &str = r#"
        #[db(table = "email")]
        struct Email {
            #[db(primary_key, pgtype = "uuid", pgdefault = "uuidv7()")]
            #[db(sqlite_type = "text")]
            #[db(sqlite_default = appframe::db::SQLITE_UUIDV7_EXPR)]
            id: EmailId,
            #[db(pgtype = "text")]
            #[db(sqlite_type = "text")]
            subject: String,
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
    "#;

    #[test]
    fn reads_annotations() {
        let model = parse_model(VALID).unwrap();

        assert_eq!(model.shape, Shape::Table("email".to_owned()));
        assert_eq!(names(&model.primary_key), ["id"]);
        assert_eq!(model.version.unwrap().to_string(), "version");
        assert_eq!(model.created_at.unwrap().to_string(), "created_at");
        assert_eq!(model.updated_at.unwrap().to_string(), "updated_at");

        let definitions: Vec<(&str, Option<&str>)> = model
            .columns
            .iter()
            .map(|column| {
                let column = scalar(column);
                (
                    column.sql_type.declared().unwrap(),
                    column.default_sql.declared().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            definitions,
            [
                ("uuid", Some("uuidv7()")),
                ("text", None),
                ("timestamptz", Some("now()")),
                ("timestamptz", Some("now()")),
                ("int8", Some("0")),
            ]
        );
    }

    #[test]
    fn reads_composite_primary_key_in_declaration_order() {
        let model = parse_model(
            r#"
            #[db(table = "membership")]
            struct Membership {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                user_id: UserId,
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                team: String,
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                team_id: TeamId,
                #[db(version, pgtype = "int8")]
                #[db(sqlite_type = "integer")]
                version: i64,
            }
        "#,
        )
        .unwrap();

        assert_eq!(names(&model.primary_key), ["user_id", "team_id"]);
    }

    #[test]
    fn reads_columns_in_declaration_order() {
        let model = parse_model(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                name: String,
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                note: Option<String>,
            }
        "#,
        )
        .unwrap();

        let columns: Vec<(String, bool, &str)> = model
            .columns
            .iter()
            .map(|column| {
                let column = scalar(column);
                (
                    column.name.to_string(),
                    column.nullable,
                    column.sql_type.declared().unwrap(),
                )
            })
            .collect();

        assert_eq!(
            columns,
            [
                ("id".to_owned(), false, "uuid"),
                ("name".to_owned(), false, "text"),
                ("note".to_owned(), true, "text"),
            ]
        );
    }

    #[test]
    fn reads_query_ops_in_declaration_order() {
        let model = parse_model(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                #[db(query_ops(eq, neq, like, any))]
                name: String,
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                #[db(query_ops(between))]
                note: Option<String>,
            }
        "#,
        )
        .unwrap();

        assert_eq!(
            scalar(&model.columns[1]).query_ops,
            [
                FilterOperator::Eq,
                FilterOperator::Neq,
                FilterOperator::Like,
                FilterOperator::Any,
            ]
        );
        assert_eq!(
            scalar(&model.columns[2]).query_ops,
            [FilterOperator::Between]
        );
        assert!(scalar(&model.columns[0]).query_ops.is_empty());
    }

    #[test]
    fn reads_every_query_operator() {
        let model = parse_model(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                #[db(query_ops(
                    eq, neq, gt, gte, lt, lte, like, ilike, not_like, not_ilike, starts_with,
                    ends_with, not_starts_with, not_ends_with, any, not_any, contains,
                    not_contains, is_null, is_not_null, between, not_between
                ))]
                name: Option<String>,
                #[db(pgtype = "text[]")]
                #[db(sqlite_type = "text")]
                #[db(query_ops(overlaps, not_overlaps, contains_all, not_contains_all))]
                tags: Vec<String>,
            }
        "#,
        )
        .unwrap();

        assert_eq!(
            scalar(&model.columns[1]).query_ops,
            [
                FilterOperator::Eq,
                FilterOperator::Neq,
                FilterOperator::Gt,
                FilterOperator::Gte,
                FilterOperator::Lt,
                FilterOperator::Lte,
                FilterOperator::Like,
                FilterOperator::ILike,
                FilterOperator::NotLike,
                FilterOperator::NotILike,
                FilterOperator::StartsWith,
                FilterOperator::EndsWith,
                FilterOperator::NotStartsWith,
                FilterOperator::NotEndsWith,
                FilterOperator::Any,
                FilterOperator::NotAny,
                FilterOperator::Contains,
                FilterOperator::NotContains,
                FilterOperator::IsNull,
                FilterOperator::IsNotNull,
                FilterOperator::Between,
                FilterOperator::NotBetween,
            ]
        );
        assert_eq!(
            scalar(&model.columns[2]).query_ops,
            [
                FilterOperator::Overlaps,
                FilterOperator::NotOverlaps,
                FilterOperator::ContainsAll,
                FilterOperator::NotContainsAll,
            ]
        );
    }

    #[test]
    fn rejects_invalid_query_ops_for_pgtype() {
        for (field, msg_part) in [
            (
                r#"#[db(sqlite_type = "text", pgtype = "text[]", query_ops(any))] tags: Vec<String>"#,
                "`any`/`not_any` cannot be used on an array column",
            ),
            (
                r#"#[db(sqlite_type = "integer", pgtype = "int8", query_ops(like))] total: i64"#,
                "pattern `query_ops` require a text column",
            ),
            (
                r#"#[db(sqlite_type = "text", pgtype = "text", query_ops(overlaps))] name: String"#,
                "array `query_ops` (`overlaps`/`contains_all`) require an array column",
            ),
            (
                r#"#[db(sqlite_type = "text", pgtype = "text", query_ops(is_null))] name: String"#,
                "nullary `query_ops` (`is_null`/`is_not_null`) require a nullable column",
            ),
        ] {
            let err = parse_model(&format!(
                r#"
                #[db(table = "widget")]
                struct Widget {{
                    #[db(primary_key, pgtype = "uuid")]
                    #[db(sqlite_type = "text")]
                    id: WidgetId,
                    {field},
                }}
                "#
            ))
            .unwrap_err()
            .to_string();
            assert!(err.contains(msg_part), "expected `{msg_part}`, got `{err}`");
        }
    }

    #[test]
    fn reads_orderable() {
        let model = parse_model(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                #[db(orderable)]
                name: String,
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                note: Option<String>,
            }
        "#,
        )
        .unwrap();

        assert!(scalar(&model.columns[1]).orderable);
        assert!(!scalar(&model.columns[0]).orderable);
        assert!(!scalar(&model.columns[2]).orderable);
    }

    #[test]
    fn rejects_duplicate_orderable() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(pgtype = "text", orderable, orderable)]
                #[db(sqlite_type = "text")]
                name: String,
            }
        "#,
        );

        assert!(message.contains("duplicate `orderable`"), "{message}");
    }

    #[test]
    fn rejects_duplicate_query_operators() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                #[db(query_ops(eq, eq))]
                name: String,
            }
        "#,
        );

        assert!(message.contains("duplicate query operator"), "{message}");
    }

    #[test]
    fn rejects_empty_query_ops() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                #[db(query_ops())]
                name: String,
            }
        "#,
        );

        assert!(message.contains("expected nested attribute"), "{message}");
    }

    #[test]
    fn rejects_unknown_query_operator() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                #[db(query_ops(eq, approximately))]
                name: String,
            }
        "#,
        );

        assert!(message.contains("unknown query operator"), "{message}");
    }

    #[test]
    fn version_and_audit_columns_are_optional() {
        let model = parse_model(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
            }
        "#,
        )
        .unwrap();

        assert!(model.version.is_none());
        assert!(model.created_at.is_none());
        assert!(model.updated_at.is_none());
    }

    #[test]
    fn requires_table_or_fragment() {
        let message = error(
            r#"
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
            }
        "#,
        );

        assert!(
            message.contains(
                "missing `#[db(table = \"...\")]`, `#[db(subquery(...))]` or `#[db(fragment)]`"
            ),
            "{message}"
        );
    }

    fn column_names(columns: &[Column]) -> Vec<String> {
        columns
            .iter()
            .map(|column| match column {
                Column::Scalar { name, .. } | Column::Flattened { name, .. } => name.to_string(),
            })
            .collect()
    }

    #[test]
    fn reads_a_fragment() {
        let fragment = parse_model(
            r#"
            #[db(fragment)]
            struct Address {
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                street: String,
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                city: Option<String>,
            }
        "#,
        )
        .unwrap();

        assert_eq!(fragment.shape, Shape::Fragment);
        assert!(fragment.primary_key.is_empty());
        assert!(fragment.version.is_none());
        assert_eq!(column_names(&fragment.columns), ["street", "city"]);
        assert!(scalar(&fragment.columns[1]).nullable);
    }

    #[test]
    fn reads_a_subquery() {
        let model = parse_model(
            r#"
            #[db(subquery(postgres = "SELECT id, name FROM widget", sqlite = "SELECT id, name FROM widget"))]
            struct WidgetSummary {
                #[db(pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                name: String,
            }
        "#,
        )
        .unwrap();

        assert_eq!(
            model.shape,
            Shape::SubQuery([
                "SELECT id, name FROM widget".to_owned(),
                "SELECT id, name FROM widget".to_owned()
            ])
        );
        assert!(model.primary_key.is_empty());
        assert!(model.version.is_none());
        assert_eq!(column_names(&model.columns), ["id", "name"]);
    }

    #[test]
    fn handwritten_sql_requires_both_dialects() {
        let missing = error(
            r#"
            #[db(subquery(postgres = "SELECT 1 AS id"))]
            struct Entry { #[db(sqlite_type = "integer", pgtype = "int8")] id: i64 }
        "#,
        );
        assert!(missing.contains("requires both"), "{missing}");
        let single = error(
            r#"
            #[db(table = "entry")]
            #[db(pg_trigger(name = "touch", timing = before, events(insert), body = "begin return new; end;"))]
            struct Entry { #[db(sqlite_type = "integer", primary_key, pgtype = "int8")] id: i64 }
        "#,
        );
        assert!(single.contains("missing SQLite trigger SQL"), "{single}");
        let custom = error(
            r#"
            #[db(table = "entry")]
            struct Entry { #[db(sqlite_type = "integer", primary_key, pgtype = "int8", pgdefault = "custom()")] id: i64 }
        "#,
        );
        assert!(custom.contains("sqlite_default"), "{custom}");
    }

    #[test]
    fn rejects_an_empty_subquery() {
        let message = error(
            r#"
            #[db(subquery(postgres = "  ", sqlite = "  "))]
            struct WidgetSummary {
                #[db(pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
            }
        "#,
        );

        assert!(
            message.contains("`subquery` must not be empty"),
            "{message}"
        );
    }

    #[test]
    fn rejects_a_subquery_with_a_trailing_semicolon() {
        let message = error(
            r#"
            #[db(subquery(postgres = "SELECT id FROM widget;", sqlite = "SELECT id FROM widget;"))]
            struct WidgetSummary {
                #[db(pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
            }
        "#,
        );

        assert!(
            message.contains("`subquery` must not end with a semicolon"),
            "{message}"
        );
    }

    #[test]
    fn rejects_subquery_with_another_shape() {
        let message = error(
            r#"
            #[db(table = "widget")]
            #[db(subquery(postgres = "SELECT id FROM widget", sqlite = "SELECT id FROM widget"))]
            struct WidgetSummary {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
            }
        "#,
        );

        assert!(
            message.contains("`table`, `subquery` and `fragment` are mutually exclusive"),
            "{message}"
        );
    }

    #[test]
    fn rejects_roles_in_a_subquery() {
        let message = error(
            r#"
            #[db(subquery(postgres = "SELECT id FROM widget", sqlite = "SELECT id FROM widget"))]
            struct WidgetSummary {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
            }
        "#,
        );

        assert!(
            message.contains("a subquery can carry only the `write_guard` role"),
            "{message}"
        );
    }

    #[test]
    fn reads_write_guard_roles_in_a_subquery() {
        let model = parse_model(
            r#"
            #[db(subquery(postgres = "SELECT tenant_id, count(*) AS total FROM widget GROUP BY tenant_id", sqlite = "SELECT tenant_id, count(*) AS total FROM widget GROUP BY tenant_id"))]
            struct WidgetSummary {
                #[db(write_guard, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                tenant_id: TenantId,
                #[db(pgtype = "bigint")]
                #[db(sqlite_type = "integer")]
                total: i64,
            }
        "#,
        )
        .unwrap();

        assert_eq!(names(&model.write_guards), ["tenant_id"]);
    }

    #[test]
    fn reads_flattened_fields_in_declaration_order() {
        let model = parse_model(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(flatten)]
                address: Address,
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                note: Option<String>,
            }
        "#,
        )
        .unwrap();

        assert_eq!(column_names(&model.columns), ["id", "address", "note"]);
        assert!(matches!(model.columns[1], Column::Flattened { .. }));
    }

    #[test]
    fn rejects_table_and_fragment_together() {
        let message = error(
            r#"
            #[db(table = "widget")]
            #[db(fragment)]
            struct Widget {
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                note: String,
            }
        "#,
        );

        assert!(
            message.contains("`table`, `subquery` and `fragment` are mutually exclusive"),
            "{message}"
        );
    }

    #[test]
    fn rejects_roles_in_a_fragment() {
        let message = error(
            r#"
            #[db(fragment)]
            struct Audit {
                #[db(created_at, pgtype = "timestamptz")]
                #[db(sqlite_type = "text")]
                created_at: DateTime<Utc>,
            }
        "#,
        );

        assert!(
            message.contains("a fragment cannot carry `#[db(...)]` roles"),
            "{message}"
        );
    }

    #[test]
    fn rejects_a_flattened_field_with_a_column_annotation() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(flatten, pgtype = "text")]
                #[db(sqlite_type = "text")]
                address: Address,
            }
        "#,
        );

        assert!(
            message.contains("`#[db(flatten)]` cannot be combined with `pgtype`"),
            "{message}"
        );
    }

    #[test]
    fn rejects_a_flattened_field_with_orderable() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(flatten, orderable)]
                address: Address,
            }
        "#,
        );

        assert!(
            message.contains("`#[db(flatten)]` cannot be combined with `orderable`"),
            "{message}"
        );
    }

    #[test]
    fn rejects_an_optional_flattened_field() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(flatten)]
                address: Option<Address>,
            }
        "#,
        );

        assert!(
            message.contains("`#[db(flatten)]` field must not be `Option`"),
            "{message}"
        );
    }

    #[test]
    fn rejects_flatten_in_a_fragment() {
        let message = error(
            r#"
            #[db(fragment)]
            struct Address {
                #[db(flatten)]
                location: Location,
            }
        "#,
        );

        assert!(
            message.contains("a fragment cannot `#[db(flatten)]` another struct"),
            "{message}"
        );
    }

    #[test]
    fn rejects_generic_tables() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget<T> {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(pgtype = "jsonb")]
                #[db(sqlite_type = "text")]
                payload: T,
            }
        "#,
        );

        assert!(
            message.contains("cannot have generic parameters"),
            "{message}"
        );
    }

    #[test]
    fn requires_primary_key() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(version, pgtype = "int8")]
                #[db(sqlite_type = "integer")]
                version: i64,
            }
        "#,
        );

        assert!(
            message.contains("missing `#[db(primary_key)]`"),
            "{message}"
        );
    }

    #[test]
    fn resolves_pgtype_and_pgdefault_independently() {
        let model = parse_model(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key)]
                id: WidgetId,
                #[db(pgdefault = inherit)]
                inherited_default: WidgetId,
                #[db(pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                own_type: WidgetId,
                #[db(pgtype = "uuid", pgdefault = "gen_random_uuid()")]
                #[db(sqlite_type = "text")]
                #[db(sqlite_default = appframe::db::SQLITE_UUIDV7_EXPR)]
                own_type_and_default: WidgetId,
                #[db(pgtype = "uuid", pgdefault = inherit)]
                #[db(sqlite_type = "text")]
                own_type_and_inherited_default: WidgetId,
            }
        "#,
        )
        .unwrap();

        let columns: Vec<(Option<&str>, Option<Option<&str>>)> = model
            .columns
            .iter()
            .map(|column| {
                let column = scalar(column);
                (column.sql_type.declared(), column.default_sql.declared())
            })
            .collect();

        assert_eq!(
            columns,
            [
                (None, Some(None)),
                (None, None),
                (Some("uuid"), Some(None)),
                (Some("uuid"), Some(Some("gen_random_uuid()"))),
                (Some("uuid"), None),
            ]
        );
    }

    #[test]
    fn rejects_empty_pgtype() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "")]
                id: WidgetId,
            }
        "#,
        );

        assert!(message.contains("`pgtype` must not be empty"), "{message}");
    }

    #[test]
    fn rejects_duplicate_pgtype() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid", pgtype = "text")]
                #[db(sqlite_type = "text")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
            }
        "#,
        );

        assert!(message.contains("duplicate `pgtype`"), "{message}");
    }

    #[test]
    fn rejects_empty_pgdefault() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid", pgdefault = "")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
            }
        "#,
        );

        assert!(
            message.contains("`pgdefault` must not be empty"),
            "{message}"
        );
    }

    #[test]
    fn rejects_duplicate_pgdefault() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid", pgdefault = "uuidv7()")]
                #[db(sqlite_type = "text")]
                #[db(sqlite_default = appframe::db::SQLITE_UUIDV7_EXPR)]
                #[db(pgdefault = "gen_random_uuid()")]
                #[db(sqlite_default = appframe::db::SQLITE_UUIDV7_EXPR)]
                id: WidgetId,
            }
        "#,
        );

        assert!(message.contains("duplicate `pgdefault`"), "{message}");
    }

    #[test]
    fn rejects_bare_pgdefault() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                #[db(pgdefault)]
                id: WidgetId,
            }
        "#,
        );

        assert!(
            message.contains("bare `pgdefault` is not supported"),
            "{message}"
        );
    }

    #[test]
    fn rejects_none_pgdefault() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid", pgdefault = none)]
                #[db(sqlite_type = "text")]
                id: WidgetId,
            }
        "#,
        );

        assert!(
            message.contains("expected `inherit` or a string literal"),
            "{message}"
        );
    }

    #[test]
    fn rejects_duplicate_roles() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(version, pgtype = "int8")]
                #[db(sqlite_type = "integer")]
                version: i64,
                #[db(version, pgtype = "int8")]
                #[db(sqlite_type = "integer")]
                other_version: i64,
            }
        "#,
        );

        assert!(message.contains("duplicate `#[db(...)]` role"), "{message}");
    }

    #[test]
    fn reports_primary_key_repeated_on_one_field_as_multiple_roles() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                #[db(primary_key)]
                id: WidgetId,
                #[db(version, pgtype = "int8")]
                #[db(sqlite_type = "integer")]
                version: i64,
            }
        "#,
        );

        assert!(message.contains("at most one"), "{message}");
    }

    #[test]
    fn rejects_unknown_attributes() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(pgtype = "timestamptz", created)]
                #[db(sqlite_type = "text")]
                created_at: DateTime<Utc>,
                #[db(version, pgtype = "int8")]
                #[db(sqlite_type = "integer")]
                version: i64,
            }
        "#,
        );

        assert!(message.contains("unknown attribute"), "{message}");
    }

    #[test]
    fn rejects_optional_role_fields() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(created_at, pgtype = "timestamptz")]
                #[db(sqlite_type = "text")]
                created_at: Option<DateTime<Utc>>,
                #[db(version, pgtype = "int8")]
                #[db(sqlite_type = "integer")]
                version: i64,
            }
        "#,
        );

        assert!(message.contains("must not be `Option`"), "{message}");
    }

    #[test]
    fn rejects_optional_primary_key_field() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: Option<WidgetId>,
                #[db(version, pgtype = "int8")]
                #[db(sqlite_type = "integer")]
                version: i64,
            }
        "#,
        );

        assert!(
            message.contains("`#[db(primary_key)]` field must not be `Option`"),
            "{message}"
        );
    }

    #[test]
    fn rejects_wrong_role_types() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(version, pgtype = "int4")]
                #[db(sqlite_type = "integer")]
                version: i32,
            }
        "#,
        );

        assert!(message.contains("must be `i64`"), "{message}");
    }

    #[test]
    fn rejects_multiple_roles_on_one_field() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, version, pgtype = "int8")]
                #[db(sqlite_type = "integer")]
                id: i64,
            }
        "#,
        );

        assert!(message.contains("at most one"), "{message}");
    }

    #[test]
    fn rejects_non_structs() {
        let message = error(r#"#[db(table = "widget")] enum Widget { A }"#);

        assert!(message.contains("only be derived for structs"), "{message}");
    }

    fn parse_type_error(source: &str) -> String {
        parse_type(&syn::parse_str::<DeriveInput>(source).unwrap())
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn rejects_one_sided_storage() {
        for attrs in [
            r#"pgtype = "text""#,
            r#"sqlite_type = "text""#,
            r#"pgtype = "text", sqlite_type = "text", pgdefault = "0""#,
            r#"pgtype = "text", sqlite_type = "text", sqlite_default = "0""#,
        ] {
            let field = error(&format!(
                r#"#[db(table = "items")] struct Item {{ #[db(primary_key, {attrs})] id: String }}"#
            ));
            assert!(field.contains("declare both"), "{field}");
            let ty = parse_type_error(&format!("#[db({attrs})] struct ItemId(String);"));
            assert!(
                ty.contains("missing") || ty.contains("declare both"),
                "{ty}"
            );
        }
    }

    #[test]
    fn reads_type_annotations() {
        let annotations = parse_type(
            &syn::parse_str::<DeriveInput>(
                r#"
                #[db(pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                #[db(pgdefault = "uuidv7()")]
                #[db(sqlite_default = appframe::db::SQLITE_UUIDV7_EXPR)]
                struct WidgetId(uuid::Uuid);
            "#,
            )
            .unwrap(),
        )
        .unwrap();

        assert_eq!(annotations.pg_type, "uuid");
        assert_eq!(annotations.pg_default.as_deref(), Some("uuidv7()"));
    }

    #[test]
    fn type_requires_pgtype() {
        let message = parse_type_error(
            r#"
            struct WidgetId(uuid::Uuid);
        "#,
        );

        assert!(
            message.contains("missing `#[db(pgtype = \"...\")]`"),
            "{message}"
        );
    }

    #[test]
    fn type_rejects_field_annotations() {
        let message = parse_type_error(
            r#"
            #[db(pgtype = "uuid")]
            #[db(sqlite_type = "text")]
            struct WidgetId(#[db(sqlite_type = "text", pgtype = "text")] uuid::Uuid);
        "#,
        );

        assert!(
            message.contains("takes its annotations on the struct"),
            "{message}"
        );
    }

    #[test]
    fn type_rejects_model_annotations() {
        let message = parse_type_error(
            r#"
            #[db(table = "widget")]
            struct WidgetId(uuid::Uuid);
        "#,
        );

        assert!(
            message.contains(
                "the struct accepts `pgtype`, `sqlite_type`, `pgdefault`, `sqlite_default` or \
                 `default_sql`"
            ),
            "{message}"
        );
    }

    #[test]
    fn reads_write_guard_roles() {
        let model = parse_model(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(write_guard, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                tenant_id: TenantId,
                #[db(write_guard, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                user_id: UserId,
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                name: String,
            }
        "#,
        )
        .unwrap();

        assert_eq!(names(&model.write_guards), ["tenant_id", "user_id"]);
    }

    #[test]
    fn allows_write_guard_and_primary_key_on_one_column() {
        let model = parse_model(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, write_guard, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                tenant_id: TenantId,
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                name: String,
            }
        "#,
        )
        .unwrap();

        assert_eq!(names(&model.primary_key), ["tenant_id"]);
        assert_eq!(names(&model.write_guards), ["tenant_id"]);
    }

    #[test]
    fn rejects_a_defaulted_write_guard_column() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(write_guard, pgtype = "uuid", pgdefault = "uuidv7()")]
                #[db(sqlite_type = "text")]
                #[db(sqlite_default = appframe::db::SQLITE_UUIDV7_EXPR)]
                tenant_id: TenantId,
            }
        "#,
        );

        assert!(
            message.contains("`#[db(write_guard)]` field must not have a default"),
            "{message}"
        );
    }

    #[test]
    fn accepts_an_optional_write_guard_column() {
        let model = parse_model(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(write_guard, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                tenant_id: Option<TenantId>,
            }
        "#,
        )
        .unwrap();

        assert_eq!(names(&model.write_guards), ["tenant_id"]);
        assert!(matches!(
            &model.columns[1],
            Column::Scalar { nullable: true, .. }
        ));
    }

    #[test]
    fn rejects_an_optional_primary_key_and_write_guard_column() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, write_guard, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                tenant_id: Option<TenantId>,
            }
        "#,
        );

        assert!(
            message.contains("`#[db(primary_key)]` field must not be `Option`"),
            "{message}"
        );
    }

    #[test]
    fn rejects_a_defaulted_optional_write_guard_column() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: WidgetId,
                #[db(write_guard, pgtype = "uuid", pgdefault = "uuidv7()")]
                #[db(sqlite_type = "text")]
                #[db(sqlite_default = appframe::db::SQLITE_UUIDV7_EXPR)]
                tenant_id: Option<TenantId>,
            }
        "#,
        );

        assert!(
            message.contains("`#[db(write_guard)]` field must not have a default"),
            "{message}"
        );
    }

    #[test]
    fn rejects_a_foreign_key_scope_that_is_not_a_column() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: Uuid,
                #[db(pgtype = "uuid", foreign_key(table = "other", column = "id", scope = "missing"))]
                #[db(sqlite_type = "text")]
                other_id: Uuid,
            }
        "#,
        );

        assert!(
            message.contains("`scope` `missing` is not a scalar column"),
            "{message}"
        );
    }

    #[test]
    fn rejects_a_trigger_on_a_fragment() {
        let message = error(
            r#"
            #[db(fragment)]
            #[db(pg_trigger = "fragment_trigger")]
            struct Address {
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                street: String,
            }
        "#,
        );

        assert!(
            message.contains("`#[db(pg_trigger)]` is only legal on a table row"),
            "{message}"
        );
    }

    #[test]
    fn rejects_generated_on_a_role_field() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid", generated(postgres = "1", sqlite = "1"))]
                #[db(sqlite_type = "text")]
                id: Uuid,
            }
        "#,
        );

        assert!(
            message.contains("`#[db(generated)]` cannot be combined with a role"),
            "{message}"
        );
    }

    #[test]
    fn rejects_unique_on_a_primary_key() {
        let message = error(
            r#"
            #[db(table = "widget")]
            struct Widget {
                #[db(primary_key, pgtype = "uuid", unique)]
                #[db(sqlite_type = "text")]
                id: Uuid,
            }
        "#,
        );

        assert!(
            message.contains("`#[db(unique)]` is redundant on a primary-key field"),
            "{message}"
        );
    }

    #[test]
    fn rejects_a_struct_unique_with_an_unknown_column() {
        let message = error(
            r#"
            #[db(table = "widget")]
            #[db(unique(columns = [id, missing]))]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: Uuid,
            }
        "#,
        );

        assert!(
            message.contains("`unique` column `missing` is not a scalar column"),
            "{message}"
        );
    }

    #[test]
    fn reads_a_field_trigger_definition() {
        let model = parse_model(
            r#"
            #[db(table = "invoice")]
            #[db(sqlite_trigger(name = "invoice_totals", timing = after, events(insert, update), body = "select 1;"))]
            struct Invoice {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: Uuid,
                #[db(pg_trigger(
                    name = "invoice_totals",
                    timing = before,
                    events(update, insert),
                    body = "begin return new; end;"
                ))]
                net_amount: i64,
            }
        "#,
        )
        .unwrap();

        assert_eq!(
            model.triggers,
            [TriggerRef {
                name: "invoice_totals".to_owned(),
                table: "invoice".to_owned(),
            }]
        );
        assert_eq!(model.postgres_trigger_definitions.len(), 1);
        let trigger = &model.postgres_trigger_definitions[0];
        assert_eq!(trigger.name, "invoice_totals");
        assert_eq!(trigger.table, "invoice");
        assert_eq!(trigger.timing, TriggerTiming::Before);
        assert_eq!(trigger.events, [TriggerEvent::Insert, TriggerEvent::Update]);
        assert_eq!(trigger.level, TriggerLevel::Row);
        assert_eq!(trigger.function, "invoice_totals");
        assert_eq!(trigger.language, "plpgsql");
        assert_eq!(trigger.body, "begin return new; end;");

        let Column::Scalar { triggers, .. } = &model.columns[1] else {
            panic!("expected a scalar column");
        };
        assert_eq!(triggers, &model.triggers);
    }

    #[test]
    fn reads_a_trigger_installed_on_another_table() {
        let model = parse_model(
            r#"
            #[db(table = "invoice")]
            struct Invoice {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: Uuid,
                #[db(pg_trigger(name = "invoice_row_totals", on = "invoice_row"))]
                net_amount: i64,
                #[db(pg_trigger = "invoice_totals")]
                tax_amount: i64,
            }
        "#,
        )
        .unwrap();

        assert_eq!(
            model.triggers,
            [
                TriggerRef {
                    name: "invoice_row_totals".to_owned(),
                    table: "invoice_row".to_owned(),
                },
                TriggerRef {
                    name: "invoice_totals".to_owned(),
                    table: "invoice".to_owned(),
                },
            ]
        );
        assert!(model.postgres_trigger_definitions.is_empty());
    }

    #[test]
    fn rejects_conflicting_trigger_definitions() {
        let message = error(
            r#"
            #[db(table = "invoice")]
            struct Invoice {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: Uuid,
                #[db(pg_trigger(
                    name = "invoice_totals",
                    timing = before,
                    events(insert),
                    body = "begin return new; end;"
                ))]
                net_amount: i64,
                #[db(pg_trigger(
                    name = "invoice_totals",
                    timing = before,
                    events(update),
                    body = "begin return new; end;"
                ))]
                tax_amount: i64,
            }
        "#,
        );

        assert!(
            message.contains("conflicting `pg_trigger` definitions"),
            "{message}"
        );
    }

    #[test]
    fn rejects_a_trigger_reference_with_definition_options() {
        let message = error(
            r#"
            #[db(table = "invoice")]
            struct Invoice {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: Uuid,
                #[db(pg_trigger(name = "invoice_totals", timing = before))]
                net_amount: i64,
            }
        "#,
        );

        assert!(
            message.contains("without `body` is a reference"),
            "{message}"
        );
    }

    #[test]
    fn rejects_empty_trigger_events() {
        let message = error(
            r#"
            #[db(table = "invoice")]
            struct Invoice {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: Uuid,
                #[db(pg_trigger(
                    name = "invoice_totals",
                    timing = before,
                    events(),
                    body = "begin return new; end;"
                ))]
                net_amount: i64,
            }
        "#,
        );

        assert!(message.contains("expected nested attribute"), "{message}");
    }

    #[test]
    fn rejects_a_row_level_truncate_trigger() {
        let message = error(
            r#"
            #[db(table = "invoice")]
            struct Invoice {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: Uuid,
                #[db(pg_trigger(
                    name = "invoice_truncate",
                    timing = before,
                    events(truncate),
                    body = "begin return null; end;"
                ))]
                net_amount: i64,
            }
        "#,
        );

        assert!(
            message.contains("`truncate` requires `level = statement`"),
            "{message}"
        );
    }

    #[test]
    fn checks_require_unique_names_and_sql_for_each_backend() {
        let model = r#"
            #[db(table = "item")]
            #[db(check(name = "positive", postgres = "id > 0", sqlite = "id > 0"))]
            struct Item {
                #[db(primary_key)]
                #[db(pgtype = "bigint")]
                #[db(sqlite_type = "integer")]
                id: i64,
            }
        "#;
        let parsed = parse_model(model).unwrap();
        assert_eq!(parsed.checks[0].name.as_ref().unwrap().value(), "positive");
        assert_eq!(parsed.checks[0].expression, ["id > 0", "id > 0"]);
        let single = model.replace(", sqlite = \"id > 0\"", "");
        assert!(error(&single).contains("requires both"));
        let pg = format!("#[db_backend(Postgres)] {single}");
        assert_eq!(
            parse_model(&pg).unwrap().checks[0].expression,
            ["id > 0", ""]
        );
        assert!(error(&model.replace("positive", " ")).contains("name must not be empty"));
        assert!(error(&model.replace("id > 0", " ")).contains("must not be empty"));
        assert!(error(&model.replace("name = \"positive\", ", "")).contains("requires `name`"));
        let duplicate =
            format!(r#"#[db(check(name = "positive", postgres = "true", sqlite = "1"))] {model}"#);
        assert!(error(&duplicate).contains("duplicate `check` name"));
        let fragment = model
            .replace("table = \"item\"", "fragment")
            .replace("#[db(primary_key)]", "");
        assert!(error(&fragment).contains("only legal on a table row"));
    }

    #[test]
    fn reads_indexes_with_default_names() {
        let model = parse_model(
            r#"
            #[db(table = "widget")]
            #[db(index(columns = [name]))]
            #[db(index(columns = [tenant_id, name], name = "widget_tenant_name_idx"))]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: Uuid,
                #[db(pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                tenant_id: Uuid,
                #[db(pgtype = "text")]
                #[db(sqlite_type = "text")]
                name: String,
            }
        "#,
        )
        .unwrap();

        assert_eq!(
            model.indexes,
            [
                IndexAnnotation {
                    name: "widget_name_idx".to_owned(),
                    sqlite_name: "widget_name_idx".to_owned(),
                    columns: vec!["name".to_owned()],
                },
                IndexAnnotation {
                    name: "widget_tenant_name_idx".to_owned(),
                    sqlite_name: "widget_tenant_name_idx".to_owned(),
                    columns: vec!["tenant_id".to_owned(), "name".to_owned()],
                },
            ]
        );
    }

    #[test]
    fn rejects_an_index_on_a_missing_column() {
        let message = error(
            r#"
            #[db(table = "widget")]
            #[db(index(columns = [missing]))]
            struct Widget {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: Uuid,
            }
        "#,
        );

        assert!(
            message.contains("`index` column `missing` is not a scalar column"),
            "{message}"
        );
    }

    #[test]
    fn reads_foreign_key_actions() {
        let model = parse_model(
            r#"
            #[db(table = "child")]
            struct Child {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: Uuid,
                #[db(foreign_key(
                    table = "parent",
                    column = "id",
                    on_delete = cascade,
                    on_update = set_null
                ))]
                parent_id: Uuid,
            }
        "#,
        )
        .unwrap();

        assert_eq!(model.foreign_keys.len(), 1);
        assert_eq!(model.foreign_keys[0].on_delete, ForeignKeyAction::Cascade);
        assert_eq!(model.foreign_keys[0].on_update, ForeignKeyAction::SetNull);
    }

    #[test]
    fn rejects_an_unknown_foreign_key_action() {
        let message = error(
            r#"
            #[db(table = "child")]
            struct Child {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: Uuid,
                #[db(foreign_key(table = "parent", column = "id", on_delete = explode))]
                parent_id: Uuid,
            }
        "#,
        );

        assert!(
            message.contains("expected `no_action`, `restrict`, `cascade`"),
            "{message}"
        );
    }

    #[test]
    fn rejects_a_trigger_on_a_virtual_column() {
        let message = error(
            r#"
            #[db(table = "invoice")]
            struct Invoice {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: Uuid,
                #[db(generated(postgres = "1", sqlite = "1"))]
                #[db(pg_trigger = "invoice_totals")]
                net_amount: i64,
            }
        "#,
        );

        assert!(
            message.contains("`#[db(pg_trigger)]` cannot be combined with `generated`"),
            "{message}"
        );
    }

    #[test]
    fn rejects_a_trigger_on_a_role_field() {
        let message = error(
            r#"
            #[db(table = "invoice")]
            struct Invoice {
                #[db(primary_key, pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: Uuid,
                #[db(version, pgtype = "int8")]
                #[db(sqlite_type = "integer")]
                #[db(pg_trigger = "invoice_totals")]
                version: i64,
            }
        "#,
        );

        assert!(
            message.contains("`#[db(pg_trigger)]` cannot be combined with a role"),
            "{message}"
        );
    }

    #[test]
    fn dedents_trigger_bodies_indoc_style() {
        assert_eq!(
            dedent_body("begin return new; end;"),
            "begin return new; end;"
        );
        assert_eq!(dedent_body("   \n  \n"), "");

        let multiline = "\n        begin\n            new.x := 1;\n                \n            \
                         return new;\n        end;\n    ";
        assert_eq!(
            dedent_body(multiline),
            "begin\n    new.x := 1;\n\n    return new;\nend;"
        );

        let inline_first = "begin\n            new.x := 1;\n            return new;\n        end;";
        assert_eq!(
            dedent_body(inline_first),
            "begin\n    new.x := 1;\n    return new;\nend;"
        );

        let flush_left = "begin\n    new.x := 1;\nend;";
        assert_eq!(dedent_body(flush_left), "begin\n    new.x := 1;\nend;");

        let deeper_first_line =
            "\n            -- comment\n        begin\n            return new;\n        end;\n";
        assert_eq!(
            dedent_body(deeper_first_line),
            "    -- comment\nbegin\n    return new;\nend;"
        );
    }

    #[test]
    fn reads_auto_increment_modes() {
        let model = parse_model(
            r#"
            #[db(table = "measurement_point")]
            struct MeasurementPoint {
                #[db(primary_key)]
                #[db(pgtype = "bigint")]
                #[db(sqlite_type = "integer")]
                #[db(auto_increment = by_default)]
                id: i64,
                #[db(pgtype = "bigint")]
                #[db(sqlite_type = "integer")]
                #[db(auto_increment = always)]
                seq: i64,
            }
        "#,
        )
        .unwrap();

        let Column::Scalar {
            auto_increment: id_auto_increment,
            ..
        } = &model.columns[0]
        else {
            panic!("expected scalar");
        };
        let Column::Scalar {
            auto_increment: seq_auto_increment,
            ..
        } = &model.columns[1]
        else {
            panic!("expected scalar");
        };

        assert_eq!(*id_auto_increment, Some(AutoIncrement::ByDefault));
        assert_eq!(*seq_auto_increment, Some(AutoIncrement::Always));
    }

    #[test]
    fn rejects_invalid_auto_increment_forms_and_combinations() {
        for (snippet, expected) in [
            (
                r#"
                #[db(table = "t")]
                struct T {
                    #[db(primary_key, pgtype = "bigint", auto_increment)]
                    #[db(sqlite_type = "integer")]
                    id: i64,
                }
                "#,
                "bare `auto_increment` is not supported",
            ),
            (
                r#"
                #[db(table = "t")]
                struct T {
                    #[db(primary_key, pgtype = "bigint", auto_increment = never)]
                    #[db(sqlite_type = "integer")]
                    id: i64,
                }
                "#,
                "expected `by_default` or `always` after `auto_increment =`",
            ),
            (
                r#"
                #[db(table = "t")]
                struct T {
                    #[db(primary_key, pgtype = "bigint", auto_increment = always, auto_increment = by_default)]
                    #[db(sqlite_type = "integer")]
                    id: i64,
                }
                "#,
                "duplicate `auto_increment`",
            ),
            (
                r#"
                #[db(table = "t")]
                struct T {
                    #[db(primary_key, pgtype = "bigint")]
                    #[db(sqlite_type = "integer")]
                    id: i64,
                    #[db(flatten, auto_increment = always)]
                    extra: Extra,
                }
                "#,
                "`#[db(flatten)]` cannot be combined with `auto_increment`",
            ),
            (
                r#"
                #[db(fragment)]
                struct F {
                    #[db(pgtype = "bigint", auto_increment = by_default)]
                    #[db(sqlite_type = "integer")]
                    id: i64,
                }
                "#,
                "`#[db(auto_increment)]` is only legal on a table row",
            ),
            (
                r#"
                #[db(subquery(postgres = "select 1 as id", sqlite = "select 1 as id"))]
                struct S {
                    #[db(pgtype = "bigint", auto_increment = by_default)]
                    #[db(sqlite_type = "integer")]
                    id: i64,
                }
                "#,
                "`#[db(auto_increment)]` is only legal on a table row",
            ),
            (
                r#"
                #[db(table = "t")]
                struct T {
                    #[db(primary_key, pgtype = "bigint", auto_increment = by_default)]
                    #[db(sqlite_type = "integer")]
                    id: Option<i64>,
                }
                "#,
                "`#[db(auto_increment)]` field must not be `Option`",
            ),
            (
                r#"
                #[db(table = "t")]
                struct T {
                    #[db(primary_key, pgtype = "bigint", pgdefault = "1", auto_increment = by_default)]
                    #[db(sqlite_type = "integer")]
                    #[db(sqlite_default = "1")]
                    id: i64,
                }
                "#,
                "`#[db(auto_increment)]` cannot be combined with `pgdefault`",
            ),
            (
                r#"
                #[db(table = "t")]
                struct T {
                    #[db(primary_key, pgtype = "bigint")]
                    #[db(sqlite_type = "integer")]
                    id: i64,
                    #[db(pgtype = "bigint", generated(postgres = "1", sqlite = "1"), auto_increment = always)]
                    #[db(sqlite_type = "integer")]
                    v: i64,
                }
                "#,
                "`#[db(auto_increment)]` cannot be combined with `generated`",
            ),
            (
                r#"
                #[db(table = "t")]
                struct T {
                    #[db(primary_key, pgtype = "bigint")]
                    #[db(sqlite_type = "integer")]
                    id: i64,
                    #[db(pgtype = "bigint", pg_trigger = "fill_seq", auto_increment = always)]
                    #[db(sqlite_type = "integer")]
                    seq: i64,
                }
                "#,
                "`#[db(pg_trigger)]` cannot be combined with `auto_increment`",
            ),
            (
                r#"
                #[db(table = "t")]
                struct T {
                    #[db(primary_key, pgtype = "bigint")]
                    #[db(sqlite_type = "integer")]
                    id: i64,
                    #[db(version, pgtype = "bigint", auto_increment = by_default)]
                    #[db(sqlite_type = "integer")]
                    version: i64,
                }
                "#,
                "`#[db(auto_increment)]` can only be combined with `primary_key`",
            ),
            (
                r#"
                #[db(table = "t")]
                struct T {
                    #[db(primary_key, write_guard, pgtype = "bigint", auto_increment = by_default)]
                    #[db(sqlite_type = "integer")]
                    id: i64,
                }
                "#,
                "`#[db(auto_increment)]` can only be combined with `primary_key`",
            ),
        ] {
            let message = error(snippet);
            assert!(message.contains(expected), "{message}");
        }
    }
}
