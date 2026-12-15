//! `#[derive(Stateful)]` macro: generates `FromState` and `SetState` for named struct fields.

use proc_macro2::TokenStream;
use quote::quote;
use syn::DeriveInput;
use syn::Fields;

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
    for field in &fields.named {
        if has_skip_attr(field)? {
            continue;
        }
        let field_ident = field.ident.as_ref().expect("named field");
        let ty = &field.ty;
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

fn has_skip_attr(field: &syn::Field) -> syn::Result<bool> {
    let mut skip = false;
    for attr in &field.attrs {
        if !attr.path().is_ident("state") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("skip") {
                skip = true;
                Ok(())
            } else {
                Err(meta.error("expected `#[state(skip)]`"))
            }
        })?;
    }
    Ok(skip)
}
