use super::annotations;
use super::keys;
use super::optional;
use proc_macro2::TokenStream as TokenStream2;
use quote::format_ident;
use quote::quote;
use syn::DeriveInput;

pub(crate) fn expand(
    input: &DeriveInput,
    annotations: &annotations::Annotations,
) -> syn::Result<TokenStream2> {
    let name = &input.ident;
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();

    // `Vec` because a `const` cannot splice another model's columns; built once and leaked for `'static`.
    let push_columns: Vec<TokenStream2> = annotations
        .columns
        .iter()
        .map(|column| match column {
            annotations::Column::Scalar {
                name,
                ty,
                nullable,
                sql_type,
                default_sql,
                query_ops,
                orderable,
                generated,
                auto_increment,
                triggers,
                ..
            } => {
                let literal = annotations.sql_name(name);
                let ty = annotations::underlying(ty);
                let [sql_type, default_sql] = super::storage_tokens(ty, annotations.backend.as_ref(), sql_type, default_sql);
                let generated = match generated {
                    Some([pg, sq]) => quote!(::core::option::Option::Some(::appframe::db::DialectSql { postgres: #pg, sqlite: #sq })),
                    None => quote!(::core::option::Option::None),
                };
                let auto_increment = match auto_increment {
                    Some(annotations::AutoIncrement::ByDefault) => {
                        quote!(::core::option::Option::Some(
                            ::appframe::db::AutoIncrement::ByDefault
                        ))
                    }
                    Some(annotations::AutoIncrement::Always) => {
                        quote!(::core::option::Option::Some(
                            ::appframe::db::AutoIncrement::Always
                        ))
                    }
                    None => quote!(::core::option::Option::None),
                };
                let query_ops: Vec<TokenStream2> = query_ops
                    .iter()
                    .map(|operator| {
                        let operator =
                            syn::Ident::new(operator.variant(), proc_macro2::Span::call_site());
                        quote!(::appframe::schema::FilterOperator::#operator)
                    })
                    .collect();
                let triggers: Vec<TokenStream2> = triggers
                    .iter()
                    .map(|trigger| {
                        let name = &trigger.name;
                        let table = &trigger.table;
                        quote! {
                            ::appframe::db::TriggerRef {
                                name: #name,
                                table: #table,
                            }
                        }
                    })
                    .collect();
                syn::parse_quote! {
                    columns.push(::appframe::db::ColumnMeta {
                        name: #literal,
                        value_kind: <#ty as ::appframe::db::DbCodec>::VALUE_KIND,
                        sql_type: #sql_type,
                        default_sql: #default_sql,
                        nullable: #nullable,
                        generated: #generated,
                        auto_increment: #auto_increment,
                        orderable: #orderable,
                        query_ops: &[#(#query_ops),*],
                        triggers: &[#(#triggers),*],
                    });
                }
            }
            annotations::Column::Flattened { name, ty } => syn::parse_quote! {
                match <#ty as ::appframe::db::Model>::meta() {
                    ::appframe::db::Meta::Fragment(fragment) => {
                        columns.extend_from_slice(fragment.columns);
                    }
                    ::appframe::db::Meta::Table(meta) => panic!(
                        "`#[db(flatten)]` field `{}` has type `{}`, which is a table; \
                         flattened fields must be `#[db(fragment)]` structs",
                        ::core::stringify!(#name),
                        meta.table,
                    ),
                    ::appframe::db::Meta::SubQuery(_) => panic!(
                        "`#[db(flatten)]` field `{}` has type `{}`, which is a subquery; \
                         flattened fields must be `#[db(fragment)]` structs",
                        ::core::stringify!(#name),
                        ::core::stringify!(#ty),
                    ),
                }
            },
        })
        .collect();

    let kind = match annotations.shape {
        annotations::Shape::Table(_) => Some(quote!(::appframe::db::Table)),
        annotations::Shape::SubQuery(_) => Some(quote!(::appframe::db::Subquery)),
        annotations::Shape::Fragment => None,
    };
    let fragments: Vec<_> = annotations
        .columns
        .iter()
        .filter_map(|column| match column {
            annotations::Column::Flattened { ty, .. } => Some(ty),
            _ => None,
        })
        .collect();
    let support = if let Some(backend) = &annotations.backend {
        let backend = quote!(::appframe::db::#backend);
        let schema = kind.map(|kind| quote! {
            impl #kind<#backend> for #name where #(#fragments: ::appframe::db::SupportsBackend<#backend>,)* {}
        });
        quote! {
            impl #impl_generics ::appframe::db::SupportsBackend<#backend> for #name #type_generics #where_clause {}
            #schema
        }
    } else {
        let mut generics = input.generics.clone();
        generics.params.push(syn::parse_quote!(__Backend: ?Sized));
        for fragment in fragments {
            generics
                .make_where_clause()
                .predicates
                .push(syn::parse_quote!(#fragment: ::appframe::db::SupportsBackend<__Backend>));
        }
        let (impl_backend, _, backend_where) = generics.split_for_impl();
        let schema =
            kind.map(|kind| quote!(impl<B: ::appframe::db::Backend> #kind<B> for #name where #name: ::appframe::db::SupportsBackend<B> {}));
        quote! {
            impl #impl_backend ::appframe::db::SupportsBackend<__Backend> for #name #type_generics #backend_where {}
            #schema
        }
    };

    let metadata = match &annotations.shape {
        annotations::Shape::Fragment => quote! {
            static META: ::std::sync::OnceLock<::appframe::db::TableFragment> =
                ::std::sync::OnceLock::new();

            ::appframe::db::Meta::Fragment(META.get_or_init(|| {
                let mut columns: ::std::vec::Vec<::appframe::db::ColumnMeta> =
                    ::std::vec::Vec::new();
                #(#push_columns)*

                ::appframe::db::TableFragment {
                    columns: ::std::boxed::Box::leak(columns.into_boxed_slice()),
                }
            }))
        },
        annotations::Shape::SubQuery([pg, sq]) => {
            let tiebreaker: Vec<&str> = annotations
                .tiebreaker
                .as_deref()
                .map(|tb| tb.iter().map(String::as_str).collect())
                .unwrap_or_default();
            let query_permissions: Vec<&str> = annotations
                .query_permissions
                .iter()
                .map(String::as_str)
                .collect();
            let write_guards: Vec<String> = annotations
                .write_guards
                .iter()
                .map(|name| annotations.sql_name(name))
                .collect();

            quote! {
                static META: ::std::sync::OnceLock<::appframe::db::SubQuery> =
                    ::std::sync::OnceLock::new();

                ::appframe::db::Meta::SubQuery(META.get_or_init(|| {
                    let mut columns: ::std::vec::Vec<::appframe::db::ColumnMeta> =
                        ::std::vec::Vec::new();
                    #(#push_columns)*

                    ::appframe::db::SubQuery {
                        sql: ::appframe::db::DialectSql {postgres: #pg, sqlite: #sq},
                        columns: ::std::boxed::Box::leak(columns.into_boxed_slice()),
                        tiebreaker: &[#(#tiebreaker),*],
                        query_permissions: &[#(#query_permissions),*],
                        write_guards: &[#(#write_guards),*],
                    }
                }))
            }
        }
        annotations::Shape::Table(table) => {
            let primary_key: Vec<String> = annotations
                .primary_key
                .iter()
                .map(|name| annotations.sql_name(name))
                .collect();
            let version = optional(
                annotations
                    .version
                    .as_ref()
                    .map(|name| annotations.sql_name(name)),
            );
            let created_at = optional(
                annotations
                    .created_at
                    .as_ref()
                    .map(|name| annotations.sql_name(name)),
            );
            let updated_at = optional(
                annotations
                    .updated_at
                    .as_ref()
                    .map(|name| annotations.sql_name(name)),
            );
            let write_guards: Vec<String> = annotations
                .write_guards
                .iter()
                .map(|name| annotations.sql_name(name))
                .collect();

            let foreign_keys: Vec<TokenStream2> = annotations
                .foreign_keys
                .iter()
                .map(|foreign_key| {
                    let table = &foreign_key.table;
                    let columns: Vec<&str> =
                        foreign_key.columns.iter().map(String::as_str).collect();
                    let referenced_columns: Vec<&str> = foreign_key
                        .referenced_columns
                        .iter()
                        .map(String::as_str)
                        .collect();
                    let on_delete = foreign_key_action(foreign_key.on_delete);
                    let on_update = foreign_key_action(foreign_key.on_update);

                    quote! {
                        ::appframe::db::ForeignKey {
                            columns: &[#(#columns),*],
                            table: #table,
                            referenced_columns: &[#(#referenced_columns),*],
                            on_delete: #on_delete,
                            on_update: #on_update,
                        }
                    }
                })
                .collect();

            let unique_keys: Vec<TokenStream2> = annotations
                .unique_keys
                .iter()
                .map(|columns| {
                    let columns: Vec<&str> = columns.iter().map(String::as_str).collect();
                    quote! {
                        ::appframe::db::UniqueKey {
                            columns: &[#(#columns),*],
                        }
                    }
                })
                .collect();

            let checks = annotations.checks.iter().map(|check| {
                let name = match &check.name {
                    Some(name) => quote!(::core::option::Option::Some(#name)),
                    None => quote!(::core::option::Option::None),
                };
                let [pg, sq] = &check.expression;
                quote! {
                    ::appframe::db::CheckConstraint {
                        name: #name,
                        expression: ::appframe::db::DialectSql { postgres: #pg, sqlite: #sq },
                    }
                }
            });

            let indexes: Vec<TokenStream2> = annotations
                .indexes
                .iter()
                .map(|index| {
                    let name = &index.name;
                    let sqlite_name = &index.sqlite_name;
                    let columns: Vec<&str> = index.columns.iter().map(String::as_str).collect();
                    quote! {
                        ::appframe::db::Index {
                            name: #name,
                            sqlite_name: #sqlite_name,
                            columns: &[#(#columns),*],
                        }
                    }
                })
                .collect();

            let triggers: Vec<TokenStream2> = annotations
                .triggers
                .iter()
                .map(|trigger| {
                    let name = &trigger.name;
                    let table = &trigger.table;
                    quote! {
                        ::appframe::db::TriggerRef {
                            name: #name,
                            table: #table,
                        }
                    }
                })
                .collect();

            let postgres_trigger_definitions: Vec<TokenStream2> = annotations
                .postgres_trigger_definitions
                .iter()
                .map(|trigger| {
                    let name = &trigger.name;
                    let table = &trigger.table;
                    let timing = match trigger.timing {
                        annotations::TriggerTiming::Before => {
                            quote!(::appframe::db::TriggerTiming::Before)
                        }
                        annotations::TriggerTiming::After => {
                            quote!(::appframe::db::TriggerTiming::After)
                        }
                    };
                    let events: Vec<TokenStream2> = trigger
                        .events
                        .iter()
                        .map(|event| match event {
                            annotations::TriggerEvent::Insert => {
                                quote!(::appframe::db::TriggerEvent::Insert)
                            }
                            annotations::TriggerEvent::Update => {
                                quote!(::appframe::db::TriggerEvent::Update)
                            }
                            annotations::TriggerEvent::Delete => {
                                quote!(::appframe::db::TriggerEvent::Delete)
                            }
                            annotations::TriggerEvent::Truncate => {
                                quote!(::appframe::db::TriggerEvent::Truncate)
                            }
                        })
                        .collect();
                    let level = match trigger.level {
                        annotations::TriggerLevel::Row => {
                            quote!(::appframe::db::TriggerLevel::Row)
                        }
                        annotations::TriggerLevel::Statement => {
                            quote!(::appframe::db::TriggerLevel::Statement)
                        }
                    };
                    let condition = optional(trigger.condition.as_deref());
                    let function = &trigger.function;
                    let language = &trigger.language;
                    let body = &trigger.body;

                    quote! {
                        ::appframe::db::PostgresTrigger {
                            name: #name,
                            table: #table,
                            timing: #timing,
                            events: &[#(#events),*],
                            level: #level,
                            condition: #condition,
                            function: #function,
                            language: #language,
                            body: #body,
                        }
                    }
                })
                .collect();

            let sqlite_trigger_definitions: Vec<TokenStream2> = annotations
                .sqlite_trigger_definitions
                .iter()
                .map(|trigger| {
                    let name = &trigger.name;
                    let table = &trigger.table;
                    let timing = match trigger.timing {
                        annotations::TriggerTiming::Before => {
                            quote!(::appframe::db::TriggerTiming::Before)
                        }
                        annotations::TriggerTiming::After => {
                            quote!(::appframe::db::TriggerTiming::After)
                        }
                    };
                    let events: Vec<TokenStream2> = trigger
                        .events
                        .iter()
                        .map(|event| match event {
                            annotations::TriggerEvent::Insert => {
                                quote!(::appframe::db::TriggerEvent::Insert)
                            }
                            annotations::TriggerEvent::Update => {
                                quote!(::appframe::db::TriggerEvent::Update)
                            }
                            annotations::TriggerEvent::Delete => {
                                quote!(::appframe::db::TriggerEvent::Delete)
                            }
                            annotations::TriggerEvent::Truncate => {
                                quote!(::appframe::db::TriggerEvent::Truncate)
                            }
                        })
                        .collect();
                    let update_of: Vec<&str> =
                        trigger.update_of.iter().map(String::as_str).collect();
                    let condition = optional(trigger.condition.as_deref());
                    let body = &trigger.body;

                    quote! {
                        ::appframe::db::SqliteTrigger {
                            name: #name,
                            table: #table,
                            timing: #timing,
                            events: &[#(#events),*],
                            update_of: &[#(#update_of),*],
                            condition: #condition,
                            body: #body,
                        }
                    }
                })
                .collect();

            let tiebreaker = match &annotations.tiebreaker {
                Some(tb) => {
                    let cols: Vec<&str> = tb.iter().map(String::as_str).collect();
                    quote!(::core::option::Option::Some(&[#(#cols),*]))
                }
                None => quote!(::core::option::Option::None),
            };
            let query_permissions: Vec<&str> = annotations
                .query_permissions
                .iter()
                .map(String::as_str)
                .collect();

            quote! {
                static META: ::std::sync::OnceLock<::appframe::db::TableMeta> =
                    ::std::sync::OnceLock::new();

                ::appframe::db::Meta::Table(META.get_or_init(|| {
                    let mut columns: ::std::vec::Vec<::appframe::db::ColumnMeta> =
                        ::std::vec::Vec::new();
                    #(#push_columns)*

                    let foreign_keys: ::std::vec::Vec<::appframe::db::ForeignKey> =
                        vec![#(#foreign_keys),*];
                    let unique_keys: ::std::vec::Vec<::appframe::db::UniqueKey> =
                        vec![#(#unique_keys),*];
                    let indexes: ::std::vec::Vec<::appframe::db::Index> = vec![#(#indexes),*];
                    let triggers: ::std::vec::Vec<::appframe::db::TriggerRef> =
                        vec![#(#triggers),*];
                    let postgres_trigger_definitions: ::std::vec::Vec<::appframe::db::PostgresTrigger> =
                        vec![#(#postgres_trigger_definitions),*];
                    let sqlite_trigger_definitions:
                        ::std::vec::Vec<::appframe::db::SqliteTrigger> =
                        vec![#(#sqlite_trigger_definitions),*];

                    ::appframe::db::TableMeta {
                        table: #table,
                        primary_key: &[#(#primary_key),*],
                        version: #version,
                        created_at: #created_at,
                        updated_at: #updated_at,
                        write_guards: &[#(#write_guards),*],
                        columns: ::std::boxed::Box::leak(columns.into_boxed_slice()),
                        foreign_keys: ::std::boxed::Box::leak(foreign_keys.into_boxed_slice()),
                        unique_keys: ::std::boxed::Box::leak(unique_keys.into_boxed_slice()),
                        checks: &[#(#checks),*],
                        indexes: ::std::boxed::Box::leak(indexes.into_boxed_slice()),
                        triggers: ::std::boxed::Box::leak(triggers.into_boxed_slice()),
                        postgres_trigger_definitions:
                            ::std::boxed::Box::leak(postgres_trigger_definitions.into_boxed_slice()),
                        sqlite_trigger_definitions: ::std::boxed::Box::leak(
                            sqlite_trigger_definitions.into_boxed_slice(),
                        ),
                        tiebreaker: #tiebreaker,
                        query_permissions: &[#(#query_permissions),*],
                    }
                }))
            }
        }
    };

    let keys = keys::expand(input, annotations)?;

    let relations = if annotations.relations.is_empty() {
        quote!()
    } else {
        let items: Vec<TokenStream2> = annotations
            .relations
            .iter()
            .map(|rel| {
                let const_name = format_ident!("{}", rel.name.to_ascii_uppercase());
                let rel_name = &rel.name;
                let target = &rel.target;
                let card = match rel.cardinality {
                    annotations::RelationCardinality::One => quote!(One),
                    annotations::RelationCardinality::OptionalOne => quote!(OptionalOne),
                    annotations::RelationCardinality::Many => quote!(Many),
                };
                let mut expr = match &rel.keys {
                    annotations::RelationKeys::Explicit {
                        local_key,
                        target_key,
                    } => quote! {
                        ::appframe::db::Relation::new(
                            #rel_name,
                            ::appframe::db::Cardinality::#card,
                            &[#(#local_key),*],
                            &[#(#target_key),*],
                        )
                    },
                    annotations::RelationKeys::Inverse(path) => quote! {
                        #path.inverse(#rel_name, ::appframe::db::Cardinality::#card)
                    },
                };
                if !rel.includable {
                    expr = quote!(#expr.with_includable(false));
                }
                quote! {
                    pub const #const_name: ::appframe::db::Relation<#name, #target> = #expr;
                }
            })
            .collect();

        quote! {
            impl #name {
                #(#items)*
            }
        }
    };

    let from_db_row_fields: Vec<TokenStream2> = annotations
        .columns
        .iter()
        .map(|column| match column {
            annotations::Column::Scalar { name, ty, .. } => {
                let literal = annotations.sql_name(name);
                quote!(#name: <#ty as ::appframe::db::DbCodec>::decode_db(row, #literal)?)
            }
            annotations::Column::Flattened { name, ty } => {
                quote!(#name: <#ty as ::appframe::db::FromDbRow>::from_db_row(row)?)
            }
        })
        .collect();

    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics ::appframe::db::Model for #name #type_generics #where_clause {
            const ENTITY_NAME: &'static str = ::core::stringify!(#name);

            fn meta() -> ::appframe::db::Meta {
                #metadata
            }
        }

        #[automatically_derived]
        impl #impl_generics ::appframe::db::FromDbRow for #name #type_generics #where_clause {
            fn from_db_row(
                row: &::appframe::db::DbRow,
            ) -> ::core::result::Result<Self, ::sqlx::Error> {
                ::core::result::Result::Ok(Self {
                    #(#from_db_row_fields),*
                })
            }
        }

        #support
        #keys

        #relations
    })
}

fn foreign_key_action(action: annotations::ForeignKeyAction) -> TokenStream2 {
    match action {
        annotations::ForeignKeyAction::NoAction => {
            quote!(::appframe::db::ForeignKeyAction::NoAction)
        }
        annotations::ForeignKeyAction::Restrict => {
            quote!(::appframe::db::ForeignKeyAction::Restrict)
        }
        annotations::ForeignKeyAction::Cascade => quote!(::appframe::db::ForeignKeyAction::Cascade),
        annotations::ForeignKeyAction::SetNull => quote!(::appframe::db::ForeignKeyAction::SetNull),
        annotations::ForeignKeyAction::SetDefault => {
            quote!(::appframe::db::ForeignKeyAction::SetDefault)
        }
    }
}
