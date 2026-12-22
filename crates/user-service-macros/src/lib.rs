//! Proc macros for `user-service`: `#[global_permission]`, `#[tenant_permission]`, and `#[derive(OwnerTenantIds)]`.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::Data;
use syn::DeriveInput;
use syn::Fields;
use syn::FnArg;
use syn::Ident;
use syn::Index;
use syn::ItemFn;
use syn::LitStr;
use syn::Pat;
use syn::Token;
use syn::Type;
use syn::parse::Parse;
use syn::parse::ParseStream;
use syn::parse_macro_input;
use syn::parse_quote;

struct PermLit {
    scope: LitStr,
    action: LitStr,
}

impl Parse for PermLit {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let lit: LitStr = input.parse()?;
        let value = lit.value();
        let Some((scope, action)) = value.split_once(':') else {
            return Err(syn::Error::new_spanned(
                lit,
                "permission must be formatted as `\"scope:action\"`",
            ));
        };
        if scope.is_empty()
            || action.is_empty()
            || scope.chars().any(char::is_whitespace)
            || action.chars().any(char::is_whitespace)
        {
            return Err(syn::Error::new_spanned(
                lit,
                "permission scope and action must be non-empty without whitespace",
            ));
        }
        Ok(Self {
            scope: LitStr::new(scope, lit.span()),
            action: LitStr::new(action, lit.span()),
        })
    }
}

struct TenantPermArgs {
    perm: PermLit,
    from: Option<Ident>,
}

impl Parse for TenantPermArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let perm: PermLit = input.parse()?;
        let mut from = None;
        if input.peek(Token![,]) {
            input.parse::<Token![,]>()?;
            if !input.is_empty() {
                let key: Ident = input.parse()?;
                if key != "from" {
                    return Err(syn::Error::new_spanned(
                        key,
                        "expected `from = <param_name>`",
                    ));
                }
                input.parse::<Token![=]>()?;
                from = Some(input.parse()?);
            }
        }
        if !input.is_empty() {
            return Err(input.error("unexpected trailing tokens in `#[tenant_permission]`"));
        }
        Ok(Self { perm, from })
    }
}

fn has_http_route_attr(func: &ItemFn) -> bool {
    func.attrs.iter().any(|attr| {
        attr.path()
            .segments
            .last()
            .is_some_and(|seg| seg.ident == "http_route")
    })
}

fn expand_global_permission(args: PermLit, mut func: ItemFn) -> syn::Result<TokenStream2> {
    if !has_http_route_attr(&func) {
        return Err(syn::Error::new_spanned(
            &func.sig.ident,
            "`#[global_permission]` must be placed above `#[http_route(...)]`",
        ));
    }

    let scope = args.scope;
    let action = args.action;

    func.attrs.push(parse_quote! {
        #[http_route_guard(
            where(
                S: ::appframe::state::HasAuth,
                <S as ::appframe::state::HasAuth>::Auth: ::user_service::permissions::TenantSession
            ),
            before(::user_service::permissions::require_permission(#scope, #action))
        )]
    });

    Ok(quote!(#func))
}

fn expand_tenant_permission(args: TenantPermArgs, mut func: ItemFn) -> syn::Result<TokenStream2> {
    if !has_http_route_attr(&func) {
        return Err(syn::Error::new_spanned(
            &func.sig.ident,
            "`#[tenant_permission]` must be placed above `#[http_route(...)]`",
        ));
    }

    let mut validated: Vec<(Ident, Box<Type>)> = Vec::new();
    for input in &func.sig.inputs {
        let FnArg::Typed(pat_type) = input else {
            continue;
        };
        let is_non_validated = pat_type.attrs.iter().any(|attr| {
            attr.path().is_ident("database")
                || attr.path().is_ident("dep")
                || attr.path().is_ident("req")
        });
        if is_non_validated {
            continue;
        }
        let Pat::Ident(pat_ident) = &*pat_type.pat else {
            return Err(syn::Error::new_spanned(
                &pat_type.pat,
                "`#[tenant_permission]` requires simple identifier parameter names",
            ));
        };
        validated.push((pat_ident.ident.clone(), pat_type.ty.clone()));
    }

    let target_idx = match args.from {
        Some(target_ident) => validated
            .iter()
            .position(|(ident, _)| ident == &target_ident)
            .ok_or_else(|| {
                syn::Error::new_spanned(
                    target_ident,
                    "parameter named in `from = ...` was not found among validated route \
                     parameters",
                )
            })?,
        None => {
            if validated.len() != 1 {
                return Err(syn::Error::new_spanned(
                    &func.sig.ident,
                    "`#[tenant_permission]` requires exactly 1 validated parameter or `from = \
                     <param>`",
                ));
            }
            0
        }
    };

    let tys = validated.iter().map(|(_, ty)| ty);
    let tuple_ty = quote!((#(#tys,)*));
    let idx = Index::from(target_idx);
    let scope = args.perm.scope;
    let action = args.perm.action;

    func.attrs.push(parse_quote! {
        #[http_route_guard(
            where(
                S: ::appframe::state::HasAuth,
                <S as ::appframe::state::HasAuth>::Auth: ::user_service::permissions::TenantSession
            ),
            after(::user_service::permissions::after_tenant_permission(
                #scope,
                #action,
                |v: &#tuple_ty| ::user_service::permissions::OwnerTenantIds::owner_tenant_ids(&v.#idx)
            ))
        )]
    });

    Ok(quote!(#func))
}

fn expand_owner_tenant_ids(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new_spanned(
            input,
            "`#[derive(OwnerTenantIds)]` only supports structs",
        ));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(syn::Error::new_spanned(
            input,
            "`#[derive(OwnerTenantIds)]` requires named fields",
        ));
    };

    let marked: Vec<&Ident> = fields
        .named
        .iter()
        .filter(|field| {
            field
                .attrs
                .iter()
                .any(|attr| attr.path().is_ident("tenant"))
        })
        .filter_map(|field| field.ident.as_ref())
        .collect();

    let field_ident = match marked.len() {
        1 => marked[0],
        n if n > 1 => {
            return Err(syn::Error::new_spanned(
                input,
                "multiple fields marked with `#[tenant]`",
            ));
        }
        _ => fields
            .named
            .iter()
            .filter_map(|field| field.ident.as_ref())
            .find(|ident| *ident == "tenant_id")
            .ok_or_else(|| {
                syn::Error::new_spanned(
                    input,
                    "`#[derive(OwnerTenantIds)]` requires a `#[tenant]` field or a `tenant_id` \
                     field",
                )
            })?,
    };

    let ident = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics ::user_service::permissions::OwnerTenantIds for #ident #ty_generics #where_clause {
            fn owner_tenant_ids(&self) -> ::std::vec::Vec<::user_service::db::models::tenant::TenantId> {
                ::user_service::permissions::OwnerTenantIds::owner_tenant_ids(&self.#field_ident)
            }
        }
    })
}

/// Attaches a global `scope:action` permission check before parsing on an `#[http_route]` function.
#[proc_macro_attribute]
pub fn global_permission(args: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(args as PermLit);
    let func = parse_macro_input!(item as ItemFn);

    match expand_global_permission(args, func) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Attaches a post-validation tenant-scoped `scope:action` permission check on an `#[http_route]` function.
#[proc_macro_attribute]
pub fn tenant_permission(args: TokenStream, item: TokenStream) -> TokenStream {
    let args = parse_macro_input!(args as TenantPermArgs);
    let func = parse_macro_input!(item as ItemFn);

    match expand_tenant_permission(args, func) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Derives `OwnerTenantIds` from a struct's `#[tenant]` or `tenant_id` field.
#[proc_macro_derive(OwnerTenantIds, attributes(tenant))]
pub fn derive_owner_tenant_ids(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    match expand_owner_tenant_ids(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}
