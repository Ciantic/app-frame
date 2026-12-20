use crate::db::Bind;
use crate::db::Combinator;
use crate::db::Db;
use crate::db::Dialect;
use crate::db::ErasedColumn;
use crate::db::Meta;
use crate::db::PgDb;
use crate::db::QueryLimits;
use crate::db::RawQuery;
use crate::db::codec::DbArguments;
use crate::db::codec::DbCodec;
use crate::db::codec::DbRow;
use crate::db::codec::ScalarKind;
use crate::db::codec::ValueKind;
use crate::db::postgres::render::PgRenderer;
use crate::db::postgres::render::push_order_by;
use crate::db::postgres::render::push_placeholder;
use crate::db::postgres::render::push_select_list;
use crate::db::postgres::render::push_source;
use crate::db::query::Error;
use crate::db::query::JoinKeyVal;
use crate::db::query::plan::PlannedChildSql;
use crate::db::query::render::find_col;
use crate::db::query::render::push_identifier;
use chrono::DateTime;
use chrono::NaiveDate;
use chrono::Utc;
use std::sync::Arc;
use uuid::Uuid;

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

    let mut join_cols = Vec::with_capacity(target_join_cols.len());
    let mut join_col_names = Vec::with_capacity(target_join_cols.len());
    let mut join_col_kinds = Vec::with_capacity(target_join_cols.len());
    for &target_col in target_join_cols {
        let Some(col) = find_col(columns, target_col) else {
            return Err(Error::UnknownColumn {
                name: target_col.to_owned(),
                known: columns.iter().map(|c| c.name()).collect(),
            });
        };
        join_cols.push(col);
        join_col_names.push(col.name());
        join_col_kinds.push(col.value_kind());
    }

    let parent_pred = parent_key_predicate(&join_cols);
    let key_count = join_col_kinds.len();
    let mut renderer = PgRenderer::new_with_placeholders(limits, key_count);

    let mut where_sql = format!(" WHERE {parent_pred}");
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

            renderer.placeholders += 1;
            let mut ph_off = String::new();
            push_placeholder(&mut ph_off, renderer.placeholders);
            renderer.values.push(Arc::new(i64::from(eff_offset)));

            renderer.placeholders += 1;
            let mut ph_end = String::new();
            push_placeholder(&mut ph_end, renderer.placeholders);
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
        join_col_names,
        join_col_kinds,
        display_sql_fn: display_sql,
    })
}

fn parent_key_predicate(cols: &[&'static dyn ErasedColumn]) -> String {
    if cols.len() == 1 {
        let mut pred = String::new();
        push_identifier(&mut pred, cols[0].name());
        pred.push_str(" = ANY($1)");
        return pred;
    }

    let mut target_idents = Vec::with_capacity(cols.len());
    let mut unnest_exprs = Vec::with_capacity(cols.len());
    for (idx, col) in cols.iter().enumerate() {
        let mut ident = String::new();
        push_identifier(&mut ident, col.name());
        target_idents.push(ident);
        unnest_exprs.push(format!("${}::{}[]", idx + 1, col.sql_type().postgres));
    }

    format!(
        "({}) IN (SELECT * FROM unnest({}))",
        target_idents.join(", "),
        unnest_exprs.join(", ")
    )
}

pub(crate) fn display_sql(sql: &str, _join_col_names: &[&'static str]) -> String {
    sql.to_owned()
}

pub(crate) async fn execute_batches(
    db: &PgDb,
    plan: &PlannedChildSql,
    key_batches: &[Vec<JoinKeyVal>],
) -> Result<Vec<DbRow>, Error> {
    let mut arguments = DbArguments::for_dialect(Dialect::Postgres);
    for (idx, &kind) in plan.join_col_kinds.iter().enumerate() {
        let col_keys: Vec<JoinKeyVal> = key_batches
            .iter()
            .filter_map(|tuple| tuple.get(idx).cloned())
            .collect();
        bind_join_key_array(kind, &col_keys, &mut arguments)?;
    }
    for param in plan.params.iter().skip(plan.join_col_kinds.len()) {
        if let Some(value) = param {
            value.bind(&mut arguments)?;
        }
    }
    Ok(db.fetch_all_raw(plan.sql.clone(), arguments).await?)
}

fn bind_join_key_array(
    kind: ValueKind,
    keys: &[JoinKeyVal],
    arguments: &mut DbArguments,
) -> Result<(), Error> {
    match kind {
        ValueKind::Scalar(ScalarKind::Uuid) => {
            let vals: Vec<Uuid> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::Uuid(v) => Some(*v),
                    _ => None,
                })
                .collect();
            Uuid::bind_list_refs(vals.iter(), arguments)?;
        }
        ValueKind::Scalar(ScalarKind::Int16) => {
            let vals: Vec<i16> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::I16(v) => Some(*v),
                    _ => None,
                })
                .collect();
            i16::bind_list_refs(vals.iter(), arguments)?;
        }
        ValueKind::Scalar(ScalarKind::Int32) => {
            let vals: Vec<i32> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::I32(v) => Some(*v),
                    _ => None,
                })
                .collect();
            i32::bind_list_refs(vals.iter(), arguments)?;
        }
        ValueKind::Scalar(ScalarKind::Int64) => {
            let vals: Vec<i64> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::I64(v) => Some(*v),
                    _ => None,
                })
                .collect();
            i64::bind_list_refs(vals.iter(), arguments)?;
        }
        ValueKind::Scalar(ScalarKind::Text) => {
            let vals: Vec<String> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::String(v) => Some(v.clone()),
                    _ => None,
                })
                .collect();
            String::bind_list_refs(vals.iter(), arguments)?;
        }
        ValueKind::Scalar(ScalarKind::Bool) => {
            let vals: Vec<bool> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::Bool(v) => Some(*v),
                    _ => None,
                })
                .collect();
            bool::bind_list_refs(vals.iter(), arguments)?;
        }
        ValueKind::Scalar(ScalarKind::Date) => {
            let vals: Vec<NaiveDate> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::Date(v) => Some(*v),
                    _ => None,
                })
                .collect();
            NaiveDate::bind_list_refs(vals.iter(), arguments)?;
        }
        ValueKind::Scalar(ScalarKind::DateTime) => {
            let vals: Vec<DateTime<Utc>> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::DateTime(v) => Some(*v),
                    _ => None,
                })
                .collect();
            DateTime::<Utc>::bind_list_refs(vals.iter(), arguments)?;
        }
        other => {
            return Err(Error::UnsupportedType {
                column: "join_key",
                value_type: other.as_str(),
            });
        }
    }
    Ok(())
}
