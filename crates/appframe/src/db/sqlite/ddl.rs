//! SQLite DDL generation.

use crate::db::ColumnMeta;
use crate::db::ForeignKeyAction;
use crate::db::SQLITE_UUIDV7_EXPR;
use crate::db::SqliteTrigger;
use crate::db::TableMeta;
use crate::db::TriggerEvent;
use crate::db::codec::SQLITE_NOW_EXPR;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

pub(crate) fn column_type(column: &ColumnMeta) -> &'static str {
    column
        .sqlite_type
        .unwrap_or_else(|| map_pg_type_to_sqlite(column.pg_type))
}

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

pub(crate) fn column_default(column: &ColumnMeta) -> Option<&'static str> {
    if let Some(sql) = column.sqlite_default {
        return Some(sql);
    }
    Some(match column.pg_default?.trim() {
        "uuidv7()" | "gen_random_uuid()" => SQLITE_UUIDV7_EXPR,
        "now()" | "current_timestamp" => SQLITE_NOW_EXPR,
        "true" => "1",
        "false" => "0",
        literal => literal,
    })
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
                if c.identity.is_some() && column_type(c).eq_ignore_ascii_case("integer") {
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
    let sqlite_type = column_type(column);
    if is_rowid_pk {
        return format!("    {} integer primary key", identifier(column.name));
    }

    let mut definition = format!("    {} {sqlite_type}", identifier(column.name));
    if crate::db::query::value::is_numeric(column.pg_type) {
        definition.push_str(" collate appframe_decimal");
    }
    if let Some(expression) = column.generated {
        let expression = expression.sqlite;
        definition.push_str(&format!(" generated always as ({expression}) virtual"));
    }
    if !column.nullable {
        definition.push_str(" not null");
    }
    if column.generated.is_none()
        && let Some(default) = column_default(column)
    {
        definition.push_str(&format!(" default {default}"));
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
        for trig in meta.postgres_trigger_definitions {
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

fn quoted_columns(columns: &[&str]) -> String {
    columns
        .iter()
        .map(|column| identifier(column))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
