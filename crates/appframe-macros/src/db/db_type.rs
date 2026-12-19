use super::annotations;
use super::optional;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::DeriveInput;

pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let annotations = annotations::parse_type(input)?;
    let name = &input.ident;
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();
    let pg_type = &annotations.pg_type;
    let pg_default = optional(annotations.pg_default.as_deref());
    let sqlite_type = optional(annotations.sqlite_type.as_deref());
    let sqlite_default = match &annotations.sqlite_default {
        Some(sql) => quote!(::core::option::Option::Some(#sql)),
        None => quote!(::core::option::Option::None),
    };
    let schema_impl = expand_type_schema(input, &annotations);
    let codec_impl = super::codec::expand(input).unwrap_or_else(|_| quote!());

    Ok(syn::parse_quote! {
        #[automatically_derived]
        impl #impl_generics ::appframe::db::DbType for #name #type_generics #where_clause {
            const PG_TYPE: &'static str = #pg_type;
            const SQLITE_TYPE: ::core::option::Option<&'static str> = #sqlite_type;
            const PG_DEFAULT: ::core::option::Option<&'static str> = #pg_default;
            const SQLITE_DEFAULT: ::core::option::Option<&'static str> = #sqlite_default;
        }

        #codec_impl
        #schema_impl
    })
}

fn expand_type_schema(
    input: &DeriveInput,
    annotations: &annotations::TypeAnnotations,
) -> TokenStream2 {
    let syn::Data::Struct(data) = &input.data else {
        return quote!();
    };
    let syn::Fields::Unnamed(fields) = &data.fields else {
        return quote!();
    };
    if fields.unnamed.len() != 1 || !input.generics.params.is_empty() {
        return quote!();
    }
    let field = &fields.unnamed[0];
    let inner_ty = &field.ty;
    let name = &input.ident;
    let is_uuidv7 = annotations.pg_default.as_deref() == Some("uuidv7()")
        && matches!(
            inner_ty,
            syn::Type::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == "Uuid")
        );

    let mut is_email = false;
    let mut min_len: Option<i128> = None;
    let mut max_len: Option<i128> = None;
    for attr in &field.attrs {
        if !attr.path().is_ident("garde") {
            continue;
        }
        let _ = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("email") {
                is_email = true;
            } else if meta.path.is_ident("length") {
                let _ = meta.parse_nested_meta(|nested| {
                    if nested.path.is_ident("min") {
                        let lit: syn::LitInt = nested.value()?.parse()?;
                        min_len = lit.base10_parse().ok();
                    } else if nested.path.is_ident("max") {
                        let lit: syn::LitInt = nested.value()?.parse()?;
                        max_len = lit.base10_parse().ok();
                    }
                    Ok(())
                });
            }
            Ok(())
        });
    }

    let mut base = if is_uuidv7 {
        quote!(::appframe::schema::SchemaExpr::UuidV7)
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

    if let Some(min) = min_len {
        base = quote!(::appframe::schema::SchemaExpr::min(#base, #min));
    }
    if let Some(max) = max_len {
        base = quote!(::appframe::schema::SchemaExpr::max(#base, #max));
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
