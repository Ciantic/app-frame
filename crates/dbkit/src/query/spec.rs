//! Target-neutral query route schema metadata (`QueryRouteSpec`) for SDK/OpenAPI generation.

use crate::Cardinality;
use crate::FilterOperator;
use crate::Meta;
use crate::Queryable;
use crate::Selectable;
use crate::query::GraphTable;
use crate::query::QueryGraph;
use crate::query::graph::source_name_of;
use serde::Deserialize;
use serde::Serialize;
use std::collections::VecDeque;

/// Cardinality of an includable relation in [`QueryRelationSpec`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryRelationCardinality {
    One,
    OptionalOne,
    Many,
}

impl From<Cardinality> for QueryRelationCardinality {
    fn from(value: Cardinality) -> Self {
        match value {
            Cardinality::One => QueryRelationCardinality::One,
            Cardinality::OptionalOne => QueryRelationCardinality::OptionalOne,
            Cardinality::Many => QueryRelationCardinality::Many,
        }
    }
}

/// Target-neutral descriptor of one queryable column for SDK/schema generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryFieldSpec {
    pub name: String,
    pub pg_type: String,
    pub nullable: bool,
    pub orderable: bool,
    pub allowed_ops: Vec<FilterOperator>,
}

/// Target-neutral descriptor of one includable relation edge on a queryable entity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryRelationSpec {
    pub name: String,
    pub target_entity: String,
    pub cardinality: QueryRelationCardinality,
}

/// Target-neutral descriptor of a single `Queryable` entity (columns and outgoing relations).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryEntitySpec {
    pub entity_name: String,
    pub table: String,
    pub fields: Vec<QueryFieldSpec>,
    pub relations: Vec<QueryRelationSpec>,
}

/// Target-neutral descriptor of a queryable HTTP route: its root entity and all entities reachable via `include`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryRouteSpec {
    pub root_entity: String,
    pub entities: Vec<QueryEntitySpec>,
}

impl QueryRouteSpec {
    /// Builds a [`QueryRouteSpec`] by BFS from root model `M` across `graph`.
    pub fn build<M: Queryable + Selectable>(graph: &QueryGraph) -> Self
    where
        M::Select: serde::Serialize,
    {
        let root_meta = M::meta();
        let root_source = source_name_of::<M>(root_meta);
        let effective_graph = if graph.find_table(root_source).is_some() {
            graph.clone()
        } else {
            graph.clone().add_model::<M>()
        };

        let mut queue = VecDeque::new();
        let mut visited: Vec<&'static str> = Vec::new();
        let mut entities = Vec::new();
        queue.push_back(root_source);

        while let Some(source_name) = queue.pop_front() {
            if visited.contains(&source_name) {
                continue;
            }
            visited.push(source_name);

            if let Some(gt) = effective_graph.find_table(source_name) {
                entities.push(graph_table_to_spec(&effective_graph, gt));
                for rel in effective_graph.relations_from(source_name) {
                    if !visited.contains(&rel.dst_table) {
                        queue.push_back(rel.dst_table);
                    }
                }
            }
        }

        Self {
            root_entity: M::ENTITY_NAME.to_owned(),
            entities,
        }
    }

    /// Finds the [`QueryEntitySpec`] for `entity_name`.
    pub fn find_entity(&self, entity_name: &str) -> Option<&QueryEntitySpec> {
        self.entities
            .iter()
            .find(|entity| entity.entity_name == entity_name)
    }
}

fn graph_table_to_spec(graph: &QueryGraph, gt: &GraphTable) -> QueryEntitySpec {
    let table = match gt.meta {
        Meta::Table(meta) => meta.table,
        Meta::SubQuery(_) | Meta::Fragment(_) => gt.source_name,
    };

    let fields = gt
        .columns
        .iter()
        .map(|col| QueryFieldSpec {
            name: col.name().to_owned(),
            pg_type: col.pg_type().to_owned(),
            nullable: col.nullable(),
            orderable: col.orderable(),
            allowed_ops: col.query_ops().to_vec(),
        })
        .collect();

    let relations = graph
        .relations_from(gt.source_name)
        .into_iter()
        .filter_map(|rel| {
            graph
                .find_table(rel.dst_table)
                .map(|dst| QueryRelationSpec {
                    name: rel.name.to_owned(),
                    target_entity: dst.entity_name.to_owned(),
                    cardinality: rel.cardinality.into(),
                })
        })
        .collect();

    QueryEntitySpec {
        entity_name: gt.entity_name.to_owned(),
        table: table.to_owned(),
        fields,
        relations,
    }
}
