//! Derive of `DbQuery`: `<Model>Column`, `<Model>Columns`, `<Model>Select`, `Model::query()`, and `Queryable`.

use super::annotations;
use super::annotations::Column;
use super::columns;
use proc_macro2::TokenStream;
use quote::format_ident;
use quote::quote;
use syn::DeriveInput;
use syn::Type;

pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let annotations = annotations::parse(input)?;
    let columns = columns::expand(input, &annotations)?;
    let name = &input.ident;
    let columns_type = format_ident!("{name}Column");
    let select = format_ident!("{name}Select");
    let doc = format!(
        "One row of [`{name}`] decoded from a projection: every column is a \
         [`appframe::db::Selected`], `Set` when the query selected it and `Absent` otherwise."
    );
    let generics = &input.generics;
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();

    let mut definitions = Vec::new();
    let mut decoders = Vec::new();
    let mut selected_decoders = Vec::new();
    let mut emptiness = Vec::new();

    for column in &annotations.columns {
        match column {
            Column::Flattened { name: field, ty } => {
                let nested = select_type(ty);
                definitions.push(quote! {
                    #[serde(default, skip_serializing_if = "::appframe::db::SelectRow::is_empty")]
                    pub #field: #nested
                });
                emptiness.push(quote! { ::appframe::db::SelectRow::is_empty(&self.#field) });
                decoders.push(quote! {
                    #field: <#nested as ::sqlx::FromRow<'r, ::sqlx::postgres::PgRow>>::from_row(row)?
                });
                selected_decoders.push(quote! {
                    #field: <#nested as ::appframe::db::SelectRow>::from_row_selected(
                        row,
                        selected,
                        ::appframe::db::IncludedMap::new(),
                    )?
                });
            }
            Column::Scalar {
                name: field, ty, ..
            } => {
                definitions.push(quote! {
                    #[serde(default, skip_serializing_if = "::appframe::db::Selected::is_absent")]
                    pub #field: ::appframe::db::Selected<#ty>
                });
                emptiness.push(quote! { self.#field.is_absent() });
                let literal = field.to_string();
                let literal = literal.trim_start_matches("r#");
                decoders.push(quote! {
                    #field: ::appframe::db::selected(row, #literal)?
                });
                selected_decoders.push(quote! {
                    #field: ::appframe::db::selected_if(row, #literal, selected)?
                });
            }
        }
    }

    let empty = if emptiness.is_empty() {
        quote!(self.included.is_empty())
    } else {
        quote!(#(#emptiness)&&* && self.included.is_empty())
    };

    let register_relations: Vec<TokenStream> = annotations
        .relations
        .iter()
        .filter(|rel| rel.includable)
        .map(|rel| {
            let const_name = format_ident!("{}", rel.name.to_ascii_uppercase());
            quote! {
                graph.register_relation(Self::#const_name);
            }
        })
        .collect();
    let register_fn = if register_relations.is_empty() {
        quote!()
    } else {
        quote! {
            fn register_relations(graph: &mut ::appframe::db::QueryGraph) {
                #(#register_relations)*
            }
        }
    };

    let tenant_filterable = match (&annotations.shape, &annotations.tenant) {
        (annotations::Shape::Table(_) | annotations::Shape::SubQuery(_), Some(tenant)) => {
            let is_filterable = annotations.columns.iter().any(|col| match col {
                annotations::Column::Scalar {
                    name, query_ops, ..
                } => {
                    name == tenant
                        && query_ops.iter().any(|op| {
                            matches!(
                                op,
                                annotations::FilterOperator::Eq | annotations::FilterOperator::Any
                            )
                        })
                }
                _ => false,
            });
            if is_filterable {
                quote! {
                    #[automatically_derived]
                    impl #impl_generics ::appframe::db::TenantFilterable for #name #type_generics
                        #where_clause
                    {}
                }
            } else {
                quote!()
            }
        }
        _ => quote!(),
    };

    Ok(quote! {
        #columns

        #[doc = #doc]
        #[derive(
            Debug,
            Clone,
            Default,
            PartialEq,
            ::serde::Serialize,
            ::serde::Deserialize,
        )]
        pub struct #select #generics {
            #(#definitions,)*
            #[serde(flatten, default, skip_serializing_if = "::appframe::db::IncludedMap::is_empty")]
            pub included: ::appframe::db::IncludedMap,
        }

        impl #generics ::appframe::db::SelectRow for #select {
            /// Whether every column in the row is absent.
            fn is_empty(&self) -> bool {
                #empty
            }

            fn from_row_selected(
                row: &::sqlx::postgres::PgRow,
                selected: ::core::option::Option<&[&str]>,
                included: ::appframe::db::IncludedMap,
            ) -> ::core::result::Result<Self, ::sqlx::Error> {
                ::core::result::Result::Ok(Self {
                    #(#selected_decoders,)*
                    included,
                })
            }
        }

        impl<'r> ::sqlx::FromRow<'r, ::sqlx::postgres::PgRow> for #select {
            fn from_row(
                row: &'r ::sqlx::postgres::PgRow,
            ) -> ::core::result::Result<Self, ::sqlx::Error> {
                ::core::result::Result::Ok(Self {
                    #(#decoders,)*
                    included: ::appframe::db::IncludedMap::new(),
                })
            }
        }

        #[automatically_derived]
        impl ::appframe::db::Queryable for #name {
            type Column = #columns_type;
            type Select = #select;

            fn query_columns() -> &'static [&'static dyn ::appframe::db::ErasedColumn] {
                static COLUMNS: ::std::sync::OnceLock<&'static [&'static dyn ::appframe::db::ErasedColumn]> =
                    ::std::sync::OnceLock::new();

                *COLUMNS.get_or_init(|| {
                    let cols: ::std::vec::Vec<&'static dyn ::appframe::db::ErasedColumn> =
                        <#columns_type as ::appframe::db::Column>::all()
                            .iter()
                            .map(|c| c as &'static dyn ::appframe::db::ErasedColumn)
                            .collect();
                    ::std::boxed::Box::leak(cols.into_boxed_slice())
                })
            }

            #register_fn
        }

        #tenant_filterable
    })
}

/// The select type of a flattened field: its last path segment plus `Select`.
fn select_type(ty: &Type) -> Type {
    let Type::Path(path) = ty else {
        return ty.clone();
    };

    let mut path = path.clone();
    if let Some(segment) = path.path.segments.last_mut() {
        segment.ident = format_ident!("{}Select", segment.ident);
    }

    Type::Path(path)
}
