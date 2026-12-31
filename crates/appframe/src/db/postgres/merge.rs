use super::render::push_identifier;
use super::render::quoted;
use super::render::quoted_table;
use crate::db::Db;
use crate::db::DbArguments;
use crate::db::DbCodec;
use crate::db::FromDbRow;
use crate::db::MergeExecutor;
use crate::db::PgDb;
use crate::db::Postgres;
use crate::db::SqlDialect;
use crate::db::TableMeta;
use crate::db::batch::ColPresence;
use crate::db::batch::key_string;
use crate::db::merge::MergeAction;
use crate::db::merge::query::MergeError;
use crate::db::merge::query::MergeLimits;
use crate::db::merge::query::MergeOutcome;
use crate::db::merge::query::MergeRow;
use crate::db::merge::query::RenderedMerge;
use crate::db::merge::query::check_batch_preconditions;
use crate::db::merge::query::table_meta;
use std::collections::HashMap;
use std::collections::HashSet;

const MERGE_ACTION_COL: &str = "_merge_action";

fn parse_merge_action(raw: &str) -> Result<MergeAction, MergeError> {
    match raw {
        "INSERT" => Ok(MergeAction::Inserted),
        "UPDATE" => Ok(MergeAction::Updated),
        other => Err(MergeError::SqlError(format!(
            "unexpected merge action value `{other}`"
        ))),
    }
}

/// Macro-generated columnar batch-binding hooks for PostgreSQL `MERGE ... USING unnest(...)`.
pub trait PgMergeRow: MergeRow {
    fn bind_identity_column(
        entries: &[Self],
        col_idx: usize,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;

    fn bind_pk_column(
        entries: &[Self],
        col_idx: usize,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;

    fn bind_write_guard_column(
        entries: &[Self],
        col_idx: usize,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;

    fn bind_version_column(
        entries: &[Self],
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;

    fn bind_merge_column(
        entries: &[Self],
        col_idx: usize,
        args: &mut DbArguments,
        values: &mut Vec<serde_json::Value>,
    ) -> Result<(), sqlx::Error>;
}

impl<P: PgMergeRow> MergeExecutor<P> for PgDb
where
    P::Model: crate::db::Table<crate::db::Postgres>,
{
    async fn execute_merge<R>(
        &self,
        meta: &'static TableMeta,
        entries: &[P],
        returning_cols: &[&str],
        limits: MergeLimits,
        result_key: fn(&R) -> String,
    ) -> Result<Vec<MergeOutcome<R>>, MergeError>
    where
        R: FromDbRow + Send,
    {
        let rendered = render(entries, returning_cols, limits)?;
        let expected_keys: Vec<_> = entries
            .iter()
            .map(|entry| key_string(&entry.extract_key()))
            .collect();
        self.transaction(|tx| async move {
            let rows = tx.fetch_all_raw(rendered.sql, rendered.arguments).await?;

            let mut returned: HashMap<String, MergeOutcome<R>> = HashMap::with_capacity(rows.len());
            for row in &rows {
                let raw_action = String::decode_db(row, MERGE_ACTION_COL)?;
                let action = parse_merge_action(&raw_action)
                    .map_err(|err| sqlx::Error::Decode(Box::new(err)))?;
                let value = R::from_db_row(row)?;
                returned.insert(result_key(&value), MergeOutcome { action, value });
            }

            if returned.len() == expected_keys.len() {
                let mut ordered = Vec::with_capacity(expected_keys.len());
                for key in &expected_keys {
                    let outcome = returned.remove(key).ok_or_else(|| {
                        MergeError::SqlError(format!("merge RETURNING missing expected key {key}"))
                    })?;
                    ordered.push(outcome);
                }
                return Ok(ordered);
            }

            let missing_indices: Vec<usize> = expected_keys
                .iter()
                .enumerate()
                .filter(|(_, key)| !returned.contains_key(key.as_str()))
                .map(|(idx, _)| idx)
                .collect();
            let missing_detail = missing_indices
                .iter()
                .map(|&idx| expected_keys[idx].as_str())
                .collect::<Vec<_>>()
                .join(", ");

            if meta.version.is_some() {
                let id_cols = P::identity_columns();
                if !missing_indices.is_empty()
                    && !meta.primary_key.is_empty()
                    && !id_cols.is_empty()
                {
                    let mut select_sql = String::new();
                    for (idx, col) in meta.primary_key.iter().enumerate() {
                        if idx > 0 {
                            select_sql.push_str(", ");
                        }
                        select_sql.push_str("_t.");
                        push_identifier(&mut select_sql, col);
                    }
                    let table_sql = quoted_table(meta.table);

                    let mut args = Postgres.arguments();
                    let mut dummy = Vec::new();
                    let diag_sql = if missing_indices.len() == 1 {
                        entries[missing_indices[0]].bind_single_identity(&mut args, &mut dummy)?;
                        let mut where_sql = String::new();
                        for (idx, col) in id_cols.iter().enumerate() {
                            if idx > 0 {
                                where_sql.push_str(" AND ");
                            }
                            where_sql.push_str("_t.");
                            push_identifier(&mut where_sql, col);
                            let op = if meta.column(col).expect("column in table metadata").nullable
                            {
                                " IS NOT DISTINCT FROM $"
                            } else {
                                " = $"
                            };
                            where_sql.push_str(&format!("{op}{}", idx + 1));
                        }
                        format!("SELECT {select_sql} FROM {table_sql} AS _t WHERE {where_sql}")
                    } else if id_cols.len() == 1 {
                        let pg_ty = meta
                            .column(id_cols[0])
                            .expect("column in table metadata")
                            .sql_type
                            .postgres;
                        P::bind_identity_column(entries, 0, &mut args, &mut dummy)?;
                        let mut col_sql = String::from("_t.");
                        push_identifier(&mut col_sql, id_cols[0]);
                        format!(
                            "SELECT {select_sql} FROM {table_sql} AS _t WHERE {col_sql} = \
                             ANY($1::{pg_ty}[])"
                        )
                    } else {
                        let mut unnest_args = Vec::new();
                        let mut values_cols = Vec::new();
                        let mut join_clauses = Vec::new();
                        for (idx, col) in id_cols.iter().enumerate() {
                            let col_meta = meta.column(col).expect("column in table metadata");
                            let pg_ty = col_meta.sql_type.postgres;
                            let alias = format!("id_{idx}");
                            P::bind_identity_column(entries, idx, &mut args, &mut dummy)?;
                            unnest_args.push(format!("${}::{pg_ty}[]", idx + 1));
                            values_cols.push(quoted(&alias));
                            if col_meta.nullable {
                                join_clauses.push(format!(
                                    "_t.{} IS NOT DISTINCT FROM _v.{}",
                                    quoted(col),
                                    quoted(&alias)
                                ));
                            } else {
                                join_clauses.push(format!(
                                    "_t.{} = _v.{}",
                                    quoted(col),
                                    quoted(&alias)
                                ));
                            }
                        }
                        format!(
                            "SELECT {select_sql} FROM {table_sql} AS _t JOIN unnest({}) AS _v({}) \
                             ON {}",
                            unnest_args.join(", "),
                            values_cols.join(", "),
                            join_clauses.join(" AND ")
                        )
                    };

                    let existing = tx.fetch_all_raw(diag_sql, args).await?;
                    let existing_keys: HashSet<String> = existing
                        .iter()
                        .map(|row| {
                            let pk = P::Key::from_db_row(row)?;
                            Ok(key_string(&pk))
                        })
                        .collect::<Result<_, sqlx::Error>>()?;
                    if missing_indices
                        .iter()
                        .any(|&idx| existing_keys.contains(&expected_keys[idx]))
                    {
                        return Err(MergeError::VersionConflict {
                            detail: missing_detail,
                        });
                    }
                }
            }

            Err(MergeError::NotFound {
                detail: missing_detail,
            })
        })
        .await
    }
}

/// Renders a PostgreSQL 17+ `MERGE INTO ... USING unnest(...) ... RETURNING merge_action(), ...` statement.
pub(crate) fn render<P: PgMergeRow>(
    entries: &[P],
    returning_cols: &[&str],
    limits: MergeLimits,
) -> Result<RenderedMerge, MergeError> {
    let meta = table_meta::<P>()?;
    check_batch_preconditions(entries, limits)?;

    let pk_cols = P::pk_columns();
    let separate_write_guards = P::separate_write_guard_columns();
    let merge_cols = P::merge_columns();
    if pk_cols.is_empty() {
        return Err(MergeError::SqlError(format!(
            "model '{}' has no primary key columns",
            meta.table
        )));
    }
    if returning_cols.is_empty() {
        return Err(MergeError::SqlError(format!(
            "model '{}' has no RETURNING columns",
            meta.table
        )));
    }

    let row_presences: Vec<Vec<bool>> = entries.iter().map(MergeRow::cell_presences).collect();
    let col_presences: Vec<ColPresence> = (0..merge_cols.len())
        .map(|col_idx| {
            let has_present = row_presences.iter().any(|r| r[col_idx]);
            let has_absent = row_presences.iter().any(|r| !r[col_idx]);
            match (has_present, has_absent) {
                (false, _) => ColPresence::AllAbsent,
                (true, false) => ColPresence::AllPresent,
                (true, true) => ColPresence::Mixed,
            }
        })
        .collect();

    let mut arguments = Postgres.arguments();
    let mut values = Vec::new();
    let mut placeholders = 0usize;

    let mut unnest_args = Vec::new();
    let mut values_cols = Vec::new();
    let mut on_clauses = Vec::new();
    let mut matched_guards = Vec::new();
    let mut not_matched_guards = Vec::new();
    let mut set_clauses = Vec::new();
    let mut insert_col_names = Vec::new();
    let mut insert_val_exprs = Vec::new();

    for (idx, col) in pk_cols.iter().enumerate() {
        let pg_ty = meta
            .column(col)
            .expect("column in table metadata")
            .sql_type
            .postgres;
        let alias = format!("k_{idx}");
        P::bind_pk_column(entries, idx, &mut arguments, &mut values)?;
        placeholders += 1;
        unnest_args.push(format!("${placeholders}::{pg_ty}[]"));
        values_cols.push(quoted(&alias));
        on_clauses.push(format!("_t.{} = _v.{}", quoted(col), quoted(&alias)));
        insert_col_names.push(quoted(col));
        insert_val_exprs.push(format!("_v.{}", quoted(&alias)));
    }

    for (idx, wg_col) in separate_write_guards.iter().enumerate() {
        let wg_col_meta = meta.column(wg_col).expect("column in table metadata");
        let wg_pg_ty = wg_col_meta.sql_type.postgres;
        let alias = format!("wg_{idx}");
        P::bind_write_guard_column(entries, idx, &mut arguments, &mut values)?;
        placeholders += 1;
        unnest_args.push(format!("${placeholders}::{wg_pg_ty}[]"));
        values_cols.push(quoted(&alias));
        if wg_col_meta.nullable {
            matched_guards.push(format!(
                "_t.{} IS NOT DISTINCT FROM _v.{}",
                quoted(wg_col),
                quoted(&alias)
            ));
        } else {
            matched_guards.push(format!("_t.{} = _v.{}", quoted(wg_col), quoted(&alias)));
        }
        insert_col_names.push(quoted(wg_col));
        insert_val_exprs.push(format!("_v.{}", quoted(&alias)));
    }

    if let Some(version_col) = meta.version {
        P::bind_version_column(entries, &mut arguments, &mut values)?;
        placeholders += 1;
        unnest_args.push(format!("${placeholders}::int8[]"));
        values_cols.push(quoted("ver"));
        matched_guards.push(format!("_v.{} IS NOT NULL", quoted("ver")));
        matched_guards.push(format!("_t.{} = _v.{}", quoted(version_col), quoted("ver")));
        not_matched_guards.push(format!("_v.{} IS NULL", quoted("ver")));
        set_clauses.push(format!(
            "{} = _t.{} + 1",
            quoted(version_col),
            quoted(version_col)
        ));
    }

    for (col_idx, (spec, presence)) in merge_cols.iter().zip(col_presences).enumerate() {
        let pg_ty = spec.sql_type.postgres;
        let is_array = spec.value_kind.is_array();
        match presence {
            ColPresence::AllAbsent => {
                if spec.is_updated_at {
                    let def_sql = spec.default_sql.map(|d| d.postgres).unwrap_or("now()");
                    set_clauses.push(format!("{} = {def_sql}", quoted(spec.name)));
                }
            }
            ColPresence::AllPresent => {
                let v_alias = format!("v_{col_idx}");
                P::bind_merge_column(entries, col_idx, &mut arguments, &mut values)?;
                placeholders += 1;
                let bind_ty = if is_array { "text" } else { pg_ty };
                unnest_args.push(format!("${placeholders}::{bind_ty}[]"));
                values_cols.push(quoted(&v_alias));
                let val_expr = if is_array {
                    format!("_v.{}::{pg_ty}", quoted(&v_alias))
                } else {
                    format!("_v.{}", quoted(&v_alias))
                };
                insert_col_names.push(quoted(spec.name));
                insert_val_exprs.push(val_expr.clone());
                if !spec.is_created_at {
                    set_clauses.push(format!("{} = {val_expr}", quoted(spec.name)));
                }
            }
            ColPresence::Mixed => {
                let m_alias = format!("m_{col_idx}");
                let v_alias = format!("v_{col_idx}");
                let mask: Vec<bool> = row_presences.iter().map(|r| r[col_idx]).collect();
                values.push(serde_json::to_value(&mask).expect("bool slice serializes"));
                bool::bind_list_refs(mask.iter(), &mut arguments)?;
                placeholders += 1;
                unnest_args.push(format!("${placeholders}::boolean[]"));
                values_cols.push(quoted(&m_alias));

                P::bind_merge_column(entries, col_idx, &mut arguments, &mut values)?;
                placeholders += 1;
                let bind_ty = if is_array { "text" } else { pg_ty };
                unnest_args.push(format!("${placeholders}::{bind_ty}[]"));
                values_cols.push(quoted(&v_alias));

                let val_expr = if is_array {
                    format!("_v.{}::{pg_ty}", quoted(&v_alias))
                } else {
                    format!("_v.{}", quoted(&v_alias))
                };
                let insert_else = spec
                    .default_sql
                    .map(|d| d.postgres.to_owned())
                    .unwrap_or_else(|| format!("NULL::{pg_ty}"));
                insert_col_names.push(quoted(spec.name));
                insert_val_exprs.push(format!(
                    "CASE WHEN _v.{} THEN {val_expr} ELSE {insert_else} END",
                    quoted(&m_alias)
                ));
                if !spec.is_created_at {
                    let update_else = if spec.is_updated_at {
                        spec.default_sql
                            .map(|d| d.postgres)
                            .unwrap_or("now()")
                            .to_owned()
                    } else {
                        format!("_t.{}", quoted(spec.name))
                    };
                    set_clauses.push(format!(
                        "{} = CASE WHEN _v.{} THEN {val_expr} ELSE {update_else} END",
                        quoted(spec.name),
                        quoted(&m_alias)
                    ));
                }
            }
        }
    }

    if placeholders > 65535 {
        return Err(MergeError::SqlError(
            "merge exceeds PostgreSQL 65535 bind-parameter limit".to_owned(),
        ));
    }

    if set_clauses.is_empty() {
        let pk_col = pk_cols[0];
        set_clauses.push(format!("{} = _t.{}", quoted(pk_col), quoted(pk_col)));
    }

    let matched_cond = if matched_guards.is_empty() {
        String::new()
    } else {
        format!(" AND {}", matched_guards.join(" AND "))
    };
    let not_matched_cond = if not_matched_guards.is_empty() {
        String::new()
    } else {
        format!(" AND {}", not_matched_guards.join(" AND "))
    };
    let ret_cols: String = returning_cols
        .iter()
        .map(|c| format!("_t.{}", quoted(c)))
        .collect::<Vec<_>>()
        .join(", ");

    let sql = format!(
        "MERGE INTO {} AS _t USING unnest({}) AS _v({}) ON {} WHEN MATCHED{} THEN UPDATE SET {} \
         WHEN NOT MATCHED{} THEN INSERT ({}) VALUES ({}) RETURNING merge_action() AS {}, {}",
        quoted_table(meta.table),
        unnest_args.join(", "),
        values_cols.join(", "),
        on_clauses.join(" AND "),
        matched_cond,
        set_clauses.join(", "),
        not_matched_cond,
        insert_col_names.join(", "),
        insert_val_exprs.join(", "),
        quoted(MERGE_ACTION_COL),
        ret_cols
    );

    Ok(RenderedMerge {
        sql,
        arguments,
        values,
    })
}
