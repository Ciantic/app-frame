//! Derive of `<Model>Patch`, `Model::empty_patch`, and `PatchRow` with set-based column-array binding.

use super::annotations;
use super::annotations::Column;
use proc_macro2::TokenStream;
use quote::format_ident;
use quote::quote;
use syn::DeriveInput;
use syn::Ident;
use syn::Type;

pub fn expand(
    input: &DeriveInput,
    annotations: &annotations::Annotations,
) -> syn::Result<TokenStream> {
    if let annotations::Shape::SubQuery(_) = annotations.shape {
        return Err(syn::Error::new_spanned(
            input,
            "`DbPatch` cannot be derived for a `#[db(subquery(...))]` struct; a subquery is \
             read-only",
        ));
    }

    let name = &input.ident;
    let visibility = &input.vis;
    let version = annotations.version.as_ref();
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();

    let patch = format_ident!("{name}Patch");
    let doc = format!(
        "Patch input of [`{name}`]. The primary key is required, as is `version` when the model \
         has one; every other column is a [`appframe::db::Patch`] field."
    );
    let generics = &input.generics;

    let mut definitions = Vec::new();
    let mut initializers = Vec::new();
    let mut empty_patch_fields = Vec::new();
    let mut setters = Vec::new();
    let mut key_parameters = Vec::new();
    let mut version_parameter = None;

    let mut patch_col_pushes = Vec::new();
    let mut cell_presence_pushes = Vec::new();
    let mut invalid_null_checks = Vec::new();
    let mut single_cell_arms = Vec::new();
    let mut batch_cell_arms = Vec::new();

    let mut id_fields: Vec<&Ident> = Vec::new();
    let mut separate_write_guards: Vec<&Ident> = Vec::new();
    let mut version_field: Option<&Ident> = None;
    let mut schema_pushes = Vec::new();
    let mut validate_stmts = Vec::new();

    for column in &annotations.columns {
        if matches!(column, Column::Scalar { readonly: true, .. }) {
            continue;
        }
        let (field_name, ty, nullable, sql_type, default_sql, generated, auto_increment, triggers) =
            match column {
                Column::Scalar {
                    name,
                    ty,
                    nullable,
                    sql_type,
                    default_sql,
                    generated,
                    auto_increment,
                    triggers,
                    ..
                } => (
                    name,
                    ty,
                    *nullable,
                    sql_type,
                    default_sql,
                    generated,
                    auto_increment,
                    triggers,
                ),
                Column::Flattened { name, ty } => {
                    let nested = patch_type(ty);
                    definitions.push(quote! {
                        #[serde(flatten)]
                        pub #name: #nested
                    });
                    validate_stmts.push(quote! {
                        ::appframe::validation::Validate::validate_into(&self.#name, ctx);
                    });
                    initializers.push(quote!(#name: <#nested>::new()));
                    empty_patch_fields.push(quote!(#name: <#nested>::new()));

                    patch_col_pushes.push(quote! {
                        cols.extend(<#nested as ::appframe::db::PatchRow>::patch_columns());
                    });
                    cell_presence_pushes.push(quote! {
                    out.extend(<#nested as ::appframe::db::PatchRow>::cell_presences(&self.#name));
                });
                    invalid_null_checks.push(quote! {
                        if let ::core::option::Option::Some(col) =
                            <#nested as ::appframe::db::PatchRow>::has_invalid_null(&self.#name)
                        {
                            return ::core::option::Option::Some(col);
                        }
                    });
                    single_cell_arms.push(quote! {
                        let count = <#nested as ::appframe::db::PatchRow>::patch_columns().len();
                        if col_idx < offset + count {
                            return <#nested as ::appframe::db::PatchRow>::bind_single_cell(
                                &self.#name,
                                col_idx - offset,
                                args,
                                values,
                            );
                        }
                        offset += count;
                    });
                    batch_cell_arms.push(quote! {
                        let count = <#nested as ::appframe::db::PatchRow>::patch_columns().len();
                        if col_idx < offset + count {
                            let sub: ::std::vec::Vec<#nested> =
                                entries.iter().map(|e| e.#name.clone()).collect();
                            return <#nested as ::appframe::db::postgres::PgPatchRow>::bind_patch_column(
                                &sub,
                                col_idx - offset,
                                args,
                                values,
                            );
                        }
                        offset += count;
                    });

                    let field = field_text(name);
                    let setter = format_ident!("set_{field}");
                    let doc = format!("Sets the flattened `{field}` patch.");
                    setters.push(quote! {
                        #[doc = #doc]
                        pub fn #setter(mut self, value: #nested) -> Self {
                            self.#name = value;
                            self
                        }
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
        let [sql_type_expr, default_sql_expr] = super::storage_tokens(
            underlying,
            annotations.backend.as_ref(),
            sql_type,
            default_sql,
        );

        let sql_name = annotations.sql_name(field_name);
        if annotations.primary_key.contains(field_name) {
            let col = &sql_name;
            definitions.push(quote! {
                #[serde(rename = #sql_name)]
                pub #field_name: #ty
            });
            initializers.push(quote!(#field_name));
            empty_patch_fields.push(quote!(#field_name: self.#field_name.clone()));
            key_parameters.push(quote!(#field_name: #ty));
            id_fields.push(field_name);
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

        if matches!(auto_increment, Some(annotations::AutoIncrement::Always)) {
            continue;
        }

        if version == Some(field_name) {
            let col = &sql_name;
            definitions.push(quote! {
                #[serde(rename = #sql_name)]
                pub #field_name: #ty
            });
            initializers.push(quote!(#field_name));
            empty_patch_fields.push(quote!(#field_name: self.#field_name.clone()));
            version_parameter = Some(quote!(#field_name: #ty));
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
                    false,
                ));
            });
            continue;
        }

        if annotations.write_guards.contains(field_name) {
            let col = &sql_name;
            let setter = format_ident!("set_{}", field_text(field_name));
            let doc = format!("Sets write guard `{col}` on this patch.");
            definitions.push(quote! {
                #[serde(default, skip_serializing_if = "::core::option::Option::is_none")]
                #[serde(rename = #sql_name)]
                pub #field_name: ::core::option::Option<#inner>
            });
            initializers.push(quote!(#field_name: ::core::option::Option::None));
            if nullable {
                empty_patch_fields.push(quote!(#field_name: self.#field_name.clone()));
            } else {
                empty_patch_fields.push(
                    quote!(#field_name: ::core::option::Option::Some(self.#field_name.clone())),
                );
            }
            setters.push(quote! {
                #[doc = #doc]
                pub fn #setter(mut self, value: impl ::core::convert::Into<#inner>) -> Self {
                    self.#field_name = ::core::option::Option::Some(::core::convert::Into::into(value));
                    self
                }
            });
            separate_write_guards.push(field_name);
            schema_pushes.push(quote! {
                fields.push(::appframe::schema::SchemaField::new(
                    #col,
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
            continue;
        }

        let is_created_at = annotations.created_at.as_ref() == Some(field_name);
        let is_updated_at = annotations.updated_at.as_ref() == Some(field_name);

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
            #[serde(rename = #sql_name)]
            pub #field_name: ::appframe::db::Patch<#inner>
        });
        initializers.push(quote!(#field_name: ::appframe::db::Patch::Absent));
        empty_patch_fields.push(quote!(#field_name: ::appframe::db::Patch::Absent));

        let col_lit = syn::LitStr::new(&sql_name, field_name.span());
        if !is_created_at && !is_updated_at {
            validate_stmts.push(quote! {
                ctx.with_field(#col_lit, |ctx| {
                    #[allow(unused_imports)]
                    use ::appframe::validation::FallbackValidate as _;
                    #[allow(unused_imports)]
                    use ::appframe::validation::HasValidate as _;
                    (&&::appframe::validation::ValidateProbe(&self.#field_name))
                        .probe_validate(ctx);
                });
            });
        }

        schema_pushes.push(quote! {
            let base = {
                #[allow(unused_imports)]
                use ::appframe::schema::FallbackSchema as _;
                #[allow(unused_imports)]
                use ::appframe::schema::HasSchema as _;
                (&&::appframe::schema::SchemaProbe::<#inner>::new()).probe_schema()
            };
            let field_schema = if #nullable {
                ::appframe::schema::SchemaExpr::nullable(base)
            } else {
                base
            };
            fields.push(::appframe::schema::SchemaField::new(#col_lit, field_schema, true));
        });

        let updated_at_default = if is_updated_at {
            default_sql_expr
        } else {
            quote!(::core::option::Option::None)
        };

        patch_col_pushes.push(quote! {
            cols.push(::appframe::db::PatchColumnSpec {
                name: #col_lit,
                value_kind: <#underlying as ::appframe::db::DbCodec>::VALUE_KIND,
                sql_type: #sql_type_expr,
                nullable: #nullable,
                is_updated_at: #is_updated_at,
                updated_at_default: #updated_at_default,
            });
        });

        cell_presence_pushes.push(quote! {
            out.push(!self.#field_name.is_absent());
        });

        if !nullable {
            invalid_null_checks.push(quote! {
                if self.#field_name.is_null() {
                    return ::core::option::Option::Some(#col_lit);
                }
            });
        }

        let bind_single_body = quote! {
            match &self.#field_name {
                ::appframe::db::Patch::Set(v) => {
                    ::appframe::db::batch::bind_single_value(v, args, values)?;
                    ::core::result::Result::Ok(true)
                }
                ::appframe::db::Patch::Null | ::appframe::db::Patch::Absent => ::core::result::Result::Ok(false),
            }
        };
        single_cell_arms.push(quote! {
            if col_idx == offset {
                return { #bind_single_body };
            }
            offset += 1;
        });

        let bind_batch_body = quote! {
            ::appframe::db::postgres::bind_column(
                entries.iter().map(|e| e.#field_name.as_set()),
                args,
            )?;
            values.push(::appframe::db::serde_json::Value::Null);
            ::core::result::Result::Ok(())
        };
        batch_cell_arms.push(quote! {
            if col_idx == offset {
                return { #bind_batch_body };
            }
            offset += 1;
        });

        let field = field_text(field_name);
        let setter = format_ident!("set_{field}");
        let doc = format!("Sets `{field}` on this patch.");
        setters.push(quote! {
            #[doc = #doc]
            pub fn #setter(mut self, value: impl ::core::convert::Into<#inner>) -> Self {
                self.#field_name = ::appframe::db::Patch::Set(::core::convert::Into::into(value));
                self
            }
        });

        if nullable {
            let clear = format_ident!("clear_{field}");
            let doc = format!("Clears `{field}` on this patch by setting it to `NULL`.");
            setters.push(quote! {
                #[doc = #doc]
                pub fn #clear(mut self) -> Self {
                    self.#field_name = ::appframe::db::Patch::Null;
                    self
                }
            });
        }
    }

    let parameters = key_parameters.into_iter().chain(version_parameter);
    let builder = quote! {
        impl #impl_generics #patch #type_generics #where_clause {
            #[doc = "Starts a patch with the required key and version fields; every other column \
                     is absent."]
            pub fn new(#(#parameters),*) -> Self {
                Self { #(#initializers),* }
            }

            #(#setters)*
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
    let write_guard_row = quote! {
        #[automatically_derived]
        impl #impl_generics ::appframe::db::WriteGuardRow for #patch #type_generics #where_clause {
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
            let pk_fields: Vec<&Ident> = id_fields.clone();
            (
                quote!(#pk_ident),
                quote!(#pkv_ident),
                quote!(#pk_ident { #(#pk_fields: self.#pk_fields.clone()),* }),
                quote!(#pk_ident { #(#pk_fields: result.#pk_fields.clone()),* }),
                quote!(model.pk()),
            )
        } else {
            (quote!(()), quote!(()), quote!(()), quote!(()), quote!(()))
        };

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
        .map(|f| {
            let col = annotations.sql_name(f);
            let lit = syn::LitStr::new(&col, f.span());
            quote!(#lit)
        })
        .collect();

    let wg_presence_exprs: Vec<TokenStream> = separate_write_guards
        .iter()
        .map(|f| quote!(self.#f.is_some()))
        .collect();

    let single_wg_arms: Vec<TokenStream> = separate_write_guards
        .iter()
        .enumerate()
        .map(|(idx, f)| {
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
        .map(|(idx, f)| {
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

    let (single_ver_bind, batch_ver_bind) = match version_field {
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

    let patch_methods = if is_table {
        quote! {
            impl #impl_generics #name #type_generics #where_clause {
                #[doc = "Starts an empty patch from this row's identity and version."]
                #[allow(dead_code)]
                pub fn empty_patch(&self) -> #patch #type_generics {
                    #patch {
                        #(#empty_patch_fields),*
                    }
                }

                #[doc = "A transaction that applies the given patches."]
                pub fn patch(
                    entries: impl ::core::iter::IntoIterator<Item = #patch #type_generics>,
                ) -> ::appframe::db::PatchQuery<#patch #type_generics> {
                    ::appframe::db::PatchQuery::new(entries)
                }

                #[doc = "A transaction that applies a single patch."]
                #[allow(dead_code)]
                pub fn patch_one(entry: #patch #type_generics) -> ::appframe::db::PatchQuery<#patch #type_generics> {
                    ::appframe::db::PatchQuery::new(::core::iter::once(entry))
                }
            }
        }
    } else {
        quote!()
    };

    let schema_impl = if input.generics.params.is_empty() {
        quote! {
            #[automatically_derived]
            impl ::appframe::schema::Schema for #patch {
                fn schema() -> ::appframe::schema::SchemaExpr {
                    let mut fields = ::std::vec::Vec::new();
                    #(#schema_pushes)*
                    ::appframe::schema::SchemaExpr::named(
                        ::core::stringify!(#patch),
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
        #[derive(Debug, Clone, ::serde::Serialize, ::serde::Deserialize)]
        #visibility struct #patch #generics {
            #(#definitions),*
        }

        #[automatically_derived]
        impl #impl_generics ::appframe::validation::Validate for #patch #type_generics #where_clause {
            #[allow(unused_variables)]
            fn validate_into(&self, ctx: &mut ::appframe::validation::ValidationContext<'_>) {
                #(#validate_stmts)*
            }
        }

        #schema_impl

        #builder

        #[automatically_derived]
        impl #impl_generics ::appframe::db::PatchRow for #patch #type_generics #where_clause {
            type Model = #name #type_generics;
            type Key = #key_ty;
            type Result = #result_ty;

            fn patch_columns() -> ::std::vec::Vec<::appframe::db::PatchColumnSpec> {
                let mut cols = ::std::vec::Vec::new();
                #(#patch_col_pushes)*
                cols
            }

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

            #[allow(unused_variables)]
            fn bind_single_cell(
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
            impl #impl_generics ::appframe::db::postgres::PgPatchRow for #patch #type_generics #where_clause {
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

                #[allow(unused_variables)]
                fn bind_patch_column(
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
        }

        #[automatically_derived]
        impl #impl_generics ::appframe::db::Patchable for #name #type_generics #where_clause {
            type Patch = #patch #type_generics;
        }

        #write_guard_row

        #patch_methods
    })
}

fn field_text(name: &syn::Ident) -> String {
    name.to_string().trim_start_matches("r#").to_owned()
}

fn patch_type(ty: &Type) -> Type {
    let Type::Path(path) = ty else {
        return ty.clone();
    };

    let mut path = path.clone();
    if let Some(segment) = path.path.segments.last_mut() {
        segment.ident = format_ident!("{}Patch", segment.ident);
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
}
