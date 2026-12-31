//! `#[payload(...)]` attribute macro: derives payload traits, sets serde's crate path, and omits `None` fields.

use crate::schema::consume_unknown_meta;
use proc_macro2::TokenStream;
use quote::quote;
use std::collections::HashSet;
use syn::Attribute;
use syn::Data;
use syn::DeriveInput;
use syn::Fields;
use syn::GenericArgument;
use syn::Ident;
use syn::LitStr;
use syn::Path;
use syn::PathArguments;
use syn::Result;
use syn::Token;
use syn::Type;
use syn::ext::IdentExt;
use syn::parse::Parser;
use syn::parse_quote;
use syn::punctuated::Punctuated;

pub(crate) fn expand(args: TokenStream, mut input: DeriveInput) -> Result<TokenStream> {
    let mut omitted = HashSet::new();
    syn::meta::parser(|meta| {
        if !meta.path.is_ident("skip") {
            return Err(meta.error("expected `skip(...)`"));
        }
        if !omitted.is_empty() {
            return Err(meta.error("repeated `skip(...)` clause"));
        }
        let content;
        syn::parenthesized!(content in meta.input);
        let names = Punctuated::<Ident, Token![,]>::parse_terminated(&content)?;
        if names.is_empty() {
            return Err(meta.error("expected at least one trait in `skip(...)`"));
        }
        for name in names {
            let key = name.to_string();
            if !matches!(key.as_str(), "Debug" | "Clone" | "PartialEq" | "Eq") {
                return Err(syn::Error::new_spanned(
                    name,
                    "only Debug, Clone, PartialEq and Eq can be skipped",
                ));
            }
            if key == "PartialEq" {
                omitted.insert("Eq".to_owned());
            }
            omitted.insert(key);
        }
        Ok(())
    })
    .parse2(args)?;

    let mut has_serde_crate = false;

    for attr in &input.attrs {
        if attr.path().is_ident("derive") {
            let paths = attr.parse_args_with(Punctuated::<Path, Token![,]>::parse_terminated)?;
            for path in paths {
                if let Some(last) = path.segments.last() {
                    omitted.insert(last.ident.unraw().to_string());
                }
            }
        } else if attr.path().is_ident("serde") {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("crate") {
                    let _: LitStr = meta.value()?.parse()?;
                    has_serde_crate = true;
                } else {
                    consume_unknown_meta(&meta)?;
                }
                Ok(())
            })?;
        }
    }

    if omitted.contains("DbType") && crate::db::db_type::branded_field(&input).is_some() {
        omitted.insert("Schema".to_owned());
    }

    let candidates: [Path; 7] = [
        parse_quote!(Debug),
        parse_quote!(Clone),
        parse_quote!(PartialEq),
        parse_quote!(Eq),
        parse_quote!(::appframe::serde::Serialize),
        parse_quote!(::appframe::serde::Deserialize),
        parse_quote!(::appframe::schema::Schema),
    ];
    let generated_derives: Vec<_> = candidates
        .into_iter()
        .filter(|path| !omitted.contains(&path.segments.last().unwrap().ident.to_string()))
        .collect();

    match &mut input.data {
        Data::Struct(data_struct) => {
            if let Fields::Named(fields) = &mut data_struct.fields {
                add_skip_none_attrs(&mut fields.named)?;
            }
        }
        Data::Enum(data_enum) => {
            for variant in &mut data_enum.variants {
                if let Fields::Named(fields) = &mut variant.fields {
                    add_skip_none_attrs(&mut fields.named)?;
                }
            }
        }
        Data::Union(data) => {
            return Err(syn::Error::new_spanned(
                data.union_token,
                "`#[payload]` requires a struct or enum",
            ));
        }
    }

    if !generated_derives.is_empty() {
        let derive_attr: Attribute = parse_quote!(#[derive(#(#generated_derives),*)]);
        input.attrs.insert(0, derive_attr);
    }

    if !has_serde_crate {
        let crate_attr: Attribute = parse_quote!(#[serde(crate = "::appframe::serde")]);
        input.attrs.push(crate_attr);
    }

    Ok(quote!(#input))
}

fn add_skip_none_attrs(fields: &mut Punctuated<syn::Field, Token![,]>) -> Result<()> {
    for field in fields.iter_mut() {
        if !is_option_type(&field.ty) {
            continue;
        }
        let mut opt_out = false;
        for attr in &field.attrs {
            if !attr.path().is_ident("serde") {
                continue;
            }
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("skip")
                    || meta.path.is_ident("skip_serializing")
                    || meta.path.is_ident("flatten")
                {
                    opt_out = true;
                } else if meta.path.is_ident("skip_serializing_if")
                    || meta.path.is_ident("serialize_with")
                    || meta.path.is_ident("with")
                {
                    let _: LitStr = meta.value()?.parse()?;
                    opt_out = true;
                } else {
                    consume_unknown_meta(&meta)?;
                }
                Ok(())
            })?;
        }
        if !opt_out {
            field.attrs.push(
                parse_quote!(#[serde(skip_serializing_if = "::core::option::Option::is_none")]),
            );
        }
    }
    Ok(())
}

fn is_option_type(mut ty: &Type) -> bool {
    while let Type::Group(group) = ty {
        ty = &group.elem;
    }
    let Type::Path(tp) = ty else {
        return false;
    };
    if tp.qself.is_some() {
        return false;
    }
    let segments: Vec<_> = tp.path.segments.iter().collect();
    let last = match segments.as_slice() {
        [last] if tp.path.leading_colon.is_none() && last.ident == "Option" => last,
        [root, module, last]
            if (root.ident == "std" || root.ident == "core")
                && root.arguments.is_empty()
                && module.ident == "option"
                && module.arguments.is_empty()
                && last.ident == "Option" =>
        {
            last
        }
        _ => return false,
    };
    matches!(
        &last.arguments,
        PathArguments::AngleBracketed(args)
            if args.args.len() == 1 && matches!(args.args.first(), Some(GenericArgument::Type(_)))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_args() {
        let invalid_cases = [
            quote!(skip()),
            quote!(skip(Default)),
            quote!(skip(Serialize)),
            quote!(skip(Deserialize)),
            quote!(skip(Schema)),
            quote!(skip(Hash)),
            quote!(skip(Debug), skip(Clone)),
            quote!(skip(Debug) skip(Clone)),
            quote!(skip(std::fmt::Debug)),
            quote!(skip(Debug = true)),
            quote!(skip(Debug(x))),
            quote!(skip = Debug),
            quote!(skip),
            quote!(skip[Debug]),
            quote!(skip("Debug")),
            quote!(unknown),
            quote!(unknown(Debug)),
            quote!(skip(Debug), unknown),
            quote!(skip(Debug),, ),
        ];

        for args in invalid_cases {
            assert!(
                expand(
                    args.clone(),
                    parse_quote!(
                        struct Clip;
                    )
                )
                .is_err(),
                "{args}"
            );
        }
        assert!(expand(quote!(), parse_quote!(union Bits { bits: u32 })).is_err());
    }

    #[test]
    fn only_standard_derives_can_be_omitted() {
        let expanded = expand(
            quote!(skip(Debug, Clone, PartialEq,),),
            parse_quote!(
                enum Mode {
                    On,
                    Off,
                }
            ),
        )
        .unwrap();
        let item: DeriveInput = syn::parse2(expanded).unwrap();
        let expected: Attribute = parse_quote!(#[derive(::appframe::serde::Serialize, ::appframe::serde::Deserialize, ::appframe::schema::Schema)]);
        assert_eq!(item.attrs[0], expected);
    }

    #[test]
    fn serde_keys_are_distinguished_from_values() {
        let input: DeriveInput = parse_quote! {
            #[serde(rename = "crate")]
            struct Clip {
                #[serde(skip)]
                internal: Option<String>,
                #[serde(skip_serializing)]
                write_only: Option<String>,
                #[serde(with = "codec")]
                encoded: Option<String>,
                #[serde(flatten)]
                extra: Option<Metadata>,
                items: Vec<Option<String>>,
                other: custom::Option<String>,
                #[serde(rename = "skip_serializing_if", deserialize_with = "read")]
                caption: Option<String>,
            }
        };
        let expanded = expand(quote!(), input.clone()).unwrap();
        let item: DeriveInput = syn::parse2(expanded).unwrap();
        let serde_crate: Attribute = parse_quote!(#[serde(crate = "::appframe::serde")]);
        assert!(item.attrs.contains(&serde_crate));
        let (Data::Struct(before), Data::Struct(after)) = (input.data, item.data) else {
            unreachable!()
        };
        for (original, field) in before.fields.iter().zip(&after.fields) {
            if field.ident.as_ref().unwrap() == "caption" {
                let skip: Attribute =
                    parse_quote!(#[serde(skip_serializing_if = "::core::option::Option::is_none")]);
                assert!(field.attrs.contains(&skip));
            } else {
                assert_eq!(field, original);
            }
        }
    }
}
