//! `#[derive(SessionAuth)]` macro: implements CRUD authorizer traits for a `Session` type.

use proc_macro2::TokenStream;
use quote::quote;
use syn::DeriveInput;
use syn::GenericParam;
use syn::Generics;
use syn::WherePredicate;
use syn::parse_quote;

fn impl_generics_with(
    base: &Generics,
    extra_where: Vec<WherePredicate>,
) -> (TokenStream, TokenStream) {
    let mut generics = base.clone();
    generics.params.push(parse_quote!(__HttpkitState));
    generics.params.push(parse_quote!(__HttpkitModel));
    let where_clause = generics.make_where_clause();
    where_clause.predicates.extend(extra_where);
    let (impl_generics, _, where_clause) = generics.split_for_impl();
    (quote!(#impl_generics), quote!(#where_clause))
}

fn row_authorizer_impl(
    input: &DeriveInput,
    trait_path: TokenStream,
    model_bound: TokenStream,
    row_ty: TokenStream,
    action: &str,
) -> TokenStream {
    let ident = &input.ident;
    let (_, type_generics, _) = input.generics.split_for_impl();
    let (impl_generics, where_clause) = impl_generics_with(
        &input.generics,
        vec![
            parse_quote!(__HttpkitState: ::std::marker::Sync),
            parse_quote!(__HttpkitModel: #model_bound),
            parse_quote!(#row_ty: ::httpkit::dbkit::TenantRow),
            parse_quote!(<Self as ::httpkit::Session>::TenantId: ::httpkit::serde::de::DeserializeOwned),
        ],
    );

    quote! {
        #[automatically_derived]
        impl #impl_generics #trait_path<__HttpkitState, __HttpkitModel> for #ident #type_generics #where_clause {
            fn authorize<'a>(
                &'a self,
                _state: &'a __HttpkitState,
                entries: &'a [#row_ty],
            ) -> ::httpkit::http::BoxFuture<'a, ::httpkit::ApiResult<()>> {
                let result = ::httpkit::authorize_rows(
                    self,
                    entries,
                    ::httpkit::default_scope::<__HttpkitModel>(),
                    #action,
                );
                ::std::boxed::Box::pin(async move { result })
            }

            fn update_meta(meta: &mut ::httpkit::RouteMeta) {
                ::httpkit::add_row_permission_meta(
                    meta,
                    <__HttpkitModel as ::httpkit::dbkit::Model>::meta().tenant().is_some(),
                    ::httpkit::default_scope::<__HttpkitModel>(),
                    #action,
                );
            }
        }
    }
}

pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    for param in &input.generics.params {
        if let GenericParam::Type(ty) = param
            && (ty.ident == "__HttpkitState" || ty.ident == "__HttpkitModel")
        {
            return Err(syn::Error::new_spanned(
                ty,
                "generic parameter name is reserved by `#[derive(SessionAuth)]`",
            ));
        }
    }

    let ident = &input.ident;
    let (_, type_generics, _) = input.generics.split_for_impl();
    let (query_impl_generics, query_where_clause) = impl_generics_with(
        &input.generics,
        vec![
            parse_quote!(__HttpkitState: ::std::marker::Sync),
            parse_quote!(__HttpkitModel: ::httpkit::dbkit::Queryable),
            parse_quote!(
                <Self as ::httpkit::Session>::TenantId:
                    ::std::clone::Clone + ::httpkit::serde::de::DeserializeOwned
            ),
        ],
    );

    let insert_impl = row_authorizer_impl(
        input,
        quote!(::httpkit::InsertAuthorizer),
        quote!(::httpkit::dbkit::Insertable),
        quote!(<__HttpkitModel as ::httpkit::dbkit::Insertable>::Insert),
        "create",
    );
    let patch_impl = row_authorizer_impl(
        input,
        quote!(::httpkit::PatchAuthorizer),
        quote!(::httpkit::dbkit::Patchable),
        quote!(<__HttpkitModel as ::httpkit::dbkit::Patchable>::Patch),
        "patch",
    );
    let merge_impl = row_authorizer_impl(
        input,
        quote!(::httpkit::MergeAuthorizer),
        quote!(::httpkit::dbkit::Mergeable),
        quote!(<__HttpkitModel as ::httpkit::dbkit::Mergeable>::Merge),
        "merge",
    );
    let delete_impl = row_authorizer_impl(
        input,
        quote!(::httpkit::DeleteAuthorizer),
        quote!(::httpkit::dbkit::Deletable),
        quote!(<__HttpkitModel as ::httpkit::dbkit::Deletable>::DeleteKey),
        "delete",
    );

    Ok(quote! {
        #[automatically_derived]
        impl #query_impl_generics ::httpkit::QueryAuthorizer<__HttpkitState, __HttpkitModel> for #ident #type_generics #query_where_clause {
            fn authorize<'a>(
                &'a self,
                _state: &'a __HttpkitState,
                ctx: ::httpkit::QueryAuthContext<'a, __HttpkitModel>,
            ) -> ::httpkit::http::BoxFuture<'a, ::httpkit::ApiResult<()>> {
                let result = ::httpkit::authorize_query(
                    self,
                    ctx.query,
                    ctx.graph,
                    <__HttpkitModel as ::httpkit::dbkit::Model>::meta().tenant(),
                    ::httpkit::default_scope::<__HttpkitModel>(),
                    "read",
                );
                ::std::boxed::Box::pin(async move { result })
            }

            fn update_meta(meta: &mut ::httpkit::RouteMeta, _graph: &::httpkit::dbkit::QueryGraph) {
                ::httpkit::add_query_permission_meta::<__HttpkitModel>(
                    meta,
                    <__HttpkitModel as ::httpkit::dbkit::Model>::meta().tenant(),
                    ::httpkit::default_scope::<__HttpkitModel>(),
                    "read",
                );
            }
        }

        #insert_impl
        #patch_impl
        #merge_impl
        #delete_impl
    })
}
