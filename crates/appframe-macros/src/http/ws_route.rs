//! `#[ws_route(...)]` attribute macro: preserves the function and emits `<fn_name>::route()`.

use crate::http::route::default_operation_id;
use crate::http::route::take_route_guards;
use proc_macro2::TokenStream;
use quote::format_ident;
use quote::quote;
use syn::FnArg;
use syn::ItemFn;
use syn::LitStr;
use syn::Pat;
use syn::PatType;
use syn::Token;
use syn::Type;
use syn::parse::Parse;
use syn::parse::ParseStream;

struct WsRouteArgs {
    operation_id: Option<LitStr>,
    bidirectional: bool,
    event_ty: Option<Type>,
    client_message_ty: Option<Type>,
}

impl Parse for WsRouteArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut operation_id = None;
        let mut bidirectional = false;
        let mut event_ty = None;
        let mut client_message_ty = None;

        while !input.is_empty() {
            if input.peek(LitStr) {
                if operation_id.is_some() {
                    return Err(input.error("duplicate `#[ws_route]` operation_id literal"));
                }
                operation_id = Some(input.parse()?);
            } else {
                let ident: syn::Ident = input.parse()?;
                let name = ident.to_string();
                match name.as_str() {
                    "bidirectional" => bidirectional = true,
                    "operation_id" => {
                        input.parse::<Token![=]>()?;
                        operation_id = Some(input.parse()?);
                    }
                    "event" => {
                        input.parse::<Token![=]>()?;
                        event_ty = Some(input.parse()?);
                    }
                    "client_message" => {
                        input.parse::<Token![=]>()?;
                        client_message_ty = Some(input.parse()?);
                    }
                    _ => {
                        return Err(syn::Error::new_spanned(
                            ident,
                            format!("unexpected `#[ws_route]` argument `{name}`"),
                        ));
                    }
                }
            }

            if input.peek(Token![,]) {
                input.parse::<Token![,]>()?;
            }
        }

        Ok(Self {
            operation_id,
            bidirectional,
            event_ty,
            client_message_ty,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WsParamKind {
    Dep,
    Query,
    Path,
    Req,
    Ctx,
    Body,
}

pub(crate) fn expand(args: TokenStream, mut func: ItemFn) -> syn::Result<TokenStream> {
    let args = syn::parse2::<WsRouteArgs>(args)?;
    let guards = take_route_guards(&mut func)?;
    let fn_vis = &func.vis;
    let fn_ident = &func.sig.ident;
    let is_async = func.sig.asyncness.is_some();

    let mut dep_generics = Vec::new();
    let mut dep_bounds = Vec::new();
    let mut extract_stmts = Vec::new();
    let mut validated_types = Vec::new();
    let mut validated_vars = Vec::new();
    let mut call_args = Vec::new();
    let mut query_schema_ty: Option<Type> = None;
    let mut body_schema_ty: Option<Type> = None;

    for (index, input) in func.sig.inputs.iter_mut().enumerate() {
        let FnArg::Typed(pat_type) = input else {
            return Err(syn::Error::new_spanned(
                input,
                "`#[ws_route]` does not support `self` parameters",
            ));
        };

        let kind = take_ws_param_kind(pat_type)?;
        let ty = &pat_type.ty;
        let param_name = ws_param_ident(pat_type)?;

        match kind {
            WsParamKind::Dep => {
                let idx_ident = format_ident!("Idx{index}");
                let (inner_ty, is_ref) = match &**ty {
                    Type::Reference(reference) => (&*reference.elem, true),
                    other => (other, false),
                };
                dep_generics.push(quote!(#idx_ident));
                dep_bounds.push(quote!(S: ::appframe::state::FromState<#inner_ty, #idx_ident>));
                if is_ref {
                    call_args.push(quote! {
                        ::appframe::state::FromState::<#inner_ty, #idx_ident>::from_state(&w.inner)
                    });
                } else {
                    call_args.push(quote! {
                        ::core::clone::Clone::clone(
                            ::appframe::state::FromState::<#inner_ty, #idx_ident>::from_state(&w.inner)
                        )
                    });
                }
            }
            WsParamKind::Req => {
                let is_ref = matches!(&**ty, Type::Reference(_));
                if is_ref {
                    call_args.push(quote!(&req));
                } else {
                    call_args.push(quote!(req.clone()));
                }
            }
            WsParamKind::Ctx => {
                call_args.push(quote!(stream_ctx));
            }
            WsParamKind::Query => {
                let var = format_ident!("__arg_{index}");
                if query_schema_ty.is_none() {
                    query_schema_ty = Some((**ty).clone());
                }
                extract_stmts.push(quote! {
                    let #var = ::appframe::api::respond::parse_query_params::<#ty>(&req.query)?;
                    {
                        #[allow(unused_imports)]
                        use ::appframe::validation::FallbackValidate as _;
                        #[allow(unused_imports)]
                        use ::appframe::validation::HasValidate as _;
                        (&&::appframe::validation::ValidateProbe(&#var)).probe_validate_result()?;
                    }
                });
                validated_types.push(quote!(#ty));
                validated_vars.push(var.clone());
                call_args.push(quote!(#var));
            }
            WsParamKind::Path => {
                let var = format_ident!("__arg_{index}");
                let key = param_name.to_string();
                extract_stmts.push(quote! {
                    let #var = ::appframe::api::respond::parse_path_param::<#ty>(&req, #key)?;
                    {
                        #[allow(unused_imports)]
                        use ::appframe::validation::FallbackValidate as _;
                        #[allow(unused_imports)]
                        use ::appframe::validation::HasValidate as _;
                        (&&::appframe::validation::ValidateProbe(&#var)).probe_validate_result()?;
                    }
                });
                validated_types.push(quote!(#ty));
                validated_vars.push(var.clone());
                call_args.push(quote!(#var));
            }
            WsParamKind::Body => {
                let var = format_ident!("__arg_{index}");
                if body_schema_ty.is_none() {
                    body_schema_ty = Some((**ty).clone());
                }
                extract_stmts.push(quote! {
                    let #var = ::appframe::api::respond::parse_json_body::<#ty>(&req.body)?;
                    {
                        #[allow(unused_imports)]
                        use ::appframe::validation::FallbackValidate as _;
                        #[allow(unused_imports)]
                        use ::appframe::validation::HasValidate as _;
                        (&&::appframe::validation::ValidateProbe(&#var)).probe_validate_result()?;
                    }
                });
                validated_types.push(quote!(#ty));
                validated_vars.push(var.clone());
                call_args.push(quote!(#var));
            }
        }
    }

    let validated_tuple_ty = if validated_types.is_empty() {
        quote!(())
    } else {
        quote!((#(#validated_types,)*))
    };
    let validated_tuple_expr = if validated_vars.is_empty() {
        quote!(())
    } else {
        quote!((#(#validated_vars,)*))
    };
    let validated_destruct = if validated_vars.is_empty() {
        quote!(let _ = w.ctx.0;)
    } else {
        quote!(let (#(#validated_vars,)*) = w.ctx.0;)
    };

    let call_expr = if is_async {
        quote!(super::#fn_ident(#(#call_args),*).await)
    } else {
        quote!(super::#fn_ident(#(#call_args),*))
    };

    let op_id = args
        .operation_id
        .unwrap_or_else(|| default_operation_id(fn_ident));
    let stream_kind = if args.bidirectional {
        quote!(::appframe::api::StreamKind::Bidirectional)
    } else {
        quote!(::appframe::api::StreamKind::ServerPush)
    };

    let guard_bounds = guards.where_preds;
    let guard_before = guards
        .before
        .into_iter()
        .map(|expr| quote!(.with_middleware(#expr)));
    let guard_after = guards
        .after
        .into_iter()
        .map(|expr| quote!(.with_after_validation(#expr)));

    let query_meta = match query_schema_ty {
        Some(ty) => quote! {
            {
                #[allow(unused_imports)]
                use ::appframe::schema::FallbackSchema as _;
                #[allow(unused_imports)]
                use ::appframe::schema::HasSchema as _;
                meta.query_schema =
                    (&&::appframe::schema::SchemaProbe::<#ty>::new()).probe_opt_schema();
            }
        },
        None => quote!(),
    };

    let body_meta = match body_schema_ty {
        Some(ty) => quote! {
            {
                #[allow(unused_imports)]
                use ::appframe::schema::FallbackSchema as _;
                #[allow(unused_imports)]
                use ::appframe::schema::HasSchema as _;
                meta.body_schema =
                    (&&::appframe::schema::SchemaProbe::<#ty>::new()).probe_opt_schema();
            }
        },
        None => quote!(),
    };

    let event_schema_expr = match args.event_ty {
        Some(ty) => quote! {
            {
                #[allow(unused_imports)]
                use ::appframe::schema::FallbackSchema as _;
                #[allow(unused_imports)]
                use ::appframe::schema::HasSchema as _;
                (&&::appframe::schema::SchemaProbe::<#ty>::new())
                    .probe_opt_schema()
                    .unwrap_or(::appframe::schema::SchemaExpr::Unknown)
            }
        },
        None => quote!(::appframe::schema::SchemaExpr::Unknown),
    };

    let client_msg_schema_expr = match args.client_message_ty {
        Some(ty) => quote! {
            {
                #[allow(unused_imports)]
                use ::appframe::schema::FallbackSchema as _;
                #[allow(unused_imports)]
                use ::appframe::schema::HasSchema as _;
                (&&::appframe::schema::SchemaProbe::<#ty>::new()).probe_opt_schema()
            }
        },
        None => quote!(::core::option::Option::None),
    };

    Ok(quote! {
        #func

        #fn_vis mod #fn_ident {
            #[allow(unused_imports)]
            use super::*;

            pub fn route<S, #(#dep_generics),*>()
                -> ::appframe::api::Route<S, ::appframe::state::WithCtx<::appframe::api::Validated<#validated_tuple_ty>, S>>
            where
                S: ::core::clone::Clone + ::core::marker::Send + ::core::marker::Sync + 'static,
                #(#guard_bounds,)*
                #(#dep_bounds,)*
            {
                let middleware = ::appframe::api::Middleware::provide_sync(
                    |_state: &S, req: &::appframe::api::Request| -> ::appframe::api::ApiResult<::appframe::api::Validated<#validated_tuple_ty>> {
                        #(#extract_stmts)*
                        ::core::result::Result::Ok(::appframe::api::Validated(#validated_tuple_expr))
                    },
                );

                let handle: ::appframe::api::StreamHandler<::appframe::state::WithCtx<::appframe::api::Validated<#validated_tuple_ty>, S>> =
                    ::std::sync::Arc::new(|w, req, stream_ctx| {
                        ::std::boxed::Box::pin(async move {
                            let _ = &req;
                            let _ = &stream_ctx;
                            #validated_destruct
                            let __result = #call_expr;
                            use ::appframe::api::respond::*;
                            let __wrap = ::appframe::api::respond::Wrap::new(__result);
                            (&&&&&__wrap).respond_stream()
                        })
                    });

                ::appframe::api::Route::stream(middleware, handle)
                    .with_operation_id(#op_id)
                    .with_meta(|mut meta| {
                        #query_meta
                        #body_meta
                        meta.stream = ::core::option::Option::Some(::appframe::api::StreamSpec {
                            kind: #stream_kind,
                            event_schema: #event_schema_expr,
                            client_message_schema: #client_msg_schema_expr,
                        });
                        meta
                    })
                    #(#guard_after)*
                    #(#guard_before)*
            }
        }
    })
}

fn take_ws_param_kind(pat_type: &mut PatType) -> syn::Result<WsParamKind> {
    let mut found = None;
    let mut kept = Vec::with_capacity(pat_type.attrs.len());

    for attr in pat_type.attrs.drain(..) {
        let kind = if attr.path().is_ident("dep") {
            Some(WsParamKind::Dep)
        } else if attr.path().is_ident("query") {
            Some(WsParamKind::Query)
        } else if attr.path().is_ident("path") {
            Some(WsParamKind::Path)
        } else if attr.path().is_ident("req") {
            Some(WsParamKind::Req)
        } else if attr.path().is_ident("ctx") {
            Some(WsParamKind::Ctx)
        } else if attr.path().is_ident("body") {
            Some(WsParamKind::Body)
        } else {
            None
        };

        if let Some(kind) = kind {
            if !matches!(attr.meta, syn::Meta::Path(_)) {
                return Err(syn::Error::new_spanned(
                    attr,
                    "parameter marker attribute takes no arguments",
                ));
            }
            if found.is_some() {
                return Err(syn::Error::new_spanned(
                    attr,
                    "a parameter may have at most one `ws_route` source attribute",
                ));
            }
            found = Some(kind);
        } else {
            kept.push(attr);
        }
    }

    pat_type.attrs = kept;
    Ok(found.unwrap_or(WsParamKind::Body))
}

fn ws_param_ident(pat_type: &PatType) -> syn::Result<&syn::Ident> {
    match &*pat_type.pat {
        Pat::Ident(pat_ident) => Ok(&pat_ident.ident),
        other => Err(syn::Error::new_spanned(
            other,
            "`#[ws_route]` parameters must be simple identifiers",
        )),
    }
}
