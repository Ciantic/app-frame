use crate::db::Db;
use crate::db::Dialect;
use crate::db::PgDb;
use crate::db::codec::DbArguments;
use crate::db::codec::DbCodec;
use crate::db::codec::DbRow;
use crate::db::query::Bind;
use crate::db::query::Error;
use crate::db::query::JoinKeyVal;
use crate::db::query::render::push_identifier;
use crate::db::query::value::base_name;
use chrono::DateTime;
use chrono::NaiveDate;
use chrono::Utc;
use std::sync::Arc;
use uuid::Uuid;

pub(crate) fn parent_key_predicate(
    col_names: &[&'static str],
    col_types: &[&'static str],
) -> String {
    if col_names.len() == 1 {
        let mut pred = String::new();
        push_identifier(&mut pred, col_names[0]);
        pred.push_str(" = ANY($1)");
        return pred;
    }

    let mut target_idents = Vec::with_capacity(col_names.len());
    let mut unnest_exprs = Vec::with_capacity(col_names.len());
    for (idx, (&name, &pg_type)) in col_names.iter().zip(col_types).enumerate() {
        let mut ident = String::new();
        push_identifier(&mut ident, name);
        target_idents.push(ident);
        unnest_exprs.push(format!("${}::{pg_type}[]", idx + 1));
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
    sql: &str,
    params: &[Option<Arc<dyn Bind>>],
    join_col_types: &[&'static str],
    key_batches: &[Vec<JoinKeyVal>],
) -> Result<Vec<DbRow>, Error> {
    let mut arguments = DbArguments::for_dialect(Dialect::Postgres);
    for (idx, pg_type) in join_col_types.iter().enumerate() {
        let col_keys: Vec<JoinKeyVal> = key_batches
            .iter()
            .filter_map(|tuple| tuple.get(idx).cloned())
            .collect();
        bind_join_key_array(pg_type, &col_keys, &mut arguments)?;
    }
    for param in params.iter().skip(join_col_types.len()) {
        if let Some(value) = param {
            value.bind(&mut arguments)?;
        }
    }
    Ok(db.fetch_all_raw(sql.to_owned(), arguments).await?)
}

fn bind_join_key_array(
    pg_type: &str,
    keys: &[JoinKeyVal],
    arguments: &mut DbArguments,
) -> Result<(), Error> {
    match base_name(pg_type).to_ascii_lowercase().as_str() {
        "uuid" => {
            let vals: Vec<Uuid> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::Uuid(v) => Some(*v),
                    _ => None,
                })
                .collect();
            Uuid::bind_list_refs(vals.iter(), arguments)?;
        }
        "int2" | "smallint" => {
            let vals: Vec<i16> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::I16(v) => Some(*v),
                    _ => None,
                })
                .collect();
            i16::bind_list_refs(vals.iter(), arguments)?;
        }
        "int4" | "int" | "integer" => {
            let vals: Vec<i32> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::I32(v) => Some(*v),
                    _ => None,
                })
                .collect();
            i32::bind_list_refs(vals.iter(), arguments)?;
        }
        "int8" | "bigint" => {
            let vals: Vec<i64> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::I64(v) => Some(*v),
                    _ => None,
                })
                .collect();
            i64::bind_list_refs(vals.iter(), arguments)?;
        }
        "text" | "varchar" | "character varying" | "bpchar" | "char" | "name" | "citext" => {
            let vals: Vec<String> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::String(v) => Some(v.clone()),
                    _ => None,
                })
                .collect();
            String::bind_list_refs(vals.iter(), arguments)?;
        }
        "bool" | "boolean" => {
            let vals: Vec<bool> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::Bool(v) => Some(*v),
                    _ => None,
                })
                .collect();
            bool::bind_list_refs(vals.iter(), arguments)?;
        }
        "date" => {
            let vals: Vec<NaiveDate> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::Date(v) => Some(*v),
                    _ => None,
                })
                .collect();
            NaiveDate::bind_list_refs(vals.iter(), arguments)?;
        }
        "timestamptz" | "timestamp with time zone" => {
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
                pg_type: other.to_owned(),
            });
        }
    }
    Ok(())
}
