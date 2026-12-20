//! `#[derive(Stateful)]` macro: generates `FromState`, `SetState`, and optional `HasDb` for named struct fields.

use proc_macro2::TokenStream;
use quote::quote;
use syn::DeriveInput;
use syn::Fields;
use syn::spanned::Spanned;

struct FieldAttr {
    skip: bool,
    db: bool,
}

pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let ident = &input.ident;
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();

    let syn::Data::Struct(data) = &input.data else {
        return Err(syn::Error::new_spanned(
            input,
            "`Stateful` can only be derived on a struct",
        ));
    };

    let Fields::Named(fields) = &data.fields else {
        return Err(syn::Error::new_spanned(
            input,
            "`Stateful` requires a struct with named fields",
        ));
    };

    let mut impls = Vec::new();
    let mut db_field: Option<(&syn::Ident, &syn::Type)> = None;
    for field in &fields.named {
        let attr = parse_state_attr(field)?;
        if attr.skip && attr.db {
            return Err(syn::Error::new(
                field.span(),
                "cannot combine `#[state(skip)]` and `#[state(db)]` on the same field",
            ));
        }
        if attr.skip {
            continue;
        }
        let field_ident = field.ident.as_ref().expect("named field");
        let ty = &field.ty;
        if attr.db {
            if db_field.is_some() {
                return Err(syn::Error::new(
                    field.span(),
                    "only one field may be marked `#[state(db)]`",
                ));
            }
            db_field = Some((field_ident, ty));
        }
        impls.push(quote! {
            #[automatically_derived]
            impl #impl_generics ::appframe::state::FromState<#ty, ::appframe::state::Root> for #ident #type_generics #where_clause {
                fn from_state(&self) -> &#ty {
                    &self.#field_ident
                }
            }

            #[automatically_derived]
            impl #impl_generics ::appframe::state::SetState<#ty, ::appframe::state::Root> for #ident #type_generics #where_clause {
                fn set_state(&mut self, value: #ty) {
                    self.#field_ident = value;
                }
            }
        });
    }

    if let Some((field_ident, ty)) = db_field {
        impls.push(quote! {
            #[automatically_derived]
            impl #impl_generics ::appframe::state::HasDb for #ident #type_generics #where_clause {
                type Db = #ty;

                fn db(&self) -> &#ty {
                    &self.#field_ident
                }

                fn set_db(&mut self, db: #ty) {
                    self.#field_ident = db;
                }
            }
        });
    }

    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics ::appframe::state::FromState<#ident #type_generics, ::appframe::state::SelfIdx> for #ident #type_generics #where_clause {
            fn from_state(&self) -> &#ident #type_generics {
                self
            }
        }

        #(#impls)*
    })
}

fn parse_state_attr(field: &syn::Field) -> syn::Result<FieldAttr> {
    let mut parsed = FieldAttr {
        skip: false,
        db: false,
    };
    for attr in &field.attrs {
        if !attr.path().is_ident("state") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("skip") {
                parsed.skip = true;
                Ok(())
            } else if meta.path.is_ident("db") {
                parsed.db = true;
                Ok(())
            } else {
                Err(meta.error("expected `#[state(skip)]` or `#[state(db)]`"))
            }
        })?;
    }
    Ok(parsed)
}
