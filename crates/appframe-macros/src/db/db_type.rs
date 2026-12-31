use super::annotations;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::DeriveInput;

pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let annotations = annotations::parse_type(input)?;
    let name = &input.ident;
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();
    let pg_type = &annotations.pg_type;
    let sqlite_type = &annotations.sqlite_type;
    let default_sql = match (&annotations.pg_default, &annotations.sqlite_default) {
        (Some(pg), Some(sq)) => quote!(
            ::core::option::Option::Some(::appframe::db::DialectSql { postgres: #pg, sqlite: #sq })
        ),
        _ => quote!(::core::option::Option::None),
    };
    let schema_impl = expand_type_schema(input, &annotations);
    let codec_impl = super::codec::expand(input).unwrap_or_else(|_| quote!());

    Ok(syn::parse_quote! {
        #[automatically_derived]
        impl #impl_generics ::appframe::db::DbType for #name #type_generics #where_clause {
            const SQL_TYPE: ::appframe::db::DialectSql = ::appframe::db::DialectSql {
                postgres: #pg_type,
                sqlite: #sqlite_type,
            };
            const DEFAULT_SQL: ::core::option::Option<::appframe::db::DialectSql> = #default_sql;
        }

        #codec_impl
        #schema_impl
    })
}

fn sqlite_default_is_uuidv7(expr: Option<&syn::Expr>) -> bool {
    matches!(
        expr,
        Some(syn::Expr::Path(path))
            if path
                .path
                .segments
                .last()
                .is_some_and(|segment| segment.ident == "SQLITE_UUIDV7_EXPR")
    )
}

pub(crate) fn branded_field(input: &DeriveInput) -> Option<&syn::Field> {
    let syn::Data::Struct(data) = &input.data else {
        return None;
    };
    let syn::Fields::Unnamed(fields) = &data.fields else {
        return None;
    };
    if fields.unnamed.len() != 1 || !input.generics.params.is_empty() {
        return None;
    }
    fields.unnamed.first()
}

fn expand_type_schema(
    input: &DeriveInput,
    annotations: &annotations::TypeAnnotations,
) -> TokenStream2 {
    let Some(field) = branded_field(input) else {
        return quote!();
    };
    let inner_ty = &field.ty;
    let name = &input.ident;
    let is_uuidv7 = (annotations.pg_default.as_deref() == Some("uuidv7()")
        || sqlite_default_is_uuidv7(annotations.sqlite_default.as_ref()))
        && matches!(
            inner_ty,
            syn::Type::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == "Uuid")
        );

    let mut is_email = false;
    let mut is_uuid = false;
    let mut is_uuidv7_attr = false;
    let mut min_val: Option<i128> = None;
    let mut max_val: Option<i128> = None;
    let mut pattern: Option<String> = None;
    for attr in &field.attrs {
        if !attr.path().is_ident("validate") {
            continue;
        }
        let _ = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("email") {
                is_email = true;
            } else if meta.path.is_ident("uuidv7") {
                is_uuidv7_attr = true;
            } else if meta.path.is_ident("uuid") {
                is_uuid = true;
            } else if meta.path.is_ident("non_empty") || meta.path.is_ident("trimmed_non_empty") {
                if min_val.is_none_or(|m| m < 1) {
                    min_val = Some(1);
                }
            } else if meta.path.is_ident("length") || meta.path.is_ident("range") {
                let _ = meta.parse_nested_meta(|nested| {
                    if nested.path.is_ident("min") {
                        let expr: syn::Expr = nested.value()?.parse()?;
                        if let Ok(v) = parse_i128_lit(&expr) {
                            min_val = Some(v);
                        }
                    } else if nested.path.is_ident("max") {
                        let expr: syn::Expr = nested.value()?.parse()?;
                        if let Ok(v) = parse_i128_lit(&expr) {
                            max_val = Some(v);
                        }
                    }
                    Ok(())
                });
            } else if meta.path.is_ident("pattern") {
                let content;
                syn::parenthesized!(content in meta.input);
                if content.peek(syn::LitStr) {
                    let lit: syn::LitStr = content.parse()?;
                    pattern = Some(lit.value());
                } else {
                    while !content.is_empty() {
                        let key: syn::Ident = content.parse()?;
                        content.parse::<syn::Token![=]>()?;
                        let val: syn::LitStr = content.parse()?;
                        if key == "regex" {
                            pattern = Some(val.value());
                        }
                        if content.peek(syn::Token![,]) {
                            content.parse::<syn::Token![,]>()?;
                        }
                    }
                }
            } else {
                let _ = crate::schema::consume_unknown_meta(&meta);
            }
            Ok(())
        });
    }

    let mut base = if is_uuidv7 || is_uuidv7_attr {
        quote!(::appframe::schema::SchemaExpr::UuidV7)
    } else if is_uuid {
        quote!(::appframe::schema::SchemaExpr::Uuid)
    } else if is_email {
        quote!(::appframe::schema::SchemaExpr::Email)
    } else {
        quote!({
            #[allow(unused_imports)]
            use ::appframe::schema::FallbackSchema as _;
            #[allow(unused_imports)]
            use ::appframe::schema::HasSchema as _;
            (&&::appframe::schema::SchemaProbe::<#inner_ty>::new()).probe_schema()
        })
    };

    if let Some(min) = min_val {
        base = quote!(::appframe::schema::SchemaExpr::min(#base, #min));
    }
    if let Some(max) = max_val {
        base = quote!(::appframe::schema::SchemaExpr::max(#base, #max));
    }
    if let Some(pat) = pattern {
        base = quote!(::appframe::schema::SchemaExpr::regex(#base, #pat, ""));
    }

    quote! {
        #[automatically_derived]
        impl ::appframe::schema::Schema for #name {
            fn schema() -> ::appframe::schema::SchemaExpr {
                ::appframe::schema::SchemaExpr::brand_primitive(::core::stringify!(#name), #base)
            }
        }
    }
}

fn parse_i128_lit(expr: &syn::Expr) -> syn::Result<i128> {
    match expr {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Int(lit),
            ..
        }) => lit.base10_parse(),
        syn::Expr::Unary(syn::ExprUnary {
            op: syn::UnOp::Neg(_),
            expr: inner,
            ..
        }) => {
            if let syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Int(lit),
                ..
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
