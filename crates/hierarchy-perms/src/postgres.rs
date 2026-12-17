use super::Delete;
use super::Policy;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt::Write;

pub fn render<P: Policy>() -> Result<String, String> {
    let (s, read, crud) = (P::SCHEMA, P::READ, P::CRUD);
    let roles = format!("{read}, {crud}");
    let nodes = P::nodes();
    let tables: BTreeMap<_, _> = nodes.iter().map(|n| (n.table.table, n)).collect();
    if tables.is_empty() || tables.len() != nodes.len() || read == crud {
        return Err("expected unique resources and distinct roles".into());
    }
    let mut ids = BTreeMap::new();
    for (&t, n) in &tables {
        for name in [s, read, crud, t]
            .into_iter()
            .chain(n.table.columns.iter().map(|c| c.name))
        {
            if name.is_empty()
                || name.len() > 63
                || !name.starts_with(|c: char| c.is_ascii_lowercase())
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                || name == "public"
            {
                return Err(format!("invalid permission identifier {name}"));
            }
        }
        if t.len() > 50 || t == "admin" || n.table.primary_key != ["id"] {
            return Err(format!(
                "invalid resource {t}, expected single primary key id"
            ));
        }
        let ty = n
            .table
            .columns
            .iter()
            .find(|c| c.name == "id")
            .unwrap()
            .pg_type;
        if !matches!(ty, "uuid" | "bigint" | "integer" | "smallint" | "text") {
            return Err(format!("unsupported {t} key type {ty}"));
        }
        ids.insert(t, ty);
        if n.parents.is_empty()
            && (!n.membership || n.reveal || n.visible || n.delete == Delete::ManageParent)
        {
            return Err(format!("invalid root settings for {t}"));
        }
        for fields in [n.insert, n.patch] {
            let mut seen = BTreeSet::new();
            for &field in fields {
                if !seen.insert(field) || !n.table.columns.iter().any(|c| c.name == field) {
                    return Err(format!("invalid or duplicate field {t}.{field}"));
                }
            }
        }
        if n.patch.contains(&"id") {
            return Err(format!("cannot patch {t}.id"));
        }
    }
    let mut sql = format!(
        "CREATE SCHEMA {s};
CREATE TABLE {s}.admin_member(user_id uuid PRIMARY KEY);
CREATE FUNCTION {s}.user_id() RETURNS uuid LANGUAGE sql STABLE
AS $$ SELECT nullif(current_setting('{s}.user_id', true),'')::uuid $$;
CREATE FUNCTION {s}.is_admin() RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET \
         search_path=pg_catalog
AS $$ SELECT EXISTS (SELECT FROM {s}.admin_member WHERE user_id={s}.user_id()) $$;
GRANT USAGE ON SCHEMA {s} TO {roles};
GRANT EXECUTE ON FUNCTION {s}.is_admin() TO {roles};\n"
    );
    let mut pending = BTreeMap::new();
    let mut inline_reads = BTreeMap::new();
    for (&t, n) in &tables {
        let ty = ids[t];
        let mut keys = BTreeSet::new();
        for &(parent, fk) in &n.parents {
            if !keys.insert(fk)
                || n.patch.contains(&fk)
                || !n.table.foreign_keys.iter().any(|f| {
                    f.table == parent && f.columns == [fk] && f.referenced_columns == ["id"]
                })
                || !n.table.columns.iter().any(|c| {
                    c.name == fk && c.nullable == n.optional && ids.get(parent) == Some(&c.pg_type)
                })
            {
                return Err(format!("invalid or writable parent {t}.{fk} -> {parent}"));
            }
        }
        if n.optional && keys.len() > 1 {
            writeln!(
                sql,
                "ALTER TABLE public.\"{t}\" ADD CONSTRAINT \"chk-{t}-parent\" CHECK \
                 (num_nonnulls({}) <= 1);",
                keys.iter()
                    .map(|k| format!("\"{k}\""))
                    .collect::<Vec<_>>()
                    .join(",")
            )
            .unwrap();
        }
        if n.membership {
            let cascade = if n.parents.is_empty() {
                "ON DELETE CASCADE"
            } else {
                ""
            };
            writeln!(
                sql,
                "CREATE TABLE {s}.{t}_member(user_id uuid NOT NULL, {t}_id {ty} REFERENCES \
                 public.\"{t}\"(id) {cascade}, manage boolean NOT NULL DEFAULT false, PRIMARY \
                 KEY(user_id,{t}_id));"
            )
            .unwrap();
        }
        for kind in ["readable", "managed", "visible"] {
            let mut terms = Vec::new();
            let mut deps = Vec::new();
            if kind == "visible" {
                terms.push(format!("SELECT * FROM {s}.readable_{t}_ids()"));
                deps.push(("readable", t));
                for (&child, c) in &tables {
                    for &(parent, fk) in &c.parents {
                        if c.reveal && parent == t {
                            terms.push(format!(
                                "SELECT \"{fk}\" FROM public.\"{child}\" WHERE \"{fk}\" IS NOT \
                                 NULL AND id IN (SELECT * FROM {s}.visible_{child}_ids())"
                            ));
                            deps.push(("visible", child));
                        }
                    }
                }
            } else {
                if n.membership {
                    let flag = if kind == "managed" { " AND manage" } else { "" };
                    terms.push(format!(
                        "SELECT {t}_id FROM {s}.{t}_member WHERE user_id={s}.user_id(){flag}"
                    ));
                }
                let mut conditions = vec![];
                if n.parents.is_empty() || n.optional {
                    conditions.push(format!("(SELECT {s}.is_admin())"));
                }
                let source = if n.visible && kind == "readable" {
                    "visible"
                } else {
                    kind
                };
                for &(parent, fk) in &n.parents {
                    conditions.push(format!(
                        "\"{fk}\" IN (SELECT * FROM {s}.{source}_{parent}_ids())"
                    ));
                    deps.push((source, parent));
                }
                // Leaf policies can check the parent keys on the current row without rescanning their own table.
                if kind == "readable"
                    && !n.parents.is_empty()
                    && !tables
                        .values()
                        .any(|c| c.reveal && c.parents.iter().any(|&(p, _)| p == t))
                {
                    let mut inline = conditions.clone();
                    if n.membership {
                        let direct = &terms[0];
                        writeln!(
                            sql,
                            "CREATE FUNCTION {s}.granted_{t}_ids() RETURNS SETOF {ty} LANGUAGE \
                             sql STABLE SECURITY DEFINER SET search_path=pg_catalog AS $$ \
                             {direct} $$;
GRANT EXECUTE ON FUNCTION {s}.granted_{t}_ids() TO {roles};"
                        )
                        .unwrap();
                        inline.push(format!("id IN (SELECT * FROM {s}.granted_{t}_ids())"));
                    }
                    inline_reads.insert(t, inline.join(" OR "));
                }
                terms.push(format!(
                    "SELECT id FROM public.\"{t}\" WHERE {}",
                    conditions.join(" OR ")
                ));
            }
            pending.insert((kind, t), (deps, terms.join("\nUNION\n")));
        }
    }
    while !pending.is_empty() {
        let Some(key) = pending
            .iter()
            .find(|(_, (deps, _))| deps.iter().all(|d| !pending.contains_key(d)))
            .map(|(k, _)| *k)
        else {
            return Err(format!(
                "cyclic permission dependencies: {:?}",
                pending.keys()
            ));
        };
        let (kind, t) = key;
        let (_, body) = pending.remove(&key).unwrap();
        let ty = ids[t];
        writeln!(
            sql,
            "CREATE FUNCTION {s}.{kind}_{t}_ids() RETURNS SETOF {ty} LANGUAGE sql STABLE SECURITY \
             DEFINER SET search_path=pg_catalog AS $$\n{body}\n$$;"
        )
        .unwrap();
        let target = if kind == "managed" { crud } else { &roles };
        writeln!(
            sql,
            "GRANT EXECUTE ON FUNCTION {s}.{kind}_{t}_ids() TO {target};"
        )
        .unwrap();
    }
    writeln!(
        sql,
        "REVOKE EXECUTE ON ALL FUNCTIONS IN SCHEMA {s} FROM PUBLIC;"
    )
    .unwrap();
    for (&t, n) in &tables {
        let table = format!("public.\"{t}\"");
        let admin = format!("(SELECT {s}.is_admin())");
        let mut parents = vec![];
        if n.optional || n.parents.is_empty() {
            parents.push(admin.clone());
        }
        for &(parent, fk) in &n.parents {
            parents.push(format!(
                "\"{fk}\" IN (SELECT * FROM {s}.managed_{parent}_ids())"
            ));
        }
        let parent = parents.join(" OR ");
        let own = format!("id IN (SELECT * FROM {s}.managed_{t}_ids())");
        let update = if n.membership { &own } else { &parent };
        let delete = match n.delete {
            Delete::Default if n.parents.is_empty() => &own,
            Delete::Default | Delete::ManageParent => &parent,
            Delete::ManageSelf => &own,
            Delete::Admin => &admin,
            Delete::Deny => "false",
        };
        let select = inline_reads
            .remove(t)
            .unwrap_or_else(|| format!("id IN (SELECT * FROM {s}.visible_{t}_ids())"));
        writeln!(
            sql,
            "ALTER TABLE {table} ENABLE ROW LEVEL SECURITY;
GRANT SELECT ON {table} TO {roles};
CREATE POLICY {t}_select ON {table} FOR SELECT TO {roles} USING ({select});"
        )
        .unwrap();
        let columns = |fields: &[&str]| {
            fields
                .iter()
                .map(|f| format!("\"{f}\""))
                .collect::<Vec<_>>()
                .join(", ")
        };
        if !n.insert.is_empty() {
            writeln!(
                sql,
                "GRANT INSERT ({}) ON {table} TO {crud};
CREATE POLICY {t}_insert ON {table} FOR INSERT TO {crud} WITH CHECK ({parent});
CREATE POLICY {t}_returning ON {table} FOR SELECT TO {crud} USING ({parent});",
                columns(n.insert)
            )
            .unwrap();
        }
        if !n.patch.is_empty() {
            writeln!(
                sql,
                "GRANT UPDATE ({}) ON {table} TO {crud};
CREATE POLICY {t}_update ON {table} FOR UPDATE TO {crud} USING ({update}) WITH CHECK ({update});",
                columns(n.patch)
            )
            .unwrap();
        }
        if n.delete != Delete::Deny {
            writeln!(
                sql,
                "GRANT DELETE ON {table} TO {crud};
CREATE POLICY {t}_delete ON {table} FOR DELETE TO {crud} USING ({delete});"
            )
            .unwrap();
        }
    }
    Ok(sql)
}
