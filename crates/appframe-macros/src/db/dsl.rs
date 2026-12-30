use appframe_codegen::Operation;
use appframe_codegen::annotations::*;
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
    syn::custom_keyword!(readonly);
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
    Readonly,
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
    spec: TriggerSpec,
    columns: Vec<Ident>,
}

struct SqliteTriggerDef(SqliteTriggerInput);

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

        Ok(Self(
            TriggerSpec {
                name: Some(name),
                table: on,
                timing,
                events,
                update_of: Some(update_of.iter().map(plain_name).collect()),
                condition,
                body,
                ..Default::default()
            }
            .sqlite()?,
        ))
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
    checks: Vec<CheckAnnotation>,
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
                } else if input.peek(kw::readonly) {
                    input.parse::<kw::readonly>()?;
                    default = DefaultSpec::Readonly;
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

struct CheckDef(CheckAnnotation);

impl Parse for CheckDef {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let name = parse_ident_or_litstr(input)?;
        input.parse::<Token![:]>()?;
        let body;
        braced!(body in input);
        let expression = parse_dialect_sql(&body)?;
        for sql in &expression {
            if sql.value().trim().is_empty() {
                return Err(syn::Error::new(
                    sql.span(),
                    "`check` expression must not be empty",
                ));
            }
        }
        Ok(Self(CheckAnnotation {
            name: Some(name),
            expression: expression.map(|sql| sql.value()),
        }))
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
            spec: TriggerSpec {
                name: Some(name),
                table: on,
                timing,
                events,
                level,
                condition,
                function,
                language,
                body,
                ..Default::default()
            },
            columns: columns.unwrap_or_default(),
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
        let mut checks = None;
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
                "checks" => {
                    if checks.is_some() {
                        return Err(syn::Error::new(section.span(), "duplicate `checks`"));
                    }
                    checks = Some(parse_bracketed_list::<CheckDef>(&body)?);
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
            checks: checks
                .unwrap_or_default()
                .into_iter()
                .map(|check| check.0)
                .collect(),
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

fn unwrap_relation_type(ty: &Type) -> (Type, RelationCardinality) {
    if let Type::Path(path) = ty
        && let Some(segment) = path.path.segments.last()
        && let syn::PathArguments::AngleBracketed(args) = &segment.arguments
        && let Some(syn::GenericArgument::Type(inner)) = args
            .args
            .iter()
            .find(|arg| matches!(arg, syn::GenericArgument::Type(_)))
    {
        if segment.ident == "Option" {
            return (inner.clone(), RelationCardinality::OptionalOne);
        }
        if segment.ident == "Vec" {
            return (inner.clone(), RelationCardinality::Many);
        }
    }
    (ty.clone(), RelationCardinality::One)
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

fn build_derives(
    shape: ShapeKind,
    without: &[Ident],
) -> syn::Result<(Vec<TokenStream2>, Vec<Operation>)> {
    let mut entries = vec![
        ("Debug", quote!(Debug)),
        ("Clone", quote!(Clone)),
        ("PartialEq", quote!(PartialEq)),
        ("Eq", quote!(Eq)),
        ("Serialize", quote!(::serde::Serialize)),
        ("Deserialize", quote!(::serde::Deserialize)),
        ("Schema", quote!(::appframe::schema::Schema)),
        ("FromRow", quote!(::sqlx::FromRow)),
    ];
    let mut operations = vec![("DbModel", Operation::Model)];
    if matches!(shape, ShapeKind::Table | ShapeKind::Fragment) {
        operations.extend([
            ("DbPatch", Operation::Patch),
            ("DbInsert", Operation::Insert),
            ("DbMerge", Operation::Merge),
        ]);
    }
    if shape == ShapeKind::Table {
        operations.push(("DbDelete", Operation::Delete));
    }
    operations.push(("DbQuery", Operation::Query));

    for skip in without {
        let name = skip.to_string();
        if let Some(pos) = operations.iter().position(|(key, _)| *key == name) {
            operations.remove(pos);
            continue;
        }
        let Some(pos) = entries.iter().position(|(key, _)| *key == name) else {
            return Err(syn::Error::new(
                skip.span(),
                format!("`{name}` is not in this shape's default derives"),
            ));
        };
        entries.remove(pos);
    }

    Ok((
        entries.into_iter().map(|(_, tokens)| tokens).collect(),
        operations.into_iter().map(|(_, op)| op).collect(),
    ))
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

    let (derives, operations) = build_derives(model.shape, &model.without)?;
    let shape = match (model.shape, &model.sql) {
        (ShapeKind::Table, None) => Shape::Table(model.table_name.as_ref().unwrap().value()),
        (ShapeKind::Fragment, None) => Shape::Fragment,
        (ShapeKind::SubQuery, Some([pg, sq])) => Shape::SubQuery([pg.value(), sq.value()]),
        (ShapeKind::SubQuery, None) => {
            return Err(syn::Error::new(
                model.name.span(),
                "subquery requires `sql: { postgres: ..., sqlite: ... }`",
            ));
        }
        _ => {
            return Err(syn::Error::new(
                model.name.span(),
                "`sql:` is only valid on a `subquery`",
            ));
        }
    };
    let mut metadata = ModelInput {
        shape: Some(shape),
        checks: model.checks,
        ..Default::default()
    };
    let names = |ids: &[Ident]| ids.iter().map(plain_name).collect::<Vec<_>>();
    metadata.tiebreaker = model.tiebreaker.as_deref().map(names);
    if let Some(perms) = &model.permissions {
        if perms.is_empty() {
            return Err(syn::Error::new(
                model.name.span(),
                "`permissions` requires at least one permission",
            ));
        }
        for item in perms {
            add_permission(&mut metadata.query_permissions, item)?;
        }
    }
    for group in &model.unique {
        if group.len() > 1 {
            metadata.unique_keys.push(names(group));
        }
    }
    for idx in &model.indexes {
        metadata.indexes.push(IndexInput {
            columns: names(&idx.columns),
            name: idx.name.as_ref().map(LitStr::value),
            span: idx.columns[0].span(),
        });
    }
    for rel in &model.relations {
        let (target, cardinality) = unwrap_relation_type(&rel.ty);
        let Type::Path(target) = target else {
            return Err(syn::Error::new_spanned(
                target,
                "expected relation target type path",
            ));
        };
        let keys = match &rel.source {
            RelationSource::Keys {
                local_key,
                target_key,
            } => RelationKeys::Explicit {
                local_key: names(local_key),
                target_key: names(target_key),
            },
            RelationSource::Inverse(path) => RelationKeys::Inverse(path.clone()),
        };
        metadata.relations.push(RelationAnnotation {
            name: rel.name.to_string(),
            span: rel.name.span(),
            target,
            cardinality,
            keys,
            includable: rel.includable.unwrap_or(true),
        });
    }
    metadata.sqlite_triggers = model
        .sqlite_triggers
        .into_iter()
        .map(|trigger| trigger.0)
        .collect();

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

        let mut field = FieldAnnotations {
            flatten: col.flattened,
            ..Default::default()
        };
        if !col.flattened {
            if pk_cols.contains(&col_name_str) {
                field.roles.push(Role::PrimaryKey);
            }
            if write_guard_cols.contains(&col_name_str) {
                field.roles.push(Role::WriteGuard);
            }
            if created_at_col.as_deref() == Some(col_name_str.as_str()) {
                field.roles.push(Role::CreatedAt);
            }
            if updated_at_col.as_deref() == Some(col_name_str.as_str()) {
                field.roles.push(Role::UpdatedAt);
            }
            if version_col.as_deref() == Some(col_name_str.as_str()) {
                field.roles.push(Role::Version);
            }

            if let Some(storage) = &col.storage {
                field.pg_type = Some(storage.postgres.value());
                field.sqlite_type = Some(storage.sqlite.value());
                if let Some((pg, sq)) = &storage.defaults {
                    field.pg_default = Some(FieldDefault::Declared(pg.value()));
                    field.sqlite_default = Some(sq.clone());
                }
            }
            if field.pg_default.is_some()
                && matches!(col.default, DefaultSpec::Inherit | DefaultSpec::Sql(_))
            {
                return Err(syn::Error::new(col.name.span(), "duplicate column default"));
            }
            match &col.default {
                DefaultSpec::None => {}
                DefaultSpec::Readonly => field.readonly = true,
                DefaultSpec::Inherit => field.pg_default = Some(FieldDefault::Inherit),
                DefaultSpec::Sql([pg, sq]) => {
                    field.pg_default = Some(FieldDefault::Declared(pg.value()));
                    field.sqlite_default = Some(syn::parse_quote!(#sq));
                }
                DefaultSpec::Virtual([pg, sq]) => field.generated = Some([pg.value(), sq.value()]),
                DefaultSpec::AutoIncrementByDefault => {
                    field.auto_increment = Some(AutoIncrement::ByDefault)
                }
                DefaultSpec::AutoIncrementAlways => {
                    field.auto_increment = Some(AutoIncrement::Always)
                }
            }
            for filter in &model.filters {
                if filter.column == col.name {
                    for op in &filter.ops {
                        field.add_operator(&syn::Path::from(op.clone()))?;
                    }
                }
            }
            field.orderable = order_cols.contains(&col_name_str);

            for trig in &model.postgres_triggers {
                if trig.columns.contains(&col.name) {
                    field.triggers.push(
                        TriggerSpec {
                            name: trig.spec.name.clone(),
                            table: trig.spec.table.clone(),
                            ..Default::default()
                        }
                        .postgres()?,
                    );
                }
            }

            field.unique = single_uniques.contains(&col_name_str);
            for fk in &model.foreign_keys {
                if fk.column == col.name {
                    if field.foreign_key.is_some() {
                        return Err(syn::Error::new(col.name.span(), "duplicate `foreign_key`"));
                    }
                    field.foreign_key = Some(ForeignKeyAnnotation {
                        table: fk.table.value(),
                        column: fk.ref_column.value(),
                        scope: fk.scope.as_ref().map(LitStr::value),
                        on_delete: fk
                            .on_delete
                            .as_ref()
                            .map(parse_foreign_key_action)
                            .transpose()?
                            .unwrap_or(ForeignKeyAction::NoAction),
                        on_update: fk
                            .on_update
                            .as_ref()
                            .map(parse_foreign_key_action)
                            .transpose()?
                            .unwrap_or(ForeignKeyAction::NoAction),
                    });
                }
            }

            if is_option_type(&col.ty) && !has_serde_skip_serializing_if(&col.attrs) {
                field_attrs.push(quote!(#[serde(skip_serializing_if = "Option::is_none")]));
            }
        }

        metadata.fields.push(field);
        let name = &col.name;
        let ty = &col.ty;
        fields_tokens.push(quote! {
            #(#field_attrs)*
            #vis #name: #ty,
        });
    }

    for trig in model.postgres_triggers {
        let emit = trig.spec.body.is_some() || trig.columns.is_empty();
        let trigger = trig.spec.postgres()?;
        if emit {
            metadata.triggers.push(trigger);
        }
    }

    let outer_attrs = &model.attrs;
    let vis = &model.vis;
    let name = &model.name;

    let input = syn::parse_quote! {
        #(#outer_attrs)*
        #[derive(#(#derives),*)]
        #vis struct #name {
            #(#fields_tokens)*
        }
    };
    appframe_codegen::generate(input, metadata, &operations)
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
            ::appframe::db::DbType,
        )]
        #storage
        #[sqlx(transparent)]
        #vis struct #name(#vis #inner_ty);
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
    fn expands_selected_operations_without_database_derives() {
        let tokens = super::expand(quote::quote! {
            table Sample("sample") {
                columns: { id: i64 as postgres("bigint") and sqlite("integer") }
                primary_key: id,
                without: [DbPatch, DbMerge, DbDelete],
            }
        })
        .unwrap()
        .to_string();
        assert!(tokens.contains("struct SampleInsert") && tokens.contains("enum SampleColumn"));
        assert!(!tokens.contains("DbModel") && !tokens.contains("DbInsert"));
        assert!(
            !tokens.contains("SamplePatch")
                && !tokens.contains("SampleMerge")
                && !tokens.contains("SampleDelete")
        );
    }

    #[test]
    fn rejects_invalid_storage_before_emitting_the_model() {
        let err = super::expand(quote::quote! {
            table Sample("sample") {
                columns: { id: i64 as postgres("bigint" = "0") and sqlite("integer" = 0) }
                primary_key: id,
            }
        })
        .unwrap_err();
        assert!(
            err.to_string()
                .contains("SQLite default string or constant"),
            "{err}"
        );
    }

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
