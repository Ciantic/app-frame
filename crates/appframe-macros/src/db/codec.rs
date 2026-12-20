//! Derive of `appframe::db::DbCodec` and `ArrayElement` for one-field tuple newtypes.

use proc_macro2::TokenStream;
use quote::quote;
use syn::Data;
use syn::DeriveInput;
use syn::Fields;

pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new_spanned(
            input,
            "`DbCodec` can only be derived for a one-field tuple struct",
        ));
    };
    let Fields::Unnamed(fields) = &data.fields else {
        return Err(syn::Error::new_spanned(
            &data.fields,
            "`DbCodec` requires a one-field tuple struct, such as `OrderId(pub Uuid)`",
        ));
    };
    if fields.unnamed.len() != 1 {
        return Err(syn::Error::new_spanned(
            &data.fields,
            "`DbCodec` requires exactly one field",
        ));
    }

    let name = &input.ident;
    let inner_ty = &fields.unnamed[0].ty;
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();

    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics ::appframe::db::DbCodec for #name #type_generics #where_clause {
            const VALUE_KIND: ::appframe::db::ValueKind =
                <#inner_ty as ::appframe::db::DbCodec>::VALUE_KIND;

            fn bind_db(
                &self,
                args: &mut ::appframe::db::DbArguments,
            ) -> ::core::result::Result<(), ::sqlx::Error> {
                <#inner_ty as ::appframe::db::DbCodec>::bind_db(&self.0, args)
            }

            fn bind_null(
                args: &mut ::appframe::db::DbArguments,
            ) -> ::core::result::Result<(), ::sqlx::Error> {
                <#inner_ty as ::appframe::db::DbCodec>::bind_null(args)
            }

            fn decode_db(
                row: &::appframe::db::DbRow,
                col: &str,
            ) -> ::core::result::Result<Self, ::sqlx::Error> {
                <#inner_ty as ::appframe::db::DbCodec>::decode_db(row, col).map(Self)
            }

            fn bind_list_refs<'a>(
                values: impl ::core::iter::Iterator<Item = &'a Self>,
                args: &mut ::appframe::db::DbArguments,
            ) -> ::core::result::Result<(), ::sqlx::Error>
            where
                Self: 'a,
            {
                <#inner_ty as ::appframe::db::DbCodec>::bind_list_refs(
                    values.map(|v| &v.0),
                    args,
                )
            }
        }

        ::appframe::__appframe_postgres! {
            #[automatically_derived]
            impl #impl_generics ::appframe::db::postgres::PgColumn for #name #type_generics #where_clause {
                fn bind_column<'a>(
                    values: impl ::core::iter::Iterator<Item = ::core::option::Option<&'a Self>>,
                    args: &mut ::sqlx::postgres::PgArguments,
                ) -> ::core::result::Result<(), ::sqlx::Error>
                where
                    Self: 'a,
                {
                    <#inner_ty as ::appframe::db::postgres::PgColumn>::bind_column(
                        values.map(|opt| opt.map(|v| &v.0)),
                        args,
                    )
                }
            }
        }
    })
}
