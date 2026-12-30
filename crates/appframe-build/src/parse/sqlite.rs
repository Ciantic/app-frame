use super::*;
use sqlite3_parser::Bump;
use sqlite3_parser::FallibleIterator;
use sqlite3_parser::ast::ColumnConstraint as C;
use sqlite3_parser::ast::TableConstraint as T;
use sqlite3_parser::ast::*;
use sqlite3_parser::lexer::sql::Parser;

fn name(s: &str) -> String {
    s.trim_matches(['"', '\'', '[', ']', '`']).to_owned()
}

fn foreign(local: Vec<String>, clause: &ForeignKeyClause, tags: Tags) -> Foreign {
    let mut actions = ["no_action"; 2];
    for arg in clause.args {
        let (i, act) = match arg {
            RefArg::OnDelete(act) => (0, act),
            RefArg::OnUpdate(act) => (1, act),
            _ => continue,
        };
        actions[i] = match act {
            RefAct::Restrict => "restrict",
            RefAct::Cascade => "cascade",
            RefAct::SetNull => "set_null",
            RefAct::SetDefault => "set_default",
            RefAct::NoAction => "no_action",
        };
    }
    Foreign {
        actions,
        local,
        target: name(clause.tbl_name.0),
        remote: clause
            .columns
            .unwrap_or_default()
            .iter()
            .map(|c| name(c.col_name.0))
            .collect(),
        tags,
    }
}

pub(super) fn read(input: &mut Input) -> Result<Objects> {
    let mut objects = Objects::new();
    let bump = Bump::new();
    let mut parser = Parser::new(&bump, input.sql.as_bytes());
    let lines: Vec<_> = std::iter::once(0)
        .chain(input.sql.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let mut end = 0;
    while let Some(cmd) = parser.next().map_err(|e| anyhow::anyhow!("{e}"))? {
        let mut start = end;
        let pos = parser.position();
        end = input
            .tokens
            .partition_point(|t| t.start < lines[pos.line - 1] + pos.column - 1);
        while start < end && input.tokens[start].text == ";" {
            start += 1;
        }
        let mut obj = Object::default();
        let table = match cmd {
            Cmd::Stmt(Stmt::CreateTable {
                tbl_name,
                body:
                    CreateTableBody::ColumnsAndConstraints {
                        columns,
                        constraints,
                        ..
                    },
                ..
            }) => {
                let ranges = input.groups(start, end, false)?;
                obj.checks = input.checks(&ranges, str::to_owned);
                let mut ranges = ranges.iter();
                for c in columns.iter() {
                    let key = name(c.col_name.0);
                    let mut col = Column {
                        nullable: true,
                        tags: input.take(ranges.next().context("missing column")?.start),
                        ..Default::default()
                    };
                    if let Some(ty) = &c.col_type {
                        col.storage = ty.name.to_lowercase();
                        match &ty.size {
                            Some(TypeSize::MaxSize(n)) => col.storage.push_str(&format!("({n})")),
                            Some(TypeSize::TypeSize(n, m)) => {
                                col.storage.push_str(&format!("({n},{m})"))
                            }
                            None => (),
                        }
                    }
                    for cc in c.constraints {
                        match &cc.constraint {
                            C::NotNull { nullable, .. } => col.nullable = *nullable,
                            C::PrimaryKey { auto_increment, .. } => {
                                obj.pk = vec![key.clone()];
                                if *auto_increment {
                                    col.identity = Some("by_default");
                                }
                            }
                            C::Default(e) => col.default = Some(e.to_string()),
                            C::Unique(_) => obj.unique.push(vec![key.clone()]),
                            C::Generated { expr, .. } => col.generated = Some(expr.to_string()),
                            C::ForeignKey { clause, .. } => {
                                obj.fks
                                    .push(foreign(vec![key.clone()], clause, Tags::default()))
                            }
                            _ => (),
                        }
                    }
                    obj.columns.insert(key, col);
                }
                for c in constraints.unwrap_or_default() {
                    let tags = input.take(ranges.next().context("missing constraint")?.start);
                    match &c.constraint {
                        T::ForeignKey {
                            columns, clause, ..
                        } => {
                            obj.fks.push(foreign(
                                columns.iter().map(|c| name(c.col_name.0)).collect(),
                                clause,
                                tags,
                            ));
                            continue;
                        }
                        T::PrimaryKey { columns, .. } => {
                            obj.pk = columns.iter().map(|c| name(&c.expr.to_string())).collect()
                        }
                        T::Unique { columns, .. } => obj
                            .unique
                            .push(columns.iter().map(|c| name(&c.expr.to_string())).collect()),
                        _ => (),
                    }
                    ensure!(tags.items.is_empty(), "{}: expected foreign key", tags.at);
                }
                name(tbl_name.name.0)
            }
            Cmd::Stmt(Stmt::CreateView {
                view_name,
                columns: aliases,
                select,
                ..
            }) => {
                if input.tokens[start].tags.items.is_empty()
                    && !input.primary.is_some_and(|db| {
                        db.get(&name(view_name.name.0))
                            .is_some_and(|o| o.tags.has("model"))
                    })
                {
                    continue;
                }
                obj.view = true;
                let ranges = input.groups(start, end, aliases.is_none())?;
                let OneSelect::Select { columns, from, .. } = &select.body.select else {
                    bail!("expected view SELECT")
                };
                ensure!(
                    select.body.compounds.is_none() || aliases.is_some(),
                    "use an explicit column list for compound view {view_name}"
                );
                let source =
                    from.as_ref()
                        .filter(|f| f.joins.is_none())
                        .and_then(|f| match f.select? {
                            SelectTable::Table(t, ..) => Some(name(t.name.0)),
                            _ => None,
                        });
                for (i, c) in columns.iter().enumerate() {
                    let ResultColumn::Expr(e, alias) = c else {
                        ensure!(
                            aliases.is_none() && columns.len() == 1,
                            "expand * in {view_name}"
                        );
                        obj.star = Some(source.clone().context("ambiguous * in view")?);
                        continue;
                    };
                    let source_col = match e {
                        Expr::Id(id) => Some(name(id.0)),
                        Expr::Name(n) | Expr::Qualified(_, n) => Some(name(n.0)),
                        _ => None,
                    };
                    let key = aliases
                        .and_then(|a| a.get(i))
                        .map(|a| name(a.col_name.0))
                        .or_else(|| {
                            alias.as_ref().map(|a| match a {
                                As::As(n) | As::Elided(n) => name(n.0),
                            })
                        })
                        .or_else(|| source_col.clone())
                        .context("view expression requires alias")?;
                    let origin = source.clone().zip(source_col);
                    let tags =
                        input.take(ranges.get(i).context("view column count mismatch")?.start);
                    ensure!(
                        obj.columns
                            .insert(
                                key.clone(),
                                Column {
                                    nullable: true,
                                    origin,
                                    tags,
                                    ..Default::default()
                                }
                            )
                            .is_none(),
                        "duplicate {view_name}.{key}"
                    );
                }
                name(view_name.name.0)
            }
            _ => continue,
        };
        obj.tags = input.take(start);
        ensure!(
            objects.insert(table.clone(), obj).is_none(),
            "duplicate {table}"
        );
    }
    Ok(objects)
}
