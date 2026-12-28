//! Generation of `{Model}PK` and `{Model}PKV`, decoded by column name.

use super::annotations;
use super::annotations::Column;
use proc_macro2::TokenStream;
use quote::format_ident;
use quote::quote;
use syn::DeriveInput;
use syn::Ident;
use syn::Type;
use syn::Visibility;

pub(crate) fn expand(
    input: &DeriveInput,
    annotations: &annotations::Annotations,
) -> syn::Result<TokenStream> {
    if !matches!(annotations.shape, annotations::Shape::Table(_)) {
        return Ok(quote!());
    }

    let name = &input.ident;
    let visibility = &input.vis;
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();

    let mut key = Vec::new();
    for field in &annotations.primary_key {
        key.push(column(annotations, field)?);
    }

    let pk_ident = format_ident!("{name}PK");
    let pkv_ident = format_ident!("{name}PKV");

    let version = annotations.version.as_ref();

    let pk_doc = format!("The primary key of [`{name}`].");
    let pk = key_struct(annotations, &pk_ident, visibility, &key, pk_doc);

    let pkv = if let Some(version_col) = version {
        let mut fields = key.clone();
        fields.push(column(annotations, version_col)?);
        let doc = format!("The primary key and version of [`{name}`].");
        key_struct(annotations, &pkv_ident, visibility, &fields, doc)
    } else {
        let doc =
            format!("The primary key of [`{name}`]; unversioned, so this aliases [`{pk_ident}`].");
        quote! {
            #[doc = #doc]
            #[allow(dead_code)]
            #visibility type #pkv_ident = #pk_ident;
        }
    };

    let pk_fields: Vec<&Ident> = key.iter().map(|(field, _)| *field).collect();
    let pk_method = quote! {
        impl #impl_generics #name #type_generics #where_clause {
            #[doc = "Extracts the primary key of this row."]
            #[allow(dead_code)]
            pub fn pk(&self) -> #pk_ident {
                #pk_ident {
                    #(#pk_fields: self.#pk_fields.clone()),*
                }
            }
        }
    };

    Ok(quote! {
        #pk
        #pkv
        #pk_method
    })
}

/// The key fields as written in the model: primary key, then version.
fn key_struct(
    annotations: &annotations::Annotations,
    name: &Ident,
    visibility: &Visibility,
    fields: &[(&Ident, &Type)],
    doc: String,
) -> TokenStream {
    let mut definitions = Vec::new();
    let mut decoders = Vec::new();
    let mut schema_fields = Vec::new();

    for (field, ty) in fields {
        let literal = syn::LitStr::new(&annotations.sql_name(field), field.span());

        definitions.push(quote!(#[serde(rename=#literal)] pub #field: #ty));
        decoders.push(quote!(#field: <#ty as ::appframe::db::DbCodec>::decode_db(row, #literal)?));
        schema_fields.push(quote! {
            fields.push(::appframe::schema::SchemaField::new(
                #literal,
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
        #visibility struct #name {
            #(#definitions),*
        }

        #[automatically_derived]
        impl ::appframe::schema::Schema for #name {
            fn schema() -> ::appframe::schema::SchemaExpr {
                let mut fields = ::std::vec::Vec::new();
                #(#schema_fields)*
                ::appframe::schema::SchemaExpr::named(
                    ::core::stringify!(#name),
                    ::appframe::schema::SchemaExpr::obj(fields, ::core::option::Option::None),
                    ::core::option::Option::None,
                )
            }
        }

        #[automatically_derived]
        impl ::appframe::db::FromDbRow for #name {
            fn from_db_row(
                row: &::appframe::db::DbRow,
            ) -> ::core::result::Result<Self, ::sqlx::Error> {
                ::core::result::Result::Ok(Self {
                    #(#decoders),*
                })
            }
        }
    }
}

/// Looks up the scalar field behind a role annotation.
fn column<'a>(
    annotations: &'a annotations::Annotations,
    field: &Ident,
) -> syn::Result<(&'a Ident, &'a Type)> {
    annotations
        .columns
        .iter()
        .find_map(|column| match column {
            Column::Scalar { name, ty, .. } if name == field => Some((name, ty)),
            _ => None,
        })
        .ok_or_else(|| {
            syn::Error::new_spanned(
                field,
                "a primary key or version column must be a scalar field",
            )
        })
}
