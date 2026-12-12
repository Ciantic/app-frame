//! Derive of `<Model>Select`: one `Selected<T>` per column, so a missing column differs from a selected `NULL`.

use crate::annotations;
use crate::annotations::Column;
use proc_macro2::TokenStream;
use quote::format_ident;
use quote::quote;
use syn::DeriveInput;
use syn::Type;

pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let annotations = annotations::parse(input)?;
    let name = &input.ident;
    let select = format_ident!("{name}Select");
    let doc = format!(
        "One row of [`{name}`] decoded from a projection: every column is a [`dbkit::Selected`], \
         `Set` when the query selected it and `Absent` otherwise."
    );
    let generics = &input.generics;

    let mut definitions = Vec::new();
    let mut decoders = Vec::new();
    let mut selected_decoders = Vec::new();
    let mut emptiness = Vec::new();

    for column in &annotations.columns {
        match column {
            Column::Flattened { name: field, ty } => {
                let nested = select_type(ty);
                definitions.push(quote! {
                    #[serde(default, skip_serializing_if = "::dbkit::SelectRow::is_empty")]
                    pub #field: #nested
                });
                emptiness.push(quote! { ::dbkit::SelectRow::is_empty(&self.#field) });
                decoders.push(quote! {
                    #field: <#nested as ::sqlx::FromRow<'r, ::sqlx::postgres::PgRow>>::from_row(row)?
                });
                selected_decoders.push(quote! {
                    #field: <#nested as ::dbkit::SelectRow>::from_row_selected(
                        row,
                        selected,
                        ::dbkit::IncludedMap::new(),
                    )?
                });
            }
            Column::Scalar {
                name: field, ty, ..
            } => {
                definitions.push(quote! {
                    #[serde(default, skip_serializing_if = "::dbkit::Selected::is_absent")]
                    pub #field: ::dbkit::Selected<#ty>
                });
                emptiness.push(quote! { self.#field.is_absent() });
                let literal = field.to_string();
                let literal = literal.trim_start_matches("r#");
                decoders.push(quote! {
                    #field: ::dbkit::selected(row, #literal)?
                });
                selected_decoders.push(quote! {
                    #field: ::dbkit::selected_if(row, #literal, selected)?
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
            fn register_relations(graph: &mut ::dbkit::QueryGraph) {
                #(#register_relations)*
            }
        }
    };

    Ok(quote! {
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
            #[serde(flatten, default, skip_serializing_if = "::dbkit::IncludedMap::is_empty")]
            pub included: ::dbkit::IncludedMap,
        }

        impl #generics ::dbkit::SelectRow for #select {
            /// Whether every column in the row is absent.
            fn is_empty(&self) -> bool {
                #empty
            }

            fn from_row_selected(
                row: &::sqlx::postgres::PgRow,
                selected: ::core::option::Option<&[&str]>,
                included: ::dbkit::IncludedMap,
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
                    included: ::dbkit::IncludedMap::new(),
                })
            }
        }

        impl ::dbkit::Selectable for #name {
            type Select = #select;

            #register_fn
        }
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
