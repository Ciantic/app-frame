use proc_macro2::Span;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::Attribute;
use syn::Data;
use syn::DeriveInput;
use syn::Expr;
use syn::ExprLit;
use syn::Field;
use syn::Fields;
use syn::GenericArgument;
use syn::GenericParam;
use syn::Ident;
use syn::Lit;
use syn::Meta;
use syn::Path;
use syn::PathArguments;
use syn::Result;
use syn::Token;
use syn::Type;
use syn::parse_quote;
use syn::spanned::Spanned;

#[derive(Default)]
struct ContainerAttrs {
    schema_name: Option<String>,
    serde_rename: Option<String>,
    rename_all: Option<String>,
    tag: Option<String>,
    content: Option<String>,
    untagged: bool,
    transparent: bool,
    inline: bool,
    brand: bool,
    crate_path: Option<Path>,
}

#[derive(Default)]
struct FieldAttrs {
    rename: Option<String>,
    skip: bool,
    default: bool,
    flatten: bool,
    skip_serializing_if: Option<String>,
    with_expr: Option<Expr>,
    schema_optional: bool,
    schema_nullable: bool,
    recursive: bool,
    val_email: bool,
    val_uuid: bool,
    val_uuidv7: bool,
    val_min: Option<i128>,
    val_max: Option<i128>,
    val_pattern: Option<String>,
}

#[derive(Default)]
struct VariantAttrs {
    rename: Option<String>,
    rename_all: Option<String>,
    skip: bool,
}

pub(crate) fn consume_unknown_meta(meta: &syn::meta::ParseNestedMeta<'_>) -> Result<()> {
    if meta.input.peek(Token![=]) {
        let _: Expr = meta.value()?.parse()?;
    } else if meta.input.peek(syn::token::Paren) {
        let content;
        syn::parenthesized!(content in meta.input);
        let _: TokenStream2 = content.parse()?;
    }
    Ok(())
}

fn parse_i128_expr(expr: &Expr) -> Result<i128> {
    match expr {
        Expr::Lit(ExprLit {
            lit: Lit::Int(lit), ..
        }) => lit.base10_parse(),
        Expr::Unary(syn::ExprUnary {
            op: syn::UnOp::Neg(_),
            expr: inner,
            ..
        }) => {
            if let Expr::Lit(ExprLit {
                lit: Lit::Int(lit), ..
            }) = &**inner
            {
                let v: i128 = lit.base10_parse()?;
                Ok(-v)
            } else {
                Err(syn::Error::new_spanned(expr, "expected integer literal"))
            }
        }
        _ => Err(syn::Error::new_spanned(expr, "expected integer literal")),
    }
}

fn extract_doc(attrs: &[Attribute]) -> Option<String> {
    let mut lines = Vec::new();
    for attr in attrs {
        if !attr.path().is_ident("doc") {
            continue;
        }
        if let Meta::NameValue(nv) = &attr.meta
            && let Expr::Lit(ExprLit {
                lit: Lit::Str(lit), ..
            }) = &nv.value
        {
            let val = lit.value();
            lines.push(val.strip_prefix(' ').unwrap_or(&val).to_owned());
        }
    }
    let joined = lines.join("\n").trim().to_owned();
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

pub(crate) fn apply_rename_all(name: &str, rule: Option<&str>) -> Result<String> {
    let Some(rule) = rule else {
        return Ok(name.to_owned());
    };
    let mut words: Vec<String> = Vec::new();
    for segment in name.split(['_', '-']).filter(|s| !s.is_empty()) {
        let chars: Vec<char> = segment.chars().collect();
        let mut start = 0;
        for i in 1..chars.len() {
            let prev = chars[i - 1];
            let curr = chars[i];
            let next_is_lower = chars.get(i + 1).is_some_and(|c| c.is_lowercase());
            let boundary = ((prev.is_lowercase() || prev.is_ascii_digit()) && curr.is_uppercase())
                || (prev.is_uppercase() && curr.is_uppercase() && next_is_lower);
            if boundary {
                words.push(chars[start..i].iter().collect());
                start = i;
            }
        }
        words.push(chars[start..].iter().collect());
    }
    if words.is_empty() {
        return Ok(name.to_owned());
    }
    let converted = match rule {
        "lowercase" => words.join("").to_lowercase(),
        "UPPERCASE" => words.join("").to_uppercase(),
        "snake_case" => words
            .iter()
            .map(|w| w.to_lowercase())
            .collect::<Vec<_>>()
            .join("_"),
        "SCREAMING_SNAKE_CASE" => words
            .iter()
            .map(|w| w.to_uppercase())
            .collect::<Vec<_>>()
            .join("_"),
        "kebab-case" => words
            .iter()
            .map(|w| w.to_lowercase())
            .collect::<Vec<_>>()
            .join("-"),
        "SCREAMING-KEBAB-CASE" => words
            .iter()
            .map(|w| w.to_uppercase())
            .collect::<Vec<_>>()
            .join("-"),
        "PascalCase" => words
            .iter()
            .map(|w| {
                let mut ch = w.chars();
                match ch.next() {
                    Some(first) => {
                        format!("{}{}", first.to_uppercase(), ch.as_str().to_lowercase())
                    }
                    None => String::new(),
                }
            })
            .collect::<String>(),
        "camelCase" => words
            .iter()
            .enumerate()
            .map(|(idx, w)| {
                if idx == 0 {
                    w.to_lowercase()
                } else {
                    let mut ch = w.chars();
                    match ch.next() {
                        Some(first) => {
                            format!("{}{}", first.to_uppercase(), ch.as_str().to_lowercase())
                        }
                        None => String::new(),
                    }
                }
            })
            .collect::<String>(),
        other => {
            return Err(syn::Error::new(
                Span::call_site(),
                format!("unsupported serde rename_all rule `{other}`"),
            ));
        }
    };
    Ok(converted)
}

fn parse_container_attrs(attrs: &[Attribute]) -> Result<ContainerAttrs> {
    let mut out = ContainerAttrs::default();
    for attr in attrs {
        if attr.path().is_ident("serde") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("rename") {
                    if meta.input.peek(Token![=]) {
                        let lit: syn::LitStr = meta.value()?.parse()?;
                        out.serde_rename = Some(lit.value());
                    } else {
                        consume_unknown_meta(&meta)?;
                    }
                } else if meta.path.is_ident("rename_all") {
                    if meta.input.peek(Token![=]) {
                        let lit: syn::LitStr = meta.value()?.parse()?;
                        out.rename_all = Some(lit.value());
                    } else {
                        consume_unknown_meta(&meta)?;
                    }
                } else if meta.path.is_ident("tag") {
                    let lit: syn::LitStr = meta.value()?.parse()?;
                    out.tag = Some(lit.value());
                } else if meta.path.is_ident("content") {
                    let lit: syn::LitStr = meta.value()?.parse()?;
                    out.content = Some(lit.value());
                } else if meta.path.is_ident("untagged") {
                    out.untagged = true;
                } else if meta.path.is_ident("transparent") {
                    out.transparent = true;
                } else {
                    consume_unknown_meta(&meta)?;
                }
                Ok(())
            })?;
        } else if attr.path().is_ident("schema") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("name") {
                    let lit: syn::LitStr = meta.value()?.parse()?;
                    out.schema_name = Some(lit.value());
                } else if meta.path.is_ident("inline") {
                    out.inline = true;
                } else if meta.path.is_ident("brand") {
                    out.brand = true;
                } else if meta.path.is_ident("crate") {
                    let path: Path = meta.value()?.parse()?;
                    out.crate_path = Some(path);
                } else {
                    return Err(meta.error("unknown `#[schema(...)]` container attribute"));
                }
                Ok(())
            })?;
        }
    }
    if out.untagged && (out.tag.is_some() || out.content.is_some()) {
        return Err(syn::Error::new(
            Span::call_site(),
            "`#[serde(untagged)]` cannot be combined with `tag` or `content`",
        ));
    }
    if out.content.is_some() && out.tag.is_none() {
        return Err(syn::Error::new(
            Span::call_site(),
            "`#[serde(content = ...)]` requires `#[serde(tag = ...)]`",
        ));
    }
    if out.brand && out.inline {
        return Err(syn::Error::new(
            Span::call_site(),
            "`#[schema(brand)]` cannot be combined with `#[schema(inline)]`",
        ));
    }
    Ok(out)
}

fn parse_field_attrs(attrs: &[Attribute]) -> Result<FieldAttrs> {
    let mut out = FieldAttrs::default();
    for attr in attrs {
        if attr.path().is_ident("serde") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("rename") {
                    if meta.input.peek(Token![=]) {
                        let lit: syn::LitStr = meta.value()?.parse()?;
                        out.rename = Some(lit.value());
                    } else {
                        consume_unknown_meta(&meta)?;
                    }
                } else if meta.path.is_ident("skip") || meta.path.is_ident("skip_serializing") {
                    out.skip = true;
                } else if meta.path.is_ident("default") {
                    out.default = true;
                    if meta.input.peek(Token![=]) {
                        let _: Expr = meta.value()?.parse()?;
                    }
                } else if meta.path.is_ident("flatten") {
                    out.flatten = true;
                } else if meta.path.is_ident("skip_serializing_if") {
                    let lit: syn::LitStr = meta.value()?.parse()?;
                    out.skip_serializing_if = Some(lit.value());
                } else {
                    consume_unknown_meta(&meta)?;
                }
                Ok(())
            })?;
        } else if attr.path().is_ident("validate") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("email") {
                    out.val_email = true;
                } else if meta.path.is_ident("uuid") {
                    out.val_uuid = true;
                } else if meta.path.is_ident("uuidv7") {
                    out.val_uuidv7 = true;
                } else if meta.path.is_ident("non_empty") || meta.path.is_ident("trimmed_non_empty")
                {
                    if out.val_min.is_none_or(|m| m < 1) {
                        out.val_min = Some(1);
                    }
                } else if meta.path.is_ident("length") || meta.path.is_ident("range") {
                    meta.parse_nested_meta(|nested| {
                        if nested.path.is_ident("min") {
                            let expr: Expr = nested.value()?.parse()?;
                            out.val_min = Some(parse_i128_expr(&expr)?);
                        } else if nested.path.is_ident("max") {
                            let expr: Expr = nested.value()?.parse()?;
                            out.val_max = Some(parse_i128_expr(&expr)?);
                        } else {
                            consume_unknown_meta(&nested)?;
                        }
                        Ok(())
                    })?;
                } else if meta.path.is_ident("pattern") {
                    let content;
                    syn::parenthesized!(content in meta.input);
                    if content.peek(syn::LitStr) {
                        let lit: syn::LitStr = content.parse()?;
                        out.val_pattern = Some(lit.value());
                    } else {
                        while !content.is_empty() {
                            let key: Ident = content.parse()?;
                            content.parse::<Token![=]>()?;
                            let val: syn::LitStr = content.parse()?;
                            if key == "regex" {
                                out.val_pattern = Some(val.value());
                            }
                            if content.peek(Token![,]) {
                                content.parse::<Token![,]>()?;
                            }
                        }
                    }
                } else {
                    consume_unknown_meta(&meta)?;
                }
                Ok(())
            })?;
        } else if attr.path().is_ident("schema") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("skip") {
                    out.skip = true;
                } else if meta.path.is_ident("with") {
                    let expr: Expr = meta.value()?.parse()?;
                    out.with_expr = Some(expr);
                } else if meta.path.is_ident("optional") {
                    out.schema_optional = true;
                } else if meta.path.is_ident("nullable") {
                    out.schema_nullable = true;
                } else if meta.path.is_ident("recursive") {
                    out.recursive = true;
                } else {
                    return Err(meta.error("unknown `#[schema(...)]` field attribute"));
                }
                Ok(())
            })?;
        }
    }
    Ok(out)
}

fn parse_variant_attrs(attrs: &[Attribute]) -> Result<VariantAttrs> {
    let mut out = VariantAttrs::default();
    for attr in attrs {
        if attr.path().is_ident("serde") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("rename") {
                    if meta.input.peek(Token![=]) {
                        let lit: syn::LitStr = meta.value()?.parse()?;
                        out.rename = Some(lit.value());
                    } else {
                        consume_unknown_meta(&meta)?;
                    }
                } else if meta.path.is_ident("rename_all") {
                    if meta.input.peek(Token![=]) {
                        let lit: syn::LitStr = meta.value()?.parse()?;
                        out.rename_all = Some(lit.value());
                    } else {
                        consume_unknown_meta(&meta)?;
                    }
                } else if meta.path.is_ident("skip") || meta.path.is_ident("skip_serializing") {
                    out.skip = true;
                } else {
                    consume_unknown_meta(&meta)?;
                }
                Ok(())
            })?;
        } else if attr.path().is_ident("schema") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("skip") {
                    out.skip = true;
                } else {
                    return Err(meta.error("unknown `#[schema(...)]` variant attribute"));
                }
                Ok(())
            })?;
        }
    }
    Ok(out)
}

fn unwrap_option_type(ty: &Type) -> Option<&Type> {
    let Type::Path(tp) = ty else {
        return None;
    };
    if tp.qself.is_some() {
        return None;
    }
    let last = tp.path.segments.last()?;
    if last.ident != "Option" {
        return None;
    }
    let PathArguments::AngleBracketed(args) = &last.arguments else {
        return None;
    };
    if args.args.len() != 1 {
        return None;
    }
    if let GenericArgument::Type(inner) = &args.args[0] {
        Some(inner)
    } else {
        None
    }
}

fn build_type_schema_expr(
    ty: &Type,
    recursive: bool,
    self_ident: &Ident,
    self_name_expr: &TokenStream2,
    crate_path: &Path,
) -> TokenStream2 {
    if recursive
        && let Type::Path(tp) = ty
        && tp.qself.is_none()
    {
        if let Some(last) = tp.path.segments.last() {
            if last.ident == *self_ident {
                return quote!(#crate_path::SchemaExpr::recursive_ref(#self_name_expr));
            }
            if matches!(
                last.ident.to_string().as_str(),
                "Box" | "Arc" | "Rc" | "Vec" | "Option"
            ) && let PathArguments::AngleBracketed(args) = &last.arguments
                && args.args.len() == 1
                && let GenericArgument::Type(inner) = &args.args[0]
            {
                let inner_expr =
                    build_type_schema_expr(inner, true, self_ident, self_name_expr, crate_path);
                return match last.ident.to_string().as_str() {
                    "Vec" => quote!(#crate_path::SchemaExpr::array(#inner_expr)),
                    "Option" => quote!(#crate_path::SchemaExpr::exact_optional(#inner_expr)),
                    _ => inner_expr,
                };
            }
        }
    }
    quote!(<#ty as #crate_path::Schema>::schema())
}

fn apply_validate_refinements(
    mut base: TokenStream2,
    attrs: &FieldAttrs,
    crate_path: &Path,
) -> TokenStream2 {
    if attrs.val_email {
        base = quote!(#crate_path::SchemaExpr::Email);
    } else if attrs.val_uuidv7 {
        base = quote!(#crate_path::SchemaExpr::UuidV7);
    } else if attrs.val_uuid {
        base = quote!(#crate_path::SchemaExpr::Uuid);
    }
    if let Some(min) = attrs.val_min {
        base = quote!(#crate_path::SchemaExpr::min(#base, #min));
    }
    if let Some(max) = attrs.val_max {
        base = quote!(#crate_path::SchemaExpr::max(#base, #max));
    }
    if let Some(pattern) = &attrs.val_pattern {
        base = quote!(#crate_path::SchemaExpr::regex(#base, #pattern, ""));
    }
    base
}

fn build_field_expr(
    field: &Field,
    rename_all: Option<&str>,
    self_ident: &Ident,
    self_name_expr: &TokenStream2,
    crate_path: &Path,
    fields_ident: &Ident,
    catchall_ident: &Ident,
) -> Result<Option<TokenStream2>> {
    let attrs = parse_field_attrs(&field.attrs)?;
    if attrs.skip {
        return Ok(None);
    }
    let ty = &field.ty;

    if attrs.flatten {
        let flat_expr = if let Some(with_expr) = &attrs.with_expr {
            quote!(#with_expr)
        } else {
            quote!(<#ty as #crate_path::Schema>::schema())
        };
        return Ok(Some(quote! {
            let __flat_schema = #flat_expr;
            if let #crate_path::SchemaExpr::Object {
                fields: __nested_fields,
                catchall: __nested_catchall,
            } = __flat_schema.unwrap_nominal().clone()
            {
                #fields_ident.extend(__nested_fields);
                if #catchall_ident.is_none() {
                    #catchall_ident = __nested_catchall;
                }
            }
        }));
    }

    let raw_name = field
        .ident
        .as_ref()
        .ok_or_else(|| syn::Error::new_spanned(field, "expected named field"))?
        .to_string();
    let wire_name = match &attrs.rename {
        Some(r) => r.clone(),
        None => apply_rename_all(&raw_name, rename_all)?,
    };

    if let Some(with_expr) = &attrs.with_expr {
        let mut expr = apply_validate_refinements(quote!(#with_expr), &attrs, crate_path);
        if attrs.schema_nullable {
            expr = quote!(#crate_path::SchemaExpr::nullable(#expr));
        }
        let optional = attrs.default || attrs.schema_optional;
        return Ok(Some(quote! {
            #fields_ident.push(#crate_path::SchemaField::new(#wire_name, #expr, #optional));
        }));
    }

    if let Some(inner_ty) = unwrap_option_type(ty) {
        let inner_base = build_type_schema_expr(
            inner_ty,
            attrs.recursive,
            self_ident,
            self_name_expr,
            crate_path,
        );
        let inner_expr = apply_validate_refinements(inner_base, &attrs, crate_path);
        let is_skip_none = attrs
            .skip_serializing_if
            .as_deref()
            .is_some_and(|p| p == "Option::is_none" || p.ends_with("::is_none"));
        let (field_expr, optional) = if attrs.schema_nullable {
            (
                quote!(#crate_path::SchemaExpr::nullable(#inner_expr)),
                attrs.default || attrs.schema_optional,
            )
        } else if is_skip_none || attrs.schema_optional {
            (
                quote!(#crate_path::SchemaExpr::exact_optional(#inner_expr)),
                false,
            )
        } else {
            (
                quote!(#crate_path::SchemaExpr::nullable(#inner_expr)),
                attrs.default,
            )
        };
        return Ok(Some(quote! {
            #fields_ident.push(#crate_path::SchemaField::new(#wire_name, #field_expr, #optional));
        }));
    }

    let base = build_type_schema_expr(ty, attrs.recursive, self_ident, self_name_expr, crate_path);
    let mut expr = apply_validate_refinements(base, &attrs, crate_path);
    if attrs.schema_nullable {
        expr = quote!(#crate_path::SchemaExpr::nullable(#expr));
    }
    let optional = attrs.default || attrs.schema_optional;
    Ok(Some(quote! {
        #fields_ident.push(#crate_path::SchemaField::new(#wire_name, #expr, #optional));
    }))
}

fn build_named_fields_obj(
    fields: &syn::FieldsNamed,
    rename_all: Option<&str>,
    self_ident: &Ident,
    self_name_expr: &TokenStream2,
    crate_path: &Path,
    extra_fields: Vec<TokenStream2>,
) -> Result<TokenStream2> {
    let fields_ident = Ident::new("__fields", Span::call_site());
    let catchall_ident = Ident::new("__catchall", Span::call_site());
    let mut stmts = extra_fields;
    for field in &fields.named {
        if let Some(stmt) = build_field_expr(
            field,
            rename_all,
            self_ident,
            self_name_expr,
            crate_path,
            &fields_ident,
            &catchall_ident,
        )? {
            stmts.push(stmt);
        }
    }
    Ok(quote! {{
        let mut #fields_ident: ::std::vec::Vec<#crate_path::SchemaField> = ::std::vec::Vec::new();
        let mut #catchall_ident: ::core::option::Option<::std::boxed::Box<#crate_path::SchemaExpr>> = ::core::option::Option::None;
        #(#stmts)*
        #crate_path::SchemaExpr::Object {
            fields: #fields_ident,
            catchall: #catchall_ident,
        }
    }})
}

fn build_tuple_item_expr(
    field: &Field,
    self_ident: &Ident,
    self_name_expr: &TokenStream2,
    crate_path: &Path,
) -> Result<TokenStream2> {
    let attrs = parse_field_attrs(&field.attrs)?;
    // A positional value cannot be omitted without shifting subsequent elements.
    let inner = unwrap_option_type(&field.ty).filter(|_| attrs.with_expr.is_none());
    let base = if let Some(with_expr) = &attrs.with_expr {
        quote!(#with_expr)
    } else {
        build_type_schema_expr(
            inner.unwrap_or(&field.ty),
            attrs.recursive,
            self_ident,
            self_name_expr,
            crate_path,
        )
    };
    let mut expr = apply_validate_refinements(base, &attrs, crate_path);
    if inner.is_some() || attrs.schema_nullable {
        expr = quote!(#crate_path::SchemaExpr::nullable(#expr));
    }
    Ok(expr)
}

pub(crate) fn expand(input: &DeriveInput) -> Result<TokenStream2> {
    let container = parse_container_attrs(&input.attrs)?;
    let crate_path: Path = container
        .crate_path
        .clone()
        .unwrap_or_else(|| parse_quote!(::appframe::schema));
    let self_ident = &input.ident;
    let doc = match extract_doc(&input.attrs) {
        Some(d) => quote!(::core::option::Option::Some(::std::string::String::from(#d))),
        None => quote!(::core::option::Option::None),
    };

    let type_params: Vec<&Ident> = input
        .generics
        .params
        .iter()
        .filter_map(|p| match p {
            GenericParam::Type(tp) => Some(&tp.ident),
            _ => None,
        })
        .collect();

    let mut generics = input.generics.clone();
    for tp in &type_params {
        generics
            .make_where_clause()
            .predicates
            .push(parse_quote!(#tp: #crate_path::Schema));
    }
    let (impl_generics, type_generics, where_clause) = generics.split_for_impl();

    let base_name = container
        .schema_name
        .clone()
        .or_else(|| container.serde_rename.clone())
        .unwrap_or_else(|| self_ident.to_string());

    let self_name_expr: TokenStream2 =
        if !type_params.is_empty() && !container.inline && container.schema_name.is_none() {
            let parts = type_params.iter().map(|tp| {
                quote! {
                    if let #crate_path::SchemaExpr::Named { name: __arg_name, .. } =
                        <#tp as #crate_path::Schema>::schema()
                    {
                        __name.push_str(&__arg_name);
                    }
                }
            });
            quote!({
                let mut __name = ::std::string::String::from(#base_name);
                #(#parts)*
                __name
            })
        } else {
            quote!(::std::string::String::from(#base_name))
        };

    let body_expr: TokenStream2 = match &input.data {
        Data::Struct(data) => {
            if container.brand {
                let Fields::Unnamed(fields) = &data.fields else {
                    return Err(syn::Error::new_spanned(
                        input,
                        "`#[schema(brand)]` is only supported on single-field tuple structs",
                    ));
                };
                if fields.unnamed.len() != 1 {
                    return Err(syn::Error::new_spanned(
                        input,
                        "`#[schema(brand)]` is only supported on single-field tuple structs",
                    ));
                }
                let inner = build_tuple_item_expr(
                    &fields.unnamed[0],
                    self_ident,
                    &self_name_expr,
                    &crate_path,
                )?;
                return Ok(quote! {
                    #[automatically_derived]
                    impl #impl_generics #crate_path::Schema for #self_ident #type_generics #where_clause {
                        fn schema() -> #crate_path::SchemaExpr {
                            #crate_path::SchemaExpr::brand_primitive(#self_name_expr, #inner)
                        }
                    }
                });
            }

            match &data.fields {
                Fields::Named(fields) => build_named_fields_obj(
                    fields,
                    container.rename_all.as_deref(),
                    self_ident,
                    &self_name_expr,
                    &crate_path,
                    Vec::new(),
                )?,
                Fields::Unnamed(fields) if fields.unnamed.len() == 1 => build_tuple_item_expr(
                    &fields.unnamed[0],
                    self_ident,
                    &self_name_expr,
                    &crate_path,
                )?,
                Fields::Unnamed(fields) => {
                    let mut elems = Vec::new();
                    for f in &fields.unnamed {
                        elems.push(build_tuple_item_expr(
                            f,
                            self_ident,
                            &self_name_expr,
                            &crate_path,
                        )?);
                    }
                    quote!(#crate_path::SchemaExpr::Tuple(::std::vec![#(#elems),*]))
                }
                Fields::Unit => quote!(#crate_path::SchemaExpr::Null),
            }
        }
        Data::Enum(data) => {
            if container.brand {
                return Err(syn::Error::new_spanned(
                    input,
                    "`#[schema(brand)]` is not supported on enums",
                ));
            }
            let mut active_variants = Vec::new();
            for v in &data.variants {
                let vattrs = parse_variant_attrs(&v.attrs)?;
                if !vattrs.skip {
                    active_variants.push((v, vattrs));
                }
            }
            if active_variants.is_empty() {
                return Err(syn::Error::new_spanned(
                    input,
                    "`Schema` cannot be derived for an enum with no serialized variants",
                ));
            }

            let all_unit = active_variants
                .iter()
                .all(|(v, _)| matches!(v.fields, Fields::Unit));

            if all_unit
                && container.tag.is_none()
                && container.content.is_none()
                && !container.untagged
            {
                let mut names = Vec::new();
                for (v, vattrs) in &active_variants {
                    let vname = match &vattrs.rename {
                        Some(r) => r.clone(),
                        None => {
                            apply_rename_all(&v.ident.to_string(), container.rename_all.as_deref())?
                        }
                    };
                    names.push(quote!(::std::string::String::from(#vname)));
                }
                quote!(#crate_path::SchemaExpr::Enum(::std::vec![#(#names),*]))
            } else if let Some(tag) = &container.tag
                && container.content.is_none()
            {
                // Internally tagged: #[serde(tag = "...")]
                let mut members = Vec::new();
                for (v, vattrs) in &active_variants {
                    let vname = match &vattrs.rename {
                        Some(r) => r.clone(),
                        None => {
                            apply_rename_all(&v.ident.to_string(), container.rename_all.as_deref())?
                        }
                    };
                    let tag_stmt = quote! {
                        __fields.push(#crate_path::SchemaField::new(
                            #tag,
                            #crate_path::SchemaExpr::Literal(::std::string::String::from(#vname)),
                            false,
                        ));
                    };
                    let member = match &v.fields {
                        Fields::Unit => quote! {
                            #crate_path::SchemaExpr::obj(
                                ::std::vec![#crate_path::SchemaField::new(
                                    #tag,
                                    #crate_path::SchemaExpr::Literal(::std::string::String::from(#vname)),
                                    false,
                                )],
                                ::core::option::Option::None,
                            )
                        },
                        Fields::Named(fields) => {
                            let eff_rename = vattrs
                                .rename_all
                                .as_deref()
                                .or(container.rename_all.as_deref());
                            build_named_fields_obj(
                                fields,
                                eff_rename,
                                self_ident,
                                &self_name_expr,
                                &crate_path,
                                vec![tag_stmt],
                            )?
                        }
                        Fields::Unnamed(fields) if fields.unnamed.len() == 1 => {
                            let inner = build_tuple_item_expr(
                                &fields.unnamed[0],
                                self_ident,
                                &self_name_expr,
                                &crate_path,
                            )?;
                            quote! {{
                                let mut __fields = ::std::vec::Vec::new();
                                let mut __catchall = ::core::option::Option::None;
                                #tag_stmt
                                let __inner_schema = #inner;
                                if let #crate_path::SchemaExpr::Object {
                                    fields: __nested_fields,
                                    catchall: __nested_catchall,
                                } = __inner_schema.unwrap_nominal().clone()
                                {
                                    __fields.extend(__nested_fields);
                                    __catchall = __nested_catchall;
                                }
                                #crate_path::SchemaExpr::Object {
                                    fields: __fields,
                                    catchall: __catchall,
                                }
                            }}
                        }
                        Fields::Unnamed(_) => {
                            return Err(syn::Error::new(
                                v.span(),
                                "internally tagged enum tuple variants may only have a single \
                                 field",
                            ));
                        }
                    };
                    members.push(member);
                }
                quote! {
                    #crate_path::SchemaExpr::DiscriminatedUnion {
                        discriminator: ::std::string::String::from(#tag),
                        members: ::std::vec![#(#members),*],
                    }
                }
            } else if let (Some(tag), Some(content)) = (&container.tag, &container.content) {
                // Adjacently tagged: #[serde(tag = "...", content = "...")]
                let mut members = Vec::new();
                for (v, vattrs) in &active_variants {
                    let vname = match &vattrs.rename {
                        Some(r) => r.clone(),
                        None => {
                            apply_rename_all(&v.ident.to_string(), container.rename_all.as_deref())?
                        }
                    };
                    let tag_field = quote! {
                        #crate_path::SchemaField::new(
                            #tag,
                            #crate_path::SchemaExpr::Literal(::std::string::String::from(#vname)),
                            false,
                        )
                    };
                    let payload_opt = match &v.fields {
                        Fields::Unit => None,
                        Fields::Unnamed(fields) if fields.unnamed.len() == 1 => {
                            Some(build_tuple_item_expr(
                                &fields.unnamed[0],
                                self_ident,
                                &self_name_expr,
                                &crate_path,
                            )?)
                        }
                        Fields::Unnamed(fields) => {
                            let mut elems = Vec::new();
                            for f in &fields.unnamed {
                                elems.push(build_tuple_item_expr(
                                    f,
                                    self_ident,
                                    &self_name_expr,
                                    &crate_path,
                                )?);
                            }
                            Some(quote!(#crate_path::SchemaExpr::Tuple(::std::vec![#(#elems),*])))
                        }
                        Fields::Named(fields) => {
                            let eff_rename = vattrs
                                .rename_all
                                .as_deref()
                                .or(container.rename_all.as_deref());
                            Some(build_named_fields_obj(
                                fields,
                                eff_rename,
                                self_ident,
                                &self_name_expr,
                                &crate_path,
                                Vec::new(),
                            )?)
                        }
                    };
                    let member = match payload_opt {
                        None => quote! {
                            #crate_path::SchemaExpr::obj(
                                ::std::vec![#tag_field],
                                ::core::option::Option::None,
                            )
                        },
                        Some(payload) => quote! {
                            #crate_path::SchemaExpr::obj(
                                ::std::vec![
                                    #tag_field,
                                    #crate_path::SchemaField::new(#content, #payload, false),
                                ],
                                ::core::option::Option::None,
                            )
                        },
                    };
                    members.push(member);
                }
                quote! {
                    #crate_path::SchemaExpr::DiscriminatedUnion {
                        discriminator: ::std::string::String::from(#tag),
                        members: ::std::vec![#(#members),*],
                    }
                }
            } else if container.untagged {
                // Untagged: #[serde(untagged)]
                let mut members = Vec::new();
                for (v, vattrs) in &active_variants {
                    let member = match &v.fields {
                        Fields::Unit => quote!(#crate_path::SchemaExpr::Null),
                        Fields::Unnamed(fields) if fields.unnamed.len() == 1 => {
                            build_tuple_item_expr(
                                &fields.unnamed[0],
                                self_ident,
                                &self_name_expr,
                                &crate_path,
                            )?
                        }
                        Fields::Unnamed(fields) => {
                            let mut elems = Vec::new();
                            for f in &fields.unnamed {
                                elems.push(build_tuple_item_expr(
                                    f,
                                    self_ident,
                                    &self_name_expr,
                                    &crate_path,
                                )?);
                            }
                            quote!(#crate_path::SchemaExpr::Tuple(::std::vec![#(#elems),*]))
                        }
                        Fields::Named(fields) => {
                            let eff_rename = vattrs
                                .rename_all
                                .as_deref()
                                .or(container.rename_all.as_deref());
                            build_named_fields_obj(
                                fields,
                                eff_rename,
                                self_ident,
                                &self_name_expr,
                                &crate_path,
                                Vec::new(),
                            )?
                        }
                    };
                    members.push(member);
                }
                quote!(#crate_path::SchemaExpr::Union(::std::vec![#(#members),*]))
            } else {
                // Externally tagged data enum
                let mut members = Vec::new();
                for (v, vattrs) in &active_variants {
                    let vname = match &vattrs.rename {
                        Some(r) => r.clone(),
                        None => {
                            apply_rename_all(&v.ident.to_string(), container.rename_all.as_deref())?
                        }
                    };
                    let member = match &v.fields {
                        Fields::Unit => {
                            quote!(#crate_path::SchemaExpr::Literal(::std::string::String::from(#vname)))
                        }
                        Fields::Unnamed(fields) if fields.unnamed.len() == 1 => {
                            let inner = build_tuple_item_expr(
                                &fields.unnamed[0],
                                self_ident,
                                &self_name_expr,
                                &crate_path,
                            )?;
                            quote! {
                                #crate_path::SchemaExpr::obj(
                                    ::std::vec![#crate_path::SchemaField::new(#vname, #inner, false)],
                                    ::core::option::Option::None,
                                )
                            }
                        }
                        Fields::Unnamed(fields) => {
                            let mut elems = Vec::new();
                            for f in &fields.unnamed {
                                elems.push(build_tuple_item_expr(
                                    f,
                                    self_ident,
                                    &self_name_expr,
                                    &crate_path,
                                )?);
                            }
                            let tuple =
                                quote!(#crate_path::SchemaExpr::Tuple(::std::vec![#(#elems),*]));
                            quote! {
                                #crate_path::SchemaExpr::obj(
                                    ::std::vec![#crate_path::SchemaField::new(#vname, #tuple, false)],
                                    ::core::option::Option::None,
                                )
                            }
                        }
                        Fields::Named(fields) => {
                            let eff_rename = vattrs
                                .rename_all
                                .as_deref()
                                .or(container.rename_all.as_deref());
                            let inner_obj = build_named_fields_obj(
                                fields,
                                eff_rename,
                                self_ident,
                                &self_name_expr,
                                &crate_path,
                                Vec::new(),
                            )?;
                            quote! {
                                #crate_path::SchemaExpr::obj(
                                    ::std::vec![#crate_path::SchemaField::new(#vname, #inner_obj, false)],
                                    ::core::option::Option::None,
                                )
                            }
                        }
                    };
                    members.push(member);
                }
                quote!(#crate_path::SchemaExpr::Union(::std::vec![#(#members),*]))
            }
        }
        Data::Union(_) => {
            return Err(syn::Error::new_spanned(
                input,
                "`Schema` cannot be derived for unions",
            ));
        }
    };

    let final_expr = if container.inline {
        body_expr
    } else {
        quote!(#crate_path::SchemaExpr::named(#self_name_expr, #body_expr, #doc))
    };

    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics #crate_path::Schema for #self_ident #type_generics #where_clause {
            fn schema() -> #crate_path::SchemaExpr {
                #final_expr
            }
        }
    })
}
