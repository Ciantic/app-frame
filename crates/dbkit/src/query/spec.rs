//! Target-neutral query route schema metadata (`QueryRouteSpec`) for SDK/OpenAPI generation.

use crate::Cardinality;
use crate::FilterOperator;
use crate::Meta;
use crate::Queryable;
use crate::SchemaExpr;
use crate::SchemaField;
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
    #[serde(skip)]
    pub scalar_schema: SchemaExpr,
    #[serde(skip)]
    pub elem_schema: Option<SchemaExpr>,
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

    /// Returns `true` if `entity_name` is targeted by any `One` or `OptionalOne` relation in `self`.
    pub fn is_referenced_as_one(&self, entity_name: &str) -> bool {
        self.entities.iter().any(|entity| {
            entity.relations.iter().any(|rel| {
                rel.target_entity == entity_name
                    && matches!(
                        rel.cardinality,
                        QueryRelationCardinality::One | QueryRelationCardinality::OptionalOne
                    )
            })
        })
    }

    /// Collects all named `SchemaExpr`s needed to register every entity in `self` into a `SchemaRegistry`.
    pub fn all_schema_exprs(&self) -> Vec<SchemaExpr> {
        let mut out = Vec::new();
        for entity in &self.entities {
            out.push(entity.query_schema_expr());
            if self.is_referenced_as_one(&entity.entity_name) {
                out.push(entity.reference_include_schema_expr());
            }
            out.push(entity.projection_schema_expr());
        }
        out
    }
}

impl QueryFieldSpec {
    /// Wire schema for a selected column value inside a projection object.
    pub fn projection_field_schema(&self) -> SchemaExpr {
        if self.nullable {
            SchemaExpr::nullable(self.scalar_schema.clone())
        } else {
            self.scalar_schema.clone()
        }
    }
}

impl QueryEntitySpec {
    pub fn has_orderable_fields(&self) -> bool {
        self.fields.iter().any(|f| f.orderable)
    }

    pub fn has_filterable_fields(&self) -> bool {
        self.fields.iter().any(|f| !f.allowed_ops.is_empty())
    }

    pub fn has_relations(&self) -> bool {
        !self.relations.is_empty()
    }

    /// Named enum schema `{Entity}Field` listing all selectable column names.
    pub fn field_schema_expr(&self) -> SchemaExpr {
        let names = self.fields.iter().map(|f| f.name.clone()).collect();
        SchemaExpr::named(
            format!("{}Field", self.entity_name),
            SchemaExpr::Enum(names),
            None,
        )
    }

    /// Named object schema `{Entity}Filter` listing `and`, `or`, and all allowed column operators.
    pub fn filter_schema_expr(&self) -> Option<SchemaExpr> {
        if !self.has_filterable_fields() {
            return None;
        }
        let filter_name = format!("{}Filter", self.entity_name);
        let mut fields = vec![
            SchemaField::new(
                "and",
                SchemaExpr::array(SchemaExpr::recursive_ref(&filter_name)),
                true,
            ),
            SchemaField::new(
                "or",
                SchemaExpr::array(SchemaExpr::recursive_ref(&filter_name)),
                true,
            ),
        ];
        for f in &self.fields {
            let has_eq = f.allowed_ops.contains(&FilterOperator::Eq);
            let has_is_null = f.allowed_ops.contains(&FilterOperator::IsNull);
            if has_eq && (f.nullable || has_is_null) {
                fields.push(SchemaField::new(
                    &f.name,
                    SchemaExpr::nullable(f.scalar_schema.clone()),
                    true,
                ));
            } else if has_eq {
                fields.push(SchemaField::new(&f.name, f.scalar_schema.clone(), true));
            } else if has_is_null {
                fields.push(SchemaField::new(&f.name, SchemaExpr::Null, true));
            }

            for &op in &f.allowed_ops {
                match op {
                    FilterOperator::Eq => {}
                    FilterOperator::Neq => {
                        let ty = if f.nullable {
                            SchemaExpr::nullable(f.scalar_schema.clone())
                        } else {
                            f.scalar_schema.clone()
                        };
                        fields.push(SchemaField::new(format!("{}__neq", f.name), ty, true));
                    }
                    FilterOperator::IsNull | FilterOperator::IsNotNull => {
                        fields.push(SchemaField::new(
                            format!("{}__{}", f.name, op.as_str()),
                            SchemaExpr::Boolean,
                            true,
                        ));
                    }
                    FilterOperator::Any | FilterOperator::NotAny => {
                        fields.push(SchemaField::new(
                            format!("{}__{}", f.name, op.as_str()),
                            SchemaExpr::array(f.scalar_schema.clone()),
                            true,
                        ));
                    }
                    FilterOperator::Between | FilterOperator::NotBetween => {
                        fields.push(SchemaField::new(
                            format!("{}__{}", f.name, op.as_str()),
                            SchemaExpr::Tuple(vec![
                                f.scalar_schema.clone(),
                                f.scalar_schema.clone(),
                            ]),
                            true,
                        ));
                    }
                    FilterOperator::Contains | FilterOperator::NotContains => {
                        let arg_schema = f
                            .elem_schema
                            .clone()
                            .unwrap_or_else(|| f.scalar_schema.clone());
                        fields.push(SchemaField::new(
                            format!("{}__{}", f.name, op.as_str()),
                            arg_schema,
                            true,
                        ));
                    }
                    FilterOperator::Overlaps
                    | FilterOperator::NotOverlaps
                    | FilterOperator::ContainsAll
                    | FilterOperator::NotContainsAll => {
                        let arg_schema = f
                            .elem_schema
                            .clone()
                            .unwrap_or_else(|| f.scalar_schema.clone());
                        fields.push(SchemaField::new(
                            format!("{}__{}", f.name, op.as_str()),
                            SchemaExpr::array(arg_schema),
                            true,
                        ));
                    }
                    other => {
                        fields.push(SchemaField::new(
                            format!("{}__{}", f.name, other.as_str()),
                            f.scalar_schema.clone(),
                            true,
                        ));
                    }
                }
            }
        }
        Some(SchemaExpr::named(
            filter_name,
            SchemaExpr::obj(fields, None),
            None,
        ))
    }

    /// Named enum schema `{Entity}OrderBy` listing `<field>`, `<field> asc`, and `<field> desc`.
    pub fn order_by_schema_expr(&self) -> Option<SchemaExpr> {
        if !self.has_orderable_fields() {
            return None;
        }
        let mut vals = Vec::new();
        for f in &self.fields {
            if f.orderable {
                vals.push(f.name.clone());
                vals.push(format!("{} asc", f.name));
                vals.push(format!("{} desc", f.name));
            }
        }
        Some(SchemaExpr::named(
            format!("{}OrderBy", self.entity_name),
            SchemaExpr::Enum(vals),
            None,
        ))
    }

    /// Named object schema `{Entity}Include` mapping each outgoing relation to its child query schema.
    pub fn include_schema_expr(&self) -> Option<SchemaExpr> {
        if !self.has_relations() {
            return None;
        }
        let fields = self
            .relations
            .iter()
            .map(|r| {
                let target_ref = match r.cardinality {
                    QueryRelationCardinality::One | QueryRelationCardinality::OptionalOne => {
                        SchemaExpr::recursive_ref(format!("{}ReferenceInclude", r.target_entity))
                    }
                    QueryRelationCardinality::Many => {
                        SchemaExpr::recursive_ref(format!("{}Query", r.target_entity))
                    }
                };
                SchemaField::new(&r.name, SchemaExpr::nullable(target_ref), true)
            })
            .collect();
        Some(SchemaExpr::named(
            format!("{}Include", self.entity_name),
            SchemaExpr::obj(fields, None),
            None,
        ))
    }

    /// Named object schema `{Entity}ReferenceInclude` for `One`/`OptionalOne` includes.
    pub fn reference_include_schema_expr(&self) -> SchemaExpr {
        let mut fields = vec![SchemaField::new(
            "select",
            SchemaExpr::nullable(SchemaExpr::array(self.field_schema_expr())),
            true,
        )];
        if let Some(inc) = self.include_schema_expr() {
            fields.push(SchemaField::new("include", SchemaExpr::nullable(inc), true));
        }
        SchemaExpr::named(
            format!("{}ReferenceInclude", self.entity_name),
            SchemaExpr::obj(fields, None),
            None,
        )
    }

    /// Named object schema `{Entity}Query` for root queries and `Many` child includes.
    pub fn query_schema_expr(&self) -> SchemaExpr {
        let mut fields = vec![SchemaField::new(
            "select",
            SchemaExpr::nullable(SchemaExpr::array(self.field_schema_expr())),
            true,
        )];
        if let Some(inc) = self.include_schema_expr() {
            fields.push(SchemaField::new("include", SchemaExpr::nullable(inc), true));
        }
        if let Some(flt) = self.filter_schema_expr() {
            fields.push(SchemaField::new("filters", SchemaExpr::nullable(flt), true));
        }
        if let Some(ord) = self.order_by_schema_expr() {
            fields.push(SchemaField::new(
                "order_by",
                SchemaExpr::nullable(SchemaExpr::array(ord)),
                true,
            ));
        }
        fields.push(SchemaField::new(
            "limit",
            SchemaExpr::nullable(SchemaExpr::min(SchemaExpr::Int, 0)),
            true,
        ));
        fields.push(SchemaField::new(
            "offset",
            SchemaExpr::nullable(SchemaExpr::min(SchemaExpr::Int, 0)),
            true,
        ));
        SchemaExpr::named(
            format!("{}Query", self.entity_name),
            SchemaExpr::obj(fields, None),
            None,
        )
    }

    /// Named object schema `{Entity}Projection` with all columns and relations optional.
    pub fn projection_schema_expr(&self) -> SchemaExpr {
        let mut fields: Vec<SchemaField> = self
            .fields
            .iter()
            .map(|f| SchemaField::new(&f.name, f.projection_field_schema(), true))
            .collect();
        for r in &self.relations {
            let rel_schema = match r.cardinality {
                QueryRelationCardinality::One => {
                    SchemaExpr::recursive_ref(format!("{}Projection", r.target_entity))
                }
                QueryRelationCardinality::OptionalOne => SchemaExpr::nullable(
                    SchemaExpr::recursive_ref(format!("{}Projection", r.target_entity)),
                ),
                QueryRelationCardinality::Many => SchemaExpr::array(SchemaExpr::recursive_ref(
                    format!("{}Projection", r.target_entity),
                )),
            };
            fields.push(SchemaField::new(&r.name, rel_schema, true));
        }
        SchemaExpr::named(
            format!("{}Projection", self.entity_name),
            SchemaExpr::obj(fields, None),
            None,
        )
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
            scalar_schema: col.scalar_schema(),
            elem_schema: col.elem_schema(),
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
