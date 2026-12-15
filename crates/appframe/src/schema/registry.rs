//! Deduplicated, dependency-ordered registry of named schema definitions.

use super::core::Schema;
use super::expr::SchemaExpr;
use std::fmt;

/// Named top-level schema definition collected from a `SchemaExpr`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedSchemaDef {
    pub name: String,
    pub definition: SchemaExpr,
    pub description: Option<String>,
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
