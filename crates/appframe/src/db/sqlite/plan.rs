use crate::db::Bind;
use crate::db::Combinator;
use crate::db::Db;
use crate::db::Dialect;
use crate::db::ErasedColumn;
use crate::db::Meta;
use crate::db::QueryLimits;
use crate::db::RawQuery;
use crate::db::SqliteDb;
use crate::db::codec::DbArguments;
use crate::db::codec::DbCodec;
use crate::db::codec::DbRow;
use crate::db::query::Error;
use crate::db::query::JoinKeyVal;
use crate::db::query::plan::PlannedChildSql;
use crate::db::query::render::find_col;
use crate::db::query::render::push_identifier;
use crate::db::sqlite::render::SqliteRenderer;
use crate::db::sqlite::render::push_order_by;
use crate::db::sqlite::render::push_select_list;
use crate::db::sqlite::render::push_source;
use std::sync::Arc;

const SQLITE_PARENT_KEY_SENTINEL: &str = "__DBKIT_PARENT_KEYS__";

pub(crate) fn render_child_batch_plan(
    meta: Meta,
    columns: &[&'static dyn ErasedColumn],
    local_and_target_cols: (&[&str], &[&str]),
    child_query: &RawQuery,
    is_many: bool,
    extra_select: &[&str],
    limits: &QueryLimits,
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

    let mut join_col_names = Vec::with_capacity(target_join_cols.len());
    let mut join_col_kinds = Vec::with_capacity(target_join_cols.len());
    for &target_col in target_join_cols {
        let Some(col) = find_col(columns, target_col) else {
            return Err(Error::UnknownColumn {
                name: target_col.to_owned(),
                known: columns.iter().map(|c| c.name()).collect(),
            });
        };
        join_col_names.push(col.name());
        join_col_kinds.push(col.value_kind());
    }

    let key_count = join_col_kinds.len();
    let mut renderer = SqliteRenderer::new(limits);

    let mut where_sql = format!(" WHERE {SQLITE_PARENT_KEY_SENTINEL}");
    if !child_query.filters.is_empty() {
        renderer.level(columns, &child_query.filters, Combinator::And, 0)?;
        where_sql.push_str(" AND ");
        where_sql.push_str(&renderer.sql);
    }

    let mut source_sql = String::new();
    push_source(meta, &mut source_sql)?;

    let sql = if !is_many {
        format!("SELECT {select_sql} FROM {source_sql}{where_sql}")
    } else {
        let mut order_sql = String::new();
        push_order_by(meta, columns, &child_query.order, limits, &mut order_sql)?;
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

            renderer.values.push(Arc::new(i64::from(eff_offset)));
            renderer
                .values
                .push(Arc::new(i64::from(eff_offset + eff_limit)));

            let inner_sql = format!(
                "SELECT {select_sql}, ROW_NUMBER() OVER (PARTITION BY {partition_cols} \
                 {over_order}) AS \"__dbkit_rn\" FROM {source_sql}{where_sql}"
            );
            format!(
                "SELECT {select_sql} FROM ({inner_sql}) AS \"__dbkit_sub\" WHERE \"__dbkit_rn\" > \
                 ? AND \"__dbkit_rn\" <= ? ORDER BY \"__dbkit_rn\""
            )
        }
    };

    let mut params: Vec<Option<Arc<dyn Bind>>> = vec![None; key_count];
    params.extend(renderer.values.into_iter().map(Some));

    Ok(PlannedChildSql {
        sql,
        params,
        join_col_names,
        join_col_kinds,
        display_sql_fn: display_sql,
    })
}

pub(crate) fn display_sql(sql: &str, join_col_names: &[&'static str]) -> String {
    let replacement = if join_col_names.len() == 1 {
        let mut ident = String::new();
        push_identifier(&mut ident, join_col_names[0]);
        format!("{ident} IN (<parent-keys>)")
    } else {
        let idents: Vec<String> = join_col_names
            .iter()
            .map(|name| {
                let mut ident = String::new();
                push_identifier(&mut ident, name);
                ident
            })
            .collect();
        format!("({}) IN (VALUES <parent-keys>)", idents.join(", "))
    };
    sql.replace(SQLITE_PARENT_KEY_SENTINEL, &replacement)
}

pub(crate) async fn execute_batches(
    db: &SqliteDb,
    plan: &PlannedChildSql,
    key_batches: &[Vec<JoinKeyVal>],
) -> Result<Vec<DbRow>, Error> {
    let join_col_names = &plan.join_col_names;
    let arity = join_col_names.len().max(1);
    let chunk_size = (900 / arity).max(1);
    let mut out = Vec::new();
    for chunk in key_batches.chunks(chunk_size) {
        let mut arguments = DbArguments::for_dialect(Dialect::Sqlite);
        let predicate = if arity == 1 {
            let mut ident = String::new();
            push_identifier(&mut ident, join_col_names[0]);
            let placeholders = vec!["?"; chunk.len()].join(", ");
            for tuple in chunk {
                bind_join_key_scalar(&tuple[0], &mut arguments)?;
            }
            format!("{ident} IN ({placeholders})")
        } else {
            let idents: Vec<String> = join_col_names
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
        for param in plan.params.iter().skip(join_col_names.len()) {
            if let Some(value) = param {
                value.bind(&mut arguments)?;
            }
        }
        let query_sql = plan.sql.replace(SQLITE_PARENT_KEY_SENTINEL, &predicate);
        out.extend(db.fetch_all_raw(query_sql, arguments).await?);
    }
    Ok(out)
}

fn bind_join_key_scalar(key: &JoinKeyVal, arguments: &mut DbArguments) -> Result<(), Error> {
    match key {
        JoinKeyVal::Uuid(v) => v.bind_db(arguments)?,
        JoinKeyVal::I16(v) => v.bind_db(arguments)?,
        JoinKeyVal::I32(v) => v.bind_db(arguments)?,
        JoinKeyVal::I64(v) => v.bind_db(arguments)?,
        JoinKeyVal::String(v) => v.bind_db(arguments)?,
        JoinKeyVal::Bool(v) => v.bind_db(arguments)?,
        JoinKeyVal::Date(v) => v.bind_db(arguments)?,
        JoinKeyVal::DateTime(v) => v.bind_db(arguments)?,
    }
    Ok(())
}
