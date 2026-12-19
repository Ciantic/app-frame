//! SQLite DDL generation and live `PRAGMA`-based schema verification.

use crate::db::ColumnMeta;
use crate::db::Db;
use crate::db::ForeignKeyAction;
use crate::db::SqliteTrigger;
use crate::db::TableMeta;
use crate::db::TriggerEvent;
use crate::db::codec::DbArguments;
use crate::db::codec::DbCodec;
use crate::db::codec::SQLITE_NOW_EXPR;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

/// Built-in SQLite RFC 9562 lowercase hyphenated UUIDv7 expression.
pub const SQLITE_UUIDV7_EXPR: &str =
    "(lower(printf('%08x-%04x-7%s-%s%s-%s', CAST(unixepoch('subsec') * 1000 AS INTEGER) >> 16, \
     CAST(unixepoch('subsec') * 1000 AS INTEGER) & 65535, substr(hex(randomblob(2)), 2, 3), \
     substr('89ab', abs(random() % 4) + 1, 1), substr(hex(randomblob(2)), 2, 3), \
     hex(randomblob(6)))))";

/// Maps a PostgreSQL DDL type string to its SQLite column type.
pub fn map_pg_type_to_sqlite(pg_type: &str) -> &'static str {
    let trimmed = pg_type.trim();
    if trimmed.ends_with("[]") {
        return "text";
    }
    let base = trimmed
        .split_once('(')
        .map_or(trimmed, |(b, _)| b.trim())
        .to_ascii_lowercase();
    match base.as_str() {
        "int2" | "smallint" | "int4" | "int" | "integer" | "int8" | "bigint" | "bool"
        | "boolean" => "integer",
        "float4" | "real" | "float8" | "double precision" => "real",
        "bytea" => "blob",
        _ => "text",
    }
}

/// Maps a PostgreSQL DDL default expression to its SQLite equivalent.
pub fn map_pg_default_to_sqlite(pg_default: &str) -> String {
    let trimmed = pg_default.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "uuidv7()" | "gen_random_uuid()" => SQLITE_UUIDV7_EXPR.to_owned(),
        "now()" | "current_timestamp" => SQLITE_NOW_EXPR.to_owned(),
        "true" => "1".to_owned(),
        "false" => "0".to_owned(),
        _ => strip_pg_cast(trimmed).to_owned(),
    }
}

fn strip_pg_cast(expr: &str) -> &str {
    let mut in_single = false;
    let bytes = expr.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' => {
                if in_single && i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_single = !in_single;
            }
            b':' if !in_single && i + 1 < bytes.len() && bytes[i + 1] == b':' => {
                return expr[..i].trim();
            }
            _ => {}
        }
        i += 1;
    }
    expr
}

pub(crate) fn generate_body(
    owned: &[TableMeta],
    known: &[TableMeta],
) -> Result<String, Vec<String>> {
    let mut problems = Vec::new();
    let mut known_tables = BTreeSet::new();
    for meta in known {
        if !known_tables.insert(meta.table) {
            problems.push(format!(
                "table \"{}\" is declared more than once",
                meta.table
            ));
        }
    }
    let mut owned_tables = BTreeSet::new();
    let mut index_names = BTreeSet::new();
    for meta in owned {
        if !owned_tables.insert(meta.table) {
            problems.push(format!(
                "table \"{}\" is declared more than once",
                meta.table
            ));
        }
        for index in meta.indexes {
            if !index_names.insert(index.name) {
                problems.push(format!(
                    "index name \"{}\" is declared more than once",
                    index.name
                ));
            }
        }
    }

    let mut statements = Vec::new();
    for meta in owned {
        statements.push(create_table(meta, &known_tables, &mut problems));
    }
    for meta in owned {
        for index in meta.indexes {
            statements.push(format!(
                "create index {} on {} ({});",
                identifier(index.name),
                identifier(meta.table),
                quoted_columns(index.columns),
            ));
        }
    }
    statements.extend(trigger_statements(owned, &owned_tables, &mut problems));

    if !problems.is_empty() {
        return Err(problems);
    }
    if statements.is_empty() {
        return Ok(String::new());
    }
    Ok(statements.join("\n\n"))
}

fn create_table(meta: &TableMeta, known: &BTreeSet<&str>, problems: &mut Vec<String>) -> String {
    let mut definitions = Vec::new();
    let single_int_identity_pk = if meta.primary_key.len() == 1 {
        let pk_name = meta.primary_key[0];
        meta.columns
            .iter()
            .find(|c| c.name == pk_name)
            .and_then(|c| {
                if c.identity.is_some() && map_pg_type_to_sqlite(c.pg_type) == "integer" {
                    Some(pk_name)
                } else {
                    None
                }
            })
    } else {
        None
    };

    for column in meta.columns {
        if column.identity.is_some() && single_int_identity_pk != Some(column.name) {
            problems.push(format!(
                "{}: column \"{}\" uses `pg_identity`, which SQLite only supports on a \
                 single-column integer primary key",
                meta.table, column.name
            ));
        }
        definitions.push(column_definition(
            column,
            single_int_identity_pk == Some(column.name),
        ));
    }

    if single_int_identity_pk.is_none() {
        let primary_key = quoted_columns(meta.primary_key);
        definitions.push(format!("    primary key ({primary_key})"));
    }

    for key in meta.unique_keys {
        definitions.push(format!("    unique ({})", quoted_columns(key.columns)));
    }

    for foreign_key in meta.foreign_keys {
        if !known.contains(foreign_key.table) {
            problems.push(format!(
                "{}: foreign key ({}) references table \"{}\", which is not in the composition",
                meta.table,
                foreign_key.columns.join(", "),
                foreign_key.table,
            ));
        }
        let mut clause = format!(
            "    foreign key ({}) references {} ({})",
            quoted_columns(foreign_key.columns),
            identifier(foreign_key.table),
            quoted_columns(foreign_key.referenced_columns),
        );
        if foreign_key.on_delete != ForeignKeyAction::NoAction {
            clause.push_str(&format!(" on delete {}", foreign_key.on_delete.as_str()));
        }
        if foreign_key.on_update != ForeignKeyAction::NoAction {
            clause.push_str(&format!(" on update {}", foreign_key.on_update.as_str()));
        }
        definitions.push(clause);
    }

    format!(
        "create table {} (\n{}\n);",
        identifier(meta.table),
        definitions.join(",\n"),
    )
}

fn column_definition(column: &ColumnMeta, is_rowid_pk: bool) -> String {
    let sqlite_type = map_pg_type_to_sqlite(column.pg_type);
    if is_rowid_pk {
        return format!("    {} integer primary key", identifier(column.name));
    }

    let mut definition = format!("    {} {sqlite_type}", identifier(column.name));
    if let Some(expression) = column.generated {
        definition.push_str(&format!(" generated always as ({expression}) virtual"));
    }
    if !column.nullable {
        definition.push_str(" not null");
    }
    if column.generated.is_none()
        && let Some(default) = column.pg_default
    {
        definition.push_str(&format!(" default {}", map_pg_default_to_sqlite(default)));
    }
    definition
}

fn trigger_statements(
    owned: &[TableMeta],
    owned_tables: &BTreeSet<&str>,
    problems: &mut Vec<String>,
) -> Vec<String> {
    let mut sqlite_by_table: BTreeMap<&str, Vec<&SqliteTrigger>> = BTreeMap::new();
    for meta in owned {
        for trig in meta.sqlite_trigger_definitions {
            if !owned_tables.contains(trig.table) {
                problems.push(format!(
                    "sqlite trigger `{}` is installed on table \"{}\", which this service does \
                     not own",
                    trig.name, trig.table
                ));
                continue;
            }
            sqlite_by_table.entry(trig.table).or_default().push(trig);
        }
    }

    let mut pg_tables_with_triggers: BTreeSet<&str> = BTreeSet::new();
    for meta in owned {
        for trig in meta.trigger_definitions {
            if owned_tables.contains(trig.table) {
                pg_tables_with_triggers.insert(trig.table);
            }
        }
    }
    for table in pg_tables_with_triggers {
        if !sqlite_by_table.contains_key(table) {
            problems.push(format!(
                "table \"{table}\" declares PostgreSQL triggers without SQLite trigger definitions"
            ));
        }
    }

    let mut statements = Vec::new();
    for triggers in sqlite_by_table.values() {
        for trigger in triggers {
            for &event in trigger.events {
                let name = if trigger.events.len() == 1 {
                    trigger.name.to_owned()
                } else {
                    format!("{}_{}", trigger.name, event.as_str())
                };
                let event_sql = if event == TriggerEvent::Update && !trigger.update_of.is_empty() {
                    format!("update of {}", quoted_columns(trigger.update_of))
                } else {
                    event.as_str().to_owned()
                };
                let mut stmt = format!(
                    "create trigger {}\n{} {event_sql} on {}\n",
                    identifier(&name),
                    trigger.timing.as_str(),
                    identifier(trigger.table),
                );
                if let Some(condition) = trigger.condition {
                    stmt.push_str(&format!("when ({condition})\n"));
                }
                stmt.push_str(&format!("begin\n{}\nend;", trigger.body.trim_end()));
                statements.push(stmt);
            }
        }
    }

    statements
}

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
            let expected_type = map_pg_type_to_sqlite(column.pg_type);
            if live.col_type != expected_type {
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
                let expected_default = column.pg_default.map(map_pg_default_to_sqlite);
                let live_norm = live.default_value.as_deref().map(normalize_expr);
                let expected_norm = expected_default.as_deref().map(normalize_expr);
                if live_norm != expected_norm {
                    problems.push(format!(
                        "{}: column \"{}\" default is {}, the model says {}",
                        meta.table,
                        column.name,
                        live.default_value.as_deref().unwrap_or("none"),
                        expected_default.as_deref().unwrap_or("none"),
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

fn quoted_columns(columns: &[&str]) -> String {
    columns
        .iter()
        .map(|column| identifier(column))
        .collect::<Vec<_>>()
        .join(", ")
}

fn identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
