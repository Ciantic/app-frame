//! Target-neutral structured AST describing wire and domain schemas, plus registry and `Schema` trait.

use crate::MergeAction;
use crate::MergeOutcome;
use std::fmt;
use std::marker::PhantomData;

/// Target-neutral structured AST describing wire and domain schemas.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SchemaExpr {
    String,
    Email,
    Uuid,
    UuidV7,
    IsoDatetime {
        offset: bool,
    },
    IsoDate,
    IsoTime,
    Number,
    Int,
    BigIntString {
        min: Option<i128>,
        max: Option<i128>,
    },
    Boolean,
    Null,
    #[default]
    Unknown,
    Literal(String),
    Enum(Vec<String>),
    Regex {
        inner: Box<SchemaExpr>,
        pattern: String,
        flags: String,
    },
    Min {
        inner: Box<SchemaExpr>,
        n: i128,
    },
    Max {
        inner: Box<SchemaExpr>,
        n: i128,
    },
    Nullable(Box<SchemaExpr>),
    Optional(Box<SchemaExpr>),
    ExactOptional(Box<SchemaExpr>),
    Array(Box<SchemaExpr>),
    Record {
        key: Box<SchemaExpr>,
        value: Box<SchemaExpr>,
    },
    Tuple(Vec<SchemaExpr>),
    Object {
        fields: Vec<SchemaField>,
        catchall: Option<Box<SchemaExpr>>,
    },
    Union(Vec<SchemaExpr>),
    DiscriminatedUnion {
        discriminator: String,
        members: Vec<SchemaExpr>,
    },
    Brand {
        inner: Box<SchemaExpr>,
        name: String,
    },
    Named {
        name: String,
        definition: Box<SchemaExpr>,
        description: Option<String>,
    },
    RecursiveRef(String),
}

/// Convenience field descriptor for building `SchemaExpr::Object`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaField {
    pub name: String,
    pub schema: SchemaExpr,
    pub optional: bool,
}

impl SchemaField {
    pub fn new(name: impl Into<String>, schema: SchemaExpr, optional: bool) -> Self {
        Self {
            name: name.into(),
            schema,
            optional,
        }
    }
}

/// Named top-level schema definition collected from a `SchemaExpr`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedSchemaDef {
    pub name: String,
    pub definition: SchemaExpr,
    pub description: Option<String>,
}

impl SchemaExpr {
    pub fn obj(fields: Vec<SchemaField>, catchall: Option<SchemaExpr>) -> Self {
        Self::Object {
            fields,
            catchall: catchall.map(Box::new),
        }
    }

    pub fn nullable(inner: SchemaExpr) -> Self {
        Self::Nullable(Box::new(inner))
    }

    pub fn optional(inner: SchemaExpr) -> Self {
        Self::Optional(Box::new(inner))
    }

    pub fn exact_optional(inner: SchemaExpr) -> Self {
        Self::ExactOptional(Box::new(inner))
    }

    pub fn array(elem: SchemaExpr) -> Self {
        Self::Array(Box::new(elem))
    }

    pub fn min(inner: SchemaExpr, n: i128) -> Self {
        Self::Min {
            inner: Box::new(inner),
            n,
        }
    }

    pub fn max(inner: SchemaExpr, n: i128) -> Self {
        Self::Max {
            inner: Box::new(inner),
            n,
        }
    }

    pub fn regex(inner: SchemaExpr, pattern: impl Into<String>, flags: impl Into<String>) -> Self {
        Self::Regex {
            inner: Box::new(inner),
            pattern: pattern.into(),
            flags: flags.into(),
        }
    }

    pub fn named(
        name: impl Into<String>,
        definition: SchemaExpr,
        description: Option<String>,
    ) -> Self {
        Self::Named {
            name: name.into(),
            definition: Box::new(definition),
            description,
        }
    }

    pub fn recursive_ref(name: impl Into<String>) -> Self {
        Self::RecursiveRef(name.into())
    }

    /// Strips outer `Named` and `Brand` layers so wrapper types can apply their own brand.
    pub fn unwrap_nominal(&self) -> &SchemaExpr {
        match self {
            Self::Named { definition, .. } => definition.unwrap_nominal(),
            Self::Brand { inner, .. } => inner.unwrap_nominal(),
            other => other,
        }
    }

    /// Wraps an inner schema in a branded `Named` definition, preserving outer `ExactOptional` or `Nullable`.
    pub fn brand_primitive(name: impl Into<String>, inner: SchemaExpr) -> Self {
        let name = name.into();
        let u = inner.unwrap_nominal().clone();
        match u {
            Self::ExactOptional(x) => Self::named(
                name.clone(),
                Self::exact_optional(Self::Brand {
                    inner: Box::new(x.unwrap_nominal().clone()),
                    name,
                }),
                None,
            ),
            Self::Nullable(x) => Self::named(
                name.clone(),
                Self::nullable(Self::Brand {
                    inner: Box::new(x.unwrap_nominal().clone()),
                    name,
                }),
                None,
            ),
            other => Self::named(
                name.clone(),
                Self::Brand {
                    inner: Box::new(other),
                    name,
                },
                None,
            ),
        }
    }

    /// Wraps an expression in a branded `Named` schema definition.
    pub fn branded(expr: SchemaExpr, name: impl Into<String>, description: Option<String>) -> Self {
        let name = name.into();
        Self::named(
            name.clone(),
            Self::Brand {
                inner: Box::new(expr.unwrap_nominal().clone()),
                name,
            },
            description,
        )
    }

    /// Compact structural debug summary of a `SchemaExpr`.
    pub fn describe(&self) -> String {
        match self {
            Self::String => "string".to_owned(),
            Self::Email => "email".to_owned(),
            Self::Uuid => "uuid".to_owned(),
            Self::UuidV7 => "uuidv7".to_owned(),
            Self::IsoDatetime { offset: true } => "isoDatetime(offset)".to_owned(),
            Self::IsoDatetime { offset: false } => "isoDatetime".to_owned(),
            Self::IsoDate => "isoDate".to_owned(),
            Self::IsoTime => "isoTime".to_owned(),
            Self::Number => "number".to_owned(),
            Self::Int => "int".to_owned(),
            Self::BigIntString { min, max } => format!("bigIntString({min:?}, {max:?})"),
            Self::Boolean => "boolean".to_owned(),
            Self::Null => "null".to_owned(),
            Self::Unknown => "unknown".to_owned(),
            Self::Literal(v) => format!("literal({v:?})"),
            Self::Enum(vals) => format!("enum({vals:?})"),
            Self::Regex {
                inner,
                pattern,
                flags,
            } => format!("regex({}, {pattern:?}, {flags:?})", inner.describe()),
            Self::Min { inner, n } => format!("min({}, {n})", inner.describe()),
            Self::Max { inner, n } => format!("max({}, {n})", inner.describe()),
            Self::Nullable(inner) => format!("nullable({})", inner.describe()),
            Self::Optional(inner) => format!("optional({})", inner.describe()),
            Self::ExactOptional(inner) => format!("exactOptional({})", inner.describe()),
            Self::Array(elem) => format!("array({})", elem.describe()),
            Self::Record { key, value } => {
                format!("record({}, {})", key.describe(), value.describe())
            }
            Self::Tuple(elems) => {
                let items: Vec<String> = elems.iter().map(Self::describe).collect();
                format!("tuple([{}])", items.join(", "))
            }
            Self::Object { fields, catchall } => {
                let items: Vec<String> = fields
                    .iter()
                    .map(|f| {
                        let opt = if f.optional { "?" } else { "" };
                        format!("{}{opt}: {}", f.name, f.schema.describe())
                    })
                    .collect();
                let ca = match catchall {
                    Some(c) => format!(", ...{}", c.describe()),
                    None => String::new(),
                };
                format!("object({{{}{ca}}})", items.join(", "))
            }
            Self::Union(members) => {
                let items: Vec<String> = members.iter().map(Self::describe).collect();
                format!("union({})", items.join(" | "))
            }
            Self::DiscriminatedUnion {
                discriminator,
                members,
            } => {
                let items: Vec<String> = members.iter().map(Self::describe).collect();
                format!(
                    "discriminatedUnion({discriminator:?}, {})",
                    items.join(" | ")
                )
            }
            Self::Brand { inner, name } => format!("brand({}, {name:?})", inner.describe()),
            Self::Named { name, .. } => format!("named({name:?})"),
            Self::RecursiveRef(name) => format!("recursiveRef({name:?})"),
        }
    }

    /// Collects `Named` and `RecursiveRef` names referenced directly at the surface of `self`.
    pub fn collect_direct_refs(&self) -> Vec<String> {
        let mut acc = Vec::new();
        self.collect_direct_refs_aux(&mut acc);
        acc
    }

    fn collect_direct_refs_aux(&self, acc: &mut Vec<String>) {
        match self {
            Self::Named { name, .. } | Self::RecursiveRef(name) => {
                if !acc.contains(name) {
                    acc.push(name.clone());
                }
            }
            Self::Regex { inner, .. }
            | Self::Min { inner, .. }
            | Self::Max { inner, .. }
            | Self::Nullable(inner)
            | Self::Optional(inner)
            | Self::ExactOptional(inner)
            | Self::Array(inner)
            | Self::Brand { inner, .. } => inner.collect_direct_refs_aux(acc),
            Self::Record { key, value } => {
                key.collect_direct_refs_aux(acc);
                value.collect_direct_refs_aux(acc);
            }
            Self::Tuple(elems)
            | Self::Union(elems)
            | Self::DiscriminatedUnion { members: elems, .. } => {
                for el in elems {
                    el.collect_direct_refs_aux(acc);
                }
            }
            Self::Object { fields, catchall } => {
                for f in fields {
                    f.schema.collect_direct_refs_aux(acc);
                }
                if let Some(ca) = catchall {
                    ca.collect_direct_refs_aux(acc);
                }
            }
            _ => {}
        }
    }

    /// Returns `true` if `self` is a bare `Named` or `RecursiveRef` reference.
    pub fn is_named_ref(&self) -> bool {
        matches!(self, Self::Named { .. } | Self::RecursiveRef(_))
    }

    /// Returns `true` if `RecursiveRef` appears at the surface of `self` without descending into `Named`.
    pub fn contains_direct_recursive_ref(&self) -> bool {
        match self {
            Self::RecursiveRef(_) => true,
            Self::Named { .. } => false,
            Self::Regex { inner, .. }
            | Self::Min { inner, .. }
            | Self::Max { inner, .. }
            | Self::Nullable(inner)
            | Self::Optional(inner)
            | Self::ExactOptional(inner)
            | Self::Array(inner)
            | Self::Brand { inner, .. } => inner.contains_direct_recursive_ref(),
            Self::Record { key, value } => {
                key.contains_direct_recursive_ref() || value.contains_direct_recursive_ref()
            }
            Self::Tuple(elems)
            | Self::Union(elems)
            | Self::DiscriminatedUnion { members: elems, .. } => {
                elems.iter().any(Self::contains_direct_recursive_ref)
            }
            Self::Object { fields, catchall } => {
                fields
                    .iter()
                    .any(|f| f.schema.contains_direct_recursive_ref())
                    || catchall
                        .as_deref()
                        .is_some_and(Self::contains_direct_recursive_ref)
            }
            _ => false,
        }
    }

    /// Collects `RecursiveRef` target names at the surface of `self` without descending into `Named`.
    pub fn collect_recursive_ref_targets(&self) -> Vec<String> {
        let mut acc = Vec::new();
        self.collect_recursive_ref_targets_aux(&mut acc);
        acc
    }

    fn collect_recursive_ref_targets_aux(&self, acc: &mut Vec<String>) {
        match self {
            Self::RecursiveRef(name) => {
                if !acc.contains(name) {
                    acc.push(name.clone());
                }
            }
            Self::Named { .. } => {}
            Self::Regex { inner, .. }
            | Self::Min { inner, .. }
            | Self::Max { inner, .. }
            | Self::Nullable(inner)
            | Self::Optional(inner)
            | Self::ExactOptional(inner)
            | Self::Array(inner)
            | Self::Brand { inner, .. } => inner.collect_recursive_ref_targets_aux(acc),
            Self::Record { key, value } => {
                key.collect_recursive_ref_targets_aux(acc);
                value.collect_recursive_ref_targets_aux(acc);
            }
            Self::Tuple(elems)
            | Self::Union(elems)
            | Self::DiscriminatedUnion { members: elems, .. } => {
                for el in elems {
                    el.collect_recursive_ref_targets_aux(acc);
                }
            }
            Self::Object { fields, catchall } => {
                for f in fields {
                    f.schema.collect_recursive_ref_targets_aux(acc);
                }
                if let Some(ca) = catchall {
                    ca.collect_recursive_ref_targets_aux(acc);
                }
            }
            _ => {}
        }
    }

    /// Returns `true` if `self` is an object schema (possibly `Named`) whose fields are all optional.
    pub fn is_all_optional_object(&self) -> bool {
        match self {
            Self::Named { definition, .. } => definition.is_all_optional_object(),
            Self::Object { fields, .. } => fields.iter().all(|f| {
                f.optional || matches!(f.schema, Self::Optional(_) | Self::ExactOptional(_))
            }),
            _ => false,
        }
    }

    /// Returns `true` if `Brand` appears anywhere in `self`.
    pub fn uses_brand(&self) -> bool {
        match self {
            Self::Brand { .. } => true,
            Self::Regex { inner, .. }
            | Self::Min { inner, .. }
            | Self::Max { inner, .. }
            | Self::Nullable(inner)
            | Self::Optional(inner)
            | Self::ExactOptional(inner)
            | Self::Array(inner)
            | Self::Named {
                definition: inner, ..
            } => inner.uses_brand(),
            Self::Record { key, value } => key.uses_brand() || value.uses_brand(),
            Self::Tuple(elems)
            | Self::Union(elems)
            | Self::DiscriminatedUnion { members: elems, .. } => elems.iter().any(Self::uses_brand),
            Self::Object { fields, catchall } => {
                fields.iter().any(|f| f.schema.uses_brand())
                    || catchall.as_deref().is_some_and(Self::uses_brand)
            }
            _ => false,
        }
    }
}

impl fmt::Display for SchemaExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.describe())
    }
}

/// Errors raised when registering or validating schemas in a `SchemaRegistry`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaRegistryError {
    NameConflict {
        name: String,
        existing: SchemaExpr,
        incoming: SchemaExpr,
    },
    UnresolvedRef {
        name: String,
        referenced_by: String,
    },
}

impl fmt::Display for SchemaRegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NameConflict {
                name,
                existing,
                incoming,
            } => write!(
                f,
                "Schema name conflict for '{name}': existing '{}' vs incoming '{}'",
                existing.describe(),
                incoming.describe()
            ),
            Self::UnresolvedRef {
                name,
                referenced_by,
            } => write!(
                f,
                "Unresolved schema ref '{name}' referenced by '{referenced_by}'"
            ),
        }
    }
}

impl std::error::Error for SchemaRegistryError {}

/// Deduplicated, dependency-ordered registry of named schema definitions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SchemaRegistry {
    pub defs: Vec<NamedSchemaDef>,
}

impl SchemaRegistry {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.defs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }

    pub fn find(&self, name: &str) -> Option<&NamedSchemaDef> {
        self.defs.iter().find(|d| d.name == name)
    }

    pub fn names(&self) -> Vec<&str> {
        self.defs.iter().map(|d| d.name.as_str()).collect()
    }

    fn add_named_def(&mut self, defn: NamedSchemaDef) -> Result<(), SchemaRegistryError> {
        match self.defs.iter().position(|d| d.name == defn.name) {
            None => {
                self.defs.push(defn);
                Ok(())
            }
            Some(idx) => {
                let existing = &mut self.defs[idx];
                if existing.definition != defn.definition {
                    return Err(SchemaRegistryError::NameConflict {
                        name: defn.name,
                        existing: existing.definition.clone(),
                        incoming: defn.definition,
                    });
                }
                if existing.description.is_none() && defn.description.is_some() {
                    existing.description = defn.description;
                }
                Ok(())
            }
        }
    }

    /// Registers all `Named` schemas reachable from `expr` in post-order (dependencies before dependents).
    pub fn register(&mut self, expr: &SchemaExpr) -> Result<(), SchemaRegistryError> {
        match expr {
            SchemaExpr::Regex { inner, .. }
            | SchemaExpr::Min { inner, .. }
            | SchemaExpr::Max { inner, .. }
            | SchemaExpr::Nullable(inner)
            | SchemaExpr::Optional(inner)
            | SchemaExpr::ExactOptional(inner)
            | SchemaExpr::Array(inner)
            | SchemaExpr::Brand { inner, .. } => self.register(inner),
            SchemaExpr::Record { key, value } => {
                self.register(key)?;
                self.register(value)
            }
            SchemaExpr::Tuple(elems)
            | SchemaExpr::Union(elems)
            | SchemaExpr::DiscriminatedUnion { members: elems, .. } => {
                for el in elems {
                    self.register(el)?;
                }
                Ok(())
            }
            SchemaExpr::Object { fields, catchall } => {
                for f in fields {
                    self.register(&f.schema)?;
                }
                if let Some(ca) = catchall {
                    self.register(ca)?;
                }
                Ok(())
            }
            SchemaExpr::Named {
                name,
                definition,
                description,
            } => {
                self.register(definition)?;
                self.add_named_def(NamedSchemaDef {
                    name: name.clone(),
                    definition: (**definition).clone(),
                    description: description.clone(),
                })
            }
            _ => Ok(()),
        }
    }

    pub fn register_all(&mut self, exprs: &[SchemaExpr]) -> Result<(), SchemaRegistryError> {
        for expr in exprs {
            self.register(expr)?;
        }
        Ok(())
    }

    pub fn register_type<T: Schema>(&mut self) -> Result<(), SchemaRegistryError> {
        self.register(&T::schema())
    }

    pub fn merge(&mut self, other: SchemaRegistry) -> Result<(), SchemaRegistryError> {
        for defn in other.defs {
            self.add_named_def(defn)?;
        }
        Ok(())
    }

    /// Verifies that every `RecursiveRef` inside registered schema definitions resolves in `self`.
    pub fn validate_refs(&self) -> Result<(), SchemaRegistryError> {
        for d in &self.defs {
            for ref_name in d.definition.collect_recursive_ref_targets() {
                if self.find(&ref_name).is_none() {
                    return Err(SchemaRegistryError::UnresolvedRef {
                        name: ref_name,
                        referenced_by: d.name.clone(),
                    });
                }
            }
        }
        Ok(())
    }
}

/// Associates a Rust type with its target-neutral `SchemaExpr` AST.
pub trait Schema {
    fn schema() -> SchemaExpr;
}

/// Autoref probe allowing macros to query `Schema` when implemented without failing otherwise.
pub struct SchemaProbe<T: ?Sized>(PhantomData<fn() -> T>);

impl<T: ?Sized> SchemaProbe<T> {
    pub const fn new() -> Self {
        Self(PhantomData)
    }
}

impl<T: ?Sized> Default for SchemaProbe<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[doc(hidden)]
pub trait HasSchema {
    fn probe_schema(&self) -> SchemaExpr;
    fn probe_opt_schema(&self) -> Option<SchemaExpr>;
}

impl<T: Schema + ?Sized> HasSchema for &SchemaProbe<T> {
    fn probe_schema(&self) -> SchemaExpr {
        T::schema()
    }

    fn probe_opt_schema(&self) -> Option<SchemaExpr> {
        Some(T::schema())
    }
}

#[doc(hidden)]
pub trait FallbackSchema {
    fn probe_schema(&self) -> SchemaExpr;
    fn probe_opt_schema(&self) -> Option<SchemaExpr>;
}

impl<T: ?Sized> FallbackSchema for SchemaProbe<T> {
    fn probe_schema(&self) -> SchemaExpr {
        SchemaExpr::Unknown
    }

    fn probe_opt_schema(&self) -> Option<SchemaExpr> {
        None
    }
}

impl Schema for String {
    fn schema() -> SchemaExpr {
        SchemaExpr::String
    }
}

impl Schema for &'static str {
    fn schema() -> SchemaExpr {
        SchemaExpr::String
    }
}

impl Schema for bool {
    fn schema() -> SchemaExpr {
        SchemaExpr::Boolean
    }
}

impl Schema for f32 {
    fn schema() -> SchemaExpr {
        SchemaExpr::Number
    }
}

impl Schema for f64 {
    fn schema() -> SchemaExpr {
        SchemaExpr::Number
    }
}

impl Schema for i8 {
    fn schema() -> SchemaExpr {
        SchemaExpr::Int
    }
}

impl Schema for i16 {
    fn schema() -> SchemaExpr {
        SchemaExpr::Int
    }
}

impl Schema for i32 {
    fn schema() -> SchemaExpr {
        SchemaExpr::Int
    }
}

impl Schema for i64 {
    fn schema() -> SchemaExpr {
        SchemaExpr::Int
    }
}

impl Schema for isize {
    fn schema() -> SchemaExpr {
        SchemaExpr::Int
    }
}

impl Schema for u8 {
    fn schema() -> SchemaExpr {
        SchemaExpr::min(SchemaExpr::Int, 0)
    }
}

impl Schema for u16 {
    fn schema() -> SchemaExpr {
        SchemaExpr::min(SchemaExpr::Int, 0)
    }
}

impl Schema for u32 {
    fn schema() -> SchemaExpr {
        SchemaExpr::min(SchemaExpr::Int, 0)
    }
}

impl Schema for u64 {
    fn schema() -> SchemaExpr {
        SchemaExpr::min(SchemaExpr::Int, 0)
    }
}

impl Schema for usize {
    fn schema() -> SchemaExpr {
        SchemaExpr::min(SchemaExpr::Int, 0)
    }
}

impl Schema for () {
    fn schema() -> SchemaExpr {
        SchemaExpr::Null
    }
}

impl Schema for serde_json::Value {
    fn schema() -> SchemaExpr {
        SchemaExpr::Unknown
    }
}

impl Schema for uuid::Uuid {
    fn schema() -> SchemaExpr {
        SchemaExpr::Uuid
    }
}

impl Schema for chrono::DateTime<chrono::Utc> {
    fn schema() -> SchemaExpr {
        SchemaExpr::IsoDatetime { offset: true }
    }
}

impl Schema for chrono::NaiveDateTime {
    fn schema() -> SchemaExpr {
        SchemaExpr::IsoDatetime { offset: false }
    }
}

impl Schema for chrono::NaiveDate {
    fn schema() -> SchemaExpr {
        SchemaExpr::IsoDate
    }
}

impl Schema for chrono::NaiveTime {
    fn schema() -> SchemaExpr {
        SchemaExpr::IsoTime
    }
}

impl Schema for rust_decimal::Decimal {
    fn schema() -> SchemaExpr {
        SchemaExpr::regex(SchemaExpr::String, r"^-?[0-9]+(\.[0-9]+)?$", "")
    }
}

impl<T: Schema> Schema for Option<T> {
    fn schema() -> SchemaExpr {
        SchemaExpr::exact_optional(T::schema())
    }
}

impl<T: Schema> Schema for Vec<T> {
    fn schema() -> SchemaExpr {
        SchemaExpr::array(T::schema())
    }
}

impl Schema for MergeAction {
    fn schema() -> SchemaExpr {
        SchemaExpr::named(
            "MergeAction",
            SchemaExpr::Enum(vec!["inserted".to_owned(), "updated".to_owned()]),
            None,
        )
    }
}

impl<T: Schema> Schema for MergeOutcome<T> {
    fn schema() -> SchemaExpr {
        let inner = T::schema();
        let name = match &inner {
            SchemaExpr::Named { name, .. } => format!("MergeOutcome{name}"),
            _ => "MergeOutcome".to_owned(),
        };
        SchemaExpr::named(
            name,
            SchemaExpr::obj(
                vec![
                    SchemaField::new("action", MergeAction::schema(), false),
                    SchemaField::new("value", inner, false),
                ],
                None,
            ),
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct LocalNoSchema;

    #[test]
    fn schema_probe_uses_has_schema_over_fallback() {
        assert_eq!(
            (&&SchemaProbe::<String>::new()).probe_schema(),
            SchemaExpr::String
        );
        assert_eq!(
            (&&SchemaProbe::<LocalNoSchema>::new()).probe_schema(),
            SchemaExpr::Unknown
        );
    }
}
