use super::ddl::column_default;
use super::ddl::column_type;
use super::ddl::identifier;
use crate::db::Db;
use crate::db::DbArguments;
use crate::db::DbCodec;
use crate::db::TableMeta;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

fn expected_sqlite_trigger_names<'a>(
    models: &'a [TableMeta],
) -> BTreeMap<&'a str, BTreeSet<String>> {
    let mut map: BTreeMap<&'a str, BTreeSet<String>> = BTreeMap::new();
    for meta in models {
        for trig in meta.sqlite_trigger_definitions {
            let set = map.entry(trig.table).or_default();
            for &event in trig.events {
                if trig.events.len() == 1 {
                    set.insert(trig.name.to_owned());
                } else {
                    set.insert(format!("{}_{}", trig.name, event.as_str()));
                }
            }
        }
    }
    map
}

/// Compares `models` against a live SQLite database using `sqlite_master` and `PRAGMA`s.
pub async fn check_live_schema_against_models(
    db: &Db,
    models: &[TableMeta],
) -> sqlx::Result<Vec<String>> {
    let mut problems = Vec::new();
    let table_rows = db
        .fetch_all_raw(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'"
                .to_owned(),
            DbArguments::for_dialect(db.dialect()),
        )
        .await?;
    let mut live_tables = Vec::with_capacity(table_rows.len());
    for row in &table_rows {
        live_tables.push(String::decode_db(row, "name")?);
    }

    let expected_triggers = expected_sqlite_trigger_names(models);

    for meta in models {
        let mut declared = BTreeSet::new();
        for column in meta.columns {
            if !declared.insert(column.name) {
                problems.push(format!(
                    "{}: column \"{}\" is declared more than once",
                    meta.table, column.name
                ));
            }
        }

        let col_rows = db
            .fetch_all_raw(
                format!("PRAGMA table_xinfo({})", identifier(meta.table)),
                DbArguments::for_dialect(db.dialect()),
            )
            .await?;
        let mut live_cols: BTreeMap<String, SqliteLiveCol> = BTreeMap::new();
        for row in &col_rows {
            let name = String::decode_db(row, "name")?;
            let col_type = String::decode_db(row, "type")?;
            let notnull = i64::decode_db(row, "notnull")?;
            let dflt_value = Option::<String>::decode_db(row, "dflt_value")?;
            let pk = i64::decode_db(row, "pk")?;
            let hidden = i64::decode_db(row, "hidden")?;
            let nullable = !(notnull != 0 || (pk > 0 && col_type.eq_ignore_ascii_case("integer")));
            live_cols.insert(
                name.clone(),
                SqliteLiveCol {
                    name,
                    col_type: col_type.to_ascii_lowercase(),
                    nullable,
                    default_value: dflt_value,
                    hidden,
                },
            );
        }

        for live in live_cols.values() {
            if !meta.columns.iter().any(|c| c.name == live.name) {
                problems.push(format!(
                    "table \"{}\" has column \"{}\" without a model field",
                    meta.table, live.name
                ));
            }
        }

        for column in meta.columns {
            let Some(live) = live_cols.get(column.name) else {
                problems.push(format!(
                    "{}: field \"{}\" has no column",
                    meta.table, column.name
                ));
                continue;
            };
            let expected_type = column_type(column);
            if !live.col_type.eq_ignore_ascii_case(expected_type) {
                problems.push(format!(
                    "{}: column \"{}\" is {}, the model expects {expected_type}",
                    meta.table, column.name, live.col_type
                ));
            }
            if live.nullable != column.nullable {
                problems.push(format!(
                    "{}: column \"{}\" is nullable = {}, the model says {}",
                    meta.table, column.name, live.nullable, column.nullable
                ));
            }
            let live_generated = live.hidden == 2;
            let model_generated = column.generated.is_some();
            if live_generated != model_generated {
                problems.push(format!(
                    "{}: column \"{}\" generated is {live_generated}, the model says \
                     {model_generated}",
                    meta.table, column.name
                ));
            }
            if !model_generated {
                let expected_default = column_default(column);
                let live_norm = live.default_value.as_deref().map(normalize_expr);
                let expected_norm = expected_default.map(normalize_expr);
                if live_norm != expected_norm {
                    problems.push(format!(
                        "{}: column \"{}\" default is {}, the model says {}",
                        meta.table,
                        column.name,
                        live.default_value.as_deref().unwrap_or("none"),
                        expected_default.unwrap_or("none"),
                    ));
                }
            }
        }

        // Foreign keys via PRAGMA foreign_key_list.
        let fk_rows = db
            .fetch_all_raw(
                format!("PRAGMA foreign_key_list({})", identifier(meta.table)),
                DbArguments::for_dialect(db.dialect()),
            )
            .await?;
        let mut fk_groups: BTreeMap<i64, Vec<(i64, String, String, String, String, String)>> =
            BTreeMap::new();
        for row in &fk_rows {
            let id = i64::decode_db(row, "id")?;
            let seq = i64::decode_db(row, "seq")?;
            let table = String::decode_db(row, "table")?;
            let from = String::decode_db(row, "from")?;
            let to = String::decode_db(row, "to")?;
            let on_update = String::decode_db(row, "on_update")?.to_ascii_lowercase();
            let on_delete = String::decode_db(row, "on_delete")?.to_ascii_lowercase();
            fk_groups
                .entry(id)
                .or_default()
                .push((seq, table, from, to, on_delete, on_update));
        }
        let mut live_fks = Vec::new();
        for mut group in fk_groups.into_values() {
            group.sort_by_key(|(seq, _, _, _, _, _)| *seq);
            let target = group[0].1.clone();
            let on_delete = group[0].4.clone();
            let on_update = group[0].5.clone();
            let columns: Vec<String> = group.iter().map(|(_, _, f, _, _, _)| f.clone()).collect();
            let ref_columns: Vec<String> =
                group.iter().map(|(_, _, _, t, _, _)| t.clone()).collect();
            live_fks.push((target, columns, ref_columns, on_delete, on_update));
        }

        for declared in meta.foreign_keys {
            match live_fks
                .iter()
                .find(|(_, cols, _, _, _)| same_columns(cols, declared.columns))
            {
                None => problems.push(format!(
                    "{}: foreign key ({}) is declared but no constraint exists",
                    meta.table,
                    declared.columns.join(", ")
                )),
                Some((target, _, ref_cols, on_delete, on_update)) => {
                    if target != declared.table
                        || !same_columns(ref_cols, declared.referenced_columns)
                    {
                        problems.push(format!(
                            "{}: foreign key ({}) references {target}({}), the model says {}({})",
                            meta.table,
                            declared.columns.join(", "),
                            ref_cols.join(", "),
                            declared.table,
                            declared.referenced_columns.join(", ")
                        ));
                    }
                    if on_delete != declared.on_delete.as_str() {
                        problems.push(format!(
                            "{}: foreign key ({}) on delete is {on_delete}, the model says {}",
                            meta.table,
                            declared.columns.join(", "),
                            declared.on_delete.as_str()
                        ));
                    }
                    if on_update != declared.on_update.as_str() {
                        problems.push(format!(
                            "{}: foreign key ({}) on update is {on_update}, the model says {}",
                            meta.table,
                            declared.columns.join(", "),
                            declared.on_update.as_str()
                        ));
                    }
                }
            }
        }
        for (_, cols, _, _, _) in &live_fks {
            if !meta
                .foreign_keys
                .iter()
                .any(|d| same_columns(cols, d.columns))
            {
                problems.push(format!(
                    "{}: foreign key on ({}) has no model declaration",
                    meta.table,
                    cols.join(", ")
                ));
            }
        }

        // Unique keys and non-unique indexes via PRAGMA index_list / index_info.
        let idx_rows = db
            .fetch_all_raw(
                format!("PRAGMA index_list({})", identifier(meta.table)),
                DbArguments::for_dialect(db.dialect()),
            )
            .await?;
        let mut live_unique: BTreeSet<Vec<String>> = BTreeSet::new();
        let mut live_indexes: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for row in &idx_rows {
            let origin = String::decode_db(row, "origin")?;
            if origin == "pk" {
                continue;
            }
            let idx_name = String::decode_db(row, "name")?;
            let unique = i64::decode_db(row, "unique")? != 0;
            let info_rows = db
                .fetch_all_raw(
                    format!("PRAGMA index_info({})", identifier(&idx_name)),
                    DbArguments::for_dialect(db.dialect()),
                )
                .await?;
            let mut cols: Vec<(i64, String)> = Vec::new();
            for info in &info_rows {
                let seqno = i64::decode_db(info, "seqno")?;
                let col_name = String::decode_db(info, "name")?;
                cols.push((seqno, col_name));
            }
            cols.sort_by_key(|(s, _)| *s);
            let mut col_names: Vec<String> = cols.into_iter().map(|(_, n)| n).collect();
            if unique {
                col_names.sort();
                live_unique.insert(col_names);
            } else {
                live_indexes.insert(idx_name, col_names);
            }
        }

        let declared_unique: BTreeSet<Vec<String>> = meta
            .unique_keys
            .iter()
            .map(|k| {
                let mut v: Vec<String> = k.columns.iter().map(|c| (*c).to_owned()).collect();
                v.sort();
                v
            })
            .collect();
        for key in declared_unique.difference(&live_unique) {
            problems.push(format!(
                "{}: unique key ({}) is declared but no index exists",
                meta.table,
                key.join(", ")
            ));
        }
        for key in live_unique.difference(&declared_unique) {
            problems.push(format!(
                "{}: unique index on ({}) has no model declaration",
                meta.table,
                key.join(", ")
            ));
        }

        for declared in meta.indexes {
            match live_indexes.get(declared.name) {
                None => problems.push(format!(
                    "{}: index `{}` is declared but does not exist",
                    meta.table, declared.name
                )),
                Some(cols) if !same_columns(cols, declared.columns) => problems.push(format!(
                    "{}: index `{}` is on ({}), the model says ({})",
                    meta.table,
                    declared.name,
                    cols.join(", "),
                    declared.columns.join(", ")
                )),
                Some(_) => {}
            }
        }
        for (name, cols) in &live_indexes {
            if !meta.indexes.iter().any(|d| d.name == name) {
                problems.push(format!(
                    "{}: index `{name}` on ({}) has no model declaration",
                    meta.table,
                    cols.join(", ")
                ));
            }
        }

        // Triggers via sqlite_master.
        let mut trig_args = DbArguments::for_dialect(db.dialect());
        meta.table.to_owned().bind_db(&mut trig_args)?;
        let trig_rows = db
            .fetch_all_raw(
                "SELECT name FROM sqlite_master WHERE type = 'trigger' AND tbl_name = ?".to_owned(),
                trig_args,
            )
            .await?;
        let mut live_triggers: BTreeSet<String> = BTreeSet::new();
        for row in &trig_rows {
            live_triggers.insert(String::decode_db(row, "name")?);
        }
        let empty = BTreeSet::new();
        let expected = expected_triggers.get(meta.table).unwrap_or(&empty);
        for name in expected.difference(&live_triggers) {
            problems.push(format!(
                "{}: sqlite trigger `{name}` is declared but does not exist",
                meta.table
            ));
        }
        for name in live_triggers.difference(expected) {
            problems.push(format!(
                "{}: sqlite trigger `{name}` has no model declaration",
                meta.table
            ));
        }
    }

    for table in live_tables {
        if !models.iter().any(|meta| meta.table == table) {
            problems.push(format!("table \"{table}\" has no model"));
        }
    }

    Ok(problems)
}

struct SqliteLiveCol {
    name: String,
    col_type: String,
    nullable: bool,
    default_value: Option<String>,
    hidden: i64,
}

fn normalize_expr(expr: &str) -> String {
    let mut s = expr.trim();
    while s.starts_with('(') && s.ends_with(')') {
        s = s[1..s.len() - 1].trim();
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn same_columns(live: &[String], declared: &[&str]) -> bool {
    live.len() == declared.len() && live.iter().zip(declared).all(|(a, b)| a == b)
}
