use super::*;
use std::fmt::Write;

fn ident(s: &str) -> Result<String> {
    if syn::parse_str::<syn::Ident>(s).is_ok() {
        return Ok(s.to_owned());
    }
    let raw = format!("r#{s}");
    syn::parse_str::<syn::Ident>(&raw).with_context(|| format!("invalid Rust identifier {s}"))?;
    Ok(raw)
}

fn keys(names: &[String]) -> Result<String> {
    Ok(names
        .iter()
        .map(|n| ident(n.trim_matches('"')))
        .collect::<Result<Vec<_>>>()?
        .join(","))
}

type Models<'a> = IndexMap<&'a str, &'a Object>;

fn relation(
    objects: &Models,
    source: &Object,
    name: &str,
    card: &str,
    target: &str,
    local: &[String],
    remote: &[String],
) -> Result<String> {
    let dest = objects
        .get(target)
        .with_context(|| format!("unknown relation target {target}"))?;
    ensure!(
        dest.backend.is_none() || dest.backend == source.backend,
        "{}: relation {name} targets {target} on an unavailable backend",
        source.tags.at
    );
    ensure!(
        source.query() && dest.tags.has("model"),
        "relation {name} requires generated models and a queryable source"
    );
    ensure!(
        matches!(card, "one" | "many" | "optional_one"),
        "invalid cardinality {card}"
    );
    ensure!(
        !local.is_empty() && local.len() == remote.len(),
        "invalid key lengths for {name}"
    );
    for (a, b) in local.iter().zip(remote) {
        ensure!(
            source.columns.contains_key(a) && dest.columns.contains_key(b),
            "unknown column in relation {name}"
        );
    }
    Ok(format!(
        "#[db(relation(name={name:?},target={},cardinality={card},local_key=[{}],\
         target_key=[{}]))]",
        dest.model(target),
        keys(local)?,
        keys(remote)?
    ))
}

fn view_storage(ty: &str, pg: bool) -> Option<&'static str> {
    Some(match (ty, pg) {
        ("i64", true) => "bigint",
        ("i32", true) => "integer",
        ("i16", true) => "smallint",
        ("i16" | "i32" | "i64" | "bool", false) => "integer",
        ("bool", true) => "boolean",
        ("String", _) => "text",
        ("uuid::Uuid", true) => "uuid",
        ("uuid::Uuid", false) => "text",
        _ => return None,
    })
}

impl Schema {
    fn rust_type_for(&self, objects: &Models, table: &str, key: &str) -> Result<Option<String>> {
        let mut current = (table, key);
        let mut seen = vec![];
        let mut rust = None;
        loop {
            let (t, k) = current;
            if seen.contains(&current) {
                break;
            }
            seen.push(current);
            let object = objects.get(t);
            if let Some(backend) = object.and_then(|o| o.backend) {
                ensure!(
                    objects[table].backend == Some(backend),
                    "{table}.{key} references {t}.{k} on an unavailable backend"
                );
            }
            let col = object.and_then(|o| o.columns.get(k));
            let ty = col
                .and_then(|c| c.tags.get("newtype").or_else(|| c.tags.get("type")))
                .map(|s| self.types.get(s).cloned().unwrap_or_else(|| s.to_owned()))
                .or_else(|| self.external.get(&format!("{t}.{k}")).cloned());
            if let Some(ty) = ty {
                ensure!(
                    rust.as_ref().is_none_or(|s| s == &ty),
                    "conflicting types for {table}.{key} and {t}.{k}"
                );
                rust = Some(ty);
            }
            let Some((a, b)) = col.and_then(|c| c.origin.as_ref()) else {
                break;
            };
            current = (a, b);
        }
        Ok(rust)
    }

    fn select_models<'a>(&self, schemas: &'a [Option<Objects>; 2]) -> Result<Models<'a>> {
        let mut models = Models::new();
        for i in [self.primary, 1 - self.primary] {
            let Some(db) = &schemas[i] else { continue };
            for (name, o) in db {
                if o.backend.is_some() {
                    ensure!(
                        !schemas[1 - i]
                            .as_ref()
                            .is_some_and(|other| other.contains_key(name)),
                        "{}: backend-specific object {name} also exists in the other schema",
                        o.tags.at
                    );
                } else if i != self.primary && models.contains_key(name.as_str()) {
                    continue;
                }
                if !o.tags.has("model") {
                    for tags in std::iter::once(&o.tags)
                        .chain(o.columns.values().map(|c| &c.tags))
                        .chain(o.fks.iter().map(|f| &f.tags))
                    {
                        ensure!(tags.items.is_empty(), "{}: {name} requires @model", tags.at);
                    }
                    continue;
                }
                if let Some(other) = &schemas[1 - i]
                    && o.backend.is_none()
                {
                    ensure!(
                        i == self.primary,
                        "{}: {name} requires @backend({}) or @model in the shared annotation \
                         source",
                        o.tags.at,
                        ["postgres", "sqlite"][i]
                    );
                    ensure!(
                        other.contains_key(name),
                        "{}: missing companion {name}",
                        o.tags.at
                    );
                }
                models.insert(name, o);
            }
        }
        Ok(models)
    }

    pub(super) fn render(&self, mut schemas: [Option<Objects>; 2]) -> Result<String> {
        ensure!(schemas[self.primary].is_some(), "missing annotation source");
        let single = schemas.iter().any(Option::is_none);
        for (i, schema) in schemas.iter_mut().enumerate() {
            let Some(db) = schema else { continue };
            prepare(db)?;
            let dialect = ["postgres", "sqlite"][i];
            for (name, o) in db {
                if let Some(backend) = o.tags.get("backend") {
                    ensure!(
                        backend == dialect,
                        "{}: @backend({backend}) in the wrong SQL file for {name}",
                        o.tags.at
                    );
                }
                if single || o.tags.has("backend") {
                    o.backend = Some(dialect);
                }
            }
        }
        let models = self.select_models(&schemas)?;
        let objects = &models;
        let mut code = String::new();
        let mut types = std::collections::HashSet::new();
        for (&name, &o) in objects {
            let [pg_model, sq_model] = schemas
                .each_ref()
                .map(|s| s.as_ref().and_then(|db| db.get(name)));
            let companion = if o.backend.is_none() {
                [pg_model, sq_model][1 - self.primary]
            } else {
                None
            };
            let at = &o.tags.at;
            ensure!(
                o.star.is_none() && !o.columns.is_empty(),
                "{at}: unresolved columns for {name}"
            );
            ensure!(
                !o.tags.has("relation"),
                "{at}: expected explicit relation keys"
            );
            o.tags.validate(
                &[
                    "model",
                    "backend",
                    "rust_name",
                    "tiebreaker",
                    "query_permission",
                    "relation",
                ],
                o.query(),
            )?;
            let model = ident(&o.model(name))?;
            ensure!(types.insert(model.clone()), "{at}: duplicate model {model}");
            let mut derives = String::from(
                "Debug,Clone,PartialEq,serde::Serialize,serde::Deserialize,sqlx::FromRow,\
                 appframe::schema::Schema,appframe::db::DbModel",
            );
            for op in o.tags.args("model") {
                ensure!(!o.view || op == "query", "{at}: view {name} is read-only");
                write!(derives, ",appframe::db::Db{}", op.to_upper_camel_case())?;
            }
            let mut attrs = String::new();
            if pg_model.is_none() {
                attrs.push_str("#[db_backend(Sqlite)]");
            }
            if sq_model.is_none() {
                attrs.push_str("#[db_backend(Postgres)]");
            }
            if o.view {
                ensure!(
                    !o.query() || o.tags.has("tiebreaker"),
                    "{at}: queryable view {name} requires @tiebreaker"
                );
                let cols = o
                    .columns
                    .keys()
                    .map(|k| format!("\"{}\"", k.replace('"', "\"\"")))
                    .collect::<Vec<_>>()
                    .join(", ");
                let sql = format!("SELECT {cols} FROM \"{}\"", name.replace('"', "\"\""));
                let mut args = vec![];
                if pg_model.is_some() {
                    args.push(format!("postgres={sql:?}"))
                }
                if sq_model.is_some() {
                    args.push(format!("sqlite={sql:?}"))
                }
                write!(attrs, "#[db(subquery({}))]", args.join(","))?;
            } else {
                ensure!(!o.pk.is_empty(), "{at}: {name} requires a primary key");
                write!(attrs, "#[db(table={name:?})]")?;
                for unique in &o.unique {
                    write!(attrs, "#[db(unique(columns=[{}]))]", keys(unique)?)?;
                }
            }
            if o.tags.has("tiebreaker") {
                write!(
                    attrs,
                    "#[db(tiebreaker=[{}])]",
                    keys(o.tags.args("tiebreaker"))?
                )?;
            }
            if o.tags.has("query_permission") {
                for p in o.tags.args("query_permission") {
                    syn::parse_str::<syn::LitStr>(p)?;
                }
                write!(
                    attrs,
                    "#[db(query_permission({}))]",
                    o.tags.args("query_permission").join(",")
                )?;
            }
            for (tag, args) in &o.tags.items {
                if let Some(edge) = tag.strip_prefix("relation:") {
                    let list = |s: &str, prefix: &str| -> Result<Vec<String>> {
                        Ok(s.strip_prefix(prefix)
                            .and_then(|s| s.strip_suffix(')'))
                            .context("expected local(...) and remote(...)")?
                            .split(',')
                            .map(|s| s.trim().trim_matches('"').to_owned())
                            .collect())
                    };
                    attrs.push_str(&relation(
                        objects,
                        o,
                        edge,
                        &args[1],
                        &args[2],
                        &list(&args[3], "local(")?,
                        &list(&args[4], "remote(")?,
                    )?);
                }
            }
            for f in &o.fks {
                if let Some(other) = objects.get(f.target.as_str())
                    && let Some(backend) = other.backend
                {
                    ensure!(
                        o.backend == Some(backend),
                        "{at}: foreign key from {name} targets unavailable {backend} table {}",
                        f.target
                    );
                }
                f.tags.validate(&["relation", "inverse"], o.query())?;
                ensure!(
                    !f.tags.items.keys().any(|tag| tag.starts_with("relation:")),
                    "{}: use @relation(name) on a foreign key",
                    f.tags.at
                );
                if let Some(edge) = f.tags.get("relation") {
                    let optional = f.local.iter().any(|k| o.columns[k].nullable);
                    attrs.push_str(&relation(
                        objects,
                        o,
                        edge,
                        if optional { "optional_one" } else { "one" },
                        &f.target,
                        &f.local,
                        &f.remote,
                    )?);
                }
                if f.tags.has("inverse") {
                    ensure!(
                        objects.get(f.target.as_str()).is_some_and(|t| t.query()),
                        "{}: inverse requires queryable target",
                        f.tags.at
                    );
                }
            }
            for (source, other) in objects {
                for f in other
                    .fks
                    .iter()
                    .filter(|f| f.target == name && f.tags.has("inverse"))
                {
                    let args = f.tags.args("inverse");
                    ensure!(
                        args[1] == "many"
                            || (args[1] == "optional_one"
                                && (other.pk == f.local || other.unique.contains(&f.local))),
                        "invalid inverse {}",
                        args[0]
                    );
                    attrs.push_str(&relation(
                        objects, o, &args[0], &args[1], source, &f.remote, &f.local,
                    )?);
                }
            }
            if let Some(other) = companion {
                o.tags.compare(&other.tags)?;
                ensure!(
                    other.view == o.view
                        && other.pk == o.pk
                        && other.columns.len() == o.columns.len()
                        && other.fks.len() == o.fks.len()
                        && other.unique.len() == o.unique.len()
                        && o.unique.iter().all(|u| other.unique.contains(u)),
                    "{at} and {}: incompatible schema for {name}",
                    other.tags.at
                );
                for f in &o.fks {
                    let paired = other
                        .fks
                        .iter()
                        .find(|x| {
                            x.local == f.local
                                && x.target == f.target
                                && x.remote == f.remote
                                && x.actions == f.actions
                        })
                        .context("incompatible foreign keys")?;
                    f.tags.compare(&paired.tags)?;
                }
            }
            let mut fields = String::new();
            for (key, col) in &o.columns {
                let tags = &col.tags;
                let at = &tags.at;
                tags.validate(
                    if o.view {
                        &[
                            "rust_name",
                            "type",
                            "storage",
                            "not_null",
                            "nullable",
                            "query_ops",
                            "orderable",
                            "write_guard",
                        ]
                    } else {
                        &[
                            "rust_name",
                            "type",
                            "newtype",
                            "query_ops",
                            "orderable",
                            "write_guard",
                            "version",
                            "created_at",
                            "updated_at",
                            "readonly",
                        ]
                    },
                    o.query(),
                )?;
                if tags.has("readonly") {
                    ensure!(
                        !o.pk.contains(key)
                            && !["version", "created_at", "updated_at", "write_guard"]
                                .iter()
                                .any(|k| tags.has(k)),
                        "{at}: @readonly cannot annotate a key or role"
                    );
                }
                let field = ident(tags.get("rust_name").unwrap_or(key))?;
                if tags.has("rust_name") {
                    write!(
                        fields,
                        "#[db(column={key:?})] #[sqlx(rename={key:?})] #[serde(rename={key:?})]"
                    )?;
                }
                let pg = pg_model.and_then(|obj| obj.columns.get(key));
                let sq = sq_model.and_then(|obj| obj.columns.get(key));
                if let Some(other) = companion {
                    let c = other
                        .columns
                        .get(key)
                        .with_context(|| format!("{at}: missing {name}.{key}"))?;
                    tags.compare(&c.tags)?;
                    ensure!(
                        o.view || !c.tags.has("storage"),
                        "{}: @storage is only valid on views",
                        c.tags.at
                    );
                    ensure!(
                        o.view
                            || (c.nullable == col.nullable
                                && c.default.is_some() == col.default.is_some()
                                && c.generated.is_some() == col.generated.is_some()
                                && c.identity == col.identity),
                        "{at} and {}: incompatible {name}.{key}",
                        c.tags.at
                    );
                }
                let base = pg.or(sq).unwrap();
                let inner = scalar(&base.storage, pg.is_some());
                let ty = self
                    .rust_type_for(objects, name, key)?
                    .or_else(|| inner.map(str::to_owned))
                    .with_context(|| format!("{at}: {name}.{key} requires @type"))?;
                syn::parse_str::<syn::Type>(&ty)
                    .with_context(|| format!("{at}: invalid type {ty}"))?;
                let mut storage = String::new();
                let mut generated = vec![];
                for (i, c) in [pg, sq].into_iter().enumerate() {
                    let Some(c) = c else { continue };
                    let (dialect, sqltype, default) = if i == 0 {
                        ("postgres", "pgtype", "pgdefault")
                    } else {
                        ("sqlite", "sqlite_type", "sqlite_default")
                    };
                    let sql = if let Some(value) = c.tags.get("storage") {
                        syn::parse_str::<syn::LitStr>(value)?.value()
                    } else if c.storage.is_empty() {
                        view_storage(&ty, i == 0)
                            .with_context(|| {
                                format!("{}: {name}.{key} requires @storage", c.tags.at)
                            })?
                            .to_owned()
                    } else {
                        c.storage.clone()
                    };
                    write!(storage, "#[db({sqltype}={sql:?})]")?;
                    if let Some(d) = &c.default {
                        write!(storage, "#[db({default}={d:?})]")?;
                    }
                    if let Some(g) = &c.generated {
                        generated.push(format!("{dialect}={g:?}"));
                    }
                }
                if let (Some(p), Some(s)) = (pg, sq)
                    && !o.view
                {
                    ensure!(
                        compatible(&p.storage, &s.storage),
                        "{at} and {}: incompatible storage for {name}.{key}",
                        s.tags.at
                    );
                }
                if let Some(new) = tags.get("newtype") {
                    let inner = inner.with_context(|| format!("{at}: unknown newtype storage"))?;
                    let new = ident(new)?;
                    ensure!(types.insert(new.clone()), "{at}: duplicate {new}");
                    let copy = if matches!(inner, "String" | "Vec<u8>" | "serde_json::Value") {
                        ""
                    } else {
                        "Copy,"
                    };
                    let extra = if companion.is_some() {
                        format!("#[derive(appframe::db::DbType)]{storage}")
                    } else {
                        "#[derive(appframe::db::DbCodec,appframe::schema::Schema)] #[schema(brand)]"
                            .into()
                    };
                    writeln!(
                        code,
                        "#[derive(Debug,Clone,{copy}PartialEq,Eq,Hash,serde::Serialize,\
                         serde::Deserialize,sqlx::Type,garde::Validate)]{extra}#\
                         [sqlx(transparent)] #[serde(transparent)] pub struct \
                         {new}(#[garde(skip)] pub {inner});"
                    )?;
                }
                if o.pk.contains(key) {
                    fields.push_str("#[db(primary_key)]");
                }
                for role in [
                    "write_guard",
                    "created_at",
                    "updated_at",
                    "version",
                    "readonly",
                    "orderable",
                ] {
                    if tags.has(role) {
                        write!(fields, "#[db({role})]")?;
                    }
                }
                if tags.has("query_ops") {
                    write!(
                        fields,
                        "#[db(query_ops({}))]",
                        keys(tags.args("query_ops"))?
                    )?;
                }
                if let Some(mode) = col.identity {
                    write!(fields, "#[db(auto_increment={mode})]")?;
                }
                if !generated.is_empty() {
                    write!(fields, "#[db(generated({}))]", generated.join(","))?;
                }
                for f in o.fks.iter().filter(|f| f.local.last() == Some(key)) {
                    let scope = match f.local.as_slice() {
                        [_] => String::new(),
                        [scope, _] if scope == &f.remote[0] => format!(",scope={scope:?}"),
                        _ => bail!("{at}: unsupported compound foreign key"),
                    };
                    write!(
                        fields,
                        "#[db(foreign_key(table={:?},column={:?}{scope},on_delete={},\
                         on_update={}))]",
                        f.target,
                        f.remote.last().unwrap(),
                        f.actions[0],
                        f.actions[1]
                    )?;
                }
                fields.push_str(&storage);
                if tags.has("nullable") || (col.nullable && !tags.has("not_null")) {
                    writeln!(
                        fields,
                        "#[serde(skip_serializing_if=\"Option::is_none\")] pub \
                         {field}:Option<{ty}>,"
                    )?;
                } else {
                    writeln!(fields, "pub {field}:{ty},")?;
                }
            }
            let module = ident(name)?;
            let mut exports = vec![model.clone()];
            if !o.view {
                exports.extend([format!("{model}PK"), format!("{model}PKV")]);
            }
            for op in o.tags.args("model") {
                if op == "query" {
                    exports.extend(
                        ["Column", "Columns", "Select"].map(|suffix| format!("{model}{suffix}")),
                    );
                } else {
                    exports.push(format!("{model}{}", op.to_upper_camel_case()));
                }
            }
            writeln!(
                code,
                "pub mod {module}{{#[allow(unused_imports)] use super::*; \
                 #[derive({derives})]{attrs} pub struct {model}{{{fields}}}}} pub use \
                 {module}::{{{}}};",
                exports.join(",")
            )?;
        }
        Ok(prettyplease::unparse(&syn::parse_file(&code)?))
    }
}
