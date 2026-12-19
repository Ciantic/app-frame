//! Derive of `<Model>Merge`, `Model::to_merge`, and `MergeRow` for PostgreSQL `MERGE` upserts.

use super::annotations;
use super::annotations::Column;
use super::annotations::ColumnDefault;
use proc_macro2::TokenStream;
use quote::format_ident;
use quote::quote;
use syn::DeriveInput;
use syn::Ident;
use syn::Type;

pub fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let annotations = annotations::parse(input)?;

    if let annotations::Shape::SubQuery(_) = annotations.shape {
        return Err(syn::Error::new_spanned(
            input,
            "`DbMerge` cannot be derived for a `#[db(subquery(...))]` struct; a subquery is \
             read-only",
        ));
    }

    let name = &input.ident;
    let visibility = &input.vis;
    let version = annotations.version.as_ref();
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();

    let merge = format_ident!("{name}Merge");
    let doc = format!("Full-record upsert input of [`{name}`] for PostgreSQL `MERGE`.");
    let generics = &input.generics;

    let mut definitions = Vec::new();
    let mut to_merge_fields = Vec::new();
    let mut merge_col_pushes = Vec::new();
    let mut cell_presence_pushes = Vec::new();
    let mut invalid_null_checks = Vec::new();
    let mut single_cell_arms = Vec::new();
    let mut batch_cell_arms = Vec::new();

    let mut pk_fields: Vec<(&Ident, TokenStream)> = Vec::new();
    let mut separate_write_guards: Vec<(&Ident, TokenStream)> = Vec::new();
    let mut version_field: Option<&Ident> = None;
    let mut schema_pushes = Vec::new();

    for column in &annotations.columns {
        let (field_name, ty, nullable, pg_type, pg_default, generated, identity, triggers) =
            match column {
                Column::Scalar {
                    name,
                    ty,
                    nullable,
                    pg_type,
                    pg_default,
                    generated,
                    identity,
                    triggers,
                    ..
                } => (
                    name, ty, *nullable, pg_type, pg_default, generated, identity, triggers,
                ),
                Column::Flattened { name, ty } => {
                    let nested = merge_type(ty);
                    definitions.push(quote! {
                        #[serde(flatten)]
                        #[garde(dive)]
                        pub #name: #nested
                    });
                    to_merge_fields.push(quote! {
                        #name: ::core::convert::From::from(self.#name.clone())
                    });
                    merge_col_pushes.push(quote! {
                        cols.extend(<#nested as ::appframe::db::MergeRow>::merge_columns());
                    });
                    cell_presence_pushes.push(quote! {
                    out.extend(<#nested as ::appframe::db::MergeRow>::cell_presences(&self.#name));
                });
                    invalid_null_checks.push(quote! {
                        if let ::core::option::Option::Some(col) =
                            <#nested as ::appframe::db::MergeRow>::has_invalid_null(&self.#name)
                        {
                            return ::core::option::Option::Some(col);
                        }
                    });
                    single_cell_arms.push(quote! {
                        let count = <#nested as ::appframe::db::MergeRow>::merge_columns().len();
                        if col_idx < offset + count {
                            return <#nested as ::appframe::db::MergeRow>::bind_single_merge_cell(
                                &self.#name,
                                col_idx - offset,
                                args,
                                values,
                            );
                        }
                        offset += count;
                    });
                    batch_cell_arms.push(quote! {
                        let count = <#nested as ::appframe::db::MergeRow>::merge_columns().len();
                        if col_idx < offset + count {
                            let sub: ::std::vec::Vec<#nested> =
                                entries.iter().map(|e| e.#name.clone()).collect();
                            return <#nested as ::appframe::db::MergeRow>::bind_merge_column(
                                &sub,
                                col_idx - offset,
                                args,
                                values,
                            );
                        }
                        offset += count;
                    });
                    schema_pushes.push(quote! {
                    let nested_schema = {
                        #[allow(unused_imports)]
                        use ::appframe::schema::FallbackSchema as _;
                        #[allow(unused_imports)]
                        use ::appframe::schema::HasSchema as _;
                        (&&::appframe::schema::SchemaProbe::<#nested>::new()).probe_schema()
                    };
                    if let ::appframe::schema::SchemaExpr::Object { fields: nested_fields, .. } =
                        nested_schema.unwrap_nominal().clone()
                    {
                        fields.extend(nested_fields);
                    }
                });
                    continue;
                }
            };

        if generated.is_some() || !triggers.is_empty() {
            continue;
        }

        let inner = non_optional(ty);
        let underlying = annotations::underlying(ty);
        let pg_type_expr = match pg_type {
            annotations::ColumnType::Declared(s, _) => quote!(#s),
            annotations::ColumnType::Inherited => {
                quote!(<#underlying as ::appframe::db::DbType>::PG_TYPE)
            }
        };

        if annotations.primary_key.contains(field_name) {
            let col = field_text(field_name);
            definitions.push(quote! {
                #[garde(skip)]
                pub #field_name: #ty
            });
            to_merge_fields.push(quote!(#field_name: self.#field_name.clone()));
            pk_fields.push((field_name, pg_type_expr));
            schema_pushes.push(quote! {
                fields.push(::appframe::schema::SchemaField::new(
                    #col,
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
            continue;
        }

        if matches!(identity, Some(annotations::Identity::Always)) {
            continue;
        }

        if annotations.write_guards.contains(field_name) {
            let col = field_text(field_name);
            definitions.push(quote! {
                #[garde(skip)]
                pub #field_name: #ty
            });
            to_merge_fields.push(quote!(#field_name: self.#field_name.clone()));
            separate_write_guards.push((field_name, pg_type_expr));
            schema_pushes.push(quote! {
                fields.push(::appframe::schema::SchemaField::new(
                    #col,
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
            continue;
        }

        if version == Some(field_name) {
            let col = field_text(field_name);
            definitions.push(quote! {
                #[serde(default, skip_serializing_if = "::core::option::Option::is_none")]
                #[garde(skip)]
                pub #field_name: ::core::option::Option<#ty>
            });
            to_merge_fields.push(quote! {
                #field_name: ::core::option::Option::Some(self.#field_name.clone())
            });
            version_field = Some(field_name);
            schema_pushes.push(quote! {
                fields.push(::appframe::schema::SchemaField::new(
                    #col,
                    {
                        #[allow(unused_imports)]
                        use ::appframe::schema::FallbackSchema as _;
                        #[allow(unused_imports)]
                        use ::appframe::schema::HasSchema as _;
                        (&&::appframe::schema::SchemaProbe::<#ty>::new()).probe_schema()
                    },
                    true,
                ));
            });
            continue;
        }

        let is_created_at = annotations.created_at.as_ref() == Some(field_name);
        let is_updated_at = annotations.updated_at.as_ref() == Some(field_name);
        let has_db_default = is_created_at
            || is_updated_at
            || matches!(
                pg_default,
                ColumnDefault::Declared(_, _) | ColumnDefault::Inherited
            );

        let default_sql = match pg_default {
            ColumnDefault::Declared(s, _) => quote!(::core::option::Option::Some(#s)),
            ColumnDefault::Inherited => quote!(<#underlying as ::appframe::db::DbType>::PG_DEFAULT),
            ColumnDefault::None => quote!(::core::option::Option::None),
        };

        let field = field_text(field_name);
        let col_lit = syn::LitStr::new(&field, field_name.span());
        let is_pg_array = matches!(pg_type, annotations::ColumnType::Declared(s, _) if s.trim().ends_with("[]"))
            || is_vec_type(inner);

        schema_pushes.push(quote! {
            let base = {
                #[allow(unused_imports)]
                use ::appframe::schema::FallbackSchema as _;
                #[allow(unused_imports)]
                use ::appframe::schema::HasSchema as _;
                (&&::appframe::schema::SchemaProbe::<#inner>::new()).probe_schema()
            };
            let (field_schema, is_opt) = if #has_db_default || #nullable {
                let s = if #nullable {
                    ::appframe::schema::SchemaExpr::nullable(base)
                } else {
                    base
                };
                (s, true)
            } else {
                (base, false)
            };
            fields.push(::appframe::schema::SchemaField::new(#col_lit, field_schema, is_opt));
        });

        merge_col_pushes.push(quote! {
            cols.push(::appframe::db::MergeColumnSpec {
                name: #col_lit,
                pg_type: #pg_type_expr,
                nullable: #nullable,
                is_created_at: #is_created_at,
                is_updated_at: #is_updated_at,
                default_sql: #default_sql,
            });
        });

        let garde = if is_created_at || is_updated_at || !carries_rules(inner) {
            quote!(#[garde(skip)])
        } else {
            quote!(#[garde(dive)])
        };

        if has_db_default {
            let serde_attr = if nullable {
                quote!(#[serde(default, skip_serializing_if = "::appframe::db::Patch::is_absent")])
            } else {
                quote!(
                    #[serde(
                        default,
                        deserialize_with = "::appframe::db::patch::deserialize_non_null",
                        skip_serializing_if = "::appframe::db::Patch::is_absent"
                    )]
                )
            };
            definitions.push(quote! {
                #serde_attr
                #garde
                pub #field_name: ::appframe::db::Patch<#inner>
            });
            if nullable {
                to_merge_fields.push(quote! {
                    #field_name: match &self.#field_name {
                        ::core::option::Option::Some(v) => ::appframe::db::Patch::Set(v.clone()),
                        ::core::option::Option::None => ::appframe::db::Patch::Null,
                    }
                });
            } else {
                to_merge_fields.push(quote! {
                    #field_name: ::appframe::db::Patch::Set(self.#field_name.clone())
                });
                invalid_null_checks.push(quote! {
                    if self.#field_name.is_null() {
                        return ::core::option::Option::Some(#col_lit);
                    }
                });
            }
            cell_presence_pushes.push(quote! {
                out.push(!self.#field_name.is_absent());
            });
            single_cell_arms.push(quote! {
                if col_idx == offset {
                    return match &self.#field_name {
                        ::appframe::db::Patch::Set(v) => {
                            ::appframe::db::batch::bind_single_value(v, args, values)?;
                            ::core::result::Result::Ok(true)
                        }
                        ::appframe::db::Patch::Null | ::appframe::db::Patch::Absent => {
                            ::core::result::Result::Ok(false)
                        }
                    };
                }
                offset += 1;
            });
            let bind_body = if is_pg_array {
                quote! {
                    ::appframe::db::batch::bind_column_pg_array(
                        entries.iter().map(|e| e.#field_name.as_set()),
                        args,
                    )?;
                    values.push(::appframe::db::serde_json::Value::Null);
                    ::core::result::Result::Ok(())
                }
            } else {
                quote! {
                    ::appframe::db::batch::bind_column_scalar(
                        entries.iter().map(|e| e.#field_name.as_set()),
                        args,
                    )?;
                    values.push(::appframe::db::serde_json::Value::Null);
                    ::core::result::Result::Ok(())
                }
            };
            batch_cell_arms.push(quote! {
                if col_idx == offset {
                    return { #bind_body };
                }
                offset += 1;
            });
        } else if nullable {
            definitions.push(quote! {
                #[serde(default, skip_serializing_if = "::core::option::Option::is_none")]
                #garde
                pub #field_name: ::core::option::Option<#inner>
            });
            to_merge_fields.push(quote!(#field_name: self.#field_name.clone()));
            cell_presence_pushes.push(quote!(out.push(true);));
            single_cell_arms.push(quote! {
                if col_idx == offset {
                    return match &self.#field_name {
                        ::core::option::Option::Some(v) => {
                            ::appframe::db::batch::bind_single_value(v, args, values)?;
                            ::core::result::Result::Ok(true)
                        }
                        ::core::option::Option::None => ::core::result::Result::Ok(false),
                    };
                }
                offset += 1;
            });
            let bind_body = if is_pg_array {
                quote! {
                    ::appframe::db::batch::bind_column_pg_array(
                        entries.iter().map(|e| e.#field_name.as_ref()),
                        args,
                    )?;
                    values.push(::appframe::db::serde_json::Value::Null);
                    ::core::result::Result::Ok(())
                }
            } else {
                quote! {
                    ::appframe::db::batch::bind_column_scalar(
                        entries.iter().map(|e| e.#field_name.as_ref()),
                        args,
                    )?;
                    values.push(::appframe::db::serde_json::Value::Null);
                    ::core::result::Result::Ok(())
                }
            };
            batch_cell_arms.push(quote! {
                if col_idx == offset {
                    return { #bind_body };
                }
                offset += 1;
            });
        } else {
            definitions.push(quote! {
                #garde
                pub #field_name: #ty
            });
            to_merge_fields.push(quote!(#field_name: self.#field_name.clone()));
            cell_presence_pushes.push(quote!(out.push(true);));
            single_cell_arms.push(quote! {
                if col_idx == offset {
                    ::appframe::db::batch::bind_single_value(&self.#field_name, args, values)?;
                    return ::core::result::Result::Ok(true);
                }
                offset += 1;
            });
            let bind_body = if is_pg_array {
                quote! {
                    ::appframe::db::batch::bind_column_pg_array(
                        entries.iter().map(|e| ::core::option::Option::Some(&e.#field_name)),
                        args,
                    )?;
                    values.push(::appframe::db::serde_json::Value::Null);
                    ::core::result::Result::Ok(())
                }
            } else {
                quote! {
                    ::appframe::db::batch::bind_column_scalar(
                        entries.iter().map(|e| ::core::option::Option::Some(&e.#field_name)),
                        args,
                    )?;
                    values.push(::appframe::db::serde_json::Value::Null);
                    ::core::result::Result::Ok(())
                }
            };
            batch_cell_arms.push(quote! {
                if col_idx == offset {
                    return { #bind_body };
                }
                offset += 1;
            });
        }
    }

    let write_guard_arms: Vec<TokenStream> = annotations
        .write_guards
        .iter()
        .map(|wg| {
            let col = field_text(wg);
            quote!(#col => ::core::option::Option::Some(&self.#wg),)
        })
        .collect();
    let write_guard_row = quote! {
        #[automatically_derived]
        impl #impl_generics ::appframe::db::WriteGuardRow for #merge #type_generics #where_clause {
            fn write_guard(&self, column: &str) -> ::core::option::Option<&dyn ::appframe::db::Bind> {
                match column {
                    #(#write_guard_arms)*
                    _ => ::core::option::Option::None,
                }
            }
        }
    };

    let is_table = matches!(annotations.shape, annotations::Shape::Table(_));
    let (key_ty, result_ty, extract_key_expr, key_from_result_expr, key_from_model_expr) =
        if is_table {
            let pk_ident = format_ident!("{name}PK");
            let pkv_ident = format_ident!("{name}PKV");
            let pk_id_fields: Vec<&Ident> = pk_fields.iter().map(|(f, _)| *f).collect();
            (
                quote!(#pk_ident),
                quote!(#pkv_ident),
                quote!(#pk_ident { #(#pk_id_fields: self.#pk_id_fields.clone()),* }),
                quote!(#pk_ident { #(#pk_id_fields: result.#pk_id_fields.clone()),* }),
                quote!(model.pk()),
            )
        } else {
            (quote!(()), quote!(()), quote!(()), quote!(()), quote!(()))
        };

    let pk_col_entries: Vec<TokenStream> = pk_fields
        .iter()
        .map(|(f, pg_ty)| {
            let col = field_text(f);
            let lit = syn::LitStr::new(&col, f.span());
            quote!((#lit, #pg_ty))
        })
        .collect();

    let single_pk_binds: Vec<TokenStream> = pk_fields
        .iter()
        .map(|(f, _)| {
            quote! {
                ::appframe::db::batch::bind_single_value(&self.#f, args, values)?;
            }
        })
        .collect();

    let batch_pk_arms: Vec<TokenStream> = pk_fields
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

    let mut all_identity: Vec<(&Ident, TokenStream)> = pk_fields;
    for (f, pg_ty) in &separate_write_guards {
        all_identity.push((*f, pg_ty.clone()));
    }

    let id_col_entries: Vec<TokenStream> = all_identity
        .iter()
        .map(|(f, pg_ty)| {
            let col = field_text(f);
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

    let wg_col_entries: Vec<TokenStream> = separate_write_guards
        .iter()
        .map(|(f, pg_ty)| {
            let col = field_text(f);
            let lit = syn::LitStr::new(&col, f.span());
            quote!((#lit, #pg_ty))
        })
        .collect();

    let single_wg_arms: Vec<TokenStream> = separate_write_guards
        .iter()
        .enumerate()
        .map(|(idx, (f, _))| {
            quote! {
                #idx => ::appframe::db::batch::bind_single_value(&self.#f, args, values),
            }
        })
        .collect();

    let batch_wg_arms: Vec<TokenStream> = separate_write_guards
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

    let (has_ver_body, single_ver_bind, bind_ver_body) = match version_field {
        Some(v) => (
            quote!(self.#v.is_some()),
            quote! {
                match &self.#v {
                    ::core::option::Option::Some(v) => {
                        ::appframe::db::batch::bind_single_value(v, args, values)?;
                        ::core::result::Result::Ok(true)
                    }
                    ::core::option::Option::None => ::core::result::Result::Ok(false),
                }
            },
            quote! {
                ::appframe::db::batch::bind_column_scalar(
                    entries.iter().map(|e| e.#v.as_ref()),
                    args,
                )?;
                values.push(::appframe::db::serde_json::Value::Null);
                ::core::result::Result::Ok(())
            },
        ),
        None => (
            quote!(false),
            quote!(::core::result::Result::Ok(false)),
            quote!(::core::result::Result::Ok(())),
        ),
    };

    let merge_methods = if is_table {
        quote! {
            impl #impl_generics #name #type_generics #where_clause {
                #[doc = "Converts this row into a full-record merge input."]
                #[allow(dead_code)]
                pub fn to_merge(&self) -> #merge #type_generics {
                    #merge {
                        #(#to_merge_fields),*
                    }
                }

                #[doc = "A transaction that upserts the given rows via PostgreSQL `MERGE`."]
                pub fn merge(
                    entries: impl ::core::iter::IntoIterator<Item = #merge #type_generics>,
                ) -> ::appframe::db::MergeQuery<#merge #type_generics> {
                    ::appframe::db::MergeQuery::new(entries)
                }

                #[doc = "A transaction that upserts a single row via PostgreSQL `MERGE`."]
                #[allow(dead_code)]
                pub fn merge_one(entry: #merge #type_generics) -> ::appframe::db::MergeQuery<#merge #type_generics> {
                    ::appframe::db::MergeQuery::new(::core::iter::once(entry))
                }
            }
        }
    } else {
        quote! {
            impl #impl_generics #name #type_generics #where_clause {
                #[doc = "Converts this fragment into a merge input."]
                #[allow(dead_code)]
                pub fn to_merge(&self) -> #merge #type_generics {
                    #merge {
                        #(#to_merge_fields),*
                    }
                }
            }
        }
    };

    let schema_impl = if input.generics.params.is_empty() {
        quote! {
            #[automatically_derived]
            impl ::appframe::schema::Schema for #merge {
                fn schema() -> ::appframe::schema::SchemaExpr {
                    let mut fields = ::std::vec::Vec::new();
                    #(#schema_pushes)*
                    ::appframe::schema::SchemaExpr::named(
                        ::core::stringify!(#merge),
                        ::appframe::schema::SchemaExpr::obj(fields, ::core::option::Option::None),
                        ::core::option::Option::None,
                    )
                }
            }
        }
    } else {
        quote!()
    };

    Ok(quote! {
        #[doc = #doc]
        #[derive(Debug, Clone, ::serde::Serialize, ::serde::Deserialize, ::garde::Validate)]
        #visibility struct #merge #generics {
            #(#definitions),*
        }

        #schema_impl

        impl #impl_generics ::core::convert::From<#name #type_generics> for #merge #type_generics #where_clause {
            fn from(value: #name #type_generics) -> Self {
                value.to_merge()
            }
        }

        #[automatically_derived]
        impl #impl_generics ::appframe::db::MergeRow for #merge #type_generics #where_clause {
            type Model = #name #type_generics;
            type Key = #key_ty;
            type Result = #result_ty;

            fn merge_columns() -> ::std::vec::Vec<::appframe::db::MergeColumnSpec> {
                let mut cols = ::std::vec::Vec::new();
                #(#merge_col_pushes)*
                cols
            }

            fn pk_columns() -> ::std::vec::Vec<(&'static str, &'static str)> {
                ::std::vec![#(#pk_col_entries),*]
            }

            fn separate_write_guard_columns() -> ::std::vec::Vec<(&'static str, &'static str)> {
                ::std::vec![#(#wg_col_entries),*]
            }

            fn identity_columns() -> ::std::vec::Vec<(&'static str, &'static str)> {
                ::std::vec![#(#id_col_entries),*]
            }

            fn extract_key(&self) -> Self::Key {
                #extract_key_expr
            }

            fn key_from_result(result: &Self::Result) -> Self::Key {
                let _ = result;
                #key_from_result_expr
            }

            fn key_from_model(model: &Self::Model) -> Self::Key {
                let _ = model;
                #key_from_model_expr
            }

            fn cell_presences(&self) -> ::std::vec::Vec<bool> {
                let mut out = ::std::vec::Vec::new();
                #(#cell_presence_pushes)*
                out
            }

            fn has_invalid_null(&self) -> ::core::option::Option<&'static str> {
                #(#invalid_null_checks)*
                ::core::option::Option::None
            }

            fn has_version(&self) -> bool {
                #has_ver_body
            }

            #[allow(unused_variables)]
            fn bind_single_pk(
                &self,
                args: &mut ::appframe::db::DbArguments,
                values: &mut ::std::vec::Vec<::appframe::db::serde_json::Value>,
            ) -> ::core::result::Result<(), ::sqlx::Error> {
                #(#single_pk_binds)*
                ::core::result::Result::Ok(())
            }

            #[allow(unused_variables)]
            fn bind_single_write_guard(
                &self,
                col_idx: usize,
                args: &mut ::appframe::db::DbArguments,
                values: &mut ::std::vec::Vec<::appframe::db::serde_json::Value>,
            ) -> ::core::result::Result<(), ::sqlx::Error> {
                match col_idx {
                    #(#single_wg_arms)*
                    _ => ::core::result::Result::Ok(()),
                }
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
            fn bind_single_merge_cell(
                &self,
                col_idx: usize,
                args: &mut ::appframe::db::DbArguments,
                values: &mut ::std::vec::Vec<::appframe::db::serde_json::Value>,
            ) -> ::core::result::Result<bool, ::sqlx::Error> {
                let mut offset = 0usize;
                #(#single_cell_arms)*
                ::core::result::Result::Ok(false)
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
            fn bind_pk_column(
                entries: &[Self],
                col_idx: usize,
                args: &mut ::appframe::db::DbArguments,
                values: &mut ::std::vec::Vec<::appframe::db::serde_json::Value>,
            ) -> ::core::result::Result<(), ::sqlx::Error> {
                match col_idx {
                    #(#batch_pk_arms)*
                    _ => ::core::result::Result::Ok(()),
                }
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

            #[allow(unused_variables)]
            fn bind_version_column(
                entries: &[Self],
                args: &mut ::appframe::db::DbArguments,
                values: &mut ::std::vec::Vec<::appframe::db::serde_json::Value>,
            ) -> ::core::result::Result<(), ::sqlx::Error> {
                #bind_ver_body
            }

            #[allow(unused_variables)]
            fn bind_merge_column(
                entries: &[Self],
                col_idx: usize,
                args: &mut ::appframe::db::DbArguments,
                values: &mut ::std::vec::Vec<::appframe::db::serde_json::Value>,
            ) -> ::core::result::Result<(), ::sqlx::Error> {
                let mut offset = 0usize;
                #(#batch_cell_arms)*
                ::core::result::Result::Ok(())
            }
        }

        #[automatically_derived]
        impl #impl_generics ::appframe::db::Mergeable for #name #type_generics #where_clause {
            type Merge = #merge #type_generics;
        }

        #write_guard_row

        #merge_methods
    })
}

fn field_text(name: &syn::Ident) -> String {
    name.to_string().trim_start_matches("r#").to_owned()
}

fn merge_type(ty: &Type) -> Type {
    let Type::Path(path) = ty else {
        return ty.clone();
    };

    let mut path = path.clone();
    if let Some(segment) = path.path.segments.last_mut() {
        segment.ident = format_ident!("{}Merge", segment.ident);
    }

    Type::Path(path)
}

fn non_optional(ty: &Type) -> &Type {
    let Type::Path(path) = ty else {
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

fn is_vec_type(ty: &Type) -> bool {
    let Type::Path(path) = ty else {
        return false;
    };
    path.path
        .segments
        .last()
        .is_some_and(|segment| segment.ident == "Vec")
}

fn carries_rules(ty: &Type) -> bool {
    let Type::Path(path) = ty else {
        return true;
    };
    let Some(segment) = path.path.segments.last() else {
        return true;
    };

    !matches!(
        segment.ident.to_string().as_str(),
        "String"
            | "bool"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "isize"
            | "usize"
            | "f32"
            | "f64"
            | "Uuid"
            | "DateTime"
            | "NaiveDate"
            | "Vec"
    )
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

        let message = expand(&input).unwrap_err().to_string();

        assert!(message.contains("a subquery is read-only"), "{message}");
    }
}
