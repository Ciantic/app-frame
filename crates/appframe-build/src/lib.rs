//! Generate app-frame models from annotated PostgreSQL and SQLite schema files.

#[cfg(not(any(feature = "postgres", feature = "sqlite")))]
compile_error!("enable at least one appframe-build feature: postgres or sqlite");

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use anyhow::ensure;
use heck::ToUpperCamelCase;
use indexmap::IndexMap;
use parse::Tags;

mod generate;
mod parse;
type Objects = IndexMap<String, Object>;

#[derive(Default)]
struct Object {
    backend: Option<&'static str>,
    tags: Tags,
    view: bool,
    star: Option<String>,
    columns: IndexMap<String, Column>,
    pk: Vec<String>,
    unique: Vec<Vec<String>>,
    checks: Vec<(Option<String>, String)>,
    fks: Vec<Foreign>,
}

#[derive(Default)]
struct Column {
    tags: Tags,
    storage: String,
    nullable: bool,
    default: Option<String>,
    generated: Option<String>,
    identity: Option<&'static str>,
    origin: Option<(String, String)>,
}

struct Foreign {
    local: Vec<String>,
    target: String,
    remote: Vec<String>,
    actions: [&'static str; 2],
    tags: Tags,
}

#[derive(Default)]
pub struct Schema {
    files: [Option<String>; 2],
    primary: usize,
    types: IndexMap<String, String>,
    external: IndexMap<String, String>,
}

impl Schema {
    #[cfg(feature = "postgres")]
    pub fn postgres(file: &str) -> Self {
        Self {
            files: [Some(file.into()), None],
            ..Self::default()
        }
    }

    #[cfg(feature = "sqlite")]
    pub fn sqlite(file: &str) -> Self {
        Self {
            files: [None, Some(file.into())],
            primary: 1,
            ..Self::default()
        }
    }

    #[cfg(all(feature = "postgres", feature = "sqlite"))]
    pub fn portable(postgres: &str, sqlite: &str) -> Self {
        Self {
            files: [Some(postgres.into()), Some(sqlite.into())],
            ..Self::default()
        }
    }

    #[cfg(all(feature = "postgres", feature = "sqlite"))]
    pub fn annotations_in_sqlite(mut self) -> Self {
        self.primary = 1;
        self
    }

    pub fn rust_type(mut self, name: &str, path: &str) -> Self {
        self.types.insert(name.into(), path.into());
        self
    }

    pub fn external_key(mut self, key: &str, path: &str) -> Self {
        self.external.insert(key.into(), path.into());
        self
    }

    pub fn generate(&self) -> Result<()> {
        self.generate_to("models.rs")
    }

    /// Write one independent model set to a file in Cargo's OUT_DIR.
    pub fn generate_to(&self, filename: &str) -> Result<()> {
        ensure!(
            std::path::Path::new(filename)
                .file_name()
                .is_some_and(|n| n == filename),
            "expected an output filename within OUT_DIR"
        );
        let mut schemas = [None, None];
        for i in [self.primary, 1 - self.primary] {
            if let Some(path) = &self.files[i] {
                println!("cargo:rerun-if-changed={path}");
                let sql = std::fs::read_to_string(path).with_context(|| path.clone())?;
                schemas[i] = Some(
                    parse::parse(path, &sql, i == 0, schemas[self.primary].as_ref())
                        .with_context(|| path.clone())?,
                );
            }
        }
        let code = self.render(schemas)?;
        std::fs::write(
            std::path::PathBuf::from(std::env::var_os("OUT_DIR").context("missing OUT_DIR")?)
                .join(filename),
            code,
        )?;
        Ok(())
    }
}

impl Object {
    fn model(&self, name: &str) -> String {
        self.tags
            .get("rust_name")
            .map(str::to_owned)
            .unwrap_or_else(|| name.to_upper_camel_case())
    }

    fn query(&self) -> bool {
        self.tags.args("model").iter().any(|op| op == "query")
    }
}

fn scalar(storage: &str, pg: bool) -> Option<&'static str> {
    Some(match storage.split('(').next()?.trim() {
        "uuid" => "uuid::Uuid",
        "text" | "character varying" | "varchar" | "char" | "character" => "String",
        "bool" | "boolean" => "bool",
        "integer" | "int" if !pg => "i64",
        "bigint" | "int8" => "i64",
        "integer" | "int" | "int4" => "i32",
        "smallint" | "int2" => "i16",
        "numeric" | "decimal" | "decimal_text" => "rust_decimal::Decimal",
        "timestamptz" | "timestamp with time zone" => "chrono::DateTime<chrono::Utc>",
        "timestamp" | "timestamp without time zone" => "chrono::NaiveDateTime",
        "date" => "chrono::NaiveDate",
        "bytea" | "blob" => "Vec<u8>",
        "json" | "jsonb" => "serde_json::Value",
        _ => return None,
    })
}

fn compatible(pg: &str, sq: &str) -> bool {
    let sqlite = sq.split('(').next().unwrap().trim();
    match scalar(pg, true) {
        Some(
            "uuid::Uuid"
            | "chrono::DateTime<chrono::Utc>"
            | "chrono::NaiveDateTime"
            | "chrono::NaiveDate"
            | "serde_json::Value",
        ) => sqlite == "text",
        Some("i16" | "i32" | "i64" | "bool") => {
            matches!(sqlite, "integer" | "int") || scalar(pg, true) == scalar(sq, false)
        }
        Some(t) => Some(t) == scalar(sq, false),
        None => true,
    }
}

impl Tags {
    fn validate(&self, allowed: &[&str], query: bool) -> Result<()> {
        for key in self.items.keys() {
            let k = key.split(':').next().unwrap();
            ensure!(allowed.contains(&k), "{}: misplaced @{k}", self.at);
            if matches!(
                k,
                "query_ops" | "orderable" | "tiebreaker" | "query_permission" | "relation"
            ) {
                ensure!(query, "{}: @{k} requires @model(query)", self.at);
            }
        }
        ensure!(
            !(self.has("type") && self.has("newtype")),
            "{}: conflicting Rust types",
            self.at
        );
        ensure!(
            !(self.has("nullable") && self.has("not_null")),
            "{}: conflicting nullability",
            self.at
        );
        Ok(())
    }

    fn compare(&self, other: &Self) -> Result<()> {
        for (k, v) in &other.items {
            ensure!(
                k == "storage" || self.items.get(k) == Some(v),
                "{}: @{k} differs from {}",
                other.at,
                self.at
            );
        }
        Ok(())
    }
}

fn prepare(objects: &mut Objects) -> Result<()> {
    let primary: IndexMap<_, _> = objects
        .iter()
        .map(|(n, o)| (n.clone(), o.pk.clone()))
        .collect();
    for (name, o) in objects.iter_mut() {
        for key in &o.pk {
            o.columns
                .get_mut(key)
                .with_context(|| format!("unknown key {name}.{key}"))?
                .nullable = false;
        }
        for fk in &mut o.fks {
            if fk.remote.is_empty() {
                fk.remote = primary.get(&fk.target).cloned().unwrap_or_default();
            }
            ensure!(
                fk.local.len() == fk.remote.len(),
                "invalid foreign key on {name} to {}",
                fk.target
            );
            for (local, remote) in fk.local.iter().zip(&fk.remote) {
                let c = o
                    .columns
                    .get_mut(local)
                    .context("unknown foreign key column")?;
                let origin = (fk.target.clone(), remote.clone());
                if let Some(prev) = &c.origin {
                    ensure!(
                        prev == &origin || local == remote,
                        "ambiguous key {name}.{local}"
                    );
                } else {
                    c.origin = Some(origin);
                }
            }
        }
    }
    for _ in 0..objects.len() {
        let mut expanded = vec![];
        for (name, o) in objects.iter() {
            if let Some(t) = &o.star
                && let Some(src) = objects.get(t)
                && src.star.is_none()
            {
                let columns = src
                    .columns
                    .keys()
                    .map(|k| {
                        (
                            k.clone(),
                            Column {
                                tags: Tags {
                                    at: o.tags.at.clone(),
                                    ..Default::default()
                                },
                                origin: Some((t.clone(), k.clone())),
                                nullable: true,
                                ..Default::default()
                            },
                        )
                    })
                    .collect();
                expanded.push((name.clone(), columns));
            }
        }
        if expanded.is_empty() {
            break;
        }
        for (name, columns) in expanded {
            objects[&name].columns = columns;
            objects[&name].star = None;
        }
    }
    for _ in 0..objects.len() {
        let mut updates = vec![];
        for (name, o) in objects.iter().filter(|(_, o)| o.view) {
            for (key, c) in &o.columns {
                if let Some((t, k)) = &c.origin
                    && let Some(src) = objects.get(t).and_then(|o| o.columns.get(k))
                    && !src.storage.is_empty()
                    && c.storage.is_empty()
                {
                    updates.push((name.clone(), key.clone(), src.storage.clone(), src.nullable));
                }
            }
        }
        if updates.is_empty() {
            break;
        }
        for (name, key, storage, nullable) in updates {
            let c = &mut objects[&name].columns[&key];
            c.storage = storage;
            c.nullable = nullable;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
