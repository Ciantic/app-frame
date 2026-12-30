//! Derive of `DbType`, `DbCodec`, `PgColumn`, and `ArrayElement` for JSON-serialized structs and enums.

use super::annotations;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::DeriveInput;
use syn::GenericParam;
use syn::parse_quote;

pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let annotations = annotations::parse_json_type(input)?;
    let name = &input.ident;
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();
    let pg_type = &annotations.pg_type;
    let sqlite_type = &annotations.sqlite_type;
    let default_sql = match (&annotations.pg_default, &annotations.sqlite_default) {
        (Some(pg), Some(sq)) => quote!(
            ::core::option::Option::Some(::appframe::db::DialectSql {
                postgres: #pg,
                sqlite: #sq,
            })
        ),
        _ => quote!(::core::option::Option::None),
    };

    let mut codec_generics = input.generics.clone();
    for param in &input.generics.params {
        if let GenericParam::Type(tp) = param {
            let ident = &tp.ident;
            codec_generics.make_where_clause().predicates.push(
                parse_quote!(#ident: ::appframe::serde::Serialize + ::appframe::serde::de::DeserializeOwned),
            );
        }
    }
    let (codec_impl_generics, _, codec_where_clause) = codec_generics.split_for_impl();

    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics ::appframe::db::DbType for #name #type_generics #where_clause {
            const SQL_TYPE: ::appframe::db::DialectSql = ::appframe::db::DialectSql {
                postgres: #pg_type,
                sqlite: #sqlite_type,
            };
            const DEFAULT_SQL: ::core::option::Option<::appframe::db::DialectSql> = #default_sql;
        }

        #[automatically_derived]
        impl #codec_impl_generics ::appframe::db::DbCodec for #name #type_generics #codec_where_clause {
            const VALUE_KIND: ::appframe::db::ValueKind =
                ::appframe::db::ValueKind::Scalar(::appframe::db::ScalarKind::Json);

            fn bind_db(
                &self,
                args: &mut ::appframe::db::DbArguments,
            ) -> ::core::result::Result<(), ::sqlx::Error> {
                ::appframe::db::json::bind_json(self, args)
            }

            fn bind_null(
                args: &mut ::appframe::db::DbArguments,
            ) -> ::core::result::Result<(), ::sqlx::Error> {
                ::appframe::db::json::bind_json_null(args)
            }

            fn decode_db(
                row: &::appframe::db::DbRow,
                col: &str,
            ) -> ::core::result::Result<Self, ::sqlx::Error> {
                ::appframe::db::json::decode_json(row, col)
            }

            fn bind_list_refs<'a>(
                values: impl ::core::iter::Iterator<Item = &'a Self>,
                args: &mut ::appframe::db::DbArguments,
            ) -> ::core::result::Result<(), ::sqlx::Error>
            where
                Self: 'a,
            {
                ::appframe::db::json::bind_json_list_refs(values, args)
            }
        }

        ::appframe::__appframe_postgres! {
            #[automatically_derived]
            impl #codec_impl_generics ::appframe::db::postgres::PgColumn for #name #type_generics #codec_where_clause {
                fn bind_column<'a>(
                    values: impl ::core::iter::Iterator<Item = ::core::option::Option<&'a Self>>,
                    args: &mut ::sqlx::postgres::PgArguments,
                ) -> ::core::result::Result<(), ::sqlx::Error>
                where
                    Self: 'a,
                {
                    ::appframe::db::postgres::bind_json_column(values, args)
                }
            }

            #[automatically_derived]
            impl #codec_impl_generics ::appframe::db::postgres::PgArrayElement for #name #type_generics #codec_where_clause {
                fn bind_pg_vec(
                    values: &[Self],
                    args: &mut ::sqlx::postgres::PgArguments,
                ) -> ::core::result::Result<(), ::sqlx::Error> {
                    ::appframe::db::postgres::bind_json_vec(values, args)
                }

                fn bind_pg_vec_null(
                    args: &mut ::sqlx::postgres::PgArguments,
                ) -> ::core::result::Result<(), ::sqlx::Error> {
                    ::appframe::db::postgres::bind_json_vec_null(args)
                }

                fn decode_pg_vec(
                    row: &::sqlx::postgres::PgRow,
                    col: &str,
                ) -> ::core::result::Result<::std::vec::Vec<Self>, ::sqlx::Error> {
                    ::appframe::db::postgres::decode_json_vec(row, col)
                }
            }
        }

        #[automatically_derived]
        impl #codec_impl_generics ::appframe::db::ArrayElement for #name #type_generics #codec_where_clause {}
    })
}
