//! Service-level registry of `Queryable` models and their includable `Relation` edges.

use crate::db::Cardinality;
use crate::db::ErasedColumn;
use crate::db::Meta;
use crate::db::Queryable;
use crate::db::SelectRow;
use crate::db::codec::DbRow;
use crate::db::query::Error;
use crate::db::query::Relation;
use indexmap::IndexMap;
use serde_json::Value;

/// Type-erased metadata for a `Queryable` model registered in a [`QueryGraph`].
#[derive(Clone, Copy)]
pub struct GraphTable {
    model_id: std::any::TypeId,
    pub entity_name: &'static str,
    pub source_name: &'static str,
    pub meta: Meta,
    pub query_permissions: &'static [&'static str],
    pub columns: &'static [&'static dyn ErasedColumn],
    pub(crate) decode_projection_json:
        fn(&DbRow, Option<&[&str]>, IndexMap<String, Value>) -> Result<Value, Error>,
}

impl GraphTable {
    /// Looks up a column by database name.
    pub fn column(&self, name: &str) -> Option<&'static dyn ErasedColumn> {
        self.columns
            .iter()
            .copied()
            .find(|column| column.name() == name)
    }
}

/// Type-erased relation edge connecting two [`GraphTable`]s in a [`QueryGraph`].
#[derive(Debug, Clone)]
pub struct GraphRelation {
    pub src_table: &'static str,
    pub dst_table: &'static str,
    pub name: &'static str,
    pub cardinality: Cardinality,
    pub local_key: &'static [&'static str],
    pub target_key: &'static [&'static str],
}

/// Registry of `Queryable` models and their includable `Relation` edges for `include` validation and execution.
#[derive(Clone, Default)]
pub struct QueryGraph {
    tables: Vec<GraphTable>,
    relations: Vec<GraphRelation>,
}

impl QueryGraph {
    pub const fn new() -> Self {
        Self {
            tables: Vec::new(),
            relations: Vec::new(),
        }
    }

    /// Minimal single-table graph for parse/render paths without registered relations.
    pub fn for_model<M: Queryable>() -> Self {
        let mut graph = Self::new();
        let meta = M::meta();
        let source_name = source_name_of::<M>(meta);
        graph.tables.push(GraphTable {
            model_id: std::any::TypeId::of::<M>(),
            entity_name: M::ENTITY_NAME,
            source_name,
            meta,
            query_permissions: meta.query_permissions(),
            columns: M::query_columns(),
            decode_projection_json: |_, _, _| Err(Error::MissingSelection),
        });
        graph
    }

    pub(crate) fn validate_schema<M: Queryable>(&self, schema: &crate::db::SchemaDefinition) {
        assert!(
            schema.contains::<M>(),
            "{} is absent from database",
            M::ENTITY_NAME
        );
        let mut pending = vec![source_name_of::<M>(M::meta())];
        let mut seen = std::collections::HashSet::new();
        while let Some(name) = pending.pop() {
            if seen.insert(name) {
                let table = self.find_table(name).expect("missing query source");
                assert!(
                    schema.models.contains(&table.model_id),
                    "{} is absent from database",
                    name
                );
                pending.extend(
                    self.relations_from(name)
                        .into_iter()
                        .map(|rel| rel.dst_table),
                );
            }
        }
    }

    pub fn find_table(&self, source_name: &str) -> Option<&GraphTable> {
        self.tables
            .iter()
            .find(|table| table.source_name == source_name)
    }

    pub fn find_relation(&self, src_table: &str, rel_name: &str) -> Option<&GraphRelation> {
        self.relations
            .iter()
            .find(|rel| rel.src_table == src_table && rel.name == rel_name)
    }

    /// Returns all outgoing includable relations registered for `src_table`.
    pub fn relations_from(&self, src_table: &str) -> Vec<&GraphRelation> {
        self.relations
            .iter()
            .filter(|rel| rel.src_table == src_table)
            .collect()
    }

    /// Registers a `Queryable` model and its reachable relations in the graph.
    pub fn add_model<M: Queryable>(mut self) -> Self
    where
        M::Select: serde::Serialize,
    {
        self.register_model::<M>();
        self
    }

    fn register_model<M: Queryable>(&mut self)
    where
        M::Select: serde::Serialize,
    {
        let meta = M::meta();
        let source_name = source_name_of::<M>(meta);
        if self.find_table(source_name).is_some() {
            return;
        }
        self.tables.push(GraphTable {
            model_id: std::any::TypeId::of::<M>(),
            entity_name: M::ENTITY_NAME,
            source_name,
            meta,
            query_permissions: meta.query_permissions(),
            columns: M::query_columns(),
            decode_projection_json: |row, requested, included| {
                let select = M::Select::from_row_selected(row, requested, included)?;
                Ok(serde_json::to_value(select).expect("SelectRow serializes"))
            },
        });
        M::register_relations(self);
    }

    fn insert_relation<Src: Queryable, Dst: Queryable>(
        &mut self,
        rel: Relation<Src, Dst>,
    ) -> Result<(), Error>
    where
        Src::Select: serde::Serialize,
        Dst::Select: serde::Serialize,
    {
        let src_meta = Src::meta();
        let dst_meta = Dst::meta();
        let src_name = source_name_of::<Src>(src_meta);
        let dst_name = source_name_of::<Dst>(dst_meta);

        if !rel.includable {
            return Err(Error::InvalidRelation {
                relation: rel.name.to_owned(),
                reason: format!("relation `{}` on `{src_name}` is not includable", rel.name),
            });
        }
        if rel.local_key.is_empty() || rel.local_key.len() != rel.target_key.len() {
            return Err(Error::InvalidRelation {
                relation: rel.name.to_owned(),
                reason: format!(
                    "relation `{}` on `{src_name}` has invalid join columns",
                    rel.name
                ),
            });
        }
        for local_col in rel.local_key {
            if src_meta.column(local_col).is_none() {
                return Err(Error::InvalidRelation {
                    relation: rel.name.to_owned(),
                    reason: format!(
                        "relation `{}`: unknown local join column `{local_col}` on `{src_name}`",
                        rel.name
                    ),
                });
            }
        }
        for target_col in rel.target_key {
            if dst_meta.column(target_col).is_none() {
                return Err(Error::InvalidRelation {
                    relation: rel.name.to_owned(),
                    reason: format!(
                        "relation `{}`: unknown target join column `{target_col}` on `{dst_name}`",
                        rel.name
                    ),
                });
            }
        }
        if self.find_relation(src_name, rel.name).is_some() {
            return Err(Error::InvalidRelation {
                relation: rel.name.to_owned(),
                reason: format!("duplicate relation `{}` on `{src_name}`", rel.name),
            });
        }

        self.relations.push(GraphRelation {
            src_table: src_name,
            dst_table: dst_name,
            name: rel.name,
            cardinality: rel.cardinality,
            local_key: rel.local_key,
            target_key: rel.target_key,
        });
        self.register_model::<Src>();
        self.register_model::<Dst>();
        Ok(())
    }

    /// Registers an includable `Relation<Src, Dst>` idempotently, panicking if the edge is invalid.
    pub fn register_relation<Src: Queryable, Dst: Queryable>(&mut self, rel: Relation<Src, Dst>)
    where
        Src::Select: serde::Serialize,
        Dst::Select: serde::Serialize,
    {
        if !rel.includable {
            return;
        }
        let src_name = source_name_of::<Src>(Src::meta());
        if self.find_relation(src_name, rel.name).is_some() {
            return;
        }
        self.insert_relation(rel)
            .unwrap_or_else(|error| panic!("invalid QueryGraph relation: {error}"));
    }

    /// Registers an includable `Relation<Src, Dst>` after validating join keys and duplicate names.
    pub fn add_relation<Src: Queryable, Dst: Queryable>(
        mut self,
        rel: Relation<Src, Dst>,
    ) -> Result<Self, Error>
    where
        Src::Select: serde::Serialize,
        Dst::Select: serde::Serialize,
    {
        self.insert_relation(rel)?;
        Ok(self)
    }

    /// Registers an includable `Relation<Src, Dst>` without returning a `Result` (panics on invalid edge).
    pub fn with_relation<Src: Queryable, Dst: Queryable>(self, rel: Relation<Src, Dst>) -> Self
    where
        Src::Select: serde::Serialize,
        Dst::Select: serde::Serialize,
    {
        self.add_relation(rel)
            .unwrap_or_else(|error| panic!("invalid QueryGraph relation: {error}"))
    }
}

pub(crate) fn source_name_of<M: Queryable>(meta: Meta) -> &'static str {
    match meta {
        Meta::Table(table) => table.table,
        Meta::SubQuery(_) | Meta::Fragment(_) => M::ENTITY_NAME,
    }
}
