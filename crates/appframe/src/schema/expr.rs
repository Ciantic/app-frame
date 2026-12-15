//! Schema AST expressions (`SchemaExpr`) and object field descriptors (`SchemaField`).

use std::fmt;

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
