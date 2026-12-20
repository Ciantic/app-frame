use crate::db::Db;
use crate::db::Dialect;
use crate::db::SqliteDb;
use crate::db::codec::DbArguments;
use crate::db::codec::DbCodec;
use crate::db::codec::DbRow;
use crate::db::query::Bind;
use crate::db::query::Error;
use crate::db::query::JoinKeyVal;
use crate::db::query::render::push_identifier;
use std::sync::Arc;

const SQLITE_PARENT_KEY_SENTINEL: &str = "__DBKIT_PARENT_KEYS__";

pub(crate) fn parent_key_predicate(
    _col_names: &[&'static str],
    _col_types: &[&'static str],
) -> String {
    SQLITE_PARENT_KEY_SENTINEL.to_owned()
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
    sql: &str,
    params: &[Option<Arc<dyn Bind>>],
    join_col_names: &[&'static str],
    join_col_types_len: usize,
    key_batches: &[Vec<JoinKeyVal>],
) -> Result<Vec<DbRow>, Error> {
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
        for param in params.iter().skip(join_col_types_len) {
            if let Some(value) = param {
                value.bind(&mut arguments)?;
            }
        }
        let query_sql = sql.replace(SQLITE_PARENT_KEY_SENTINEL, &predicate);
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
