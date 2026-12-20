use crate::db::Db;
use crate::db::Dialect;
use crate::db::ErasedColumn;
use crate::db::PgDb;
use crate::db::codec::DbArguments;
use crate::db::codec::DbCodec;
use crate::db::codec::DbRow;
use crate::db::codec::ScalarKind;
use crate::db::codec::ValueKind;
use crate::db::query::Error;
use crate::db::query::JoinKeyVal;
use crate::db::query::plan::PlannedChildSql;
use crate::db::query::render::push_identifier;
use chrono::DateTime;
use chrono::NaiveDate;
use chrono::Utc;
use uuid::Uuid;

pub(crate) fn parent_key_predicate(cols: &[&'static dyn ErasedColumn]) -> String {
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
