//! Derive of `<Model>Delete`, `Model::to_delete`, and `DeleteKey` for set-based hard deletes.

use super::annotations;
use super::annotations::Column;
use proc_macro2::TokenStream;
use quote::format_ident;
use quote::quote;
use syn::DeriveInput;
use syn::Ident;

pub(crate) fn expand(
    input: &DeriveInput,
    annotations: &annotations::Annotations,
) -> syn::Result<TokenStream> {
    match &annotations.shape {
        annotations::Shape::Table(_) => {}
        annotations::Shape::SubQuery(_) => {
            return Err(syn::Error::new_spanned(
                input,
                "`DbDelete` cannot be derived for a `#[db(subquery(...))]` struct; a subquery is \
                 read-only",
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
    let pkv_ident = format_ident!("{name}PKV");
    let delete_ident = format_ident!("{name}Delete");

    let mut id_fields: Vec<&Ident> = Vec::new();
    for pk_field in &annotations.primary_key {
        let _ = column_info(annotations, pk_field)?;
        id_fields.push(pk_field);
    }
    let mut separate_write_guards: Vec<(&Ident, &syn::Type, bool)> = Vec::new();
    for wg_field in &annotations.write_guards {
        if !annotations.primary_key.contains(wg_field) {
            let (ty, nullable) = column_info(annotations, wg_field)?;
            separate_write_guards.push((wg_field, ty, nullable));
        }
    }

    let pk_fields = &annotations.primary_key;
    let mut to_delete_fields: Vec<TokenStream> = id_fields
        .iter()
        .map(|f| quote!(#f: self.#f.clone()))
        .collect();
    for (wg, _, nullable) in &separate_write_guards {
        if *nullable {
            to_delete_fields.push(quote!(#wg: self.#wg.clone()));
        } else {
            to_delete_fields.push(quote!(#wg: ::core::option::Option::Some(self.#wg.clone())));
        }
    }
    if let Some(version_field) = &annotations.version {
        to_delete_fields.push(quote!(#version_field: self.#version_field.clone()));
    }

    let id_col_entries: Vec<TokenStream> = id_fields
        .iter()
        .map(|f| {
            let col = annotations.sql_name(f);
            let lit = syn::LitStr::new(&col, f.span());
            quote!(#lit)
        })
        .collect();

    let single_id_binds: Vec<TokenStream> = id_fields
        .iter()
        .map(|f| {
            quote! {
                ::appframe::db::batch::bind_single_value(&self.#f, args, values)?;
            }
        })
        .collect();

    let batch_id_arms: Vec<TokenStream> = id_fields
        .iter()
        .enumerate()
        .map(|(idx, f)| {
            quote! {
                #idx => {
                    ::appframe::db::postgres::bind_column(
                        entries.iter().map(|e| ::core::option::Option::Some(&e.#f)),
                        args,
                    )?;
                    values.push(::appframe::db::serde_json::Value::Null);
                    ::core::result::Result::Ok(())
                }
            }
        })
        .collect();

    let wg_col_entries: Vec<TokenStream> = separate_write_guards
        .iter()
        .map(|(f, _, _)| {
            let col = annotations.sql_name(f);
            let lit = syn::LitStr::new(&col, f.span());
            quote!(#lit)
        })
        .collect();

    let wg_presence_exprs: Vec<TokenStream> = separate_write_guards
        .iter()
        .map(|(f, _, _)| quote!(self.#f.is_some()))
        .collect();

    let single_wg_arms: Vec<TokenStream> = separate_write_guards
        .iter()
        .enumerate()
        .map(|(idx, (f, _, _))| {
            quote! {
                #idx => match &self.#f {
                    ::core::option::Option::Some(v) => {
                        ::appframe::db::batch::bind_single_value(v, args, values)?;
                        ::core::result::Result::Ok(true)
                    }
                    ::core::option::Option::None => ::core::result::Result::Ok(false),
                },
            }
        })
        .collect();

    let batch_wg_arms: Vec<TokenStream> = separate_write_guards
        .iter()
        .enumerate()
        .map(|(idx, (f, _, _))| {
            quote! {
                #idx => {
                    ::appframe::db::postgres::bind_column(
                        entries.iter().map(|e| e.#f.as_ref()),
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
                ::appframe::db::postgres::bind_column(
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

    let delete_type_def = if separate_write_guards.is_empty() {
        let doc = format!("Delete token of [`{name}`], aliasing [`{pkv_ident}`].");
        quote! {
            #[doc = #doc]
            #[allow(dead_code)]
            #visibility type #delete_ident = #pkv_ident;
        }
    } else {
        let doc = format!("Delete token of [`{name}`] with optional write guards.");
        let mut field_defs = Vec::new();
        let mut schema_fields = Vec::new();

        for pk_field in &annotations.primary_key {
            let (ty, _) = column_info(annotations, pk_field)?;
            let lit = syn::LitStr::new(&annotations.sql_name(pk_field), pk_field.span());
            field_defs.push(quote!(#[serde(rename=#lit)] pub #pk_field: #ty));
            schema_fields.push(quote! {
                fields.push(::appframe::schema::SchemaField::new(
                    #lit,
                    {
                        #[allow(unused_imports)]
                        use ::appframe::schema::FallbackSchema as _;
                        #[allow(unused_imports)]
                        use ::appframe::schema::HasSchema as _;
                        (&&::appframe::schema::SchemaProbe::<#ty>::new()).probe_schema()
                    },
                    false,
                ));
            });
        }
        for &(wg_field, ty, _) in &separate_write_guards {
            let inner = non_optional(ty);
            let lit = syn::LitStr::new(&annotations.sql_name(wg_field), wg_field.span());
            field_defs.push(quote! {
                #[serde(default, skip_serializing_if = "::core::option::Option::is_none")]
                #[serde(rename = #lit)]
                pub #wg_field: ::core::option::Option<#inner>
            });
            schema_fields.push(quote! {
                fields.push(::appframe::schema::SchemaField::new(
                    #lit,
                    {
                        #[allow(unused_imports)]
                        use ::appframe::schema::FallbackSchema as _;
                        #[allow(unused_imports)]
                        use ::appframe::schema::HasSchema as _;
                        (&&::appframe::schema::SchemaProbe::<#inner>::new()).probe_schema()
                    },
                    true,
                ));
            });
        }
        if let Some(v) = &annotations.version {
            let (ty, _) = column_info(annotations, v)?;
            let lit = syn::LitStr::new(&annotations.sql_name(v), v.span());
            field_defs.push(quote!(#[serde(rename=#lit)] pub #v: #ty));
            schema_fields.push(quote! {
                fields.push(::appframe::schema::SchemaField::new(
                    #lit,
                    {
                        #[allow(unused_imports)]
                        use ::appframe::schema::FallbackSchema as _;
                        #[allow(unused_imports)]
                        use ::appframe::schema::HasSchema as _;
                        (&&::appframe::schema::SchemaProbe::<#ty>::new()).probe_schema()
                    },
                    false,
                ));
            });
        }

        quote! {
            #[doc = #doc]
            #[allow(dead_code)]
            #[derive(Debug, Clone, ::serde::Serialize, ::serde::Deserialize)]
            #visibility struct #delete_ident {
                #(#field_defs),*
            }

            #[automatically_derived]
            impl ::appframe::schema::Schema for #delete_ident {
                fn schema() -> ::appframe::schema::SchemaExpr {
                    let mut fields = ::std::vec::Vec::new();
                    #(#schema_fields)*
                    ::appframe::schema::SchemaExpr::named(
                        ::core::stringify!(#delete_ident),
                        ::appframe::schema::SchemaExpr::obj(fields, ::core::option::Option::None),
                        ::core::option::Option::None,
                    )
                }
            }
        }
    };

    let write_guard_arms: Vec<TokenStream> = annotations
        .write_guards
        .iter()
        .map(|wg| {
            let col = annotations.sql_name(wg);
            if annotations.primary_key.contains(wg) {
                quote!(#col => ::core::option::Option::Some(&self.#wg),)
            } else {
                quote!(#col => self.#wg.as_ref().map(|v| v as &dyn ::appframe::db::Bind),)
            }
        })
        .collect();

    Ok(quote! {
        #delete_type_def

        #[automatically_derived]
        impl ::appframe::db::WriteGuardRow for #delete_ident {
            fn write_guard(&self, column: &str) -> ::core::option::Option<&dyn ::appframe::db::Bind> {
                match column {
                    #(#write_guard_arms)*
                    _ => ::core::option::Option::None,
                }
            }
        }

        #[automatically_derived]
        impl ::appframe::db::DeleteKey for #delete_ident {
            type Model = #name;
            type Key = #pk_ident;

            fn identity_columns() -> ::std::vec::Vec<&'static str> {
                ::std::vec![#(#id_col_entries),*]
            }

            fn write_guard_columns() -> ::std::vec::Vec<&'static str> {
                ::std::vec![#(#wg_col_entries),*]
            }

            fn write_guard_presences(&self) -> ::std::vec::Vec<bool> {
                ::std::vec![#(#wg_presence_exprs),*]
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
                args: &mut ::appframe::db::DbArguments,
                values: &mut ::std::vec::Vec<::appframe::db::serde_json::Value>,
            ) -> ::core::result::Result<(), ::sqlx::Error> {
                #(#single_id_binds)*
                ::core::result::Result::Ok(())
            }

            #[allow(unused_variables)]
            fn bind_single_version(
                &self,
                args: &mut ::appframe::db::DbArguments,
                values: &mut ::std::vec::Vec<::appframe::db::serde_json::Value>,
            ) -> ::core::result::Result<bool, ::sqlx::Error> {
                #single_ver_bind
            }

            #[allow(unused_variables)]
            fn bind_single_write_guard(
                &self,
                col_idx: usize,
                args: &mut ::appframe::db::DbArguments,
                values: &mut ::std::vec::Vec<::appframe::db::serde_json::Value>,
            ) -> ::core::result::Result<bool, ::sqlx::Error> {
                match col_idx {
                    #(#single_wg_arms)*
                    _ => ::core::result::Result::Ok(false),
                }
            }
        }

        ::appframe::__appframe_postgres! {
            #[automatically_derived]
            impl ::appframe::db::postgres::PgDeleteKey for #delete_ident {
                #[allow(unused_variables)]
                fn bind_identity_column(
                    entries: &[Self],
                    col_idx: usize,
                    args: &mut ::appframe::db::DbArguments,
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
                    args: &mut ::appframe::db::DbArguments,
                    values: &mut ::std::vec::Vec<::appframe::db::serde_json::Value>,
                ) -> ::core::result::Result<(), ::sqlx::Error> {
                    #batch_ver_bind
                }

                #[allow(unused_variables)]
                fn bind_write_guard_column(
                    entries: &[Self],
                    col_idx: usize,
                    args: &mut ::appframe::db::DbArguments,
                    values: &mut ::std::vec::Vec<::appframe::db::serde_json::Value>,
                ) -> ::core::result::Result<(), ::sqlx::Error> {
                    match col_idx {
                        #(#batch_wg_arms)*
                        _ => ::core::result::Result::Ok(()),
                    }
                }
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

fn column_info<'a>(
    annotations: &'a annotations::Annotations,
    field: &Ident,
) -> syn::Result<(&'a syn::Type, bool)> {
    annotations
        .columns
        .iter()
        .find_map(|column| match column {
            Column::Scalar {
                name, ty, nullable, ..
            } if name == field => Some((ty, *nullable)),
            _ => None,
        })
        .ok_or_else(|| {
            syn::Error::new_spanned(
                field,
                "a primary key, write_guard, or version column must be a scalar field",
            )
        })
}

fn non_optional(ty: &syn::Type) -> &syn::Type {
    let syn::Type::Path(path) = ty else {
        return ty;
    };
    let Some(segment) = path.path.segments.last() else {
        return ty;
    };
    if segment.ident != "Option" {
        return ty;
    }
    let syn::PathArguments::AngleBracketed(arguments) = &segment.arguments else {
        return ty;
    };
    match arguments.args.first() {
        Some(syn::GenericArgument::Type(inner)) => inner,
        _ => ty,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_a_subquery() {
        let input = syn::parse_str::<DeriveInput>(
            r#"
            #[db(subquery(postgres = "SELECT id FROM widget", sqlite = "SELECT id FROM widget"))]
            struct WidgetSummary {
                #[db(pgtype = "uuid")]
                #[db(sqlite_type = "text")]
                id: Uuid,
            }
        "#,
        )
        .unwrap();

        let message = expand(&input, &crate::annotations::parse(&input).unwrap())
            .unwrap_err()
            .to_string();

        assert!(message.contains("a subquery is read-only"), "{message}");
    }

    #[test]
    fn rejects_a_fragment() {
        let input = syn::parse_str::<DeriveInput>(
            r#"
            #[db(fragment)]
            struct Size {
                #[db(pgtype = "int4")]
                #[db(sqlite_type = "integer")]
                width: i32,
            }
        "#,
        )
        .unwrap();

        let message = expand(&input, &crate::annotations::parse(&input).unwrap())
            .unwrap_err()
            .to_string();

        assert!(message.contains("a fragment has no table"), "{message}");
    }
}
