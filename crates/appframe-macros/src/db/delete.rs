//! Derive of `<Model>Delete`, `Model::to_delete`, and `DeleteKey` for set-based hard deletes.

use super::annotations;
use super::annotations::Column;
use proc_macro2::TokenStream;
use quote::format_ident;
use quote::quote;
use syn::DeriveInput;
use syn::Ident;

pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let annotations = annotations::parse(input)?;

    match &annotations.shape {
        annotations::Shape::Table(_) => {}
        annotations::Shape::SubQuery(_) => {
            return Err(syn::Error::new_spanned(
                input,
                "`DbDelete` cannot be derived for a `#[db(subquery = \"...\")]` struct; a \
                 subquery is read-only",
            ));
        }
        annotations::Shape::Fragment => {
            return Err(syn::Error::new_spanned(
                input,
                "`DbDelete` cannot be derived for a `#[db(fragment)]` struct; a fragment has no \
                 table to delete from",
            ));
        }
    }

    let name = &input.ident;
    let visibility = &input.vis;
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();

    let pk_ident = format_ident!("{name}PK");
    let pktv_ident = format_ident!("{name}PKTV");
    let delete_ident = format_ident!("{name}Delete");

    let mut all_identity: Vec<(&Ident, TokenStream)> = Vec::new();
    for pk_field in &annotations.primary_key {
        all_identity.push((pk_field, column_pg_type(&annotations, pk_field)?));
    }
    if let Some(tenant_field) = &annotations.tenant
        && !annotations.primary_key.contains(tenant_field)
    {
        all_identity.push((tenant_field, column_pg_type(&annotations, tenant_field)?));
    }

    let pk_fields = &annotations.primary_key;
    let mut to_delete_fields: Vec<TokenStream> = all_identity
        .iter()
        .map(|(f, _)| quote!(#f: self.#f.clone()))
        .collect();
    if let Some(version_field) = &annotations.version {
        to_delete_fields.push(quote!(#version_field: self.#version_field.clone()));
    }

    let id_col_entries: Vec<TokenStream> = all_identity
        .iter()
        .map(|(f, pg_ty)| {
            let col = f.to_string().trim_start_matches("r#").to_owned();
            let lit = syn::LitStr::new(&col, f.span());
            quote!((#lit, #pg_ty))
        })
        .collect();

    let single_id_binds: Vec<TokenStream> = all_identity
        .iter()
        .map(|(f, _)| {
            quote! {
                ::appframe::db::batch::bind_single_value(&self.#f, args, values)?;
            }
        })
        .collect();

    let batch_id_arms: Vec<TokenStream> = all_identity
        .iter()
        .enumerate()
        .map(|(idx, (f, _))| {
            quote! {
                #idx => {
                    ::appframe::db::batch::bind_column_scalar(
                        entries.iter().map(|e| ::core::option::Option::Some(&e.#f)),
                        args,
                    )?;
                    values.push(::appframe::db::serde_json::Value::Null);
                    ::core::result::Result::Ok(())
                }
            }
        })
        .collect();

    let (single_ver_bind, batch_ver_bind) = match &annotations.version {
        Some(v) => (
            quote! {
                ::appframe::db::batch::bind_single_value(&self.#v, args, values)?;
                ::core::result::Result::Ok(true)
            },
            quote! {
                ::appframe::db::batch::bind_column_scalar(
                    entries.iter().map(|e| ::core::option::Option::Some(&e.#v)),
                    args,
                )?;
                values.push(::appframe::db::serde_json::Value::Null);
                ::core::result::Result::Ok(())
            },
        ),
        None => (
            quote!(::core::result::Result::Ok(false)),
            quote!(::core::result::Result::Ok(())),
        ),
    };

    let doc = format!("Delete token of [`{name}`], aliasing [`{pktv_ident}`].");

    Ok(quote! {
        #[doc = #doc]
        #[allow(dead_code)]
        #visibility type #delete_ident = #pktv_ident;

        #[automatically_derived]
        impl ::appframe::db::DeleteKey for #delete_ident {
            type Model = #name;
            type Key = #pk_ident;

            fn identity_columns() -> ::std::vec::Vec<(&'static str, &'static str)> {
                ::std::vec![#(#id_col_entries),*]
            }

            fn extract_key(&self) -> Self::Key {
                #pk_ident {
                    #(#pk_fields: self.#pk_fields.clone()),*
                }
            }

            fn key_from_model(model: &Self::Model) -> Self::Key {
                model.pk()
            }

            #[allow(unused_variables)]
            fn bind_single_identity(
                &self,
                args: &mut ::sqlx::postgres::PgArguments,
                values: &mut ::std::vec::Vec<::appframe::db::serde_json::Value>,
            ) -> ::core::result::Result<(), ::sqlx::Error> {
                #(#single_id_binds)*
                ::core::result::Result::Ok(())
            }

            #[allow(unused_variables)]
            fn bind_single_version(
                &self,
                args: &mut ::sqlx::postgres::PgArguments,
                values: &mut ::std::vec::Vec<::appframe::db::serde_json::Value>,
            ) -> ::core::result::Result<bool, ::sqlx::Error> {
                #single_ver_bind
            }

            #[allow(unused_variables)]
            fn bind_identity_column(
                entries: &[Self],
                col_idx: usize,
                args: &mut ::sqlx::postgres::PgArguments,
                values: &mut ::std::vec::Vec<::appframe::db::serde_json::Value>,
            ) -> ::core::result::Result<(), ::sqlx::Error> {
                match col_idx {
                    #(#batch_id_arms)*
                    _ => ::core::result::Result::Ok(()),
                }
            }

            #[allow(unused_variables)]
            fn bind_version_column(
                entries: &[Self],
                args: &mut ::sqlx::postgres::PgArguments,
                values: &mut ::std::vec::Vec<::appframe::db::serde_json::Value>,
            ) -> ::core::result::Result<(), ::sqlx::Error> {
                #batch_ver_bind
            }
        }

        #[automatically_derived]
        impl ::appframe::db::Deletable for #name {
            type DeleteKey = #delete_ident;
        }

        impl #impl_generics #name #type_generics #where_clause {
            #[doc = "Extracts the delete token for this row."]
            #[allow(dead_code)]
            pub fn to_delete(&self) -> #delete_ident {
                #delete_ident {
                    #(#to_delete_fields),*
                }
            }

            #[doc = "A transaction that hard-deletes the rows the given keys name."]
            pub fn delete(
                entries: impl ::core::iter::IntoIterator<Item = #delete_ident>,
            ) -> ::appframe::db::DeleteQuery<#delete_ident> {
                ::appframe::db::DeleteQuery::new(entries)
            }

            #[doc = "A transaction that hard-deletes a single row."]
            #[allow(dead_code)]
            pub fn delete_one(entry: #delete_ident) -> ::appframe::db::DeleteQuery<#delete_ident> {
                ::appframe::db::DeleteQuery::new(::core::iter::once(entry))
            }
        }
    })
}

fn column_pg_type(
    annotations: &annotations::Annotations,
    field: &Ident,
) -> syn::Result<TokenStream> {
    annotations
        .columns
        .iter()
        .find_map(|column| match column {
            Column::Scalar {
                name, ty, pg_type, ..
            } if name == field => {
                let underlying = annotations::underlying(ty);
                Some(match pg_type {
                    annotations::PgType::Declared(s) => quote!(#s),
                    annotations::PgType::Inherited => {
                        quote!(<#underlying as ::appframe::db::DbType>::PG_TYPE)
                    }
                })
            }
            _ => None,
        })
        .ok_or_else(|| {
            syn::Error::new_spanned(
                field,
                "a primary key or tenant column must be a scalar field",
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_a_subquery() {
        let input = syn::parse_str::<DeriveInput>(
            r#"
            #[db(subquery = "SELECT id FROM widget")]
            struct WidgetSummary {
                #[db(pgtype = "uuid")]
                id: Uuid,
            }
        "#,
        )
        .unwrap();

        let message = expand(&input).unwrap_err().to_string();

        assert!(message.contains("a subquery is read-only"), "{message}");
    }

    #[test]
    fn rejects_a_fragment() {
        let input = syn::parse_str::<DeriveInput>(
            r#"
            #[db(fragment)]
            struct Size {
                #[db(pgtype = "int4")]
                width: i32,
            }
        "#,
        )
        .unwrap();

        let message = expand(&input).unwrap_err().to_string();

        assert!(message.contains("a fragment has no table"), "{message}");
    }
}
