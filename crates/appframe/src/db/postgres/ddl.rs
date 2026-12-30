use super::render::table_parts;
use crate::db::AutoIncrement;
use crate::db::ColumnMeta;
use crate::db::ForeignKeyAction;
use crate::db::PostgresTrigger;
use crate::db::TableMeta;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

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
            if !index_names.insert((table_parts(meta.table).0, index.name)) {
                problems.push(format!(
                    "index name \"{}\" is declared more than once",
                    index.name
                ));
            }
        }
    }

    let mut statements = Vec::new();
    for meta in owned {
        statements.push(create_table(meta, &mut problems));
    }
    for meta in owned {
        statements.extend(foreign_keys(meta, &known_tables, &mut problems));
        statements.extend(indexes(meta, &mut problems));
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

fn key_identifier(meta: &TableMeta, name: &str, problems: &mut Vec<String>) -> String {
    if meta
        .checks
        .iter()
        .any(|check| check.name == Some(name) && !check.expression.postgres.is_empty())
    {
        problems.push(format!(
            "{}: check constraint \"{name}\" conflicts with a generated key",
            meta.table
        ));
    }
    identifier(name, problems)
}

fn create_table(meta: &TableMeta, problems: &mut Vec<String>) -> String {
    let (_, table) = table_parts(meta.table);
    let mut definitions = Vec::new();
    for column in meta.columns {
        definitions.push(column_definition(column, problems));
    }
    let primary_key = quoted_columns(meta.primary_key, problems);
    definitions.push(format!(
        "    constraint {} primary key ({primary_key})",
        key_identifier(meta, &format!("{}_pkey", table), problems),
    ));
    for key in meta.unique_keys {
        let name = format!("{}_{}_key", table, key.columns.join("_"));
        definitions.push(format!(
            "    constraint {} unique ({})",
            key_identifier(meta, &name, problems),
            quoted_columns(key.columns, problems),
        ));
    }

    definitions.extend(check_definitions(meta, problems));

    format!(
        "create table {} (\n{}\n);",
        table_identifier(meta.table, problems),
        definitions.join(",\n"),
    )
}

pub(super) fn check_definitions(meta: &TableMeta, problems: &mut Vec<String>) -> Vec<String> {
    meta.checks
        .iter()
        .filter(|check| !check.expression.postgres.is_empty())
        .map(|check| {
            crate::db::ddl::check_definition(
                check.name.map(|name| identifier(name, problems)),
                check.expression.postgres,
            )
        })
        .collect()
}

fn column_definition(column: &ColumnMeta, problems: &mut Vec<String>) -> String {
    let mut definition = format!(
        "    {} {}",
        identifier(column.name, problems),
        column.sql_type.postgres,
    );
    if let Some(expression) = column.generated {
        let expression = expression.postgres;
        definition.push_str(&format!(" generated always as ({expression}) virtual"));
    }
    if let Some(auto_increment) = column.auto_increment {
        let mode = match auto_increment {
            AutoIncrement::ByDefault => "by default",
            AutoIncrement::Always => "always",
        };
        definition.push_str(&format!(" generated {mode} as identity"));
    }
    if !column.nullable {
        definition.push_str(" not null");
    }
    if column.generated.is_none()
        && column.auto_increment.is_none()
        && let Some(default) = column.default_sql.map(|d| d.postgres)
    {
        definition.push_str(&format!(" default {default}"));
    }

    definition
}

fn foreign_keys(
    meta: &TableMeta,
    known: &BTreeSet<&str>,
    problems: &mut Vec<String>,
) -> Vec<String> {
    let mut statements = Vec::new();

    let (_, table) = table_parts(meta.table);
    for foreign_key in meta.foreign_keys {
        if !known.contains(foreign_key.table) {
            problems.push(format!(
                "{}: foreign key {} references table \"{}\", which is not in the composition",
                meta.table,
                columns_text(foreign_key.columns),
                foreign_key.table,
            ));
        }

        let name = format!("{}_{}_fkey", table, foreign_key.columns.join("_"));
        let mut statement = format!(
            "alter table {} add constraint {} foreign key ({}) references {} ({})",
            table_identifier(meta.table, problems),
            key_identifier(meta, &name, problems),
            quoted_columns(foreign_key.columns, problems),
            table_identifier(foreign_key.table, problems),
            quoted_columns(foreign_key.referenced_columns, problems),
        );
        if foreign_key.on_delete != ForeignKeyAction::NoAction {
            statement.push_str(&format!(" on delete {}", foreign_key.on_delete.as_str()));
        }
        if foreign_key.on_update != ForeignKeyAction::NoAction {
            statement.push_str(&format!(" on update {}", foreign_key.on_update.as_str()));
        }
        statement.push(';');
        statements.push(statement);
    }

    statements
}

fn indexes(meta: &TableMeta, problems: &mut Vec<String>) -> Vec<String> {
    meta.indexes
        .iter()
        .map(|index| {
            format!(
                "create index {} on {} ({});",
                identifier(index.name, problems),
                table_identifier(meta.table, problems),
                quoted_columns(index.columns, problems),
            )
        })
        .collect()
}

fn trigger_statements(
    owned: &[TableMeta],
    owned_tables: &BTreeSet<&str>,
    problems: &mut Vec<String>,
) -> Vec<String> {
    let mut definitions: BTreeMap<(&str, &str), &PostgresTrigger> = BTreeMap::new();
    for meta in owned {
        for trigger in meta.postgres_trigger_definitions {
            if !owned_tables.contains(trigger.table) {
                problems.push(format!(
                    "trigger `{}` is installed on table \"{}\", which this service does not own",
                    trigger.name, trigger.table,
                ));
                continue;
            }
            match definitions.get(&(trigger.table, trigger.name)) {
                Some(existing) if *existing != trigger => problems.push(format!(
                    "trigger `{}` on \"{}\" has conflicting definitions",
                    trigger.name, trigger.table,
                )),
                Some(_) => {}
                None => {
                    definitions.insert((trigger.table, trigger.name), trigger);
                }
            }
        }
    }

    for meta in owned {
        for reference in meta.triggers {
            if owned_tables.contains(reference.table)
                && !definitions.contains_key(&(reference.table, reference.name))
            {
                problems.push(format!(
                    "trigger `{}` on \"{}\" is declared but has no definition",
                    reference.name, reference.table,
                ));
            }
        }
    }

    let mut functions: BTreeMap<&str, (&str, &str)> = BTreeMap::new();
    for trigger in definitions.values() {
        match functions.get(trigger.function) {
            Some((language, body)) if *language != trigger.language || *body != trigger.body => {
                problems.push(format!(
                    "trigger function \"{}\" has conflicting definitions",
                    trigger.function,
                ));
            }
            Some(_) => {}
            None => {
                functions.insert(trigger.function, (trigger.language, trigger.body));
            }
        }
    }

    let mut statements = Vec::new();
    for (name, (language, body)) in &functions {
        let tag = dollar_tag(body);
        statements.push(format!(
            "create function {}() returns trigger language {} as {tag}\n{}\n{tag};",
            identifier(name, problems),
            identifier(language, problems),
            body.trim_end(),
        ));
    }
    for trigger in definitions.values() {
        let events: Vec<&str> = trigger.events.iter().map(|event| event.as_str()).collect();
        let mut statement = format!(
            "create trigger {}\n{} {} on {}\nfor each {}\n",
            identifier(trigger.name, problems),
            trigger.timing.as_str(),
            events.join(" or "),
            table_identifier(trigger.table, problems),
            trigger.level.as_str(),
        );
        if let Some(condition) = trigger.condition {
            statement.push_str(&format!("when ({condition})\n"));
        }
        statement.push_str(&format!(
            "execute function {}();",
            identifier(trigger.function, problems),
        ));
        statements.push(statement);
    }

    statements
}

fn quoted_columns(columns: &[&str], problems: &mut Vec<String>) -> String {
    columns
        .iter()
        .map(|column| identifier(column, problems))
        .collect::<Vec<_>>()
        .join(", ")
}

fn columns_text(columns: &[&str]) -> String {
    format!("({})", columns.join(", "))
}

fn table_identifier(table: &str, problems: &mut Vec<String>) -> String {
    let (schema, name) = table_parts(table);
    match schema {
        Some(schema) => format!(
            "{}.{}",
            identifier(schema, problems),
            identifier(name, problems)
        ),
        None => identifier(name, problems),
    }
}

fn identifier(name: &str, problems: &mut Vec<String>) -> String {
    if name.len() > 63 {
        problems.push(format!("identifier `{name}` is longer than 63 bytes"));
    }

    super::render::quoted(name)
}

fn dollar_tag(body: &str) -> String {
    if !body.contains("$$") {
        return "$$".to_owned();
    }

    let mut index = 0;
    loop {
        let tag = if index == 0 {
            "$dbkit$".to_owned()
        } else {
            format!("$dbkit{index}$")
        };
        if !body.contains(&tag) {
            return tag;
        }
        index += 1;
    }
}
