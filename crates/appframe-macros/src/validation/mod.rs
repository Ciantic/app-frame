//! Proc-macro derives for `appframe::validation::Validate` and `appframe::validation::ValidateFields`.

use proc_macro2::Span;
use proc_macro2::TokenStream as TokenStream2;
use quote::format_ident;
use quote::quote;
use std::collections::BTreeSet;
use syn::Attribute;
use syn::Data;
use syn::DeriveInput;
use syn::Expr;
use syn::Field;
use syn::Fields;
use syn::GenericArgument;
use syn::GenericParam;
use syn::Ident;
use syn::LitStr;
use syn::Path;
use syn::PathArguments;
use syn::Result;
use syn::Token;
use syn::Type;
use syn::parse_quote;
use syn::spanned::Spanned;

#[derive(Default)]
struct ContainerAttrs {
    crate_path: Option<Path>,
    rename_all: Option<String>,
    custom: Vec<Path>,
}

struct PatternRule {
    regex: String,
    code: String,
    message: String,
}

#[derive(Default)]
struct FieldAttrs {
    rename: Option<String>,
    flatten: bool,
    skip: bool,
    dive: bool,
    email: bool,
    uuid: bool,
    uuidv7: bool,
    non_empty: bool,
    trimmed_non_empty: bool,
    finite: bool,
    min_len: Option<Expr>,
    max_len: Option<Expr>,
    min_val: Option<Expr>,
    max_val: Option<Expr>,
    patterns: Vec<PatternRule>,
    custom: Vec<Path>,
}

impl FieldAttrs {
    fn has_inline_rules(&self) -> bool {
        self.email
            || self.uuid
            || self.uuidv7
            || self.non_empty
            || self.trimmed_non_empty
            || self.finite
            || self.min_len.is_some()
            || self.max_len.is_some()
            || self.min_val.is_some()
            || self.max_val.is_some()
            || !self.patterns.is_empty()
            || !self.custom.is_empty()
    }
}

#[derive(Default)]
struct VariantAttrs {
    rename_all: Option<String>,
}

fn parse_container_attrs(attrs: &[Attribute]) -> Result<ContainerAttrs> {
    let mut out = ContainerAttrs::default();
    for attr in attrs {
        if attr.path().is_ident("serde") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("rename_all") && meta.input.peek(Token![=]) {
                    let lit: LitStr = meta.value()?.parse()?;
                    out.rename_all = Some(lit.value());
                } else {
                    crate::schema::consume_unknown_meta(&meta)?;
                }
                Ok(())
            })?;
        } else if attr.path().is_ident("validate") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("crate") {
                    let path: Path = meta.value()?.parse()?;
                    out.crate_path = Some(path);
                } else if meta.path.is_ident("custom") {
                    let path: Path = meta.value()?.parse()?;
                    out.custom.push(path);
                } else {
                    return Err(meta.error("unknown `#[validate(...)]` container attribute"));
                }
                Ok(())
            })?;
        }
    }
    Ok(out)
}

fn parse_pattern_meta(meta: &syn::meta::ParseNestedMeta<'_>) -> Result<PatternRule> {
    let content;
    syn::parenthesized!(content in meta.input);
    if content.peek(LitStr) {
        let regex: LitStr = content.parse()?;
        if !content.is_empty() {
            return Err(content.error("unexpected tokens after pattern string literal"));
        }
        return Ok(PatternRule {
            regex: regex.value(),
            code: "pattern".to_owned(),
            message: "does not match required pattern".to_owned(),
        });
    }

    let mut regex = None;
    let mut code = None;
    let mut message = None;
    while !content.is_empty() {
        let key: Ident = content.parse()?;
        content.parse::<Token![=]>()?;
        let val: LitStr = content.parse()?;
        match key.to_string().as_str() {
            "regex" => regex = Some(val.value()),
            "code" => code = Some(val.value()),
            "message" => message = Some(val.value()),
            _ => {
                return Err(syn::Error::new_spanned(
                    key,
                    "expected `regex`, `code`, or `message` inside `pattern(...)`",
                ));
            }
        }
        if content.peek(Token![,]) {
            content.parse::<Token![,]>()?;
        }
    }
    let Some(regex) = regex else {
        return Err(syn::Error::new(
            meta.path.span(),
            "`pattern(...)` requires a regex string or `regex = \"...\"`",
        ));
    };
    Ok(PatternRule {
        regex,
        code: code.unwrap_or_else(|| "pattern".to_owned()),
        message: message.unwrap_or_else(|| "does not match required pattern".to_owned()),
    })
}

fn parse_field_attrs(attrs: &[Attribute]) -> Result<FieldAttrs> {
    let mut out = FieldAttrs::default();
    for attr in attrs {
        if attr.path().is_ident("serde") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("rename") && meta.input.peek(Token![=]) {
                    let lit: LitStr = meta.value()?.parse()?;
                    out.rename = Some(lit.value());
                } else if meta.path.is_ident("flatten") {
                    out.flatten = true;
                } else {
                    crate::schema::consume_unknown_meta(&meta)?;
                }
                Ok(())
            })?;
        } else if attr.path().is_ident("validate") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("skip") {
                    out.skip = true;
                } else if meta.path.is_ident("dive") {
                    out.dive = true;
                } else if meta.path.is_ident("email") {
                    out.email = true;
                } else if meta.path.is_ident("uuid") {
                    out.uuid = true;
                } else if meta.path.is_ident("uuidv7") {
                    out.uuidv7 = true;
                } else if meta.path.is_ident("non_empty") {
                    out.non_empty = true;
                } else if meta.path.is_ident("trimmed_non_empty") {
                    out.trimmed_non_empty = true;
                } else if meta.path.is_ident("finite") {
                    out.finite = true;
                } else if meta.path.is_ident("length") {
                    meta.parse_nested_meta(|nested| {
                        if nested.path.is_ident("min") {
                            out.min_len = Some(nested.value()?.parse()?);
                        } else if nested.path.is_ident("max") {
                            out.max_len = Some(nested.value()?.parse()?);
                        } else {
                            return Err(
                                nested.error("expected `min` or `max` inside `length(...)`")
                            );
                        }
                        Ok(())
                    })?;
                } else if meta.path.is_ident("range") {
                    meta.parse_nested_meta(|nested| {
                        if nested.path.is_ident("min") {
                            out.min_val = Some(nested.value()?.parse()?);
                        } else if nested.path.is_ident("max") {
                            out.max_val = Some(nested.value()?.parse()?);
                        } else {
                            return Err(nested.error("expected `min` or `max` inside `range(...)`"));
                        }
                        Ok(())
                    })?;
                } else if meta.path.is_ident("pattern") {
                    out.patterns.push(parse_pattern_meta(&meta)?);
                } else if meta.path.is_ident("custom") {
                    let path: Path = meta.value()?.parse()?;
                    out.custom.push(path);
                } else {
                    return Err(meta.error("unknown `#[validate(...)]` field attribute"));
                }
                Ok(())
            })?;
        }
    }
    if out.skip && (out.dive || out.has_inline_rules()) {
        return Err(syn::Error::new(
            Span::call_site(),
            "`#[validate(skip)]` cannot be combined with other validation rules",
        ));
    }
    Ok(out)
}

fn parse_variant_attrs(attrs: &[Attribute]) -> Result<VariantAttrs> {
    let mut out = VariantAttrs::default();
    for attr in attrs {
        if attr.path().is_ident("serde") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("rename_all") && meta.input.peek(Token![=]) {
                    let lit: LitStr = meta.value()?.parse()?;
                    out.rename_all = Some(lit.value());
                } else {
                    crate::schema::consume_unknown_meta(&meta)?;
                }
                Ok(())
            })?;
        }
    }
    Ok(out)
}

fn unwrap_wrapper_kind<'a>(ty: &'a Type) -> Option<(&'static str, &'a Type)> {
    let Type::Path(tp) = ty else {
        return None;
    };
    if tp.qself.is_some() {
        return None;
    }
    let last = tp.path.segments.last()?;
    let kind = match last.ident.to_string().as_str() {
        "Option" => "Option",
        "Patch" => "Patch",
        _ => return None,
    };
    let PathArguments::AngleBracketed(args) = &last.arguments else {
        return None;
    };
    if args.args.len() != 1 {
        return None;
    }
    if let GenericArgument::Type(inner) = &args.args[0] {
        Some((kind, inner))
    } else {
        None
    }
}

fn collect_type_params(ty: &Type, all_params: &BTreeSet<String>, used: &mut BTreeSet<String>) {
    match ty {
        Type::Path(tp) => {
            if tp.qself.is_none()
                && tp.path.leading_colon.is_none()
                && tp.path.segments.len() == 1
                && matches!(tp.path.segments[0].arguments, PathArguments::None)
            {
                let name = tp.path.segments[0].ident.to_string();
                if all_params.contains(&name) {
                    used.insert(name);
                }
            }
            for seg in &tp.path.segments {
                if let PathArguments::AngleBracketed(args) = &seg.arguments {
                    for arg in &args.args {
                        if let GenericArgument::Type(inner) = arg {
                            collect_type_params(inner, all_params, used);
                        }
                    }
                }
            }
        }
        Type::Reference(r) => collect_type_params(&r.elem, all_params, used),
        Type::Slice(s) => collect_type_params(&s.elem, all_params, used),
        Type::Array(a) => collect_type_params(&a.elem, all_params, used),
        Type::Tuple(t) => {
            for elem in &t.elems {
                collect_type_params(elem, all_params, used);
            }
        }
        Type::Paren(p) => collect_type_params(&p.elem, all_params, used),
        Type::Group(g) => collect_type_params(&g.elem, all_params, used),
        _ => {}
    }
}

fn build_inline_rules(attrs: &FieldAttrs, crate_path: &Path) -> Vec<TokenStream2> {
    let mut rules = Vec::new();
    if attrs.email {
        rules.push(quote!(#crate_path::rules::email(__v, ctx);));
    }
    if attrs.uuid {
        rules.push(quote!(#crate_path::rules::uuid(__v, ctx);));
    }
    if attrs.uuidv7 {
        rules.push(quote!(#crate_path::rules::uuidv7(__v, ctx);));
    }
    if attrs.non_empty {
        rules.push(quote!(#crate_path::rules::non_empty(__v, ctx);));
    }
    if attrs.trimmed_non_empty {
        rules.push(quote!(#crate_path::rules::trimmed_non_empty(__v, ctx);));
    }
    if attrs.finite {
        rules.push(quote!(#crate_path::rules::finite(__v, ctx);));
    }
    if let Some(min) = &attrs.min_len {
        rules.push(quote!(#crate_path::rules::min_length(__v, #min, ctx);));
    }
    if let Some(max) = &attrs.max_len {
        rules.push(quote!(#crate_path::rules::max_length(__v, #max, ctx);));
    }
    if let Some(min) = &attrs.min_val {
        rules.push(quote!(#crate_path::rules::min_value(__v, &(#min), ctx);));
    }
    if let Some(max) = &attrs.max_val {
        rules.push(quote!(#crate_path::rules::max_value(__v, &(#max), ctx);));
    }
    for pat in &attrs.patterns {
        let regex = &pat.regex;
        let code = &pat.code;
        let message = &pat.message;
        rules.push(quote! {{
            static __RE: ::std::sync::OnceLock<#crate_path::Regex> = ::std::sync::OnceLock::new();
            let __re = __RE.get_or_init(|| {
                #crate_path::Regex::new(#regex).expect("invalid validation regex")
            });
            #crate_path::rules::pattern(__v, __re, #code, #message, ctx);
        }});
    }
    for custom in &attrs.custom {
        rules.push(quote!(#custom(__v, ctx);));
    }
    rules
}

fn build_field_body(
    field: &Field,
    field_ref: &TokenStream2,
    attrs: &FieldAttrs,
    crate_path: &Path,
) -> TokenStream2 {
    let mut stmts = Vec::new();
    let inline = build_inline_rules(attrs, crate_path);
    if !inline.is_empty() {
        let wrapped = match unwrap_wrapper_kind(&field.ty) {
            Some(("Option", _)) => quote! {
                if let ::core::option::Option::Some(__v) = #field_ref {
                    #(#inline)*
                }
            },
            Some(("Patch", _)) => quote! {
                if let ::appframe::db::Patch::Set(__v) = #field_ref {
                    #(#inline)*
                }
            },
            _ => quote! {
                let __v = #field_ref;
                #(#inline)*
            },
        };
        stmts.push(wrapped);
    }

    let field_ty = &field.ty;
    if attrs.dive {
        stmts.push(quote! {
            <#field_ty as #crate_path::Validate>::validate_into(#field_ref, ctx);
        });
    } else {
        stmts.push(quote! {{
            #[allow(unused_imports)]
            use #crate_path::FallbackValidate as _;
            #[allow(unused_imports)]
            use #crate_path::HasValidate as _;
            (&&#crate_path::ValidateProbe(#field_ref)).probe_validate(ctx);
        }});
    }

    quote!(#(#stmts)*)
}

fn build_fields_stmts(
    fields: &Fields,
    rename_all: Option<&str>,
    is_enum_variant: bool,
    all_params: &BTreeSet<String>,
    used_params: &mut BTreeSet<String>,
    crate_path: &Path,
) -> Result<(Vec<TokenStream2>, Vec<Ident>)> {
    let mut stmts = Vec::new();
    let mut bindings = Vec::new();
    match fields {
        Fields::Named(named) => {
            for (idx, field) in named.named.iter().enumerate() {
                let attrs = parse_field_attrs(&field.attrs)?;
                let ident = field
                    .ident
                    .as_ref()
                    .ok_or_else(|| syn::Error::new_spanned(field, "expected named field"))?;
                let binding = format_ident!("__field_{idx}");
                if is_enum_variant {
                    bindings.push(binding.clone());
                }
                if attrs.skip {
                    continue;
                }
                collect_type_params(&field.ty, all_params, used_params);
                let field_ref = if is_enum_variant {
                    quote!(#binding)
                } else {
                    quote!(&self.#ident)
                };
                let body = build_field_body(field, &field_ref, &attrs, crate_path);
                if attrs.flatten {
                    stmts.push(body);
                } else {
                    let wire_name = match &attrs.rename {
                        Some(r) => r.clone(),
                        None => crate::schema::apply_rename_all(
                            &ident.to_string().trim_start_matches("r#"),
                            rename_all,
                        )?,
                    };
                    stmts.push(quote! {
                        ctx.with_field(#wire_name, |ctx| {
                            #body
                        });
                    });
                }
            }
        }
        Fields::Unnamed(unnamed) => {
            let transparent = unnamed.unnamed.len() == 1;
            for (idx, field) in unnamed.unnamed.iter().enumerate() {
                let attrs = parse_field_attrs(&field.attrs)?;
                let binding = format_ident!("__field_{idx}");
                if is_enum_variant {
                    bindings.push(binding.clone());
                }
                if attrs.skip {
                    continue;
                }
                collect_type_params(&field.ty, all_params, used_params);
                let index = syn::Index::from(idx);
                let field_ref = if is_enum_variant {
                    quote!(#binding)
                } else {
                    quote!(&self.#index)
                };
                let body = build_field_body(field, &field_ref, &attrs, crate_path);
                if transparent || attrs.flatten {
                    stmts.push(body);
                } else {
                    stmts.push(quote! {
                        ctx.with_index(#idx, |ctx| {
                            #body
                        });
                    });
                }
            }
        }
        Fields::Unit => {}
    }
    Ok((stmts, bindings))
}

pub(crate) fn expand(input: &DeriveInput, fields_only: bool) -> Result<TokenStream2> {
    let container = parse_container_attrs(&input.attrs)?;
    if fields_only && !container.custom.is_empty() {
        return Err(syn::Error::new_spanned(
            input,
            "`#[validate(custom = ...)]` on a container is only supported on `#[derive(Validate)]`",
        ));
    }

    let crate_path: Path = container
        .crate_path
        .clone()
        .unwrap_or_else(|| parse_quote!(::appframe::validation));
    let self_ident = &input.ident;

    let all_params: BTreeSet<String> = input
        .generics
        .params
        .iter()
        .filter_map(|p| match p {
            GenericParam::Type(tp) => Some(tp.ident.to_string()),
            _ => None,
        })
        .collect();
    let mut used_params = BTreeSet::new();

    let field_body = match &input.data {
        Data::Struct(data) => {
            let (stmts, _) = build_fields_stmts(
                &data.fields,
                container.rename_all.as_deref(),
                false,
                &all_params,
                &mut used_params,
                &crate_path,
            )?;
            quote!(#(#stmts)*)
        }
        Data::Enum(data) => {
            let mut arms = Vec::new();
            for variant in &data.variants {
                let vattrs = parse_variant_attrs(&variant.attrs)?;
                let vident = &variant.ident;
                let eff_rename = vattrs
                    .rename_all
                    .as_deref()
                    .or(container.rename_all.as_deref());
                let (stmts, bindings) = build_fields_stmts(
                    &variant.fields,
                    eff_rename,
                    true,
                    &all_params,
                    &mut used_params,
                    &crate_path,
                )?;
                let pat = match &variant.fields {
                    Fields::Unit => quote!(Self::#vident),
                    Fields::Unnamed(_) => quote!(Self::#vident(#(#bindings),*)),
                    Fields::Named(named) => {
                        let pairs = named.named.iter().zip(bindings.iter()).map(|(f, b)| {
                            let name = f.ident.as_ref().unwrap();
                            quote!(#name: #b)
                        });
                        quote!(Self::#vident { #(#pairs),* })
                    }
                };
                arms.push(quote! {
                    #pat => {
                        #(#stmts)*
                    }
                });
            }
            quote! {
                match self {
                    #(#arms)*
                }
            }
        }
        Data::Union(_) => {
            return Err(syn::Error::new_spanned(
                input,
                "`Validate` cannot be derived for unions",
            ));
        }
    };

    let mut generics = input.generics.clone();
    for tp in &input.generics.params {
        if let GenericParam::Type(tp) = tp
            && used_params.contains(&tp.ident.to_string())
        {
            let ident = &tp.ident;
            generics
                .make_where_clause()
                .predicates
                .push(parse_quote!(#ident: #crate_path::Validate));
        }
    }
    let (impl_generics, type_generics, where_clause) = generics.split_for_impl();

    if fields_only {
        Ok(quote! {
            #[automatically_derived]
            impl #impl_generics #crate_path::ValidateFields for #self_ident #type_generics #where_clause {
                #[allow(unused_variables)]
                fn validate_fields_into(&self, ctx: &mut #crate_path::ValidationContext<'_>) {
                    #field_body
                }
            }
        })
    } else {
        let custom_calls = container
            .custom
            .iter()
            .map(|path| quote!(#path(self, ctx);));
        Ok(quote! {
            #[automatically_derived]
            impl #impl_generics #crate_path::Validate for #self_ident #type_generics #where_clause {
                #[allow(unused_variables)]
                fn validate_into(&self, ctx: &mut #crate_path::ValidationContext<'_>) {
                    #field_body
                    #(#custom_calls)*
                }
            }
        })
    }
}
