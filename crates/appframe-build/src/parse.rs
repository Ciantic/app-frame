use super::*;

#[cfg(feature = "postgres")]
mod postgres;
#[cfg(feature = "sqlite")]
mod sqlite;

#[derive(Default, Clone, Debug)]
pub(super) struct Tags {
    pub at: String,
    pub items: IndexMap<String, Vec<String>>,
}

impl Tags {
    pub fn has(&self, k: &str) -> bool {
        self.items.contains_key(k)
    }

    pub fn get(&self, k: &str) -> Option<&str> {
        self.items.get(k)?.first().map(String::as_str)
    }

    pub fn args(&self, k: &str) -> &[String] {
        self.items.get(k).map(Vec::as_slice).unwrap_or_default()
    }

    fn add(&mut self, raw: &str) -> Result<()> {
        let (key, args) = if let Some((key, args)) = raw.split_once('(') {
            let args = args.strip_suffix(')').context("expected closing )")?;
            ensure!(!args.trim().is_empty(), "empty @{key} arguments");
            let mut depth = 0;
            let mut quoted = false;
            let mut values = vec![];
            let mut start = 0;
            for (i, c) in args.char_indices() {
                match c {
                    '"' => quoted = !quoted,
                    _ if quoted => (),
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    ',' if depth == 0 => {
                        values.push(args[start..i].trim().to_owned());
                        start = i + 1;
                    }
                    _ => (),
                }
            }
            values.push(args[start..].trim().to_owned());
            ensure!(
                depth == 0 && !quoted && values.iter().all(|x| !x.is_empty()),
                "invalid @{key} arguments"
            );
            (key, values)
        } else {
            (raw, vec![])
        };
        let valid = match key {
            "backend" => args.len() == 1 && matches!(args[0].as_str(), "postgres" | "sqlite"),
            "model" => args.iter().all(|s| {
                matches!(
                    s.as_str(),
                    "insert" | "query" | "delete" | "merge" | "patch"
                )
            }),
            "query_ops" | "tiebreaker" | "query_permission" => !args.is_empty(),
            "type" | "newtype" | "rust_name" | "storage" => args.len() == 1,
            "relation" => matches!(args.len(), 1 | 5),
            "inverse" => args.len() == 2,
            "write_guard" | "version" | "created_at" | "updated_at" | "orderable" | "readonly"
            | "nullable" | "not_null" => args.is_empty(),
            _ => bail!("unknown annotation @{key}"),
        };
        ensure!(valid, "invalid @{raw}");
        if !matches!(key, "relation" | "inverse") {
            for (i, arg) in args.iter().enumerate() {
                ensure!(!args[..i].contains(arg), "duplicate {arg} in @{key}");
            }
        }
        let name = if key == "relation" && args.len() == 5 {
            format!("relation:{}", args[0])
        } else {
            key.to_owned()
        };
        ensure!(self.items.insert(name, args).is_none(), "duplicate @{key}");
        Ok(())
    }
}

struct Token<'a> {
    start: usize,
    #[cfg(feature = "postgres")]
    end: usize,
    text: &'a str,
    tags: Tags,
}

struct Input<'a> {
    primary: Option<&'a Objects>,
    sql: &'a str,
    tokens: Vec<Token<'a>>,
}

impl Input<'_> {
    fn take(&mut self, i: usize) -> Tags {
        std::mem::take(&mut self.tokens[i].tags)
    }

    fn checks(
        &self,
        ranges: &[std::ops::Range<usize>],
        unquoted_name: fn(&str) -> String,
    ) -> Vec<(Option<String>, String)> {
        let mut checks = Vec::new();
        for range in ranges {
            let tokens = &self.tokens[range.clone()];
            let mut depth = 0;
            let mut check = None;
            for (i, token) in tokens.iter().enumerate() {
                match token.text {
                    "(" => {
                        if depth == 0 && i > 0 && tokens[i - 1].text.eq_ignore_ascii_case("check") {
                            let name = (i >= 3
                                && tokens[i - 3].text.eq_ignore_ascii_case("constraint"))
                            .then(|| {
                                let raw = tokens[i - 2].text;
                                match raw.as_bytes()[0] {
                                    b'"' => raw[1..raw.len() - 1].replace("\"\"", "\""),
                                    b'\'' => raw[1..raw.len() - 1].replace("''", "'"),
                                    b'`' => raw[1..raw.len() - 1].replace("``", "`"),
                                    b'[' => raw[1..raw.len() - 1].to_owned(),
                                    _ => unquoted_name(raw),
                                }
                            });
                            check = Some((name, token.start + 1));
                        }
                        depth += 1;
                    }
                    ")" => {
                        depth -= 1;
                        if depth == 0
                            && let Some((name, start)) = check.take()
                        {
                            checks.push((name, self.sql[start..token.start].to_owned()));
                        }
                    }
                    _ => {}
                }
            }
        }
        checks
    }

    fn groups(&self, start: usize, end: usize, view: bool) -> Result<Vec<std::ops::Range<usize>>> {
        let mut depth = 0;
        let mut begin = None;
        let mut ranges = vec![];
        let mut select = false;
        for i in start..end {
            let t = self.tokens[i].text;
            if begin.is_none() {
                if depth == 0 && ((!view && t == "(") || (view && t.eq_ignore_ascii_case("select")))
                {
                    begin = Some(i + 1);
                    select = view;
                    continue;
                }
            } else if depth == 0 {
                let done = if select {
                    matches!(
                        t.to_ascii_uppercase().as_str(),
                        "FROM"
                            | "WHERE"
                            | "GROUP"
                            | "ORDER"
                            | "LIMIT"
                            | "UNION"
                            | "INTERSECT"
                            | "EXCEPT"
                            | ";"
                    )
                } else {
                    t == ")"
                };
                if done || t == "," {
                    ranges.push(begin.unwrap()..i);
                    if done {
                        return Ok(ranges);
                    }
                    begin = Some(i + 1);
                    continue;
                }
            }
            match t {
                "(" => depth += 1,
                ")" => depth -= 1,
                _ => (),
            }
        }
        if let Some(i) = begin {
            ranges.push(i..end)
        }
        ensure!(!ranges.is_empty(), "expected SQL column list");
        Ok(ranges)
    }
}

pub(super) fn parse(path: &str, sql: &str, pg: bool, primary: Option<&Objects>) -> Result<Objects> {
    let mut spans = vec![];
    let read: fn(&mut Input) -> Result<Objects> = match pg {
        #[cfg(feature = "postgres")]
        true => {
            for token in pg_query::scan_tokens(sql)? {
                spans.push((token.start as usize, token.end as usize));
            }
            postgres::read
        }
        #[cfg(not(feature = "postgres"))]
        true => bail!("appframe-build requires the postgres feature for {path}"),
        #[cfg(feature = "sqlite")]
        false => {
            use sqlite3_parser::lexer::Splitter;
            use sqlite3_parser::lexer::sql::Tokenizer;
            let mut scanner = Tokenizer::new();
            let mut i = 0;
            while i < sql.len() {
                let (token, n) = scanner
                    .split(&sql.as_bytes()[i..])
                    .map_err(|e| anyhow::anyhow!("{e:?}"))?;
                ensure!(n > 0, "invalid SQLite token at byte {i}");
                if token.is_some() || sql[i..].starts_with("--") {
                    spans.push((i, i + n - usize::from(sql.as_bytes()[i + n - 1] == b'\n')));
                }
                i += n;
            }
            sqlite::read
        }
        #[cfg(not(feature = "sqlite"))]
        false => bail!("appframe-build requires the sqlite feature for {path}"),
    };
    let mut tokens = vec![];
    let mut tags = Tags::default();
    let mut prev = 0;
    let mut line = 1;
    let mut line_start = 0;
    for (start, end) in spans {
        let gap = &sql[prev..start];
        let count = gap.matches('\n').count();
        line += count;
        if let Some(i) = gap.rfind('\n') {
            line_start = prev + i + 1;
        }
        ensure!(
            tags.items.is_empty() || count <= 1,
            "{}: orphaned directive",
            tags.at
        );
        let text = &sql[start..end];
        let at = format!("{path}:{line}:{}", start - line_start + 1);
        if let Some(comment) = text.strip_prefix("--") {
            if let Some(raw) = comment.trim().strip_prefix('@') {
                ensure!(
                    sql[line_start..start].trim().is_empty(),
                    "{at}: trailing annotation"
                );
                if tags.items.is_empty() {
                    tags.at = at.clone();
                }
                tags.add(raw).with_context(|| at)?;
            }
        } else if !text.starts_with("/*") {
            if tags.at.is_empty() {
                tags.at = at;
            }
            tokens.push(Token {
                start,
                #[cfg(feature = "postgres")]
                end,
                text,
                tags: std::mem::take(&mut tags),
            });
        }
        line += text.matches('\n').count();
        if let Some(i) = text.rfind('\n') {
            line_start = start + i + 1;
        }
        prev = end;
    }
    ensure!(tags.items.is_empty(), "{}: orphaned annotation", tags.at);
    let mut input = Input {
        sql,
        tokens,
        primary,
    };
    let objects = read(&mut input)?;
    for t in input.tokens {
        ensure!(
            t.tags.items.is_empty(),
            "{}: misplaced annotation before {}",
            t.tags.at,
            t.text
        );
    }
    Ok(objects)
}
