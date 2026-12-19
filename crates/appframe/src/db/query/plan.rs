//! Two-phase query planning and batched split-query execution for `include` navigation.

use crate::db::Cardinality;
use crate::db::Column;
use crate::db::Db;
use crate::db::Dialect;
use crate::db::ErasedColumn;
use crate::db::Meta;
use crate::db::Queryable;
use crate::db::SelectRow;
use crate::db::codec::DbArguments;
use crate::db::codec::DbRow;
use crate::db::codec::FromDbRow;
use crate::db::query::Bind;
use crate::db::query::Combinator;
use crate::db::query::Error;
use crate::db::query::JoinKeyVal;
use crate::db::query::Query;
use crate::db::query::QueryGraph;
use crate::db::query::QueryLimits;
use crate::db::query::RawInclude;
use crate::db::query::RawQuery;
use crate::db::query::graph::source_name_of;
use crate::db::query::render::Renderer;
use crate::db::query::render::find_col;
use crate::db::query::render::push_identifier;
use crate::db::query::render::push_order_by;
use crate::db::query::render::push_select_list;
use crate::db::query::render::push_source;
use crate::db::query::render::render_model;
use crate::db::query::value::bind_join_key_array;
use crate::db::query::value::bind_join_key_scalar;
use crate::db::query::value::extract_join_key;
use indexmap::IndexMap;
use serde_json::Value;
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

const SQLITE_PARENT_KEY_SENTINEL: &str = "__DBKIT_PARENT_KEYS__";

/// A planned child split-query `SELECT` with `None` for leading parent join-key params and `Some` for static params.
pub struct PlannedChildSql {
    pub sql: String,
    pub params: Vec<Option<Arc<dyn Bind>>>,
    dialect: Dialect,
    join_col_names: Vec<&'static str>,
    join_col_types: Vec<&'static str>,
}

impl PlannedChildSql {
    /// Human-readable SQL with parent-key sentinel expanded for inspection.
    pub fn display_sql(&self) -> String {
        if !self.dialect.is_sqlite() {
            return self.sql.clone();
        }
        let replacement = if self.join_col_names.len() == 1 {
            let mut ident = String::new();
            push_identifier(&mut ident, self.join_col_names[0]);
            format!("{ident} IN (<parent-keys>)")
        } else {
            let idents: Vec<String> = self
                .join_col_names
                .iter()
                .map(|name| {
                    let mut ident = String::new();
                    push_identifier(&mut ident, name);
                    ident
                })
                .collect();
            format!("({}) IN (VALUES <parent-keys>)", idents.join(", "))
        };
        self.sql.replace(SQLITE_PARENT_KEY_SENTINEL, &replacement)
    }

    /// Binds the leading parent join-key arrays followed by static params (PostgreSQL).
    pub(crate) fn bind_params(
        &self,
        key_batches: &[Vec<JoinKeyVal>],
    ) -> Result<DbArguments, Error> {
        let mut arguments = DbArguments::for_dialect(self.dialect);
        for (idx, pg_type) in self.join_col_types.iter().enumerate() {
            let col_keys: Vec<JoinKeyVal> = key_batches
                .iter()
                .filter_map(|tuple| tuple.get(idx).cloned())
                .collect();
            bind_join_key_array(pg_type, &col_keys, &mut arguments)?;
        }
        for param in self.params.iter().skip(self.join_col_types.len()) {
            if let Some(value) = param {
                value.bind(&mut arguments)?;
            }
        }
        Ok(arguments)
    }

    /// Executes the planned child query against `db`, chunking SQLite `IN` / `VALUES` lists safely.
    pub(crate) async fn execute_batches(
        &self,
        db: &Db,
        key_batches: &[Vec<JoinKeyVal>],
    ) -> Result<Vec<DbRow>, Error> {
        if key_batches.is_empty() {
            return Ok(Vec::new());
        }
        if !self.dialect.is_sqlite() {
            let arguments = self.bind_params(key_batches)?;
            return Ok(db.fetch_all_raw(self.sql.clone(), arguments).await?);
        }

        let arity = self.join_col_names.len().max(1);
        let chunk_size = (900 / arity).max(1);
        let mut out = Vec::new();
        for chunk in key_batches.chunks(chunk_size) {
            let mut arguments = DbArguments::for_dialect(self.dialect);
            let predicate = if arity == 1 {
                let mut ident = String::new();
                push_identifier(&mut ident, self.join_col_names[0]);
                let placeholders = vec!["?"; chunk.len()].join(", ");
                for tuple in chunk {
                    bind_join_key_scalar(&tuple[0], &mut arguments)?;
                }
                format!("{ident} IN ({placeholders})")
            } else {
                let idents: Vec<String> = self
                    .join_col_names
                    .iter()
                    .map(|name| {
                        let mut ident = String::new();
                        push_identifier(&mut ident, name);
                        ident
                    })
                    .collect();
                let tuple_ph = format!("({})", vec!["?"; arity].join(", "));
                let values_list = vec![tuple_ph; chunk.len()].join(", ");
                for tuple in chunk {
                    for val in tuple {
                        bind_join_key_scalar(val, &mut arguments)?;
                    }
                }
                format!("({}) IN (VALUES {values_list})", idents.join(", "))
            };
            for param in self.params.iter().skip(self.join_col_types.len()) {
                if let Some(value) = param {
                    value.bind(&mut arguments)?;
                }
            }
            let sql = self.sql.replace(SQLITE_PARENT_KEY_SENTINEL, &predicate);
            out.extend(db.fetch_all_raw(sql, arguments).await?);
        }
        Ok(out)
    }
}

/// A planned split-query `SELECT` for an `include` or nested DTO relation, inspectable before execution.
pub struct PlannedChildQuery {
    pub path: Vec<String>,
    pub table_name: String,
    pub sql: String,
    pub params: Vec<Option<Arc<dyn Bind>>>,
}

impl fmt::Debug for PlannedChildQuery {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let params: Vec<Option<Value>> = self
            .params
            .iter()
            .map(|p| p.as_ref().map(|v| v.as_json()))
            .collect();
        formatter
            .debug_struct("PlannedChildQuery")
            .field("path", &self.path)
            .field("table_name", &self.table_name)
            .field("sql", &self.sql)
            .field("params", &params)
            .finish()
    }
}

type PlanDecoder<T> =
    Box<dyn FnOnce(Db, Vec<DbRow>) -> BoxFuture<'static, Result<Vec<T>, Error>> + Send>;

/// A validated, SQL-rendered query plan inspectable before execution on a [`Db`].
pub struct QueryPlan<T> {
    pub rendered: crate::db::query::Rendered,
    pub includes: Vec<PlannedChildQuery>,
    decoder: PlanDecoder<T>,
}

impl<T> QueryPlan<T> {
    pub(crate) fn new(
        rendered: crate::db::query::Rendered,
        includes: Vec<PlannedChildQuery>,
        decoder: PlanDecoder<T>,
    ) -> Self {
        Self {
            rendered,
            includes,
            decoder,
        }
    }

    pub fn sql(&self) -> &str {
        &self.rendered.sql
    }

    pub fn params(&self) -> &[Arc<dyn Bind>] {
        &self.rendered.values
    }

    pub fn includes(&self) -> &[PlannedChildQuery] {
        &self.includes
    }

    /// All SQL statements in the plan: root `SELECT` followed by each planned child split-query `SELECT`.
    pub fn all_sql(&self) -> Vec<&str> {
        let mut out = Vec::with_capacity(1 + self.includes.len());
        out.push(self.rendered.sql.as_str());
        for inc in &self.includes {
            out.push(inc.sql.as_str());
        }
        out
    }

    /// Executes the planned root query and any split-query `include`s on `db`.
    pub async fn execute(self, db: &Db) -> Result<Vec<T>, Error> {
        let crate::db::query::Rendered { sql, arguments, .. } = self.rendered;
        let parent_rows = db.fetch_all_raw(sql, arguments).await?;
        (self.decoder)(db.clone(), parent_rows).await
    }
}

impl<T> fmt::Display for QueryPlan<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(formatter, "SQL:\n  {}", self.rendered.sql)?;
        write!(
            formatter,
            "Params ({}): {:?}",
            self.rendered.values.len(),
            self.rendered.values_json()
        )?;
        for inc in &self.includes {
            let path = inc.path.join(".");
            let params: Vec<String> = inc
                .params
                .iter()
                .map(|p| match p {
                    Some(v) => v.as_json().to_string(),
                    None => "<parent-key>".to_owned(),
                })
                .collect();
            write!(
                formatter,
                "\nInclude [{path}] ({}):\n  {}\n  Params ({}): [{}]",
                inc.table_name,
                inc.sql,
                inc.params.len(),
                params.join(", ")
            )?;
        }
        Ok(())
    }
}

/// Renders a child split-query `SELECT` at plan time with `None` placeholders for parent join keys.
#[allow(clippy::too_many_arguments)]
pub fn render_child_batch_plan(
    meta: Meta,
    columns: &[&'static dyn ErasedColumn],
    local_and_target_cols: (&[&str], &[&str]),
    child_query: &RawQuery,
    is_many: bool,
    extra_select: &[&str],
    limits: &QueryLimits,
    dialect: Dialect,
) -> Result<PlannedChildSql, Error> {
    let (_, target_join_cols) = local_and_target_cols;
    if target_join_cols.is_empty() {
        return Err(Error::InvalidRelation {
            relation: "include".to_owned(),
            reason: "include relation has no join columns".to_owned(),
        });
    }

    let mut all_extra: Vec<&str> = target_join_cols.to_vec();
    for &extra in extra_select {
        if !all_extra.contains(&extra) {
            all_extra.push(extra);
        }
    }

    let mut select_sql = String::new();
    push_select_list(
        &mut select_sql,
        columns,
        child_query.select.as_deref(),
        &all_extra,
    )?;

    let (parent_pred, join_col_names, join_col_types) =
        render_parent_key_predicate(columns, target_join_cols, dialect)?;
    let key_count = join_col_types.len();

    let mut renderer = Renderer::new(limits, dialect);
    renderer.placeholders = key_count;

    let mut where_sql = format!(" WHERE {parent_pred}");
    if !child_query.filters.is_empty() {
        let mut filter_renderer = Renderer::new(limits, dialect);
        filter_renderer.placeholders = key_count;
        filter_renderer.level(columns, &child_query.filters, Combinator::And, 0)?;
        where_sql.push_str(" AND ");
        where_sql.push_str(&filter_renderer.sql);
        renderer.placeholders = filter_renderer.placeholders;
        renderer.values = filter_renderer.values;
    }

    let mut source_sql = String::new();
    push_source(meta, dialect, &mut source_sql)?;

    let sql = if !is_many {
        format!("SELECT {select_sql} FROM {source_sql}{where_sql}")
    } else {
        let mut order_sql = String::new();
        push_order_by(
            meta,
            columns,
            &child_query.order,
            limits,
            dialect,
            &mut order_sql,
        )?;
        let has_paging = child_query.limit.is_some() || child_query.offset.is_some();
        if !has_paging {
            format!("SELECT {select_sql} FROM {source_sql}{where_sql}{order_sql}")
        } else {
            let eff_limit = child_query.limit.unwrap_or(limits.default_limit);
            if eff_limit == 0 || eff_limit > limits.max_limit {
                return Err(Error::Limit);
            }
            let eff_offset = child_query.offset.unwrap_or(0);
            let mut partition_cols = String::new();
            for (idx, col) in target_join_cols.iter().enumerate() {
                if idx > 0 {
                    partition_cols.push_str(", ");
                }
                push_identifier(&mut partition_cols, col);
            }
            let over_order = if order_sql.is_empty() {
                format!("ORDER BY {partition_cols}")
            } else {
                order_sql.trim().to_owned()
            };

            renderer.placeholders += 1;
            let ph_off = if dialect.is_sqlite() {
                "?".to_owned()
            } else {
                format!("${}", renderer.placeholders)
            };
            renderer.values.push(Arc::new(i64::from(eff_offset)));

            renderer.placeholders += 1;
            let ph_end = if dialect.is_sqlite() {
                "?".to_owned()
            } else {
                format!("${}", renderer.placeholders)
            };
            renderer
                .values
                .push(Arc::new(i64::from(eff_offset + eff_limit)));

            let inner_sql = format!(
                "SELECT {select_sql}, ROW_NUMBER() OVER (PARTITION BY {partition_cols} \
                 {over_order}) AS \"__dbkit_rn\" FROM {source_sql}{where_sql}"
            );
            format!(
                "SELECT {select_sql} FROM ({inner_sql}) AS \"__dbkit_sub\" WHERE \"__dbkit_rn\" > \
                 {ph_off} AND \"__dbkit_rn\" <= {ph_end} ORDER BY \"__dbkit_rn\""
            )
        }
    };

    let mut params: Vec<Option<Arc<dyn Bind>>> = vec![None; key_count];
    params.extend(renderer.values.into_iter().map(Some));

    Ok(PlannedChildSql {
        sql,
        params,
        dialect,
        join_col_names,
        join_col_types,
    })
}

fn render_parent_key_predicate(
    columns: &[&'static dyn ErasedColumn],
    target_join_cols: &[&str],
    dialect: Dialect,
) -> Result<(String, Vec<&'static str>, Vec<&'static str>), Error> {
    let mut col_names = Vec::with_capacity(target_join_cols.len());
    let mut col_types = Vec::with_capacity(target_join_cols.len());

    for &target_col in target_join_cols {
        let Some(col) = find_col(columns, target_col) else {
            return Err(Error::UnknownColumn {
                name: target_col.to_owned(),
                known: columns.iter().map(|c| c.name()).collect(),
            });
        };
        col_names.push(col.name());
        col_types.push(col.pg_type());
    }

    if dialect.is_sqlite() {
        return Ok((SQLITE_PARENT_KEY_SENTINEL.to_owned(), col_names, col_types));
    }

    if target_join_cols.len() == 1 {
        let mut pred = String::new();
        push_identifier(&mut pred, col_names[0]);
        pred.push_str(" = ANY($1)");
        return Ok((pred, col_names, col_types));
    }

    let mut target_idents = Vec::with_capacity(col_names.len());
    let mut unnest_exprs = Vec::with_capacity(col_names.len());

    for (idx, (&name, &pg_type)) in col_names.iter().zip(&col_types).enumerate() {
        let mut ident = String::new();
        push_identifier(&mut ident, name);
        target_idents.push(ident);
        unnest_exprs.push(format!("${}::{pg_type}[]", idx + 1));
    }

    let pred = format!(
        "({}) IN (SELECT * FROM unnest({}))",
        target_idents.join(", "),
        unnest_exprs.join(", ")
    );
    Ok((pred, col_names, col_types))
}

/// Extracts join key tuples from `rows` for `join_cols` using column metadata `columns`.
pub(crate) fn extract_row_join_keys(
    columns: &[&'static dyn ErasedColumn],
    join_cols: &[&str],
    rows: &[DbRow],
) -> Result<Vec<Option<Vec<JoinKeyVal>>>, Error> {
    let mut pg_types = Vec::with_capacity(join_cols.len());
    for &col_name in join_cols {
        let Some(col) = find_col(columns, col_name) else {
            return Err(Error::UnknownColumn {
                name: col_name.to_owned(),
                known: columns.iter().map(|c| c.name()).collect(),
            });
        };
        pg_types.push(col.pg_type());
    }

    let mut keys = Vec::with_capacity(rows.len());
    for row in rows {
        let mut tuple = Vec::with_capacity(join_cols.len());
        let mut all_present = true;
        for (&col_name, &pg_type) in join_cols.iter().zip(&pg_types) {
            match extract_join_key(pg_type, row, col_name)? {
                Some(val) => tuple.push(val),
                None => {
                    all_present = false;
                    break;
                }
            }
        }
        keys.push(if all_present { Some(tuple) } else { None });
    }
    Ok(keys)
}

/// Deduplicates non-`None` join key tuples, preserving first-seen order.
pub(crate) fn dedup_key_tuples(keys: &[Option<Vec<JoinKeyVal>>]) -> Vec<Vec<JoinKeyVal>> {
    let mut out: Vec<Vec<JoinKeyVal>> = Vec::new();
    for key in keys.iter().flatten() {
        if !out.contains(key) {
            out.push(key.clone());
        }
    }
    out
}

pub(crate) fn collect_join_cols_for_includes(
    source_name: &str,
    graph: &QueryGraph,
    includes: &IndexMap<String, RawInclude>,
) -> Result<Vec<&'static str>, Error> {
    let mut cols = Vec::new();
    for rel_name in includes.keys() {
        let Some(rel) = graph.find_relation(source_name, rel_name) else {
            return Err(Error::UnknownRelation {
                relation: rel_name.clone(),
                table: source_name.to_owned(),
            });
        };
        for &local_col in rel.local_key {
            if !cols.contains(&local_col) {
                cols.push(local_col);
            }
        }
    }
    Ok(cols)
}

fn plan_includes_for_table(
    graph: &QueryGraph,
    limits: &QueryLimits,
    dialect: Dialect,
    depth: usize,
    parent_path: &[String],
    parent_table: &str,
    includes: &IndexMap<String, RawInclude>,
) -> Result<Vec<PlannedChildQuery>, Error> {
    if includes.is_empty() {
        return Ok(Vec::new());
    }
    if depth >= limits.max_include_depth {
        return Err(Error::IncludeDepth {
            max: limits.max_include_depth,
        });
    }

    let mut plans = Vec::new();
    for (rel_name, inc_node) in includes {
        let Some(rel) = graph.find_relation(parent_table, rel_name) else {
            return Err(Error::UnknownRelation {
                relation: rel_name.clone(),
                table: parent_table.to_owned(),
            });
        };
        let Some(dst) = graph.find_table(rel.dst_table) else {
            return Err(Error::UnknownRelation {
                relation: rel_name.clone(),
                table: rel.dst_table.to_owned(),
            });
        };

        let (child_raw, is_many) = match inc_node {
            RawInclude::Ref { select, includes } => (
                RawQuery {
                    select: select.clone(),
                    includes: includes.clone(),
                    ..RawQuery::default()
                },
                false,
            ),
            RawInclude::Many(cq) => (cq.clone(), true),
        };

        let child_extra =
            collect_join_cols_for_includes(dst.source_name, graph, &child_raw.includes)?;
        let planned = render_child_batch_plan(
            dst.meta,
            dst.columns,
            (rel.local_key, rel.target_key),
            &child_raw,
            is_many,
            &child_extra,
            limits,
            dialect,
        )?;

        let mut path = parent_path.to_vec();
        path.push(rel_name.clone());
        plans.push(PlannedChildQuery {
            path: path.clone(),
            table_name: dst.source_name.to_owned(),
            sql: planned.display_sql(),
            params: planned.params,
        });

        let nested = plan_includes_for_table(
            graph,
            limits,
            dialect,
            depth + 1,
            &path,
            dst.source_name,
            &child_raw.includes,
        )?;
        plans.extend(nested);
    }

    Ok(plans)
}

fn load_includes_for_rows(
    pool: Db,
    graph: QueryGraph,
    limits: QueryLimits,
    depth: usize,
    parent_table: &'static str,
    parent_cols: &'static [&'static dyn ErasedColumn],
    parent_rows: Arc<Vec<DbRow>>,
    includes: IndexMap<String, RawInclude>,
) -> BoxFuture<'static, Result<Vec<IndexMap<String, Value>>, Error>> {
    Box::pin(async move {
        let mut per_row: Vec<IndexMap<String, Value>> = vec![IndexMap::new(); parent_rows.len()];
        if includes.is_empty() || parent_rows.is_empty() {
            return Ok(per_row);
        }
        if depth >= limits.max_include_depth {
            return Err(Error::IncludeDepth {
                max: limits.max_include_depth,
            });
        }

        let dialect = pool.dialect();
        for (rel_name, inc_node) in includes {
            let Some(rel) = graph.find_relation(parent_table, &rel_name) else {
                return Err(Error::UnknownRelation {
                    relation: rel_name,
                    table: parent_table.to_owned(),
                });
            };
            let Some(dst) = graph.find_table(rel.dst_table).copied() else {
                return Err(Error::UnknownRelation {
                    relation: rel_name,
                    table: rel.dst_table.to_owned(),
                });
            };

            let (child_raw, is_many) = match inc_node {
                RawInclude::Ref { select, includes } => (
                    RawQuery {
                        select,
                        includes,
                        ..RawQuery::default()
                    },
                    false,
                ),
                RawInclude::Many(cq) => (cq, true),
            };

            let row_keys = extract_row_join_keys(parent_cols, rel.local_key, &parent_rows)?;
            let key_batches = dedup_key_tuples(&row_keys);

            let child_rows = if key_batches.is_empty() {
                Arc::new(Vec::new())
            } else {
                let child_extra =
                    collect_join_cols_for_includes(dst.source_name, &graph, &child_raw.includes)?;
                let planned = render_child_batch_plan(
                    dst.meta,
                    dst.columns,
                    (rel.local_key, rel.target_key),
                    &child_raw,
                    is_many,
                    &child_extra,
                    &limits,
                    dialect,
                )?;
                Arc::new(planned.execute_batches(&pool, &key_batches).await?)
            };

            if child_rows.is_empty() {
                for (p_idx, key_opt) in row_keys.iter().enumerate() {
                    let empty_val = match rel.cardinality {
                        Cardinality::Many => Value::Array(Vec::new()),
                        Cardinality::OptionalOne => Value::Null,
                        Cardinality::One => {
                            if key_opt.is_some() {
                                return Err(Error::MissingRequiredRelatedRow {
                                    relation: rel_name,
                                });
                            }
                            return Err(Error::MissingJoinKey { relation: rel_name });
                        }
                    };
                    per_row[p_idx].insert(rel_name.clone(), empty_val);
                }
                continue;
            }

            let child_target_keys =
                extract_row_join_keys(dst.columns, rel.target_key, &child_rows)?;
            let child_nested = load_includes_for_rows(
                pool.clone(),
                graph.clone(),
                limits,
                depth + 1,
                dst.source_name,
                dst.columns,
                child_rows.clone(),
                child_raw.includes.clone(),
            )
            .await?;

            let requested_refs: Option<Vec<&str>> = child_raw
                .select
                .as_ref()
                .map(|cols| cols.iter().map(String::as_str).collect());

            let mut by_key: HashMap<Vec<JoinKeyVal>, Vec<Value>> = HashMap::new();
            for ((crow, ckey_opt), nested_map) in
                child_rows.iter().zip(child_target_keys).zip(child_nested)
            {
                if let Some(ckey) = ckey_opt {
                    let cjson =
                        (dst.decode_projection_json)(crow, requested_refs.as_deref(), nested_map)?;
                    by_key.entry(ckey).or_default().push(cjson);
                }
            }

            for (p_idx, key_opt) in row_keys.iter().enumerate() {
                let attached = match key_opt {
                    None => match rel.cardinality {
                        Cardinality::Many => Value::Array(Vec::new()),
                        Cardinality::OptionalOne => Value::Null,
                        Cardinality::One => {
                            return Err(Error::MissingJoinKey { relation: rel_name });
                        }
                    },
                    Some(p_key) => {
                        let matched = by_key.get(p_key).map(Vec::as_slice).unwrap_or(&[]);
                        match rel.cardinality {
                            Cardinality::Many => Value::Array(matched.to_vec()),
                            Cardinality::OptionalOne => {
                                matched.first().cloned().unwrap_or(Value::Null)
                            }
                            Cardinality::One => match matched.first() {
                                Some(val) => val.clone(),
                                None => {
                                    return Err(Error::MissingRequiredRelatedRow {
                                        relation: rel_name,
                                    });
                                }
                            },
                        }
                    }
                };
                per_row[p_idx].insert(rel_name.clone(), attached);
            }
        }

        Ok(per_row)
    })
}

/// Plans a `Query<M>` for full `M` row decoding, rejecting partial `select` or `include`.
pub(crate) fn plan_models<M: Queryable>(
    query: &Query<M>,
    limits: &QueryLimits,
    dialect: Dialect,
) -> Result<QueryPlan<M>, Error>
where
    M: FromDbRow + Send + Unpin,
{
    if !query.raw.includes.is_empty() {
        return Err(Error::UnsupportedQueryOp {
            message: "`plan_models` does not support `include`; use `plan_projections`".to_owned(),
        });
    }
    let rendered = render_model::<M>(&query.raw, limits, &[], true, dialect)?;
    if let Some(select) = &query.raw.select
        && !M::Column::all()
            .iter()
            .all(|column| select.iter().any(|s| s == column.name()))
    {
        return Err(Error::ProjectedModel);
    }
    Ok(QueryPlan::new(
        rendered,
        Vec::new(),
        Box::new(|_pool, rows| {
            Box::pin(async move {
                let mut out = Vec::with_capacity(rows.len());
                for row in rows {
                    out.push(M::from_db_row(&row)?);
                }
                Ok(out)
            })
        }),
    ))
}

/// Plans a `Query<M>` for projected `M::Select` row decoding, requiring an explicit `select` and no `include`.
pub(crate) fn plan_selected<M: Queryable>(
    query: &Query<M>,
    limits: &QueryLimits,
    dialect: Dialect,
) -> Result<QueryPlan<M::Select>, Error>
where
    M::Select: Send + Unpin,
{
    if query.raw.select.is_none() {
        return Err(Error::MissingSelection);
    }
    if !query.raw.includes.is_empty() {
        return Err(Error::UnsupportedQueryOp {
            message: "`plan_selected` does not support `include`; use `plan_projections`"
                .to_owned(),
        });
    }
    let rendered = render_model::<M>(&query.raw, limits, &[], true, dialect)?;
    Ok(QueryPlan::new(
        rendered,
        Vec::new(),
        Box::new(|_pool, rows| {
            Box::pin(async move {
                let mut out = Vec::with_capacity(rows.len());
                for row in rows {
                    out.push(M::Select::from_db_row(&row)?);
                }
                Ok(out)
            })
        }),
    ))
}

/// Plans a `Query<M>` for dynamic `M::Select` projection decoding and batched split-query `include`s.
pub(crate) fn plan_projections<M: Queryable>(
    query: &Query<M>,
    graph: &QueryGraph,
    limits: &QueryLimits,
    dialect: Dialect,
) -> Result<QueryPlan<M::Select>, Error>
where
    M::Select: serde::Serialize + Send + Unpin,
{
    let meta = M::meta();
    let columns = M::query_columns();
    let source_name = source_name_of::<M>(meta);
    let extra_cols = collect_join_cols_for_includes(source_name, graph, &query.raw.includes)?;
    let rendered = render_model::<M>(&query.raw, limits, &extra_cols, true, dialect)?;
    let includes = plan_includes_for_table(
        graph,
        limits,
        dialect,
        0,
        &[],
        source_name,
        &query.raw.includes,
    )?;
    let requested_select = query.raw.select.clone();
    let raw_includes = query.raw.includes.clone();
    let graph = graph.clone();
    let limits = *limits;

    Ok(QueryPlan::new(
        rendered,
        includes,
        Box::new(move |pool, parent_rows| {
            Box::pin(async move {
                let parent_rows = Arc::new(parent_rows);
                let per_row_includes = load_includes_for_rows(
                    pool,
                    graph,
                    limits,
                    0,
                    source_name,
                    columns,
                    Arc::clone(&parent_rows),
                    raw_includes,
                )
                .await?;
                let requested_refs: Option<Vec<&str>> = requested_select
                    .as_ref()
                    .map(|cols| cols.iter().map(String::as_str).collect());
                let mut out = Vec::with_capacity(parent_rows.len());
                for (row, included) in parent_rows.iter().zip(per_row_includes) {
                    out.push(M::Select::from_row_selected(
                        row,
                        requested_refs.as_deref(),
                        included,
                    )?);
                }
                Ok(out)
            })
        }),
    ))
}
