//! Derive of `appframe::db::QueryProjection<Model>` for static typed DTO projections.

use proc_macro2::TokenStream;
use quote::format_ident;
use quote::quote;
use syn::Data;
use syn::DeriveInput;
use syn::Fields;
use syn::Path;
use syn::Type;
use syn::spanned::Spanned;

enum ProjField<'a> {
    Scalar {
        ident: &'a syn::Ident,
        col_name: String,
        ty: &'a Type,
    },
    Relation {
        ident: &'a syn::Ident,
        rel_path: Path,
        kind: RelKind,
        child_dto: Type,
    },
}

enum RelKind {
    One,
    OptionalOne,
    Many,
}

pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new(
            input.span(),
            "`DbProjection` can only be derived for structs",
        ));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(syn::Error::new(
            data.fields.span(),
            "`DbProjection` requires named fields",
        ));
    };

    let mut model_path: Option<Path> = None;
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("db")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("model") {
                let path: Path = meta.value()?.parse()?;
                if model_path.replace(path).is_some() {
                    return Err(meta.error("duplicate `model`"));
                }
                Ok(())
            } else {
                Err(meta.error("unknown struct attribute; `DbProjection` expects `model = ...`"))
            }
        })?;
    }

    let Some(model) = model_path else {
        return Err(syn::Error::new(
            input.span(),
            "missing `#[db(model = ...)]` on `DbProjection` struct",
        ));
    };

    let mut parsed_fields = Vec::new();
    for field in &fields.named {
        let ident = field.ident.as_ref().expect("named field");
        let mut rel_path: Option<Path> = None;
        for attr in field.attrs.iter().filter(|a| a.path().is_ident("db")) {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("relation") {
                    let path: Path = meta.value()?.parse()?;
                    if rel_path.replace(path).is_some() {
                        return Err(meta.error("duplicate `relation`"));
                    }
                    Ok(())
                } else {
                    Err(meta
                        .error("unknown field attribute; `DbProjection` expects `relation = ...`"))
                }
            })?;
        }

        if let Some(rel_path) = rel_path {
            let (kind, child_dto) = if let Some(inner) = unwrap_single_arg(&field.ty, "Option") {
                (RelKind::OptionalOne, inner.clone())
            } else if let Some(inner) = unwrap_single_arg(&field.ty, "Vec") {
                (RelKind::Many, inner.clone())
            } else {
                (RelKind::One, field.ty.clone())
            };
            parsed_fields.push(ProjField::Relation {
                ident,
                rel_path,
                kind,
                child_dto,
            });
        } else {
            let col_name = ident.to_string().trim_start_matches("r#").to_owned();
            parsed_fields.push(ProjField::Scalar {
                ident,
                col_name,
                ty: &field.ty,
            });
        }
    }

    let dto_name = &input.ident;
    let mut select_cols = Vec::new();
    let mut field_checks = Vec::new();
    let mut scalar_decodes = Vec::new();
    let mut ctor_fields = Vec::new();
    let mut rel_names = Vec::new();
    let mut rel_local_keys = Vec::new();
    let mut rel_assertions = Vec::new();
    let mut rel_plans = Vec::new();
    let mut rel_loads = Vec::new();

    for (idx, pf) in parsed_fields.iter().enumerate() {
        match pf {
            ProjField::Scalar {
                ident,
                col_name,
                ty,
            } => {
                select_cols.push(col_name.clone());
                field_checks.push(quote! {
                    let _: &#ty = &_model.#ident;
                });
                scalar_decodes.push(quote! {
                    let #ident: #ty = <#ty as ::appframe::db::DbCodec>::decode_db(&row, #col_name)?;
                });
                ctor_fields.push(quote!(#ident));
            }
            ProjField::Relation {
                ident,
                rel_path,
                kind,
                child_dto,
            } => {
                let batch_var = format_ident!("_rel_batch_{idx}");
                let (expected_card, loader_fn) = match kind {
                    RelKind::One => (
                        quote!(::appframe::db::Cardinality::One),
                        quote!(::appframe::db::query::projection::load_projection_one),
                    ),
                    RelKind::OptionalOne => (
                        quote!(::appframe::db::Cardinality::OptionalOne),
                        quote!(::appframe::db::query::projection::load_projection_opt_one),
                    ),
                    RelKind::Many => (
                        quote!(::appframe::db::Cardinality::Many),
                        quote!(::appframe::db::query::projection::load_projection_many),
                    ),
                };

                rel_assertions.push(quote! {
                    const _: () = assert!(
                        matches!(#rel_path.cardinality, #expected_card),
                        "DTO relation field type does not match relation cardinality",
                    );
                });
                rel_names.push(quote!(#rel_path.name));
                rel_local_keys.push(quote! {
                    for &key in #rel_path.local_key {
                        if !cols.contains(&key) {
                            cols.push(key);
                        }
                    }
                });
                rel_plans.push(quote! {
                    plans.extend(
                        ::appframe::db::query::projection::plan_projection_relation::<#model, _, #child_dto, _>(
                            dialect,
                            limits,
                            depth,
                            parent_path,
                            #rel_path,
                            child_includes,
                        )?,
                    );
                });
                rel_loads.push(quote! {
                    let mut #batch_var = #loader_fn::<#model, _, #child_dto>(
                        &pool,
                        limits,
                        depth,
                        #rel_path,
                        &parent_rows,
                        &child_includes,
                    )
                    .await?
                    .into_iter();
                });
                ctor_fields.push(quote! {
                    #ident: #batch_var.next().expect("aligned relation batch")
                });
            }
        }
    }

    Ok(quote! {
        #[automatically_derived]
        impl ::appframe::db::QueryProjection<#model> for #dto_name {
            fn select_cols() -> &'static [&'static str] {
                &[#(#select_cols),*]
            }

            fn extra_join_cols() -> &'static [&'static str] {
                static EXTRA: ::std::sync::OnceLock<::std::vec::Vec<&'static str>> =
                    ::std::sync::OnceLock::new();
                EXTRA.get_or_init(|| {
                    let mut cols: ::std::vec::Vec<&'static str> = ::std::vec::Vec::new();
                    #(#rel_local_keys)*
                    cols
                })
            }

            fn relation_names() -> &'static [&'static str] {
                static NAMES: ::std::sync::OnceLock<::std::vec::Vec<&'static str>> =
                    ::std::sync::OnceLock::new();
                NAMES.get_or_init(|| vec![#(#rel_names),*])
            }

            fn plan_includes<D: ::appframe::db::QueryDialect + ?::core::marker::Sized>(
                dialect: &D,
                limits: &::appframe::db::QueryLimits,
                depth: usize,
                parent_path: &[::std::string::String],
                child_includes: &::appframe::db::indexmap::IndexMap<
                    ::std::string::String,
                    ::appframe::db::query::RawInclude,
                >,
            ) -> ::core::result::Result<
                ::std::vec::Vec<::appframe::db::PlannedChildQuery>,
                ::appframe::db::query::Error,
            > {
                #(#rel_assertions)*
                let _ = (dialect, limits, depth, parent_path, child_includes);
                let mut plans: ::std::vec::Vec<::appframe::db::PlannedChildQuery> =
                    ::std::vec::Vec::new();
                #(#rel_plans)*
                ::core::result::Result::Ok(plans)
            }

            fn load_rows(
                pool: ::appframe::db::AnyDb,
                limits: ::appframe::db::QueryLimits,
                depth: usize,
                parent_rows: ::std::vec::Vec<::appframe::db::DbRow>,
                child_includes: ::appframe::db::indexmap::IndexMap<
                    ::std::string::String,
                    ::appframe::db::query::RawInclude,
                >,
            ) -> ::appframe::db::query::plan::BoxFuture<
                'static,
                ::core::result::Result<::std::vec::Vec<Self>, ::appframe::db::query::Error>,
            > {
                let _ = (&pool, &limits, depth, &child_includes);
                fn _check_fields(_model: &#model) {
                    #(#field_checks)*
                }

                ::std::boxed::Box::pin(async move {
                    #(#rel_loads)*
                    let mut out = ::std::vec::Vec::with_capacity(parent_rows.len());
                    for row in parent_rows {
                        #(#scalar_decodes)*
                        out.push(Self {
                            #(#ctor_fields),*
                        });
                    }
                    ::core::result::Result::Ok(out)
                })
            }
        }
    })
}

fn unwrap_single_arg<'a>(ty: &'a Type, wrapper: &str) -> Option<&'a Type> {
    let Type::Path(path) = ty else {
        return None;
    };
    let segment = path.path.segments.last()?;
    if segment.ident != wrapper {
        return None;
    }
    let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
        return None;
    };
    args.args.iter().find_map(|arg| match arg {
        syn::GenericArgument::Type(inner) => Some(inner),
        _ => None,
    })
}
