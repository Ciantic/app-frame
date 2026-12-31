//! Derive of `<Model>Insert`: required fields are plain, defaulted or nullable ones are `Option`, and `None` omits.

use super::annotations;
use super::annotations::Column;
use super::annotations::ColumnDefault;
use proc_macro2::TokenStream;
use quote::format_ident;
use quote::quote;
use syn::DeriveInput;
use syn::Type;

pub fn expand(
    input: &DeriveInput,
    annotations: &annotations::Annotations,
) -> syn::Result<TokenStream> {
    if let annotations::Shape::SubQuery(_) = annotations.shape {
        return Err(syn::Error::new_spanned(
            input,
            "`DbInsert` cannot be derived for a `#[db(subquery(...))]` struct; a subquery is \
             read-only",
        ));
    }

    let name = &input.ident;
    let visibility = &input.vis;
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();
    let generics = &input.generics;

    let insert = format_ident!("{name}Insert");
    let key = match &annotations.shape {
        annotations::Shape::Table(_) => {
            let key = format_ident!("{name}PK");
            quote!(#key)
        }
        annotations::Shape::SubQuery(_) | annotations::Shape::Fragment => quote!(()),
    };
    let doc = format!(
        "Insert input of [`{name}`]. Required columns are plain fields, and columns with a \
         default or a nullable column are `Option` fields. `new` takes the required fields and \
         every flattened insert; `set_` methods change one column."
    );

    let mut definitions = Vec::new();
    let mut initializers = Vec::new();
    let mut parameters = Vec::new();
    let mut setters = Vec::new();
    let mut columns = Vec::new();
    let mut insert_col_pushes = Vec::new();
    let mut cell_presence_pushes = Vec::new();
    let mut batch_cell_arms = Vec::new();
    let mut assertions = Vec::new();
    let mut schema_pushes = Vec::new();
    let mut validate_stmts = Vec::new();
    let mut to_insert_fields = Vec::new();
    let mut from_model_fields = Vec::new();

    for column in &annotations.columns {
        if matches!(column, Column::Scalar { readonly: true, .. }) {
            continue;
        }
        match column {
            Column::Flattened { name: field, ty } => {
                let nested = insert_type(ty);
                definitions.push(quote! {
                    #[serde(flatten)]
                    pub #field: #nested
                });
                validate_stmts.push(quote! {
                    ::appframe::validation::Validate::validate_into(&self.#field, ctx);
                });
                initializers.push(quote!(#field));
                parameters.push(quote!(#field: #nested));

                let text = field_text(field);
                let setter = format_ident!("set_{text}");
                let doc = format!("Sets the flattened `{text}` insert.");
                setters.push(quote! {
                    #[doc = #doc]
                    pub fn #setter(mut self, value: #nested) -> Self {
                        self.#field = value;
                        self
                    }
                });
                columns.push(quote! {
                    columns.extend(
                        <#nested as ::appframe::db::InsertRow>::columns(&self.#field),
                    );
                });
                insert_col_pushes.push(quote! {
                    cols.extend(<#nested as ::appframe::db::InsertRow>::insert_columns());
                });
                cell_presence_pushes.push(quote! {
                    out.extend(<#nested as ::appframe::db::InsertRow>::cell_presences(&self.#field));
                });
                batch_cell_arms.push(quote! {
                    let count = <#nested as ::appframe::db::InsertRow>::insert_columns().len();
                    if col_idx < offset + count {
                        let sub: ::std::vec::Vec<#nested> =
                            entries.iter().map(|e| e.#field.clone()).collect();
                        return <#nested as ::appframe::db::postgres::PgInsertRow>::bind_insert_column(
                            &sub,
                            col_idx - offset,
                            args,
                            values,
                        );
                    }
                    offset += count;
                });
                to_insert_fields.push(quote!(#field: self.#field.to_insert()));
                from_model_fields.push(quote!(#field: ::core::convert::From::from(value.#field)));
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
            Column::Scalar {
                name: field,
                ty,
                nullable,
                default_sql,
                generated,
                auto_increment,
                triggers,
                ..
            } => {
                if generated.is_some()
                    || !triggers.is_empty()
                    || matches!(
                        auto_increment,
                        Some(super::annotations::AutoIncrement::Always)
                    )
                {
                    continue;
                }
                let text = field_text(field);
                let column = syn::LitStr::new(&annotations.sql_name(field), field.span());
                let role = annotations.primary_key.contains(field)
                    || annotations.version.as_ref() == Some(field)
                    || annotations.created_at.as_ref() == Some(field)
                    || annotations.updated_at.as_ref() == Some(field)
                    || annotations.write_guards.contains(field);
                let optional = match default_sql {
                    ColumnDefault::Declared(_, _) | ColumnDefault::Inherited => true,
                    ColumnDefault::None => *nullable || auto_increment.is_some(),
                };
                if annotations.version.as_ref() == Some(field) && optional {
                    to_insert_fields.push(quote!(#field: ::core::option::Option::None));
                    from_model_fields.push(quote!(#field: ::core::option::Option::None));
                } else if optional && !*nullable {
                    to_insert_fields
                        .push(quote!(#field: ::core::option::Option::Some(self.#field.clone())));
                    from_model_fields
                        .push(quote!(#field: ::core::option::Option::Some(value.#field)));
                } else {
                    to_insert_fields.push(quote!(#field: self.#field.clone()));
                    from_model_fields.push(quote!(#field: value.#field));
                }
                let inner = non_optional(ty);
                if !role {
                    validate_stmts.push(quote! {
                        ctx.with_field(#column, |ctx| {
                            #[allow(unused_imports)]
                            use ::appframe::validation::FallbackValidate as _;
                            #[allow(unused_imports)]
                            use ::appframe::validation::HasValidate as _;
                            (&&::appframe::validation::ValidateProbe(&self.#field))
                                .probe_validate(ctx);
                        });
                    });
                }
                let setter = format_ident!("set_{text}");
                let doc = format!("Sets `{text}` on this insert.");

                schema_pushes.push(quote! {
                    fields.push(::appframe::schema::SchemaField::new(
                        #column,
                        {
                            #[allow(unused_imports)]
                            use ::appframe::schema::FallbackSchema as _;
                            #[allow(unused_imports)]
                            use ::appframe::schema::HasSchema as _;
                            (&&::appframe::schema::SchemaProbe::<#inner>::new()).probe_schema()
                        },
                        #optional,
                    ));
                });

                if optional {
                    definitions.push(quote! {
                        #[serde(
                            default,
                            skip_serializing_if = "::core::option::Option::is_none"
                        )]
                        #[serde(rename = #column)]
                        pub #field: ::core::option::Option<#inner>
                    });
                    initializers.push(quote!(#field: ::core::option::Option::None));
                    setters.push(quote! {
                        #[doc = #doc]
                        pub fn #setter(
                            mut self,
                            value: impl ::core::convert::Into<#inner>,
                        ) -> Self {
                            self.#field =
                                ::core::option::Option::Some(::core::convert::Into::into(value));
                            self
                        }
                    });
                    columns.push(quote! {
                        if let ::core::option::Option::Some(value) = &self.#field {
                            columns.push(::appframe::db::Assignment {
                                column: #column,
                                value: ::core::option::Option::Some(value),
                            });
                        }
                    });
                    insert_col_pushes.push(quote!(cols.push(#column);));
                    cell_presence_pushes.push(quote!(out.push(self.#field.is_some());));
                    batch_cell_arms.push(quote! {
                        if col_idx == offset {
                            ::appframe::db::postgres::bind_column(
                                entries.iter().map(|e| e.#field.as_ref()),
                                args,
                            )?;
                            values.push(::appframe::db::serde_json::Value::Null);
                            return ::core::result::Result::Ok(());
                        }
                        offset += 1;
                    });

                    if matches!(default_sql, ColumnDefault::Inherited)
                        && !*nullable
                        && input.generics.params.is_empty()
                    {
                        let message = format!(
                            "field `{text}` says `pgdefault = inherit`, but `{}` has no default; \
                             remove the annotation or give the type a default",
                            quote!(#inner),
                        );
                        let message = syn::LitStr::new(&message, field.span());
                        let storage = match &annotations.backend {
                            Some(b) => quote!(::appframe::db::ColumnStorage<::appframe::db::#b>),
                            None => quote!(::appframe::db::DbType),
                        };
                        assertions.push(quote! {
                            const _: () = assert!(
                                <#inner as #storage>::DEFAULT_SQL.is_some(),
                                #message
                            );
                        });
                    }
                } else {
                    definitions.push(quote! {
                        #[serde(rename = #column)]
                        pub #field: #ty
                    });
                    parameters.push(quote!(#field: impl ::core::convert::Into<#ty>));
                    initializers.push(quote!(#field: ::core::convert::Into::into(#field)));
                    setters.push(quote! {
                        #[doc = #doc]
                        pub fn #setter(
                            mut self,
                            value: impl ::core::convert::Into<#ty>,
                        ) -> Self {
                            self.#field = ::core::convert::Into::into(value);
                            self
                        }
                    });
                    columns.push(quote! {
                        columns.push(::appframe::db::Assignment {
                            column: #column,
                            value: ::core::option::Option::Some(&self.#field),
                        });
                    });
                    insert_col_pushes.push(quote!(cols.push(#column);));
                    cell_presence_pushes.push(quote!(out.push(true);));
                    batch_cell_arms.push(quote! {
                        if col_idx == offset {
                            ::appframe::db::postgres::bind_column(
                                entries.iter().map(|e| ::core::option::Option::Some(&e.#field)),
                                args,
                            )?;
                            values.push(::appframe::db::serde_json::Value::Null);
                            return ::core::result::Result::Ok(());
                        }
                        offset += 1;
                    });
                }
            }
        }
    }

    let write_guard_arms: Vec<TokenStream> = annotations
        .write_guards
        .iter()
        .map(|wg| {
            let col = annotations.sql_name(wg);
            let nullable = annotations.columns.iter().any(|column| {
                matches!(
                    column,
                    Column::Scalar {
                        name,
                        nullable: true,
                        ..
                    } if name == wg
                )
            });
            if nullable {
                quote!(#col => self.#wg.as_ref().map(|v| v as &dyn ::appframe::db::Bind),)
            } else {
                quote!(#col => ::core::option::Option::Some(&self.#wg),)
            }
        })
        .collect();
    let write_guard_row = quote! {
        #[automatically_derived]
        impl #impl_generics ::appframe::db::WriteGuardRow for #insert #type_generics #where_clause {
            fn write_guard(&self, column: &str) -> ::core::option::Option<&dyn ::appframe::db::Bind> {
                match column {
                    #(#write_guard_arms)*
                    _ => ::core::option::Option::None,
                }
            }
        }
    };

    let model_methods = match annotations.shape {
        annotations::Shape::Table(_) => quote! {
            impl #impl_generics #name #type_generics #where_clause {
                #[doc = "Converts this row into an insert input, omitting version and generated columns."]
                #[allow(dead_code)]
                pub fn to_insert(&self) -> #insert #type_generics {
                    #insert {
                        #(#to_insert_fields),*
                    }
                }

                #[doc = "A transaction that inserts the given rows and returns their primary keys."]
                pub fn insert(
                    entries: impl ::core::iter::IntoIterator<
                        Item = impl ::core::convert::Into<#insert #type_generics>,
                    >,
                ) -> ::appframe::db::InsertQuery<#insert #type_generics> {
                    ::appframe::db::InsertQuery::new(
                        entries.into_iter().map(::core::convert::Into::into),
                    )
                }
            }
        },
        annotations::Shape::SubQuery(_) | annotations::Shape::Fragment => quote! {
            impl #impl_generics #name #type_generics #where_clause {
                #[doc = "Converts this fragment into an insert input."]
                #[allow(dead_code)]
                pub fn to_insert(&self) -> #insert #type_generics {
                    #insert {
                        #(#to_insert_fields),*
                    }
                }
            }
        },
    };

    let schema_impl = if input.generics.params.is_empty() {
        quote! {
            #[automatically_derived]
            impl ::appframe::schema::Schema for #insert {
                fn schema() -> ::appframe::schema::SchemaExpr {
                    let mut fields = ::std::vec::Vec::new();
                    #(#schema_pushes)*
                    ::appframe::schema::SchemaExpr::named(
                        ::core::stringify!(#insert),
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
        #visibility struct #insert #generics {
            #(#definitions),*
        }

        #[automatically_derived]
        impl #impl_generics ::appframe::validation::Validate for #insert #type_generics #where_clause {
            #[allow(unused_variables)]
            fn validate_into(&self, ctx: &mut ::appframe::validation::ValidationContext<'_>) {
                #(#validate_stmts)*
            }
        }

        #schema_impl

        impl #impl_generics #insert #type_generics #where_clause {
            #[doc = "Starts an insert with the required fields; every optional column is absent."]
            pub fn new(#(#parameters),*) -> Self {
                Self { #(#initializers),* }
            }

            #(#setters)*
        }

        #(#assertions)*

        #[automatically_derived]
        impl #impl_generics ::appframe::db::InsertRow for #insert #type_generics #where_clause {
            type Model = #name #type_generics;
            type Key = #key;

            fn columns(&self) -> ::std::vec::Vec<::appframe::db::Assignment<'_>> {
                let mut columns = ::std::vec::Vec::new();
                #(#columns)*
                columns
            }

            fn insert_columns() -> ::std::vec::Vec<&'static str> {
                let mut cols = ::std::vec::Vec::new();
                #(#insert_col_pushes)*
                cols
            }

            fn cell_presences(&self) -> ::std::vec::Vec<bool> {
                let mut out = ::std::vec::Vec::new();
                #(#cell_presence_pushes)*
                out
            }
        }

        ::appframe::__appframe_postgres! {
            #[automatically_derived]
            impl #impl_generics ::appframe::db::postgres::PgInsertRow for #insert #type_generics #where_clause {
                #[allow(unused_variables, unused_assignments, unused_mut)]
                fn bind_insert_column(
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
        impl #impl_generics ::appframe::db::Insertable for #name #type_generics #where_clause {
            type Insert = #insert #type_generics;
        }

        impl #impl_generics ::core::convert::From<#name #type_generics> for #insert #type_generics #where_clause {
            fn from(value: #name #type_generics) -> Self {
                Self {
                    #(#from_model_fields),*
                }
            }
        }

        #write_guard_row

        #model_methods
    })
}

/// The field name as a column and method suffix: a raw identifier loses `r#`.
fn field_text(name: &syn::Ident) -> String {
    name.to_string().trim_start_matches("r#").to_owned()
}

/// The insert type of a flattened field: its last path segment plus `Insert`.
fn insert_type(ty: &Type) -> Type {
    let Type::Path(path) = ty else {
        return ty.clone();
    };

    let mut path = path.clone();
    if let Some(segment) = path.path.segments.last_mut() {
        segment.ident = format_ident!("{}Insert", segment.ident);
    }

    Type::Path(path)
}

/// The type inside `Option<...>`, or the type itself.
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
