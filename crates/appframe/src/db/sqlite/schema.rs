use super::ddl::identifier;
use crate::db::Db;
use crate::db::DbCodec;
use crate::db::SqlDialect;
use crate::db::Sqlite;
use crate::db::SqliteDb;
use crate::db::TableMeta;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

/// Checks a live SQLite pool or transaction handle against `models`.
pub(crate) async fn check_db(db: &SqliteDb, models: &[TableMeta]) -> sqlx::Result<Vec<String>> {
    check_live_schema_against_models(db, models).await
}

/// Compares `models` with the database's tables; one message per difference, and an empty list means they agree.
pub async fn check_live_schema_against_models(
    db: &SqliteDb,
    models: &[TableMeta],
) -> sqlx::Result<Vec<String>> {
    let mut problems = Vec::new();
    let table_rows = db
        .fetch_all_raw(
            "SELECT name, sql FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'"
                .to_owned(),
            Sqlite.arguments(),
        )
        .await?;
    let mut live_tables = BTreeMap::new();
    for row in &table_rows {
        live_tables.insert(
            String::decode_db(row, "name")?,
            String::decode_db(row, "sql")?,
        );
    }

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

        problems.extend(column_mismatches(db, meta, live_tables.get(meta.table)).await?);
        problems.extend(foreign_key_mismatches(db, meta).await?);
        problems.extend(unique_key_mismatches(db, meta).await?);
        problems.extend(index_mismatches(db, meta).await?);
        problems.extend(check_mismatches(
            meta,
            live_tables.get(meta.table).map_or("", String::as_str),
        ));
    }
    problems.extend(trigger_mismatches(db, models).await?);

    for table in live_tables.keys() {
        if !models.iter().any(|meta| meta.table == table.as_str()) {
            problems.push(format!("table \"{table}\" has no model"));
        }
    }

    Ok(problems)
}

/// Compares the columns from `PRAGMA table_xinfo` and the generated expressions in the table SQL with the model.
async fn column_mismatches(
    db: &SqliteDb,
    meta: &TableMeta,
    table_sql: Option<&String>,
) -> sqlx::Result<Vec<String>> {
    let mut problems = Vec::new();
    let col_rows = db
        .fetch_all_raw(
            format!("PRAGMA table_xinfo({})", identifier(meta.table)),
            Sqlite.arguments(),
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
        let expected_type = column.sql_type.sqlite;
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
                "{}: column \"{}\" generated is {live_generated}, the model says {model_generated}",
                meta.table, column.name
            ));
        }
        if let Some(expr) = column.generated
            && live_generated
            && let Some(sql) = table_sql
            && generated_expr(sql, column.name) != Some(sql_tokens(expr.sqlite))
        {
            problems.push(format!(
                "{}: column \"{}\" generated expression differs from the model",
                meta.table, column.name
            ));
        }
        if !model_generated {
            let expected_default = column.default_sql.map(|d| d.sqlite);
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

    Ok(problems)
}

/// Compares the model's foreign keys with `PRAGMA foreign_key_list`.
async fn foreign_key_mismatches(db: &SqliteDb, meta: &TableMeta) -> sqlx::Result<Vec<String>> {
    let mut problems = Vec::new();
    let fk_rows = db
        .fetch_all_raw(
            format!("PRAGMA foreign_key_list({})", identifier(meta.table)),
            Sqlite.arguments(),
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
        let ref_columns: Vec<String> = group.iter().map(|(_, _, _, t, _, _)| t.clone()).collect();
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
                if target != declared.table || !same_columns(ref_cols, declared.referenced_columns)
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

    Ok(problems)
}

/// Compares every model's SQLite trigger definitions with the triggers in `sqlite_master`, token by token.
async fn trigger_mismatches(db: &SqliteDb, models: &[TableMeta]) -> sqlx::Result<Vec<String>> {
    let mut problems = Vec::new();
    let mut expected_triggers = BTreeMap::<_, BTreeMap<String, String>>::new();
    for trigger in models.iter().flat_map(|m| m.sqlite_trigger_definitions) {
        for &event in trigger.events {
            let (name, sql) = super::ddl::trigger_sql(trigger, event);
            expected_triggers
                .entry(trigger.table)
                .or_default()
                .insert(name, sql);
        }
    }

    for meta in models {
        let mut trig_args = Sqlite.arguments();
        meta.table.to_owned().bind_db(&mut trig_args)?;
        let trig_rows = db
            .fetch_all_raw(
                "SELECT name, sql FROM sqlite_master WHERE type = 'trigger' AND tbl_name = ?"
                    .to_owned(),
                trig_args,
            )
            .await?;
        let mut expected = expected_triggers.remove(meta.table).unwrap_or_default();
        for row in &trig_rows {
            let name = String::decode_db(row, "name")?;
            let sql = String::decode_db(row, "sql")?;
            match expected.remove(&name) {
                Some(declared) if sql_tokens(&declared) != sql_tokens(&sql) => {
                    problems.push(format!(
                        "{}: sqlite trigger `{name}` definition differs from the model",
                        meta.table
                    ));
                }
                Some(_) => (),
                None => problems.push(format!(
                    "{}: sqlite trigger `{name}` has no model declaration",
                    meta.table
                )),
            }
        }
        for name in expected.keys() {
            problems.push(format!(
                "{}: sqlite trigger `{name}` is declared but does not exist",
                meta.table
            ));
        }
    }

    Ok(problems)
}

/// Compares the model's unique keys with the table's unique, non-primary indexes.
async fn unique_key_mismatches(db: &SqliteDb, meta: &TableMeta) -> sqlx::Result<Vec<String>> {
    let mut problems = Vec::new();
    let idx_rows = db
        .fetch_all_raw(
            format!("PRAGMA index_list({})", identifier(meta.table)),
            Sqlite.arguments(),
        )
        .await?;
    let mut live_unique: BTreeSet<Vec<String>> = BTreeSet::new();
    for row in &idx_rows {
        if String::decode_db(row, "origin")? == "pk" || i64::decode_db(row, "unique")? == 0 {
            continue;
        }
        let idx_name = String::decode_db(row, "name")?;
        let info_rows = db
            .fetch_all_raw(
                format!("PRAGMA index_info({})", identifier(&idx_name)),
                Sqlite.arguments(),
            )
            .await?;
        let mut col_names = Vec::new();
        for info in &info_rows {
            col_names.push(String::decode_db(info, "name")?);
        }
        col_names.sort();
        live_unique.insert(col_names);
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

    Ok(problems)
}

/// Compares the model's non-unique indexes with the table's non-primary, non-unique indexes.
async fn index_mismatches(db: &SqliteDb, meta: &TableMeta) -> sqlx::Result<Vec<String>> {
    let mut problems = Vec::new();
    let idx_rows = db
        .fetch_all_raw(
            format!("PRAGMA index_list({})", identifier(meta.table)),
            Sqlite.arguments(),
        )
        .await?;
    let mut live_indexes: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in &idx_rows {
        if String::decode_db(row, "origin")? == "pk" || i64::decode_db(row, "unique")? != 0 {
            continue;
        }
        let idx_name = String::decode_db(row, "name")?;
        let info_rows = db
            .fetch_all_raw(
                format!("PRAGMA index_info({})", identifier(&idx_name)),
                Sqlite.arguments(),
            )
            .await?;
        let mut cols: Vec<(i64, String)> = Vec::new();
        for info in &info_rows {
            let seqno = i64::decode_db(info, "seqno")?;
            let col_name = String::decode_db(info, "name")?;
            cols.push((seqno, col_name));
        }
        cols.sort_by_key(|(s, _)| *s);
        live_indexes.insert(idx_name, cols.into_iter().map(|(_, n)| n).collect());
    }

    for declared in meta.indexes {
        match live_indexes.get(declared.sqlite_name) {
            None => problems.push(format!(
                "{}: index `{}` is declared but does not exist",
                meta.table, declared.sqlite_name
            )),
            Some(cols) if !same_columns(cols, declared.columns) => problems.push(format!(
                "{}: index `{}` is on ({}), the model says ({})",
                meta.table,
                declared.sqlite_name,
                cols.join(", "),
                declared.columns.join(", ")
            )),
            Some(_) => {}
        }
    }
    for (name, cols) in &live_indexes {
        if !meta.indexes.iter().any(|d| d.sqlite_name == name) {
            problems.push(format!(
                "{}: index `{name}` on ({}) has no model declaration",
                meta.table,
                cols.join(", ")
            ));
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

fn normalize_expr(expr: &str) -> Vec<String> {
    let mut s = expr.trim();
    while s.starts_with('(') && s.ends_with(')') {
        s = s[1..s.len() - 1].trim();
    }
    sql_tokens(s)
}

fn same_columns(live: &[String], declared: &[&str]) -> bool {
    live.len() == declared.len() && live.iter().zip(declared).all(|(a, b)| a == b)
}

// sqlite_master rewrites the CREATE prefix and drops the final semicolon.
fn sql_tokens(sql: &str) -> Vec<String> {
    let mut chars = sql.trim().trim_end_matches(';').chars().peekable();
    let mut tokens = Vec::new();
    while let Some(c) = chars.next() {
        if c.is_whitespace() {
            continue;
        }
        if c == '-' && chars.next_if_eq(&'-').is_some() {
            chars.by_ref().take_while(|&ch| ch != '\n').for_each(drop);
            continue;
        }
        if c == '/' && chars.next_if_eq(&'*').is_some() {
            while let Some(ch) = chars.next() {
                if ch == '*' && chars.next_if_eq(&'/').is_some() {
                    break;
                }
            }
            continue;
        }
        let mut token = c.to_string();
        if matches!(c, '\'' | '"' | '`' | '[') {
            let end = if c == '[' { ']' } else { c };
            while let Some(ch) = chars.next() {
                token.push(ch);
                if ch == end {
                    if chars.next_if_eq(&end).is_none() {
                        break;
                    }
                    token.push(end);
                }
            }
        } else {
            if c.is_alphanumeric() || c == '_' {
                while let Some(ch) =
                    chars.next_if(|ch| ch.is_alphanumeric() || matches!(*ch, '_' | '$'))
                {
                    token.push(ch);
                }
            }
            if tokens.last().map(String::as_str) != Some("constraint") {
                token.make_ascii_lowercase();
            }
        }
        tokens.push(token);
    }
    tokens
}

// SQLite exposes CHECK expressions only in the stored CREATE TABLE statement.
fn check_mismatches(meta: &TableMeta, sql: &str) -> Vec<String> {
    let expected = meta
        .checks
        .iter()
        .filter(|check| !check.expression.sqlite.is_empty())
        .map(|check| {
            (
                check.name.map(str::to_owned),
                sql_tokens(check.expression.sqlite).join(" "),
            )
        })
        .collect();
    let mut live = Vec::new();
    let tokens = sql_tokens(sql);
    let mut depth = 0;
    let mut start = None;
    for (i, token) in tokens.iter().enumerate() {
        match token.as_str() {
            "(" => {
                if depth == 1 && tokens[i - 1] == "check" {
                    start = Some(i + 1);
                }
                depth += 1;
            }
            ")" => {
                depth -= 1;
                if depth != 1 {
                    continue;
                }
                let Some(begin) = start.take() else { continue };
                let name = (begin >= 4 && tokens[begin - 4] == "constraint").then(|| {
                    let raw = &tokens[begin - 3];
                    match raw.as_bytes()[0] {
                        b'"' => raw[1..raw.len() - 1].replace("\"\"", "\""),
                        b'\'' => raw[1..raw.len() - 1].replace("''", "'"),
                        b'`' => raw[1..raw.len() - 1].replace("``", "`"),
                        b'[' => raw[1..raw.len() - 1].to_owned(),
                        _ => raw.clone(),
                    }
                });
                live.push((name, tokens[begin..i].join(" ")));
            }
            _ => {}
        }
    }
    crate::db::ddl::check_mismatches(meta.table, expected, live)
}

// PRAGMA table_xinfo identifies generated columns but omits their expressions.
fn generated_expr(sql: &str, name: &str) -> Option<Vec<String>> {
    let tokens = sql_tokens(sql);
    let mut depth = 0;
    let mut column = false;
    let mut start = None;
    for (i, token) in tokens.iter().enumerate() {
        match token.as_str() {
            "(" => {
                if column && depth == 1 && tokens[i - 1] == "as" {
                    start = Some(i + 1);
                }
                depth += 1;
            }
            ")" => {
                depth -= 1;
                if depth == 1
                    && let Some(start) = start
                {
                    return Some(tokens[start..i].to_vec());
                }
            }
            _ => (),
        }
        if depth == 1 && matches!(token.as_str(), "(" | ",") {
            let key = tokens.get(i + 1)?;
            column = key == &identifier(name) || key.eq_ignore_ascii_case(name);
        }
    }
    None
}
