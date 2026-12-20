use proc_macro2::Span;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use std::collections::HashSet;
use syn::Attribute;
use syn::Ident;
use syn::LitBool;
use syn::LitStr;
use syn::Token;
use syn::Type;
use syn::Visibility;
use syn::braced;
use syn::bracketed;
use syn::parenthesized;
use syn::parse::Parse;
use syn::parse::ParseStream;

mod kw {
    syn::custom_keyword!(postgres);
    syn::custom_keyword!(and);
    syn::custom_keyword!(sqlite);
    syn::custom_keyword!(table);
    syn::custom_keyword!(subquery);
    syn::custom_keyword!(fragment);
    syn::custom_keyword!(flatten);
    syn::custom_keyword!(inherit);
    syn::custom_keyword!(auto_increment);
    syn::custom_keyword!(none);
    syn::custom_keyword!(on);
    syn::custom_keyword!(inverse);
    syn::custom_keyword!(scope);
    syn::custom_keyword!(on_delete);
    syn::custom_keyword!(on_update);
    syn::custom_keyword!(includable);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShapeKind {
    Table,
    SubQuery,
    Fragment,
}

struct Storage {
    postgres: LitStr,
    sqlite: LitStr,
    defaults: Option<(LitStr, syn::Expr)>,
}

impl Parse for Storage {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        input.parse::<kw::postgres>()?;
        let pg;
        parenthesized!(pg in input);
        let postgres = pg.parse()?;
        input.parse::<kw::and>()?;
        input.parse::<kw::sqlite>()?;
        let sq;
        parenthesized!(sq in input);
        let sqlite = sq.parse()?;
        let defaults = match (pg.is_empty(), sq.is_empty()) {
            (true, true) => None,
            (false, false) => {
                pg.parse::<Token![=]>()?;
                sq.parse::<Token![=]>()?;
                let defaults = (pg.parse()?, sq.parse()?);
                if !pg.is_empty() || !sq.is_empty() {
                    return Err(input.error("unexpected tokens after column default"));
                }
                Some(defaults)
            }
            _ => return Err(input.error("specify a default for both postgres and sqlite")),
        };
        Ok(Self {
            postgres,
            sqlite,
            defaults,
        })
    }
}

impl quote::ToTokens for Storage {
    fn to_tokens(&self, tokens: &mut TokenStream2) {
        let Self {
            postgres,
            sqlite,
            defaults,
        } = self;
        tokens.extend(quote!(#[db(pgtype = #postgres)] #[db(sqlite_type = #sqlite)]));
        if let Some((pg, sq)) = defaults {
            tokens.extend(quote!(#[db(default_sql(postgres = #pg, sqlite = #sq))]));
        }
    }
}

enum DefaultSpec {
    None,
    Inherit,
    Sql([LitStr; 2]),
    Virtual([LitStr; 2]),
    AutoIncrementByDefault,
    AutoIncrementAlways,
}

struct ColumnDef {
    attrs: Vec<Attribute>,
    vis: Visibility,
    flattened: bool,
    name: Ident,
    ty: Type,
    storage: Option<Storage>,
    default: DefaultSpec,
}

enum RoleTarget {
    Column(Ident),
    None,
}

struct ForeignKeyDef {
    column: Ident,
    table: LitStr,
    ref_column: LitStr,
    scope: Option<LitStr>,
    on_delete: Option<Ident>,
    on_update: Option<Ident>,
}

struct IndexDef {
    name: Option<LitStr>,
    columns: Vec<Ident>,
}

enum RelationSource {
    Keys {
        local_key: Vec<Ident>,
        target_key: Vec<Ident>,
    },
    Inverse(syn::ExprPath),
}

struct RelationDef {
    name: Ident,
    ty: Type,
    source: RelationSource,
    includable: Option<bool>,
}

struct FilterDef {
    column: Ident,
    ops: Vec<Ident>,
}

fn parse_dialect_sql(input: ParseStream<'_>) -> syn::Result<[LitStr; 2]> {
    let mut postgres = None;
    let mut sqlite = None;
    while !input.is_empty() {
        let key: Ident = input.parse()?;
        input.parse::<Token![:]>()?;
        let slot = match key.to_string().as_str() {
            "postgres" => &mut postgres,
            "sqlite" => &mut sqlite,
            _ => {
                return Err(syn::Error::new(
                    key.span(),
                    "expected `postgres` or `sqlite`",
                ));
            }
        };
        if slot.replace(input.parse()?).is_some() {
            return Err(syn::Error::new(key.span(), "duplicate SQL dialect"));
        }
        if !input.is_empty() {
            input.parse::<Token![,]>()?;
        }
    }
    match (postgres, sqlite) {
        (Some(pg), Some(sq)) => Ok([pg, sq]),
        _ => Err(input.error("expected both `postgres` and `sqlite`")),
    }
}

struct PostgresTriggerDef {
    name: LitStr,
    on: Option<LitStr>,
    timing: Option<Ident>,
    events: Option<Vec<Ident>>,
    level: Option<Ident>,
    condition: Option<LitStr>,
    function: Option<LitStr>,
    language: Option<LitStr>,
    columns: Vec<Ident>,
    body: Option<LitStr>,
}

struct SqliteTriggerDef {
    name: LitStr,
    on: Option<LitStr>,
    timing: Ident,
    events: Vec<Ident>,
    update_of: Vec<Ident>,
    condition: Option<LitStr>,
    body: LitStr,
}

impl Parse for SqliteTriggerDef {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let name = parse_ident_or_litstr(input)?;
        let content;
        braced!(content in input);

        let mut on = None;
        let mut timing = None;
        let mut events = None;
        let mut update_of = Vec::new();
        let mut condition = None;
        let mut body = None;

        while !content.is_empty() {
            let key: Ident = content.parse()?;
            content.parse::<Token![:]>()?;
            match key.to_string().as_str() {
                "on" => on = Some(parse_ident_or_litstr(&content)?),
                "timing" => timing = Some(content.parse()?),
                "events" => events = Some(parse_ident_list_brackets(&content)?),
                "update_of" => update_of = parse_ident_list_brackets(&content)?,
                "condition" => condition = Some(content.parse()?),
                "body" => {
                    if body.replace(content.parse()?).is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `body`"));
                    }
                }
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!("unknown sqlite trigger option `{other}`"),
                    ));
                }
            }
            if content.peek(Token![,]) {
                content.parse::<Token![,]>()?;
            }
        }

        let Some(timing) = timing else {
            return Err(syn::Error::new(
                name.span(),
                "missing `timing:` in sqlite trigger",
            ));
        };
        let Some(events) = events else {
            return Err(syn::Error::new(
                name.span(),
                "missing `events:` in sqlite trigger",
            ));
        };
        let Some(body) = body else {
            return Err(syn::Error::new(
                name.span(),
                "missing `body:` in sqlite trigger",
            ));
        };

        Ok(Self {
            name,
            on,
            timing,
            events,
            update_of,
            condition,
            body,
        })
    }
}

struct ModelDef {
    attrs: Vec<Attribute>,
    vis: Visibility,
    shape: ShapeKind,
    name: Ident,
    table_name: Option<LitStr>,
    sql: Option<[LitStr; 2]>,
    columns: Vec<ColumnDef>,
    primary_key: Option<Vec<Ident>>,
    write_guards: Option<Vec<Ident>>,
    created_at: Option<RoleTarget>,
    updated_at: Option<RoleTarget>,
    version: Option<RoleTarget>,
    tiebreaker: Option<Vec<Ident>>,
    permissions: Option<Vec<LitStr>>,
    without: Vec<Ident>,
    foreign_keys: Vec<ForeignKeyDef>,
    unique: Vec<Vec<Ident>>,
    indexes: Vec<IndexDef>,
    relations: Vec<RelationDef>,
    filters: Vec<FilterDef>,
    order: Vec<Ident>,
    postgres_triggers: Vec<PostgresTriggerDef>,
    sqlite_triggers: Vec<SqliteTriggerDef>,
}

struct TypeDef {
    attrs: Vec<Attribute>,
    vis: Visibility,
    name: Ident,
    inner_ty: Type,
    storage: Storage,
}

enum DslItem {
    Type(TypeDef),
    Model(ModelDef),
}

struct DslList(Vec<DslItem>);

impl Parse for DslList {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut items = Vec::new();
        while !input.is_empty() {
            items.push(input.parse()?);
        }
        Ok(Self(items))
    }
}

impl Parse for DslItem {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let attrs = input.call(Attribute::parse_outer)?;
        let vis: Visibility = input.parse()?;
        if input.peek(Token![type]) {
            input.parse::<Token![type]>()?;
            let name: Ident = input.parse()?;
            let inner;
            parenthesized!(inner in input);
            let inner_ty: Type = inner.parse()?;
            if !inner.is_empty() {
                return Err(inner.error("unexpected token after type inner type"));
            }
            input.parse::<Token![as]>()?;
            let storage = input.parse()?;
            input.parse::<Token![;]>()?;
            Ok(Self::Type(TypeDef {
                attrs,
                vis,
                name,
                inner_ty,
                storage,
            }))
        } else {
            Ok(Self::Model(ModelDef::parse_after_header(
                attrs, vis, input,
            )?))
        }
    }
}

fn parse_ident_or_litstr(input: ParseStream<'_>) -> syn::Result<LitStr> {
    if input.peek(LitStr) {
        input.parse()
    } else {
        let ident: Ident = input.parse()?;
        let s = ident.to_string();
        let trimmed = s.trim_start_matches("r#");
        Ok(LitStr::new(trimmed, ident.span()))
    }
}

fn parse_ident_list_parens(input: ParseStream<'_>) -> syn::Result<Vec<Ident>> {
    let content;
    parenthesized!(content in input);
    let mut items = Vec::new();
    while !content.is_empty() {
        items.push(content.parse()?);
        if content.peek(Token![,]) {
            content.parse::<Token![,]>()?;
        } else {
            break;
        }
    }
    if items.is_empty() {
        return Err(syn::Error::new(
            content.span(),
            "expected at least one column",
        ));
    }
    Ok(items)
}

fn parse_ident_list_brackets(input: ParseStream<'_>) -> syn::Result<Vec<Ident>> {
    let content;
    bracketed!(content in input);
    let mut items = Vec::new();
    while !content.is_empty() {
        items.push(content.parse()?);
        if content.peek(Token![,]) {
            content.parse::<Token![,]>()?;
        } else {
            break;
        }
    }
    if items.is_empty() {
        return Err(syn::Error::new(
            content.span(),
            "expected at least one identifier",
        ));
    }
    Ok(items)
}

fn parse_key_expr(input: ParseStream<'_>) -> syn::Result<Vec<Ident>> {
    if input.peek(syn::token::Paren) {
        parse_ident_list_parens(input)
    } else {
        Ok(vec![input.parse()?])
    }
}

fn parse_role_target(input: ParseStream<'_>) -> syn::Result<RoleTarget> {
    if input.peek(kw::none) {
        input.parse::<kw::none>()?;
        Ok(RoleTarget::None)
    } else {
        Ok(RoleTarget::Column(input.parse()?))
    }
}

impl Parse for ColumnDef {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let attrs = input.call(Attribute::parse_outer)?;
        let vis: Visibility = input.parse()?;
        let flattened = if input.peek(kw::flatten) && input.peek2(Ident) {
            input.parse::<kw::flatten>()?;
            true
        } else {
            false
        };
        let name: Ident = input.parse()?;
        input.parse::<Token![:]>()?;
        let ty: Type = input.parse()?;

        let mut storage = None;
        let mut default = DefaultSpec::None;

        if !flattened {
            if input.peek(Token![as]) {
                input.parse::<Token![as]>()?;
                storage = Some(input.parse::<Storage>()?);
            }
            if input.peek(Token![=]) {
                input.parse::<Token![=]>()?;
                if input.peek(kw::inherit) {
                    input.parse::<kw::inherit>()?;
                    default = DefaultSpec::Inherit;
                } else if input.peek(syn::token::Brace) {
                    let inner;
                    braced!(inner in input);
                    default = DefaultSpec::Sql(parse_dialect_sql(&inner)?);
                } else if input.peek(Token![virtual]) {
                    input.parse::<Token![virtual]>()?;
                    let inner;
                    parenthesized!(inner in input);
                    let expr = parse_dialect_sql(&inner)?;
                    if !inner.is_empty() {
                        return Err(inner.error("unexpected token after virtual expression"));
                    }
                    default = DefaultSpec::Virtual(expr);
                } else if input.peek(kw::auto_increment) {
                    input.parse::<kw::auto_increment>()?;
                    let inner;
                    parenthesized!(inner in input);
                    let mode: Ident = inner.parse().map_err(|_| {
                        inner
                            .error("expected `by_default` or `always` inside `auto_increment(...)`")
                    })?;
                    if !inner.is_empty() {
                        return Err(inner.error("unexpected token after auto_increment mode"));
                    }
                    if mode == "by_default" {
                        default = DefaultSpec::AutoIncrementByDefault;
                    } else if mode == "always" {
                        default = DefaultSpec::AutoIncrementAlways;
                    } else {
                        return Err(syn::Error::new(
                            mode.span(),
                            "expected `by_default` or `always` inside `auto_increment(...)`",
                        ));
                    }
                } else {
                    return Err(
                        input.error("specify SQL defaults inside postgres(...) and sqlite(...)")
                    );
                }
            }
        }

        Ok(Self {
            attrs,
            vis,
            flattened,
            name,
            ty,
            storage,
            default,
        })
    }
}

impl Parse for ForeignKeyDef {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let column: Ident = input.parse()?;
        input.parse::<Token![->]>()?;
        let table = parse_ident_or_litstr(input)?;
        let ref_inner;
        parenthesized!(ref_inner in input);
        let ref_column = parse_ident_or_litstr(&ref_inner)?;
        if !ref_inner.is_empty() {
            return Err(ref_inner.error("expected a single referenced column"));
        }

        let mut scope = None;
        let mut on_delete = None;
        let mut on_update = None;

        if input.peek(syn::token::Bracket) {
            let opts;
            bracketed!(opts in input);
            while !opts.is_empty() {
                if opts.peek(kw::scope) {
                    opts.parse::<kw::scope>()?;
                    opts.parse::<Token![=]>()?;
                    if scope.is_some() {
                        return Err(opts.error("duplicate `scope`"));
                    }
                    scope = Some(parse_ident_or_litstr(&opts)?);
                } else if opts.peek(kw::on_delete) {
                    opts.parse::<kw::on_delete>()?;
                    opts.parse::<Token![=]>()?;
                    if on_delete.is_some() {
                        return Err(opts.error("duplicate `on_delete`"));
                    }
                    on_delete = Some(opts.parse()?);
                } else if opts.peek(kw::on_update) {
                    opts.parse::<kw::on_update>()?;
                    opts.parse::<Token![=]>()?;
                    if on_update.is_some() {
                        return Err(opts.error("duplicate `on_update`"));
                    }
                    on_update = Some(opts.parse()?);
                } else {
                    return Err(opts.error("expected `scope`, `on_delete`, or `on_update`"));
                }

                if opts.peek(Token![,]) {
                    opts.parse::<Token![,]>()?;
                } else {
                    break;
                }
            }
        }

        Ok(Self {
            column,
            table,
            ref_column,
            scope,
            on_delete,
            on_update,
        })
    }
}

impl Parse for IndexDef {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        if input.peek(syn::token::Paren) {
            Ok(Self {
                name: None,
                columns: parse_ident_list_parens(input)?,
            })
        } else {
            let name = parse_ident_or_litstr(input)?;
            input.parse::<Token![:]>()?;
            let columns = parse_ident_list_parens(input)?;
            Ok(Self {
                name: Some(name),
                columns,
            })
        }
    }
}

impl Parse for RelationDef {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let name: Ident = input.parse()?;
        input.parse::<Token![:]>()?;
        let ty: Type = input.parse()?;

        let source = if input.peek(kw::on) {
            input.parse::<kw::on>()?;
            let local_key = parse_key_expr(input)?;
            input.parse::<Token![=]>()?;
            let target_key = parse_key_expr(input)?;
            RelationSource::Keys {
                local_key,
                target_key,
            }
        } else if input.peek(kw::inverse) {
            input.parse::<kw::inverse>()?;
            RelationSource::Inverse(input.parse()?)
        } else {
            return Err(input.error("expected `on` or `inverse` in relation"));
        };

        let mut includable = None;
        if input.peek(syn::token::Bracket) {
            let opts;
            bracketed!(opts in input);
            while !opts.is_empty() {
                opts.parse::<kw::includable>()?;
                opts.parse::<Token![=]>()?;
                if includable.is_some() {
                    return Err(opts.error("duplicate `includable`"));
                }
                includable = Some(opts.parse::<LitBool>()?.value);
                if opts.peek(Token![,]) {
                    opts.parse::<Token![,]>()?;
                } else {
                    break;
                }
            }
        }

        Ok(Self {
            name,
            ty,
            source,
            includable,
        })
    }
}

impl Parse for FilterDef {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let column: Ident = input.parse()?;
        input.parse::<Token![:]>()?;
        let ops = parse_ident_list_brackets(input)?;
        Ok(Self { column, ops })
    }
}

impl Parse for PostgresTriggerDef {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let name = parse_ident_or_litstr(input)?;
        let content;
        braced!(content in input);

        let mut on = None;
        let mut timing = None;
        let mut events = None;
        let mut level = None;
        let mut condition = None;
        let mut function = None;
        let mut language = None;
        let mut columns = None;
        let mut body = None;

        while !content.is_empty() {
            let key: Ident = content.parse()?;
            content.parse::<Token![:]>()?;
            match key.to_string().as_str() {
                "on" => {
                    if on.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `on`"));
                    }
                    on = Some(parse_ident_or_litstr(&content)?);
                }
                "timing" => {
                    if timing.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `timing`"));
                    }
                    timing = Some(content.parse()?);
                }
                "events" => {
                    if events.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `events`"));
                    }
                    events = Some(parse_ident_list_brackets(&content)?);
                }
                "level" => {
                    if level.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `level`"));
                    }
                    level = Some(content.parse()?);
                }
                "condition" => {
                    if condition.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `condition`"));
                    }
                    condition = Some(content.parse()?);
                }
                "function" => {
                    if function.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `function`"));
                    }
                    function = Some(parse_ident_or_litstr(&content)?);
                }
                "language" => {
                    if language.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `language`"));
                    }
                    language = Some(content.parse()?);
                }
                "columns" => {
                    if columns.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `columns`"));
                    }
                    columns = Some(parse_ident_list_brackets(&content)?);
                }
                "body" => {
                    if body.is_some() {
                        return Err(syn::Error::new(key.span(), "duplicate `body`"));
                    }
                    body = Some(content.parse()?);
                }
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!("unknown trigger option `{other}`"),
                    ));
                }
            }

            if content.peek(Token![,]) {
                content.parse::<Token![,]>()?;
            }
        }

        Ok(Self {
            name,
            on,
            timing,
            events,
            level,
            condition,
            function,
            language,
            columns: columns.unwrap_or_default(),
            body,
        })
    }
}

fn parse_braced_list<T: Parse>(input: ParseStream<'_>) -> syn::Result<Vec<T>> {
    let content;
    braced!(content in input);
    let mut items = Vec::new();
    while !content.is_empty() {
        items.push(content.parse()?);
        if content.peek(Token![,]) {
            content.parse::<Token![,]>()?;
        }
    }
    Ok(items)
}

fn parse_bracketed_list<T: Parse>(input: ParseStream<'_>) -> syn::Result<Vec<T>> {
    let content;
    bracketed!(content in input);
    let mut items = Vec::new();
    while !content.is_empty() {
        items.push(content.parse()?);
        if content.peek(Token![,]) {
            content.parse::<Token![,]>()?;
        }
    }
    Ok(items)
}

impl ModelDef {
    fn parse_after_header(
        attrs: Vec<Attribute>,
        vis: Visibility,
        input: ParseStream<'_>,
    ) -> syn::Result<Self> {
        let (shape, name, table_name) = if input.peek(kw::table) {
            input.parse::<kw::table>()?;
            let name: Ident = input.parse()?;
            let inner;
            parenthesized!(inner in input);
            let table_name: LitStr = inner.parse()?;
            if !inner.is_empty() {
                return Err(inner.error("unexpected token after table name"));
            }
            (ShapeKind::Table, name, Some(table_name))
        } else if input.peek(kw::subquery) {
            input.parse::<kw::subquery>()?;
            let name: Ident = input.parse()?;
            (ShapeKind::SubQuery, name, None)
        } else if input.peek(kw::fragment) {
            input.parse::<kw::fragment>()?;
            let name: Ident = input.parse()?;
            (ShapeKind::Fragment, name, None)
        } else {
            return Err(input.error("expected `type`, `table`, `subquery`, or `fragment`"));
        };

        let body;
        braced!(body in input);

        let mut columns = None;
        let mut primary_key = None;
        let mut write_guards = None;
        let mut created_at = None;
        let mut updated_at = None;
        let mut version = None;
        let mut tiebreaker = None;
        let mut permissions = None;
        let mut without = None;
        let mut sql = None;
        let mut foreign_keys = None;
        let mut unique = None;
        let mut indexes = None;
        let mut relations = None;
        let mut filters = None;
        let mut order = None;
        let mut postgres_triggers = None;
        let mut sqlite_triggers = None;

        while !body.is_empty() {
            let section: Ident = body.parse()?;
            body.parse::<Token![:]>()?;
            match section.to_string().as_str() {
                "columns" => {
                    if columns.is_some() {
                        return Err(syn::Error::new(
                            section.span(),
                            "duplicate `columns` section",
                        ));
                    }
                    columns = Some(parse_braced_list::<ColumnDef>(&body)?);
                }
                "primary_key" => {
                    if primary_key.is_some() {
                        return Err(syn::Error::new(section.span(), "duplicate `primary_key`"));
                    }
                    primary_key = Some(parse_key_expr(&body)?);
                }
                "write_guards" => {
                    if write_guards.is_some() {
                        return Err(syn::Error::new(section.span(), "duplicate `write_guards`"));
                    }
                    write_guards = Some(parse_key_expr(&body)?);
                }
                "created_at" => {
                    if created_at.is_some() {
                        return Err(syn::Error::new(section.span(), "duplicate `created_at`"));
                    }
                    created_at = Some(parse_role_target(&body)?);
                }
                "updated_at" => {
                    if updated_at.is_some() {
                        return Err(syn::Error::new(section.span(), "duplicate `updated_at`"));
                    }
                    updated_at = Some(parse_role_target(&body)?);
                }
                "version" => {
                    if version.is_some() {
                        return Err(syn::Error::new(section.span(), "duplicate `version`"));
                    }
                    version = Some(parse_role_target(&body)?);
                }
                "tiebreaker" => {
                    if tiebreaker.is_some() {
                        return Err(syn::Error::new(section.span(), "duplicate `tiebreaker`"));
                    }
                    tiebreaker = Some(parse_key_expr(&body)?);
                }
                "permissions" => {
                    if permissions.is_some() {
                        return Err(syn::Error::new(section.span(), "duplicate `permissions`"));
                    }
                    permissions = Some(parse_bracketed_list::<LitStr>(&body)?);
                }
                "without" => {
                    if without.is_some() {
                        return Err(syn::Error::new(section.span(), "duplicate `without`"));
                    }
                    without = Some(parse_bracketed_list::<Ident>(&body)?);
                }
                "sql" => {
                    if sql.is_some() {
                        return Err(syn::Error::new(section.span(), "duplicate `sql`"));
                    }
                    let inner;
                    braced!(inner in body);
                    sql = Some(parse_dialect_sql(&inner)?);
                }
                "foreign_keys" => {
                    if foreign_keys.is_some() {
                        return Err(syn::Error::new(section.span(), "duplicate `foreign_keys`"));
                    }
                    foreign_keys = Some(parse_braced_list::<ForeignKeyDef>(&body)?);
                }
                "unique" => {
                    if unique.is_some() {
                        return Err(syn::Error::new(section.span(), "duplicate `unique`"));
                    }
                    let inner;
                    bracketed!(inner in body);
                    let mut items = Vec::new();
                    while !inner.is_empty() {
                        items.push(parse_ident_list_parens(&inner)?);
                        if inner.peek(Token![,]) {
                            inner.parse::<Token![,]>()?;
                        }
                    }
                    unique = Some(items);
                }
                "indexes" => {
                    if indexes.is_some() {
                        return Err(syn::Error::new(section.span(), "duplicate `indexes`"));
                    }
                    indexes = Some(parse_bracketed_list::<IndexDef>(&body)?);
                }
                "relations" => {
                    if relations.is_some() {
                        return Err(syn::Error::new(section.span(), "duplicate `relations`"));
                    }
                    relations = Some(parse_braced_list::<RelationDef>(&body)?);
                }
                "filters" => {
                    if filters.is_some() {
                        return Err(syn::Error::new(section.span(), "duplicate `filters`"));
                    }
                    filters = Some(parse_braced_list::<FilterDef>(&body)?);
                }
                "order" => {
                    if order.is_some() {
                        return Err(syn::Error::new(section.span(), "duplicate `order`"));
                    }
                    order = Some(parse_bracketed_list::<Ident>(&body)?);
                }
                "postgres_triggers" => {
                    if postgres_triggers.is_some() {
                        return Err(syn::Error::new(
                            section.span(),
                            "duplicate `postgres_triggers`",
                        ));
                    }
                    postgres_triggers = Some(parse_braced_list::<PostgresTriggerDef>(&body)?);
                }
                "sqlite_triggers" => {
                    if sqlite_triggers.is_some() {
                        return Err(syn::Error::new(
                            section.span(),
                            "duplicate `sqlite_triggers`",
                        ));
                    }
                    sqlite_triggers = Some(parse_braced_list::<SqliteTriggerDef>(&body)?);
                }
                other => {
                    return Err(syn::Error::new(
                        section.span(),
                        format!("unknown section `{other}`"),
                    ));
                }
            }

            if body.peek(Token![,]) {
                body.parse::<Token![,]>()?;
            }
        }

        let Some(columns) = columns else {
            return Err(syn::Error::new(
                name.span(),
                "missing required `columns:` section",
            ));
        };

        Ok(Self {
            attrs,
            vis,
            shape,
            name,
            table_name,
            sql,
            columns,
            primary_key,
            write_guards,
            created_at,
            updated_at,
            version,
            tiebreaker,
            permissions,
            without: without.unwrap_or_default(),
            foreign_keys: foreign_keys.unwrap_or_default(),
            unique: unique.unwrap_or_default(),
            indexes: indexes.unwrap_or_default(),
            relations: relations.unwrap_or_default(),
            filters: filters.unwrap_or_default(),
            order: order.unwrap_or_default(),
            postgres_triggers: postgres_triggers.unwrap_or_default(),
            sqlite_triggers: sqlite_triggers.unwrap_or_default(),
        })
    }
}

fn is_option_type(ty: &Type) -> bool {
    let Type::Path(path) = ty else {
        return false;
    };
    let Some(segment) = path.path.segments.last() else {
        return false;
    };
    segment.ident == "Option" && matches!(segment.arguments, syn::PathArguments::AngleBracketed(_))
}

fn has_serde_skip_serializing_if(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("serde")
            && attr
                .meta
                .require_list()
                .is_ok_and(|list| list.tokens.to_string().contains("skip_serializing_if"))
    })
}

fn unwrap_relation_type(ty: &Type) -> (Type, Ident) {
    if let Type::Path(path) = ty
        && let Some(segment) = path.path.segments.last()
        && let syn::PathArguments::AngleBracketed(args) = &segment.arguments
        && let Some(syn::GenericArgument::Type(inner)) = args
            .args
            .iter()
            .find(|arg| matches!(arg, syn::GenericArgument::Type(_)))
    {
        if segment.ident == "Option" {
            return (inner.clone(), Ident::new("optional_one", Span::call_site()));
        }
        if segment.ident == "Vec" {
            return (inner.clone(), Ident::new("many", Span::call_site()));
        }
    }
    (ty.clone(), Ident::new("one", Span::call_site()))
}

fn check_column_exists(
    col: &Ident,
    declared: &HashSet<String>,
    flattened: &HashSet<String>,
) -> syn::Result<()> {
    let name = col.to_string();
    if flattened.contains(&name) {
        return Err(syn::Error::new(
            col.span(),
            format!("column `{name}` is flattened and cannot be referenced here"),
        ));
    }
    if !declared.contains(&name) {
        return Err(syn::Error::new(
            col.span(),
            format!("unknown column `{name}`"),
        ));
    }
    Ok(())
}

fn build_derives(shape: ShapeKind, without: &[Ident]) -> syn::Result<Vec<TokenStream2>> {
    let mut entries = vec![
        ("Debug", quote!(Debug)),
        ("Clone", quote!(Clone)),
        ("PartialEq", quote!(PartialEq)),
        ("Eq", quote!(Eq)),
        ("Serialize", quote!(::serde::Serialize)),
        ("Deserialize", quote!(::serde::Deserialize)),
        ("Schema", quote!(::appframe::schema::Schema)),
        ("FromRow", quote!(::sqlx::FromRow)),
        ("DbModel", quote!(::appframe::db::DbModel)),
    ];
    if matches!(shape, ShapeKind::Table | ShapeKind::Fragment) {
        entries.extend([
            ("DbPatch", quote!(::appframe::db::DbPatch)),
            ("DbInsert", quote!(::appframe::db::DbInsert)),
            ("DbMerge", quote!(::appframe::db::DbMerge)),
        ]);
    }
    if shape == ShapeKind::Table {
        entries.push(("DbDelete", quote!(::appframe::db::DbDelete)));
    }
    entries.push(("DbQuery", quote!(::appframe::db::DbQuery)));

    for skip in without {
        let name = skip.to_string();
        let Some(pos) = entries.iter().position(|(key, _)| *key == name) else {
            return Err(syn::Error::new(
                skip.span(),
                format!("`{name}` is not in this shape's default derives"),
            ));
        };
        entries.remove(pos);
    }

    Ok(entries.into_iter().map(|(_, tokens)| tokens).collect())
}

fn trigger_ref_attr(name: &LitStr, on: Option<&LitStr>) -> TokenStream2 {
    match on {
        Some(table) => quote!(#[db(pg_trigger(name = #name, on = #table))]),
        None => quote!(#[db(pg_trigger = #name)]),
    }
}

fn expand_model(model: ModelDef) -> syn::Result<TokenStream2> {
    let mut scalar_cols = HashSet::new();
    let mut flattened_cols = HashSet::new();
    for col in &model.columns {
        let key = col.name.to_string();
        if col.flattened {
            flattened_cols.insert(key);
        } else {
            scalar_cols.insert(key);
        }
    }

    // Validate all column references before emitting tokens.
    if let Some(pk) = &model.primary_key {
        for col in pk {
            check_column_exists(col, &scalar_cols, &flattened_cols)?;
        }
    }
    if let Some(guards) = &model.write_guards {
        for col in guards {
            check_column_exists(col, &scalar_cols, &flattened_cols)?;
        }
    }
    for role in [&model.created_at, &model.updated_at, &model.version] {
        if let Some(RoleTarget::Column(col)) = role {
            check_column_exists(col, &scalar_cols, &flattened_cols)?;
        }
    }
    if let Some(tb) = &model.tiebreaker {
        for col in tb {
            check_column_exists(col, &scalar_cols, &flattened_cols)?;
        }
    }
    for fk in &model.foreign_keys {
        check_column_exists(&fk.column, &scalar_cols, &flattened_cols)?;
    }
    for group in &model.unique {
        for col in group {
            check_column_exists(col, &scalar_cols, &flattened_cols)?;
        }
    }
    for idx in &model.indexes {
        for col in &idx.columns {
            check_column_exists(col, &scalar_cols, &flattened_cols)?;
        }
    }
    for filter in &model.filters {
        check_column_exists(&filter.column, &scalar_cols, &flattened_cols)?;
    }
    for col in &model.order {
        check_column_exists(col, &scalar_cols, &flattened_cols)?;
    }
    for trig in &model.postgres_triggers {
        for col in &trig.columns {
            check_column_exists(col, &scalar_cols, &flattened_cols)?;
        }
    }

    let derives = build_derives(model.shape, &model.without)?;
    let mut struct_db_attrs: Vec<TokenStream2> = Vec::new();

    match model.shape {
        ShapeKind::Table => {
            if model.sql.is_some() {
                return Err(syn::Error::new(
                    model.name.span(),
                    "`sql:` is only valid on a `subquery`",
                ));
            }
            let table_name = model.table_name.as_ref().expect("table has name");
            struct_db_attrs.push(quote!(#[db(table = #table_name)]));
        }
        ShapeKind::SubQuery => {
            let Some([pg, sq]) = &model.sql else {
                return Err(syn::Error::new(
                    model.name.span(),
                    "subquery requires `sql: { postgres: ..., sqlite: ... }`",
                ));
            };
            struct_db_attrs.push(quote!(#[db(subquery(postgres = #pg, sqlite = #sq))]));
        }
        ShapeKind::Fragment => {
            if model.sql.is_some() {
                return Err(syn::Error::new(
                    model.name.span(),
                    "`sql:` is only valid on a `subquery`",
                ));
            }
            struct_db_attrs.push(quote!(#[db(fragment)]));
        }
    }

    if let Some(tb) = &model.tiebreaker {
        struct_db_attrs.push(quote!(#[db(tiebreaker = [#(#tb),*])]));
    }
    if let Some(perms) = &model.permissions {
        struct_db_attrs.push(quote!(#[db(query_permission(#(#perms),*))]));
    }

    for group in &model.unique {
        if group.len() > 1 {
            struct_db_attrs.push(quote!(#[db(unique(columns = [#(#group),*]))]));
        }
    }

    for idx in &model.indexes {
        let cols = &idx.columns;
        match &idx.name {
            Some(name) => {
                struct_db_attrs.push(quote!(#[db(index(columns = [#(#cols),*], name = #name))]))
            }
            None => struct_db_attrs.push(quote!(#[db(index(columns = [#(#cols),*]))])),
        }
    }

    for rel in &model.relations {
        let rel_name = LitStr::new(&rel.name.to_string(), rel.name.span());
        let (target, cardinality) = unwrap_relation_type(&rel.ty);
        let includable = rel.includable.map(|v| quote!(, includable = #v));
        match &rel.source {
            RelationSource::Keys {
                local_key,
                target_key,
            } => {
                struct_db_attrs.push(quote! {
                    #[db(relation(
                        name = #rel_name,
                        target = #target,
                        cardinality = #cardinality,
                        local_key = [#(#local_key),*],
                        target_key = [#(#target_key),*]
                        #includable
                    ))]
                });
            }
            RelationSource::Inverse(inverse_path) => {
                struct_db_attrs.push(quote! {
                    #[db(relation(
                        name = #rel_name,
                        target = #target,
                        cardinality = #cardinality,
                        inverse = #inverse_path
                        #includable
                    ))]
                });
            }
        }
    }

    for trig in &model.postgres_triggers {
        let name = &trig.name;
        if let Some(body) = &trig.body {
            let on_part = trig.on.as_ref().map(|t| quote!(on = #t,));
            let timing_part = trig.timing.as_ref().map(|t| quote!(timing = #t,));
            let events_part = trig.events.as_ref().map(|e| quote!(events(#(#e),*),));
            let level_part = trig.level.as_ref().map(|l| quote!(level = #l,));
            let cond_part = trig.condition.as_ref().map(|c| quote!(condition = #c,));
            let func_part = trig.function.as_ref().map(|f| quote!(function = #f,));
            let lang_part = trig.language.as_ref().map(|l| quote!(language = #l,));
            struct_db_attrs.push(quote! {
                #[db(pg_trigger(
                    name = #name,
                    #on_part
                    #timing_part
                    #events_part
                    #level_part
                    #cond_part
                    #func_part
                    #lang_part
                    body = #body
                ))]
            });
        } else if trig.columns.is_empty() {
            struct_db_attrs.push(trigger_ref_attr(name, trig.on.as_ref()));
        }
    }

    for trig in &model.sqlite_triggers {
        let name = &trig.name;
        let on_part = trig.on.as_ref().map(|t| quote!(on = #t,));
        let timing = &trig.timing;
        let events = &trig.events;
        let update_of_part = if trig.update_of.is_empty() {
            quote!()
        } else {
            let cols = &trig.update_of;
            quote!(update_of = [#(#cols),*],)
        };
        let cond_part = trig.condition.as_ref().map(|c| quote!(condition = #c,));
        let body = &trig.body;
        struct_db_attrs.push(quote! {
            #[db(sqlite_trigger(
                name = #name,
                #on_part
                timing = #timing,
                events(#(#events),*),
                #update_of_part
                #cond_part
                body = #body
            ))]
        });
    }

    // Resolve role column names, auto-inferring created_at/updated_at/version on tables.
    let resolve_inferred = |spec: &Option<RoleTarget>, default_name: &str| -> Option<String> {
        match spec {
            Some(RoleTarget::Column(ident)) => Some(ident.to_string()),
            Some(RoleTarget::None) => None,
            None if model.shape == ShapeKind::Table && scalar_cols.contains(default_name) => {
                Some(default_name.to_owned())
            }
            None => None,
        }
    };
    let created_at_col = resolve_inferred(&model.created_at, "created_at");
    let updated_at_col = resolve_inferred(&model.updated_at, "updated_at");
    let version_col = resolve_inferred(&model.version, "version");
    let pk_cols: HashSet<String> = model
        .primary_key
        .iter()
        .flatten()
        .map(ToString::to_string)
        .collect();
    let write_guard_cols: HashSet<String> = model
        .write_guards
        .iter()
        .flatten()
        .map(ToString::to_string)
        .collect();
    let single_uniques: HashSet<String> = model
        .unique
        .iter()
        .filter(|group| group.len() == 1)
        .map(|group| group[0].to_string())
        .collect();
    let order_cols: HashSet<String> = model.order.iter().map(ToString::to_string).collect();

    let mut fields_tokens = Vec::with_capacity(model.columns.len());
    for col in &model.columns {
        let col_name_str = col.name.to_string();
        let vis = match &col.vis {
            Visibility::Inherited => &model.vis,
            explicit => explicit,
        };
        let mut field_attrs: Vec<TokenStream2> = col.attrs.iter().map(|a| quote!(#a)).collect();

        if col.flattened {
            field_attrs.push(quote!(#[db(flatten)]));
        } else {
            if pk_cols.contains(&col_name_str) {
                field_attrs.push(quote!(#[db(primary_key)]));
            }
            if write_guard_cols.contains(&col_name_str) {
                field_attrs.push(quote!(#[db(write_guard)]));
            }
            if created_at_col.as_deref() == Some(col_name_str.as_str()) {
                field_attrs.push(quote!(#[db(created_at)]));
            }
            if updated_at_col.as_deref() == Some(col_name_str.as_str()) {
                field_attrs.push(quote!(#[db(updated_at)]));
            }
            if version_col.as_deref() == Some(col_name_str.as_str()) {
                field_attrs.push(quote!(#[db(version)]));
            }

            if let Some(storage) = &col.storage {
                field_attrs.push(quote!(#storage));
            }
            match &col.default {
                DefaultSpec::None => {}
                DefaultSpec::Inherit => field_attrs.push(quote!(#[db(pgdefault = inherit)])),
                DefaultSpec::Sql([pg, sq]) => {
                    field_attrs.push(quote!(#[db(default_sql(postgres = #pg, sqlite = #sq))]))
                }
                DefaultSpec::Virtual([pg, sq]) => {
                    field_attrs.push(quote!(#[db(generated(postgres = #pg, sqlite = #sq))]))
                }
                DefaultSpec::AutoIncrementByDefault => {
                    field_attrs.push(quote!(#[db(auto_increment = by_default)]))
                }
                DefaultSpec::AutoIncrementAlways => {
                    field_attrs.push(quote!(#[db(auto_increment = always)]))
                }
            }

            for filter in &model.filters {
                if filter.column == col.name {
                    let ops = &filter.ops;
                    field_attrs.push(quote!(#[db(query_ops(#(#ops),*))]));
                }
            }

            if order_cols.contains(&col_name_str) {
                field_attrs.push(quote!(#[db(orderable)]));
            }

            for trig in &model.postgres_triggers {
                if trig.columns.iter().any(|c| *c == col.name) {
                    field_attrs.push(trigger_ref_attr(&trig.name, trig.on.as_ref()));
                }
            }

            if single_uniques.contains(&col_name_str) {
                field_attrs.push(quote!(#[db(unique)]));
            }

            for fk in &model.foreign_keys {
                if fk.column == col.name {
                    let table = &fk.table;
                    let ref_col = &fk.ref_column;
                    let scope = fk.scope.as_ref().map(|s| quote!(, scope = #s));
                    let on_delete = fk.on_delete.as_ref().map(|d| quote!(, on_delete = #d));
                    let on_update = fk.on_update.as_ref().map(|u| quote!(, on_update = #u));
                    field_attrs.push(quote! {
                        #[db(foreign_key(table = #table, column = #ref_col #scope #on_delete #on_update))]
                    });
                }
            }

            if is_option_type(&col.ty) && !has_serde_skip_serializing_if(&col.attrs) {
                field_attrs.push(quote!(#[serde(skip_serializing_if = "Option::is_none")]));
            }
        }

        let name = &col.name;
        let ty = &col.ty;
        fields_tokens.push(quote! {
            #(#field_attrs)*
            #vis #name: #ty,
        });
    }

    let outer_attrs = &model.attrs;
    let vis = &model.vis;
    let name = &model.name;

    Ok(quote! {
        #(#outer_attrs)*
        #[derive(#(#derives),*)]
        #(#struct_db_attrs)*
        #vis struct #name {
            #(#fields_tokens)*
        }
    })
}

fn is_copy_type(ty: &Type) -> bool {
    let Type::Path(path) = ty else {
        return false;
    };
    let Some(segment) = path.path.segments.last() else {
        return false;
    };
    matches!(
        segment.ident.to_string().as_str(),
        "Uuid"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "bool"
    )
}

fn expand_type(def: TypeDef) -> TokenStream2 {
    let attrs = &def.attrs;
    let vis = &def.vis;
    let name = &def.name;
    let inner_ty = &def.inner_ty;
    let storage = &def.storage;
    let copy_derive = is_copy_type(inner_ty).then(|| quote!(Copy,));

    quote! {
        #(#attrs)*
        #[derive(
            Debug,
            Clone,
            #copy_derive
            PartialEq,
            Eq,
            Hash,
            ::serde::Serialize,
            ::serde::Deserialize,
            ::sqlx::Type,
            ::garde::Validate,
            ::appframe::db::DbType,
        )]
        #storage
        #[sqlx(transparent)]
        #vis struct #name(#[garde(skip)] #vis #inner_ty);
    }
}

pub(crate) fn expand(input: TokenStream2) -> syn::Result<TokenStream2> {
    let DslList(items) = syn::parse2(input)?;
    let mut output = TokenStream2::new();
    for item in items {
        match item {
            DslItem::Type(def) => output.extend(expand_type(def)),
            DslItem::Model(model) => output.extend(expand_model(model)?),
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    #[test]
    fn rejects_a_one_sided_column_default() {
        let err = super::expand(quote::quote! {
            table Sample("sample") {
                columns: { id: i64 as postgres("bigint" = "0") and sqlite("integer") }
                primary_key: id,
            }
        })
        .unwrap_err();
        assert!(err.to_string().contains("default for both"), "{err}");
    }

    #[test]
    fn rejects_shared_trigger_sections() {
        let err = super::expand(quote::quote! {
            table Sample("sample") {
                columns: { id: i64 as postgres("bigint") and sqlite("integer") }
                primary_key: id,
                triggers: {}
            }
        })
        .unwrap_err();
        assert!(
            err.to_string().contains("unknown section `triggers`"),
            "{err}"
        );
    }
}
