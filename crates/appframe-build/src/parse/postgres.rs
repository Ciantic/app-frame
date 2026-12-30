use super::*;
use pg_query::NodeEnum as N;
use pg_query::protobuf::ConstrType::*;
use pg_query::protobuf::Node;
use pg_query::protobuf::ObjectType;

fn names(nodes: &[Node]) -> Vec<String> {
    nodes
        .iter()
        .filter_map(|n| match n.node.as_ref()? {
            N::String(s) => Some(s.sval.clone()),
            _ => None,
        })
        .collect()
}

pub(super) fn read(input: &mut Input) -> Result<Objects> {
    let mut objects = Objects::new();
    for raw in pg_query::parse(input.sql, 0)?.protobuf.stmts {
        let start = input
            .tokens
            .partition_point(|t| t.start < raw.stmt_location as usize);
        let end = if raw.stmt_len == 0 {
            input.tokens.len()
        } else {
            input
                .tokens
                .partition_point(|t| t.start < (raw.stmt_location + raw.stmt_len) as usize)
        };
        let Some(stmt) = raw.stmt.as_ref().and_then(|s| s.node.as_ref()) else {
            continue;
        };
        let (table, view) = match stmt {
            N::CreateStmt(t) => (t.relation.as_ref(), None),
            N::ViewStmt(v) => (v.view.as_ref(), Some((&v.aliases, v.query.as_deref()))),
            N::CreateTableAsStmt(v) if v.objtype() == ObjectType::ObjectMatview => {
                let into = v.into.as_ref().context("missing view name")?;
                (
                    into.rel.as_ref(),
                    Some((&into.col_names, v.query.as_deref())),
                )
            }
            _ => continue,
        };
        let table = table.context("missing object name")?;
        let name = table.relname.clone();
        let mut obj = Object {
            tags: input.take(start),
            view: view.is_some(),
            ..Default::default()
        };
        if !table.schemaname.is_empty() {
            ensure!(
                obj.tags.items.is_empty(),
                "{}: qualified model names are unsupported",
                obj.tags.at
            );
            continue;
        }
        if let Some((aliases, query)) = view {
            if obj.tags.items.is_empty()
                && !input
                    .primary
                    .is_some_and(|db| db.get(&name).is_some_and(|o| o.tags.has("model")))
            {
                continue;
            }
            let Some(N::SelectStmt(q)) = query.and_then(|n| n.node.as_ref()) else {
                bail!("expected SELECT for {name}")
            };
            let explicit = names(aliases);
            let ranges = input.groups(start, end, explicit.is_empty())?;
            ensure!(
                !explicit.is_empty() || !q.target_list.is_empty(),
                "use an explicit column list for compound view {name}"
            );
            ensure!(
                explicit.is_empty() || explicit.len() == ranges.len(),
                "invalid column list for {name}"
            );
            if !explicit.is_empty() && q.target_list.is_empty() {
                for (i, key) in explicit.iter().enumerate() {
                    obj.columns.insert(
                        key.clone(),
                        Column {
                            tags: input.take(ranges[i].start),
                            nullable: true,
                            ..Default::default()
                        },
                    );
                }
            } else {
                let source = match q.from_clause.as_slice() {
                    [n] => match n.node.as_ref() {
                        Some(N::RangeVar(r)) => Some(&r.relname),
                        _ => None,
                    },
                    _ => None,
                };
                for (i, n) in q.target_list.iter().enumerate() {
                    let Some(N::ResTarget(r)) = n.node.as_ref() else {
                        bail!("invalid target in {name}")
                    };
                    let source_col = match r.val.as_ref().and_then(|v| v.node.as_ref()) {
                        Some(N::ColumnRef(c)) => {
                            let fields = names(&c.fields);
                            if fields.len() != c.fields.len() {
                                ensure!(
                                    explicit.is_empty() && q.target_list.len() == 1,
                                    "expand * in {name}"
                                );
                                obj.star = Some(source.context("ambiguous * in view")?.clone());
                                continue;
                            }
                            fields.last().cloned()
                        }
                        _ => None,
                    };
                    let key = explicit
                        .get(i)
                        .cloned()
                        .or_else(|| (!r.name.is_empty()).then(|| r.name.clone()))
                        .or_else(|| source_col.clone())
                        .context("view expression requires alias")?;
                    let tags =
                        input.take(ranges.get(i).context("view column count mismatch")?.start);
                    let origin = source.zip(source_col).map(|(t, c)| (t.clone(), c));
                    ensure!(
                        obj.columns
                            .insert(
                                key.clone(),
                                Column {
                                    tags,
                                    nullable: true,
                                    origin,
                                    ..Default::default()
                                }
                            )
                            .is_none(),
                        "duplicate {name}.{key}"
                    );
                }
            }
        } else if let N::CreateStmt(t) = stmt {
            let ranges = input.groups(start, end, false)?;
            obj.checks = input.checks(&ranges, str::to_ascii_lowercase);
            ensure!(
                ranges.len() == t.table_elts.len(),
                "unsupported table elements in {name}"
            );
            for (n, range) in t.table_elts.iter().zip(ranges) {
                let mut tags = input.take(range.start);
                let mut col = Column {
                    nullable: true,
                    ..Default::default()
                };
                let (key, cs) = match n.node.as_ref() {
                    Some(N::ColumnDef(c)) => (Some(&c.colname), c.constraints.as_slice()),
                    Some(N::Constraint(_)) => (None, std::slice::from_ref(n)),
                    _ => {
                        ensure!(
                            tags.items.is_empty() && !obj.tags.has("model"),
                            "unsupported element in {name}"
                        );
                        continue;
                    }
                };
                let tokens = &input.tokens[range];
                let end = tokens.last().context("empty declaration")?.end;
                let mut type_end = end;
                for n in cs.iter().rev() {
                    let Some(N::Constraint(c)) = n.node.as_ref() else {
                        continue;
                    };
                    let keys = || {
                        key.map(|s| vec![s.clone()])
                            .unwrap_or_else(|| names(&c.keys))
                    };
                    let at = c.location as usize;
                    ensure!(
                        at <= type_end && at >= tokens[0].start,
                        "invalid constraint location in {name}"
                    );
                    match c.contype() {
                        ConstrPrimary => obj.pk = keys(),
                        ConstrUnique => obj.unique.push(keys()),
                        ConstrNotnull => col.nullable = false,
                        ConstrIdentity => {
                            col.identity = Some(if c.generated_when == "a" {
                                "always"
                            } else {
                                "by_default"
                            })
                        }
                        ConstrDefault | ConstrGenerated => {
                            let expr = &tokens[tokens.partition_point(|t| t.start < at)
                                ..tokens.partition_point(|t| t.start < type_end)];
                            if c.contype() == ConstrDefault {
                                let i = expr
                                    .iter()
                                    .position(|t| t.text.eq_ignore_ascii_case("default"))
                                    .context("missing DEFAULT")?;
                                col.default =
                                    Some(input.sql[expr[i].end..type_end].trim().to_owned());
                            } else {
                                let a = expr
                                    .iter()
                                    .find(|t| t.text == "(")
                                    .context("missing generated expression")?;
                                let b =
                                    expr.iter().rfind(|t| t.text == ")").context("missing )")?;
                                col.generated = Some(input.sql[a.end..b.start].trim().to_owned());
                            }
                        }
                        ConstrForeign => obj.fks.push(Foreign {
                            local: key
                                .map(|s| vec![s.clone()])
                                .unwrap_or_else(|| names(&c.fk_attrs)),
                            target: c
                                .pktable
                                .as_ref()
                                .context("missing FK target")?
                                .relname
                                .clone(),
                            remote: names(&c.pk_attrs),
                            actions: [c.fk_del_action.as_str(), c.fk_upd_action.as_str()].map(
                                |s| match s {
                                    "r" => "restrict",
                                    "c" => "cascade",
                                    "n" => "set_null",
                                    "d" => "set_default",
                                    _ => "no_action",
                                },
                            ),
                            tags: if key.is_none() {
                                std::mem::take(&mut tags)
                            } else {
                                Tags::default()
                            },
                        }),
                        _ => (),
                    }
                    type_end = type_end.min(at);
                }
                if let Some(key) = key {
                    let type_tokens = tokens
                        .get(1..tokens.partition_point(|t| t.start < type_end))
                        .context("missing SQL type")?;
                    let last = type_tokens.last().context("missing SQL type")?;
                    col.storage = input.sql[type_tokens[0].start..last.end]
                        .trim()
                        .to_lowercase();
                    col.tags = tags;
                    ensure!(
                        obj.columns.insert(key.clone(), col).is_none(),
                        "duplicate {name}.{key}"
                    );
                } else {
                    ensure!(tags.items.is_empty(), "{}: expected foreign key", tags.at);
                }
            }
        }
        ensure!(
            objects.insert(name.clone(), obj).is_none(),
            "duplicate {name}"
        );
    }
    Ok(objects)
}
