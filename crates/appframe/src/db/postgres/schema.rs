use super::render::quoted_table;
use super::render::table_parts;
use crate::db::AutoIncrement;
use crate::db::ForeignKeyAction;
use crate::db::PgDb;
use crate::db::PostgresTrigger;
use crate::db::TableMeta;
use crate::db::TriggerEvent;
use crate::db::TriggerLevel;
use crate::db::TriggerTiming;
use crate::db::pool::HandleInner;
use sqlx::AssertSqlSafe;
use sqlx::PgConnection;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

/// Checks a live PostgreSQL pool or transaction handle against `models`.
pub(crate) async fn check_db(db: &PgDb, models: &[TableMeta]) -> sqlx::Result<Vec<String>> {
    match &db.handle.inner {
        HandleInner::Pool(pool) => {
            let mut conn = pool.acquire().await?;
            check_live_schema_against_models(&mut conn, models).await
        }
        HandleInner::Tx(state) => {
            let mut guard = state.conn.lock().await;
            let conn = guard
                .as_deref_mut()
                .ok_or_else(|| sqlx::Error::Protocol("transaction already finished".into()))?;
            check_live_schema_against_models(conn, models).await
        }
    }
}

/// Compares `models` with the connection's tables; one message per difference, and an empty list means they agree.
pub async fn check_live_schema_against_models(
    connection: &mut PgConnection,
    models: &[TableMeta],
) -> sqlx::Result<Vec<String>> {
    let mut problems = Vec::new();

    let current: Option<String> = sqlx::query_scalar("SELECT current_schema()")
        .fetch_one(&mut *connection)
        .await?;
    let mut schemas = BTreeSet::new();
    let mut declared_tables = BTreeSet::new();
    if models.is_empty() {
        schemas.extend(current.as_deref());
    }
    for meta in models {
        let (schema, table) = table_parts(meta.table);
        let schema = schema.or(current.as_deref()).unwrap_or_default();
        schemas.insert(schema);
        declared_tables.insert((schema, table));
        let mut declared = BTreeSet::new();
        let mut duplicates = false;
        for column in meta.columns {
            if !declared.insert(column.name) {
                duplicates = true;
                problems.push(format!(
                    "{}: column \"{}\" is declared more than once",
                    meta.table, column.name
                ));
            }
        }

        let schema_columns: Vec<(String, String, bool)> = sqlx::query_as(
            "SELECT column_name, is_nullable, table_type = 'VIEW'
             FROM information_schema.columns JOIN information_schema.tables USING (table_schema, \
             table_name)
             WHERE table_schema = $2 AND table_name = $1",
        )
        .bind(table)
        .bind(schema)
        .fetch_all(&mut *connection)
        .await?;
        let view = schema_columns.first().is_some_and(|row| row.2);
        let schema_columns: BTreeMap<String, bool> = schema_columns
            .into_iter()
            .map(|(name, nullable, _)| (name, nullable == "YES"))
            .collect();

        for (column, nullable) in &schema_columns {
            match meta.columns.iter().find(|model| model.name == column) {
                None => problems.push(format!(
                    "table \"{}\" has column \"{column}\" without a model field",
                    meta.table
                )),
                Some(model) if !view && model.nullable != *nullable => problems.push(format!(
                    "{}: column \"{column}\" is nullable = {nullable}, the model says {}",
                    meta.table, model.nullable
                )),
                Some(_) => {}
            }
        }
        for column in meta.columns {
            if !schema_columns.contains_key(column.name) {
                problems.push(format!(
                    "{}: field \"{}\" has no column",
                    meta.table, column.name
                ));
            }
        }

        if !duplicates {
            problems.extend(column_mismatches(connection, meta, view).await?);
        }
        if view {
            continue;
        }
        problems.extend(foreign_key_mismatches(connection, meta, current.as_deref()).await?);
        problems.extend(unique_key_mismatches(connection, meta).await?);
        problems.extend(index_mismatches(connection, meta).await?);
    }
    problems.extend(trigger_mismatches(connection, models).await?);

    for schema in schemas {
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT table_name FROM information_schema.tables
             WHERE table_schema = $1 AND table_type = 'BASE TABLE'",
        )
        .bind(schema)
        .fetch_all(&mut *connection)
        .await?;
        for table in tables {
            if !declared_tables.contains(&(schema, table.as_str())) {
                let name = if Some(schema) == current.as_deref() {
                    table
                } else {
                    format!("{schema}.{table}")
                };
                problems.push(format!("table \"{name}\" has no model"));
            }
        }
    }

    Ok(problems)
}

/// Lets PostgreSQL parse the `pgtype` and `pgdefault` DDL and compares the result with the real columns.
async fn column_mismatches(
    connection: &mut PgConnection,
    meta: &TableMeta,
    view: bool,
) -> sqlx::Result<Vec<String>> {
    let mut problems = Vec::new();
    let probe = format!("pgtype_probe_{}", meta.table.replace('"', "\"\""));
    let mut definition: Vec<String> = meta
        .columns
        .iter()
        .map(|column| {
            if let Some(expression) = column.generated {
                let expression = expression.postgres;
                format!(
                    "\"{}\" {} GENERATED ALWAYS AS ({expression}) VIRTUAL",
                    column.name, column.sql_type.postgres
                )
            } else if let Some(auto_increment) = column.auto_increment {
                let mode = match auto_increment {
                    AutoIncrement::ByDefault => "BY DEFAULT",
                    AutoIncrement::Always => "ALWAYS",
                };
                format!(
                    "\"{}\" {} GENERATED {mode} AS IDENTITY",
                    column.name, column.sql_type.postgres
                )
            } else if let Some(default) = column.default_sql.map(|d| d.postgres) {
                format!(
                    "\"{}\" {} DEFAULT {default}",
                    column.name, column.sql_type.postgres
                )
            } else {
                format!("\"{}\" {}", column.name, column.sql_type.postgres)
            }
        })
        .collect();
    definition.extend(super::ddl::check_definitions(meta, &mut problems));
    let generated = meta.columns.iter().any(|column| column.generated.is_some());
    let has_identity = meta
        .columns
        .iter()
        .any(|column| column.auto_increment.is_some());
    let type_definition: Vec<String> = meta
        .columns
        .iter()
        .map(|column| format!("\"{}\" {}", column.name, column.sql_type.postgres))
        .collect();

    let drop = format!("DROP TABLE IF EXISTS pg_temp.\"{probe}\"");
    sqlx::raw_sql(AssertSqlSafe(drop))
        .execute(&mut *connection)
        .await?;

    let create = format!(
        "CREATE TEMPORARY TABLE pg_temp.\"{probe}\" ({})",
        if view { &type_definition } else { &definition }.join(", ")
    );
    if let Err(error) = sqlx::raw_sql(AssertSqlSafe(create))
        .execute(&mut *connection)
        .await
    {
        // Types-only retry attributes the failure to the annotation that caused it.
        let types_only = format!(
            "CREATE TEMPORARY TABLE pg_temp.\"{probe}\" ({})",
            type_definition.join(", ")
        );
        let type_error = sqlx::raw_sql(AssertSqlSafe(types_only))
            .execute(&mut *connection)
            .await
            .err();

        return Ok(vec![if type_error.is_some() {
            format!(
                "{}: `pgtype` is not valid in a column definition: {error}",
                meta.table
            )
        } else {
            let annotation = match (generated, has_identity) {
                (true, true) => "`pgdefault`, `generated` or `auto_increment`",
                (true, false) => "`pgdefault` or `generated`",
                (false, true) => "`pgdefault` or `auto_increment`",
                (false, false) => "`pgdefault`",
            };
            let annotation = if meta.checks.is_empty() {
                annotation.to_owned()
            } else {
                format!("{annotation} or `check`")
            };
            format!(
                "{}: {annotation} is not valid in a column definition: {error}",
                meta.table
            )
        }]);
    }

    let checks: Vec<(bool, String, String)> = sqlx::query_as(
        "SELECT conrelid = to_regclass($1), conname, pg_get_constraintdef(oid)
         FROM pg_constraint WHERE contype = 'c'
           AND conrelid IN (to_regclass($1), to_regclass($2))
         ORDER BY conname",
    )
    .bind(format!("pg_temp.\"{probe}\""))
    .bind(quoted_table(meta.table))
    .fetch_all(&mut *connection)
    .await?;
    let mut expected = Vec::new();
    let mut live = Vec::new();
    for (is_probe, name, definition) in checks {
        if is_probe {
            let named = meta
                .checks
                .iter()
                .any(|c| c.name == Some(name.as_str()) && !c.expression.postgres.is_empty());
            expected.push((named.then_some(name), definition));
        } else {
            live.push((Some(name), definition));
        }
    }
    problems.extend(crate::db::ddl::check_mismatches(meta.table, expected, live));

    let columns: Vec<ProbeColumn> = sqlx::query_as(
        "SELECT probe.attname AS name,
                format_type(probe.atttypid, probe.atttypmod) AS probe_type,
                format_type(real.atttypid, real.atttypmod) AS real_type,
                probe.attgenerated::text AS probe_generated,
                COALESCE(real.attgenerated::text, '') AS real_generated,
                probe.attidentity::text AS probe_identity,
                COALESCE(real.attidentity::text, '') AS real_identity,
                pg_get_expr(probe_default.adbin, probe_default.adrelid) AS probe_default,
                pg_get_expr(real_default.adbin, real_default.adrelid) AS real_default
         FROM pg_attribute probe
         LEFT JOIN pg_attribute real
           ON real.attrelid = to_regclass($2) AND real.attname = probe.attname
         LEFT JOIN pg_attrdef probe_default
           ON probe_default.adrelid = probe.attrelid
          AND probe_default.adnum = probe.attnum
         LEFT JOIN pg_attrdef real_default
           ON real_default.adrelid = real.attrelid
          AND real_default.adnum = real.attnum
         WHERE probe.attrelid = to_regclass($1)
           AND probe.attnum > 0 AND NOT probe.attisdropped",
    )
    .bind(format!("pg_temp.\"{probe}\""))
    .bind(quoted_table(meta.table))
    .fetch_all(&mut *connection)
    .await?;

    for column in meta.columns {
        let Some(probe_column) = columns.iter().find(|probe| probe.name == column.name) else {
            continue;
        };
        let Some(real_type) = &probe_column.real_type else {
            continue;
        };

        if &probe_column.probe_type != real_type {
            problems.push(format!(
                "{}: column \"{}\" is {real_type}, the model says {}",
                meta.table, column.name, column.sql_type.postgres
            ));
        }

        if view {
            continue;
        }
        if probe_column.probe_generated != probe_column.real_generated {
            problems.push(format!(
                "{}: column \"{}\" generated is {}, the model says {}",
                meta.table,
                column.name,
                generated_kind(&probe_column.real_generated),
                generated_kind(&probe_column.probe_generated),
            ));
            continue;
        }

        if probe_column.probe_identity != probe_column.real_identity {
            problems.push(format!(
                "{}: column \"{}\" identity is {}, the model says {}",
                meta.table,
                column.name,
                identity_kind(&probe_column.real_identity),
                identity_kind(&probe_column.probe_identity),
            ));
            continue;
        }

        if probe_column.probe_default != probe_column.real_default {
            let label = if probe_column.probe_generated.is_empty() {
                "default"
            } else {
                "generated expression"
            };
            problems.push(format!(
                "{}: column \"{}\" {label} is {}, the model says {}",
                meta.table,
                column.name,
                probe_column.real_default.as_deref().unwrap_or("none"),
                probe_column.probe_default.as_deref().unwrap_or("none"),
            ));
        }
    }

    Ok(problems)
}

/// Compares the model's foreign keys with the live constraints on its table.
async fn foreign_key_mismatches(
    connection: &mut PgConnection,
    meta: &TableMeta,
    current: Option<&str>,
) -> sqlx::Result<Vec<String>> {
    let live: Vec<LiveForeignKey> = sqlx::query_as(
        "SELECT con.conname AS name,
                CASE WHEN ns.nspname = current_schema() THEN target.relname::text
                     ELSE ns.nspname || '.' || target.relname END AS target,
                ARRAY(
                    SELECT att.attname
                    FROM unnest(con.conkey::int2[]) WITH ORDINALITY AS k(attnum, ord)
                    JOIN pg_attribute att
                      ON att.attrelid = con.conrelid
                     AND att.attnum = k.attnum
                    ORDER BY k.ord
                ) AS columns,
                ARRAY(
                    SELECT att.attname
                    FROM unnest(con.confkey::int2[]) WITH ORDINALITY AS k(attnum, ord)
                    JOIN pg_attribute att
                      ON att.attrelid = con.confrelid
                     AND att.attnum = k.attnum
                    ORDER BY k.ord
                ) AS referenced_columns,
                con.confdeltype::text AS on_delete,
                con.confupdtype::text AS on_update
         FROM pg_constraint con
         JOIN pg_class target ON target.oid = con.confrelid
         JOIN pg_namespace ns ON ns.oid = target.relnamespace
         WHERE con.contype = 'f'
           AND con.conrelid = to_regclass($1)",
    )
    .bind(quoted_table(meta.table))
    .fetch_all(&mut *connection)
    .await?;

    let mut problems = Vec::new();
    for declared in meta.foreign_keys {
        match live
            .iter()
            .find(|candidate| same_columns(&candidate.columns, declared.columns))
        {
            None => problems.push(format!(
                "{}: foreign key {} is declared but no constraint exists",
                meta.table,
                column_list(declared.columns),
            )),
            Some(live) => {
                let target = match table_parts(declared.table) {
                    (schema, table) if schema == current => table,
                    _ => declared.table,
                };
                if live.target != target
                    || !same_columns(&live.referenced_columns, declared.referenced_columns)
                {
                    problems.push(format!(
                        "{}: foreign key {} references {}{}, the model says {}{}",
                        meta.table,
                        column_list(declared.columns),
                        live.target,
                        column_list(&live.referenced_columns),
                        declared.table,
                        column_list(declared.referenced_columns),
                    ));
                }
                let on_delete = foreign_key_action(&live.on_delete);
                if on_delete != declared.on_delete {
                    problems.push(format!(
                        "{}: foreign key {} on delete is {}, the model says {}",
                        meta.table,
                        column_list(declared.columns),
                        on_delete.as_str(),
                        declared.on_delete.as_str(),
                    ));
                }
                let on_update = foreign_key_action(&live.on_update);
                if on_update != declared.on_update {
                    problems.push(format!(
                        "{}: foreign key {} on update is {}, the model says {}",
                        meta.table,
                        column_list(declared.columns),
                        on_update.as_str(),
                        declared.on_update.as_str(),
                    ));
                }
            }
        }
    }

    for live in &live {
        if !meta
            .foreign_keys
            .iter()
            .any(|declared| same_columns(&live.columns, declared.columns))
        {
            problems.push(format!(
                "{}: foreign key constraint `{}` on {} has no model declaration",
                meta.table,
                live.name,
                column_list(&live.columns),
            ));
        }
    }

    Ok(problems)
}

/// Compares every model's trigger declarations with the live triggers, including definitions on another table.
async fn trigger_mismatches(
    connection: &mut PgConnection,
    models: &[TableMeta],
) -> sqlx::Result<Vec<String>> {
    let mut problems = Vec::new();
    let mut declared: BTreeMap<&str, BTreeMap<&str, Option<&PostgresTrigger>>> = BTreeMap::new();
    let mut definitions: BTreeMap<(&str, &str), &PostgresTrigger> = BTreeMap::new();

    for meta in models {
        for trigger in meta.triggers {
            declared
                .entry(trigger.table)
                .or_default()
                .entry(trigger.name)
                .or_insert(None);
        }
        for definition in meta.postgres_trigger_definitions {
            let key = (definition.table, definition.name);
            match definitions.get(&key) {
                Some(existing) if *existing != definition => problems.push(format!(
                    "trigger `{}` on \"{}\" has conflicting definitions in the models",
                    definition.name, definition.table
                )),
                Some(_) => {}
                None => {
                    definitions.insert(key, definition);
                }
            }
        }
    }

    for ((table, name), definition) in &definitions {
        if let Some(table_triggers) = declared.get_mut(table)
            && let Some(slot) = table_triggers.get_mut(name)
        {
            *slot = Some(definition);
        }
    }

    let mut checked = BTreeSet::new();
    for meta in models {
        let table_triggers = declared.get(meta.table);
        let live = live_triggers(connection, meta.table).await?;

        if let Some(table_triggers) = table_triggers {
            for (&name, definition) in table_triggers {
                let Some(live) = live.iter().find(|live| live.name == name) else {
                    problems.push(format!(
                        "{}: trigger `{name}` is declared but does not exist",
                        meta.table
                    ));
                    continue;
                };
                if let Some(definition) = definition {
                    problems.extend(
                        trigger_definition_mismatches(connection, meta, live, definition).await?,
                    );
                }
            }
        }

        for live in &live {
            if !table_triggers.is_some_and(|triggers| triggers.contains_key(live.name.as_str())) {
                problems.push(format!(
                    "{}: trigger `{}` has no model declaration",
                    meta.table, live.name
                ));
            }
        }

        checked.insert(meta.table);
    }

    for (table, table_triggers) in &declared {
        if checked.contains(table) {
            continue;
        }
        for name in table_triggers.keys() {
            problems.push(format!(
                "trigger `{name}` is declared on table \"{table}\", which has no model"
            ));
        }
    }

    Ok(problems)
}

/// Compares one live trigger's timing, events, level, condition, function and body with its definition.
async fn trigger_definition_mismatches(
    connection: &mut PgConnection,
    meta: &TableMeta,
    live: &LiveTrigger,
    declared: &PostgresTrigger,
) -> sqlx::Result<Vec<String>> {
    let table = meta.table;
    let mut problems = Vec::new();
    let timing = live.timing();
    if timing != declared.timing {
        problems.push(format!(
            "{table}: trigger `{}` timing is {}, the model says {}",
            declared.name,
            timing.as_str(),
            declared.timing.as_str()
        ));
    }
    let level = live.level();
    if level != declared.level {
        problems.push(format!(
            "{table}: trigger `{}` level is {}, the model says {}",
            declared.name,
            level.as_str(),
            declared.level.as_str()
        ));
    }
    let events = live.events();
    if events.as_slice() != declared.events {
        problems.push(format!(
            "{table}: trigger `{}` events are {}, the model says {}",
            declared.name,
            trigger_events(&events),
            trigger_events(declared.events)
        ));
    }

    match (declared.condition, live.condition.as_deref()) {
        (None, None) => {}
        (None, Some(_)) => problems.push(format!(
            "{table}: trigger `{}` condition is {}, the model says none",
            declared.name,
            trigger_condition(&live.definition).unwrap_or("present")
        )),
        (Some(condition), None) => problems.push(format!(
            "{table}: trigger `{}` condition is none, the model says {condition}",
            declared.name
        )),
        (Some(condition), Some(_)) => {
            match probe_trigger_condition(connection, meta, declared, condition).await {
                Ok(probed) if probed.as_deref() == live.condition.as_deref() => {}
                Ok(_) => problems.push(format!(
                    "{table}: trigger `{}` condition is {}, the model says {condition}",
                    declared.name,
                    trigger_condition(&live.definition).unwrap_or("present")
                )),
                Err(error) => problems.push(format!(
                    "{table}: trigger `{}` condition is not valid in a trigger definition: {error}",
                    declared.name
                )),
            }
        }
    }

    if live.function != declared.function {
        problems.push(format!(
            "{table}: trigger `{}` function is `{}`, the model says `{}`",
            declared.name, live.function, declared.function
        ));
    }
    if live.language != declared.language {
        problems.push(format!(
            "{table}: trigger `{}` language is `{}`, the model says `{}`",
            declared.name, live.language, declared.language
        ));
    }
    if live.body.trim() != declared.body.trim() {
        problems.push(format!(
            "{table}: trigger `{}` body differs from the model's definition",
            declared.name
        ));
    }

    Ok(problems)
}

/// Creates a temporary trigger with the declared condition so PostgreSQL parses both into comparable trees.
async fn probe_trigger_condition(
    connection: &mut PgConnection,
    meta: &TableMeta,
    declared: &PostgresTrigger,
    condition: &str,
) -> Result<Option<String>, String> {
    let probe = format!("{}_trigger_probe", meta.table.replace('"', "\"\""));
    let function = format!("{probe}_fn");
    let probe_table = format!("pg_temp.\"{probe}\"");
    let drop_table = format!("DROP TABLE IF EXISTS {probe_table}");
    let drop_function = format!("DROP FUNCTION IF EXISTS pg_temp.\"{function}\"()");
    let _ = sqlx::raw_sql(AssertSqlSafe(drop_table.clone()))
        .execute(&mut *connection)
        .await;
    let _ = sqlx::raw_sql(AssertSqlSafe(drop_function.clone()))
        .execute(&mut *connection)
        .await;

    let columns: Vec<(String, String)> = sqlx::query_as(
        "SELECT att.attname, format_type(att.atttypid, att.atttypmod)
         FROM pg_attribute att
         WHERE att.attrelid = to_regclass($1)
           AND att.attnum > 0 AND NOT att.attisdropped
         ORDER BY att.attnum",
    )
    .bind(quoted_table(meta.table))
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| error.to_string())?;
    let definition: Vec<String> = columns
        .iter()
        .map(|(name, pg_type)| format!("\"{name}\" {pg_type}"))
        .collect();
    let create_table = format!(
        "CREATE TEMPORARY TABLE {probe_table} ({})",
        definition.join(", ")
    );
    sqlx::raw_sql(AssertSqlSafe(create_table))
        .execute(&mut *connection)
        .await
        .map_err(|error| error.to_string())?;

    let create_function = format!(
        "CREATE FUNCTION pg_temp.\"{function}\"() RETURNS trigger LANGUAGE plpgsql AS $$ begin \
         return null; end; $$"
    );
    sqlx::raw_sql(AssertSqlSafe(create_function))
        .execute(&mut *connection)
        .await
        .map_err(|error| error.to_string())?;

    let timing = declared.timing.as_str();
    let events: Vec<&str> = declared.events.iter().map(|event| event.as_str()).collect();
    let create_trigger = format!(
        "CREATE TRIGGER appframe_probe {timing} {} ON {probe_table} FOR EACH ROW WHEN \
         ({condition}) EXECUTE FUNCTION pg_temp.\"{function}\"()",
        events.join(" OR "),
    );
    let created = sqlx::raw_sql(AssertSqlSafe(create_trigger))
        .execute(&mut *connection)
        .await;

    let probed = match created {
        Ok(_) => {
            let probed: Option<String> = sqlx::query_scalar(
                "SELECT tgqual::text FROM pg_trigger
                 WHERE tgrelid = to_regclass($1) AND tgname = $2",
            )
            .bind(&probe_table)
            .bind("appframe_probe")
            .fetch_one(&mut *connection)
            .await
            .map_err(|error| error.to_string())?;

            Ok(probed)
        }
        Err(error) => Err(error.to_string()),
    };

    let _ = sqlx::raw_sql(AssertSqlSafe(drop_table))
        .execute(&mut *connection)
        .await;
    let _ = sqlx::raw_sql(AssertSqlSafe(drop_function))
        .execute(&mut *connection)
        .await;

    probed
}

/// The `WHEN` expression from `pg_get_triggerdef`, for a human-readable mismatch message.
fn trigger_condition(definition: &str) -> Option<&str> {
    let start = definition.find(" WHEN (")? + " WHEN (".len();
    let rest = &definition[start..];
    let end = rest.find(") EXECUTE ")?;

    Some(rest[..end].trim())
}

async fn live_triggers(
    connection: &mut PgConnection,
    table: &str,
) -> sqlx::Result<Vec<LiveTrigger>> {
    sqlx::query_as(
        "SELECT t.tgname AS name,
                t.tgtype::int AS kind,
                t.tgqual::text AS condition,
                pg_get_triggerdef(t.oid) AS definition,
                p.proname AS function,
                l.lanname AS language,
                p.prosrc AS body
         FROM pg_trigger t
         JOIN pg_proc p ON p.oid = t.tgfoid
         JOIN pg_language l ON l.oid = p.prolang
         WHERE t.tgrelid = to_regclass($1)
           AND NOT t.tgisinternal
         ORDER BY t.tgname",
    )
    .bind(quoted_table(table))
    .fetch_all(&mut *connection)
    .await
}

fn trigger_events(events: &[TriggerEvent]) -> String {
    format!(
        "({})",
        events
            .iter()
            .map(|event| event.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// Compares the model's unique keys with the table's unique, non-primary indexes.
async fn unique_key_mismatches(
    connection: &mut PgConnection,
    meta: &TableMeta,
) -> sqlx::Result<Vec<String>> {
    let live: Vec<LiveIndex> = sqlx::query_as(
        "SELECT index_class.relname AS name,
                ARRAY(
                    SELECT att.attname
                    FROM unnest(idx.indkey::int2[]) WITH ORDINALITY AS k(attnum, ord)
                    JOIN pg_attribute att
                      ON att.attrelid = idx.indrelid
                     AND att.attnum = k.attnum
                    WHERE k.ord <= idx.indnkeyatts
                    ORDER BY k.ord
                ) AS columns
         FROM pg_index idx
         JOIN pg_class index_class ON index_class.oid = idx.indexrelid
         WHERE idx.indrelid = to_regclass($1)
           AND idx.indisunique
           AND NOT idx.indisprimary
           AND idx.indpred IS NULL
           AND idx.indexprs IS NULL",
    )
    .bind(quoted_table(meta.table))
    .fetch_all(&mut *connection)
    .await?;

    let declared: BTreeSet<Vec<String>> = meta
        .unique_keys
        .iter()
        .map(|key| normalized_columns(key.columns))
        .collect();
    let live_columns: BTreeSet<Vec<String>> = live
        .iter()
        .map(|index| normalized_columns(&index.columns))
        .collect();
    let mut problems = Vec::new();

    for key in declared.difference(&live_columns) {
        problems.push(format!(
            "{}: unique key {} is declared but no index exists",
            meta.table,
            column_list(key),
        ));
    }
    for index in live
        .iter()
        .filter(|index| !declared.contains(&normalized_columns(&index.columns)))
    {
        problems.push(format!(
            "{}: unique index `{}` on {} has no model declaration",
            meta.table,
            index.name,
            column_list(&index.columns),
        ));
    }

    Ok(problems)
}

/// Compares the model's non-unique indexes with the table's non-primary, non-unique indexes.
async fn index_mismatches(
    connection: &mut PgConnection,
    meta: &TableMeta,
) -> sqlx::Result<Vec<String>> {
    let live: Vec<LiveIndex> = sqlx::query_as(
        "SELECT index_class.relname AS name,
                ARRAY(
                    SELECT att.attname
                    FROM unnest(idx.indkey::int2[]) WITH ORDINALITY AS k(attnum, ord)
                    JOIN pg_attribute att
                      ON att.attrelid = idx.indrelid
                     AND att.attnum = k.attnum
                    WHERE k.ord <= idx.indnkeyatts
                    ORDER BY k.ord
                ) AS columns
         FROM pg_index idx
         JOIN pg_class index_class ON index_class.oid = idx.indexrelid
         WHERE idx.indrelid = to_regclass($1)
           AND NOT idx.indisunique
           AND NOT idx.indisprimary
           AND idx.indpred IS NULL
           AND idx.indexprs IS NULL",
    )
    .bind(quoted_table(meta.table))
    .fetch_all(&mut *connection)
    .await?;

    let mut problems = Vec::new();
    for declared in meta.indexes {
        match live.iter().find(|index| index.name == declared.name) {
            None => problems.push(format!(
                "{}: index `{}` is declared but does not exist",
                meta.table, declared.name
            )),
            Some(index) if !same_columns(&index.columns, declared.columns) => {
                problems.push(format!(
                    "{}: index `{}` is on {}, the model says {}",
                    meta.table,
                    declared.name,
                    column_list(&index.columns),
                    column_list(declared.columns),
                ))
            }
            Some(_) => {}
        }
    }

    for index in &live {
        if !meta
            .indexes
            .iter()
            .any(|declared| declared.name == index.name)
        {
            problems.push(format!(
                "{}: index `{}` on {} has no model declaration",
                meta.table,
                index.name,
                column_list(&index.columns),
            ));
        }
    }

    Ok(problems)
}

fn same_columns(live: &[String], declared: &[&str]) -> bool {
    live.len() == declared.len()
        && live
            .iter()
            .zip(declared)
            .all(|(live, declared)| live == declared)
}

fn normalized_columns(columns: &[impl AsRef<str>]) -> Vec<String> {
    let mut columns: Vec<String> = columns
        .iter()
        .map(|column| column.as_ref().to_owned())
        .collect();
    columns.sort();
    columns
}

fn column_list(columns: &[impl AsRef<str>]) -> String {
    format!(
        "({})",
        columns
            .iter()
            .map(AsRef::as_ref)
            .collect::<Vec<_>>()
            .join(", ")
    )
}

#[derive(sqlx::FromRow)]
struct LiveTrigger {
    name: String,
    kind: i32,
    condition: Option<String>,
    definition: String,
    function: String,
    language: String,
    body: String,
}

impl LiveTrigger {
    fn timing(&self) -> TriggerTiming {
        if self.kind & 2 != 0 {
            TriggerTiming::Before
        } else {
            TriggerTiming::After
        }
    }

    fn level(&self) -> TriggerLevel {
        if self.kind & 1 != 0 {
            TriggerLevel::Row
        } else {
            TriggerLevel::Statement
        }
    }

    fn events(&self) -> Vec<TriggerEvent> {
        TriggerEvent::ALL
            .iter()
            .copied()
            .filter(|event| {
                let bit = match event {
                    TriggerEvent::Insert => 4,
                    TriggerEvent::Update => 16,
                    TriggerEvent::Delete => 8,
                    TriggerEvent::Truncate => 32,
                };
                self.kind & bit != 0
            })
            .collect()
    }
}

#[derive(sqlx::FromRow)]
struct LiveForeignKey {
    name: String,
    target: String,
    columns: Vec<String>,
    referenced_columns: Vec<String>,
    on_delete: String,
    on_update: String,
}

fn foreign_key_action(kind: &str) -> ForeignKeyAction {
    match kind {
        "r" => ForeignKeyAction::Restrict,
        "c" => ForeignKeyAction::Cascade,
        "n" => ForeignKeyAction::SetNull,
        "d" => ForeignKeyAction::SetDefault,
        _ => ForeignKeyAction::NoAction,
    }
}

#[derive(sqlx::FromRow)]
struct LiveIndex {
    name: String,
    columns: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct ProbeColumn {
    name: String,
    probe_type: String,
    real_type: Option<String>,
    probe_generated: String,
    real_generated: String,
    probe_identity: String,
    real_identity: String,
    probe_default: Option<String>,
    real_default: Option<String>,
}

fn generated_kind(kind: &str) -> &'static str {
    match kind {
        "s" => "stored",
        "v" => "virtual",
        _ => "none",
    }
}

fn identity_kind(kind: &str) -> &'static str {
    match kind {
        "a" => "always",
        "d" => "by default",
        _ => "none",
    }
}
