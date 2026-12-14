//! Derive macros for `dbkit`: model metadata, query, patch, insert, merge, delete and value types; see `docs/dbkit/`.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::format_ident;
use quote::quote;
use syn::DeriveInput;
use syn::Expr;

mod annotations;
mod derive_columns;
mod derive_delete;
mod derive_insert;
mod derive_keys;
mod derive_merge;
mod derive_patch;
mod derive_projection;
mod derive_query;
mod derive_value;

/// Reads a model's `#[db(...)]` annotations and generates `impl dbkit::Model`; see `docs/dbkit/annotations.md`.
#[proc_macro_derive(DbModel, attributes(db))]
pub fn derive_db_model(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as DeriveInput);

    match expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Records a value type's `pgtype` and optional `pgdefault` in `impl dbkit::DbType`; see `docs/dbkit/annotations.md`.
#[proc_macro_derive(DbType, attributes(db))]
pub fn derive_db_type(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as DeriveInput);

    match expand_type(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Generates `<Model>Patch` and `Model::patch`; see `docs/dbkit/patch-builder.md`.
#[proc_macro_derive(DbPatch, attributes(db))]
pub fn derive_db_patch(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as DeriveInput);

    match derive_patch::expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Generates `<Model>Merge` and `Model::merge` for PostgreSQL `MERGE` upserts.
#[proc_macro_derive(DbMerge, attributes(db))]
pub fn derive_db_merge(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as DeriveInput);

    match derive_merge::expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Generates `<Model>Insert` and `Model::insert`; see `docs/dbkit/insert-builder.md`.
#[proc_macro_derive(DbInsert, attributes(db))]
pub fn derive_db_insert(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as DeriveInput);

    match derive_insert::expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Adds `Model::delete(entries)`; see `docs/dbkit/delete-builder.md`.
#[proc_macro_derive(DbDelete, attributes(db))]
pub fn derive_db_delete(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as DeriveInput);

    match derive_delete::expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Generates `impl From<&T> for T` for a one-field tuple struct, so a column handle takes `&value`; T must be `Clone`.
#[proc_macro_derive(DbValue)]
pub fn derive_db_value(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as DeriveInput);

    match derive_value::expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Generates `<Model>Column`, `<Model>Columns`, `<Model>Select`, `Model::query()`, and `impl dbkit::Queryable`.
#[proc_macro_derive(DbQuery, attributes(db))]
pub fn derive_db_query(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as DeriveInput);

    match derive_query::expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Generates `dbkit::QueryProjection<Model>` for a static DTO projection struct.
#[proc_macro_derive(DbProjection, attributes(db))]
pub fn derive_db_projection(input: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(input as DeriveInput);

    match derive_projection::expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

fn expand(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let annotations = annotations::parse(input)?;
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
                pg_type,
                pg_default,
                query_ops,
                orderable,
                generated,
                triggers,
            } => {
                let literal = name.to_string();
                let literal = literal.trim_start_matches("r#");
                let ty = annotations::underlying(ty);
                let pg_type = match pg_type {
                    annotations::PgType::Declared(pg_type) => quote!(#pg_type),
                    annotations::PgType::Inherited => quote!(<#ty as ::dbkit::DbType>::PG_TYPE),
                };
                let pg_default = match pg_default {
                    annotations::PgDefault::Declared(default) => {
                        quote!(::core::option::Option::Some(#default))
                    }
                    annotations::PgDefault::None => quote!(::core::option::Option::None),
                    annotations::PgDefault::Inherited => {
                        quote!(<#ty as ::dbkit::DbType>::PG_DEFAULT)
                    }
                };
                let generated = match generated {
                    Some(expression) => quote!(::core::option::Option::Some(#expression)),
                    None => quote!(::core::option::Option::None),
                };
                let query_ops: Vec<TokenStream2> = query_ops
                    .iter()
                    .map(|operator| {
                        let operator =
                            syn::Ident::new(operator.variant(), proc_macro2::Span::call_site());
                        quote!(::dbkit::FilterOperator::#operator)
                    })
                    .collect();
                let triggers: Vec<TokenStream2> = triggers
                    .iter()
                    .map(|trigger| {
                        let name = &trigger.name;
                        let table = &trigger.table;
                        quote! {
                            ::dbkit::TriggerRef {
                                name: #name,
                                table: #table,
                            }
                        }
                    })
                    .collect();
                syn::parse_quote! {
                    columns.push(::dbkit::ColumnMeta {
                        name: #literal,
                        pg_type: #pg_type,
                        pg_default: #pg_default,
                        nullable: #nullable,
                        generated: #generated,
                        orderable: #orderable,
                        query_ops: &[#(#query_ops),*],
                        triggers: &[#(#triggers),*],
                    });
                }
            }
            annotations::Column::Flattened { name, ty } => syn::parse_quote! {
                match <#ty as ::dbkit::Model>::meta() {
                    ::dbkit::Meta::Fragment(fragment) => {
                        columns.extend_from_slice(fragment.columns);
                    }
                    ::dbkit::Meta::Table(meta) => panic!(
                        "`#[db(flatten)]` field `{}` has type `{}`, which is a table; \
                         flattened fields must be `#[db(fragment)]` structs",
                        ::core::stringify!(#name),
                        meta.table,
                    ),
                    ::dbkit::Meta::SubQuery(_) => panic!(
                        "`#[db(flatten)]` field `{}` has type `{}`, which is a subquery; \
                         flattened fields must be `#[db(fragment)]` structs",
                        ::core::stringify!(#name),
                        ::core::stringify!(#ty),
                    ),
                }
            },
        })
        .collect();

    let metadata = match &annotations.shape {
        annotations::Shape::Fragment => quote! {
            static META: ::std::sync::OnceLock<::dbkit::TableFragment> =
                ::std::sync::OnceLock::new();

            ::dbkit::Meta::Fragment(META.get_or_init(|| {
                let mut columns: ::std::vec::Vec<::dbkit::ColumnMeta> =
                    ::std::vec::Vec::new();
                #(#push_columns)*

                ::dbkit::TableFragment {
                    columns: ::std::boxed::Box::leak(columns.into_boxed_slice()),
                }
            }))
        },
        annotations::Shape::SubQuery(sql) => {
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
            let tenant = match &annotations.tenant {
                Some(tenant) => {
                    let column = syn::LitStr::new(
                        tenant.to_string().trim_start_matches("r#"),
                        tenant.span(),
                    );
                    quote!(::core::option::Option::Some(#column))
                }
                None => quote!(::core::option::Option::None),
            };

            quote! {
                static META: ::std::sync::OnceLock<::dbkit::SubQuery> =
                    ::std::sync::OnceLock::new();

                ::dbkit::Meta::SubQuery(META.get_or_init(|| {
                    let mut columns: ::std::vec::Vec<::dbkit::ColumnMeta> =
                        ::std::vec::Vec::new();
                    #(#push_columns)*

                    ::dbkit::SubQuery {
                        sql: #sql,
                        columns: ::std::boxed::Box::leak(columns.into_boxed_slice()),
                        tiebreaker: &[#(#tiebreaker),*],
                        query_permissions: &[#(#query_permissions),*],
                        tenant: #tenant,
                    }
                }))
            }
        }
        annotations::Shape::Table(table) => {
            let primary_key: Vec<String> = annotations
                .primary_key
                .iter()
                .map(|name| name.to_string().trim_start_matches("r#").to_owned())
                .collect();
            let version = optional(annotations.version.as_ref());
            let created_at = optional(annotations.created_at.as_ref());
            let updated_at = optional(annotations.updated_at.as_ref());
            let tenant = optional(annotations.tenant.as_ref());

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
                        ::dbkit::ForeignKey {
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
                        ::dbkit::UniqueKey {
                            columns: &[#(#columns),*],
                        }
                    }
                })
                .collect();

            let indexes: Vec<TokenStream2> = annotations
                .indexes
                .iter()
                .map(|index| {
                    let name = &index.name;
                    let columns: Vec<&str> = index.columns.iter().map(String::as_str).collect();
                    quote! {
                        ::dbkit::Index {
                            name: #name,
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
                        ::dbkit::TriggerRef {
                            name: #name,
                            table: #table,
                        }
                    }
                })
                .collect();

            let trigger_definitions: Vec<TokenStream2> = annotations
                .trigger_definitions
                .iter()
                .map(|trigger| {
                    let name = &trigger.name;
                    let table = &trigger.table;
                    let timing = match trigger.timing {
                        annotations::TriggerTiming::Before => {
                            quote!(::dbkit::TriggerTiming::Before)
                        }
                        annotations::TriggerTiming::After => quote!(::dbkit::TriggerTiming::After),
                    };
                    let events: Vec<TokenStream2> = trigger
                        .events
                        .iter()
                        .map(|event| match event {
                            annotations::TriggerEvent::Insert => {
                                quote!(::dbkit::TriggerEvent::Insert)
                            }
                            annotations::TriggerEvent::Update => {
                                quote!(::dbkit::TriggerEvent::Update)
                            }
                            annotations::TriggerEvent::Delete => {
                                quote!(::dbkit::TriggerEvent::Delete)
                            }
                            annotations::TriggerEvent::Truncate => {
                                quote!(::dbkit::TriggerEvent::Truncate)
                            }
                        })
                        .collect();
                    let level = match trigger.level {
                        annotations::TriggerLevel::Row => quote!(::dbkit::TriggerLevel::Row),
                        annotations::TriggerLevel::Statement => {
                            quote!(::dbkit::TriggerLevel::Statement)
                        }
                    };
                    let condition = optional(trigger.condition.as_deref());
                    let function = &trigger.function;
                    let language = &trigger.language;
                    let body = &trigger.body;

                    quote! {
                        ::dbkit::Trigger {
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
                static META: ::std::sync::OnceLock<::dbkit::TableMeta> =
                    ::std::sync::OnceLock::new();

                ::dbkit::Meta::Table(META.get_or_init(|| {
                    let mut columns: ::std::vec::Vec<::dbkit::ColumnMeta> =
                        ::std::vec::Vec::new();
                    #(#push_columns)*

                    let foreign_keys: ::std::vec::Vec<::dbkit::ForeignKey> =
                        vec![#(#foreign_keys),*];
                    let unique_keys: ::std::vec::Vec<::dbkit::UniqueKey> =
                        vec![#(#unique_keys),*];
                    let indexes: ::std::vec::Vec<::dbkit::Index> = vec![#(#indexes),*];
                    let triggers: ::std::vec::Vec<::dbkit::TriggerRef> = vec![#(#triggers),*];
                    let trigger_definitions: ::std::vec::Vec<::dbkit::Trigger> =
                        vec![#(#trigger_definitions),*];

                    ::dbkit::TableMeta {
                        table: #table,
                        primary_key: &[#(#primary_key),*],
                        version: #version,
                        created_at: #created_at,
                        updated_at: #updated_at,
                        tenant: #tenant,
                        columns: ::std::boxed::Box::leak(columns.into_boxed_slice()),
                        foreign_keys: ::std::boxed::Box::leak(foreign_keys.into_boxed_slice()),
                        unique_keys: ::std::boxed::Box::leak(unique_keys.into_boxed_slice()),
                        indexes: ::std::boxed::Box::leak(indexes.into_boxed_slice()),
                        triggers: ::std::boxed::Box::leak(triggers.into_boxed_slice()),
                        trigger_definitions:
                            ::std::boxed::Box::leak(trigger_definitions.into_boxed_slice()),
                        tiebreaker: #tiebreaker,
                        query_permissions: &[#(#query_permissions),*],
                    }
                }))
            }
        }
    };

    let keys = derive_keys::expand(input, &annotations)?;
    let tenant_owned = match (&annotations.shape, &annotations.tenant) {
        (annotations::Shape::Table(_) | annotations::Shape::SubQuery(_), Some(tenant)) => {
            let column =
                syn::LitStr::new(tenant.to_string().trim_start_matches("r#"), tenant.span());

            quote! {
                #[automatically_derived]
                impl #impl_generics ::dbkit::TenantOwned for #name #type_generics
                    #where_clause
                {
                    const TENANT_COLUMN: &'static str = #column;
                }
            }
        }
        _ => quote!(),
    };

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
                        ::dbkit::Relation::new(
                            #rel_name,
                            ::dbkit::Cardinality::#card,
                            &[#(#local_key),*],
                            &[#(#target_key),*],
                        )
                    },
                    annotations::RelationKeys::Inverse(path) => quote! {
                        #path.inverse(#rel_name, ::dbkit::Cardinality::#card)
                    },
                };
                if !rel.includable {
                    expr = quote!(#expr.with_includable(false));
                }
                quote! {
                    pub const #const_name: ::dbkit::Relation<#name, #target> = #expr;
                }
            })
            .collect();

        quote! {
            impl #name {
                #(#items)*
            }
        }
    };

    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics ::dbkit::Model for #name #type_generics #where_clause {
            const ENTITY_NAME: &'static str = ::core::stringify!(#name);

            fn meta() -> ::dbkit::Meta {
                #metadata
            }
        }

        #keys

        #tenant_owned

        #relations
    })
}

fn foreign_key_action(action: annotations::ForeignKeyAction) -> TokenStream2 {
    match action {
        annotations::ForeignKeyAction::NoAction => quote!(::dbkit::ForeignKeyAction::NoAction),
        annotations::ForeignKeyAction::Restrict => quote!(::dbkit::ForeignKeyAction::Restrict),
        annotations::ForeignKeyAction::Cascade => quote!(::dbkit::ForeignKeyAction::Cascade),
        annotations::ForeignKeyAction::SetNull => quote!(::dbkit::ForeignKeyAction::SetNull),
        annotations::ForeignKeyAction::SetDefault => {
            quote!(::dbkit::ForeignKeyAction::SetDefault)
        }
    }
}

fn optional<T: ToString>(name: Option<T>) -> Expr {
    match name {
        Some(name) => {
            let name = name.to_string();
            syn::parse_quote!(::core::option::Option::Some(#name))
        }
        None => syn::parse_quote!(::core::option::Option::None),
    }
}

fn expand_type(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let annotations = annotations::parse_type(input)?;
    let name = &input.ident;
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();
    let pg_type = &annotations.pg_type;
    let pg_default = optional(annotations.pg_default.as_deref());
    let schema_impl = expand_type_schema(input, &annotations);

    Ok(syn::parse_quote! {
        #[automatically_derived]
        impl #impl_generics ::dbkit::DbType for #name #type_generics #where_clause {
            const PG_TYPE: &'static str = #pg_type;
            const PG_DEFAULT: ::core::option::Option<&'static str> = #pg_default;
        }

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
        quote!(::dbkit::SchemaExpr::UuidV7)
    } else if is_email {
        quote!(::dbkit::SchemaExpr::Email)
    } else {
        quote!({
            #[allow(unused_imports)]
            use ::dbkit::wire_schema::FallbackSchema as _;
            #[allow(unused_imports)]
            use ::dbkit::wire_schema::HasSchema as _;
            (&&::dbkit::SchemaProbe::<#inner_ty>::new()).probe_schema()
        })
    };

    if let Some(min) = min_len {
        base = quote!(::dbkit::SchemaExpr::min(#base, #min));
    }
    if let Some(max) = max_len {
        base = quote!(::dbkit::SchemaExpr::max(#base, #max));
    }

    quote! {
        #[automatically_derived]
        impl ::dbkit::Schema for #name {
            fn schema() -> ::dbkit::SchemaExpr {
                ::dbkit::SchemaExpr::brand_primitive(::core::stringify!(#name), #base)
            }
        }
    }
}
