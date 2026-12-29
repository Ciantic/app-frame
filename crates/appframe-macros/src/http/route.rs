//! `#[http_route(...)]` attribute macro: preserves the function and emits `<fn_name>::route()`.

use proc_macro2::Span;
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
use syn::ext::IdentExt;
use syn::parse::Parse;
use syn::parse::ParseStream;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Codec {
    Json,
    Text,
}

struct RouteArgs {
    codec: Codec,
    method: syn::Ident,
    path: LitStr,
    not_batchable: bool,
    transactional: bool,
    no_ws: bool,
    operation_id: Option<LitStr>,
}

pub(crate) struct RouteGuards {
    pub(crate) where_preds: Vec<syn::WherePredicate>,
    pub(crate) before: Vec<syn::Expr>,
    pub(crate) after: Vec<syn::Expr>,
}

impl Parse for RouteGuards {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut guards = Self {
            where_preds: Vec::new(),
            before: Vec::new(),
            after: Vec::new(),
        };
        while !input.is_empty() {
            let ident = syn::Ident::parse_any(input)?;
            let content;
            syn::parenthesized!(content in input);
            match ident.to_string().as_str() {
                "where" => {
                    let preds = content.parse_terminated(syn::WherePredicate::parse, Token![,])?;
                    guards.where_preds.extend(preds);
                }
                "before" => {
                    let exprs = content.parse_terminated(syn::Expr::parse, Token![,])?;
                    guards.before.extend(exprs);
                }
                "after" => {
                    let exprs = content.parse_terminated(syn::Expr::parse, Token![,])?;
                    guards.after.extend(exprs);
                }
                other => {
                    return Err(syn::Error::new_spanned(
                        ident,
                        format!("unexpected `#[http_route_guard]` clause `{other}`"),
                    ));
                }
            }
            if input.peek(Token![,]) {
                input.parse::<Token![,]>()?;
            }
        }
        Ok(guards)
    }
}

pub(crate) fn take_route_guards(func: &mut ItemFn) -> syn::Result<RouteGuards> {
    let mut combined = RouteGuards {
        where_preds: Vec::new(),
        before: Vec::new(),
        after: Vec::new(),
    };
    let mut kept = Vec::with_capacity(func.attrs.len());

    for attr in func.attrs.drain(..) {
        if attr.path().is_ident("http_route_guard") {
            let parsed: RouteGuards = attr.parse_args()?;
            combined.where_preds.extend(parsed.where_preds);
            combined.before.extend(parsed.before);
            combined.after.extend(parsed.after);
        } else {
            kept.push(attr);
        }
    }

    func.attrs = kept;
    Ok(combined)
}

impl Parse for RouteArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut codec = None;
        let mut method = None;
        let mut path = None;
        let mut not_batchable = false;
        let mut transactional = false;
        let mut no_ws = false;
        let mut operation_id = None;

        while !input.is_empty() {
            if input.peek(LitStr) {
                if path.is_some() {
                    return Err(input.error("duplicate route path literal"));
                }
                path = Some(input.parse()?);
            } else {
                let ident: syn::Ident = input.parse()?;
                let name = ident.to_string();
                match name.as_str() {
                    "json" if codec.is_none() && method.is_none() => codec = Some(Codec::Json),
                    "text" if codec.is_none() && method.is_none() => codec = Some(Codec::Text),
                    "get" | "post" | "put" | "patch" | "delete" if method.is_none() => {
                        method = Some(ident);
                    }
                    "not_batchable" => not_batchable = true,
                    "transactional" => transactional = true,
                    "no_ws" => no_ws = true,
                    "operation_id" => {
                        input.parse::<Token![=]>()?;
                        operation_id = Some(input.parse()?);
                    }
                    _ => {
                        return Err(syn::Error::new_spanned(
                            ident,
                            format!("unexpected `#[http_route]` argument `{name}`"),
                        ));
                    }
                }
            }

            if input.peek(Token![,]) {
                input.parse::<Token![,]>()?;
            }
        }

        let Some(method) = method else {
            return Err(syn::Error::new(
                Span::call_site(),
                "missing HTTP method (`get`, `post`, `put`, `patch`, or `delete`)",
            ));
        };
        let Some(path) = path else {
            return Err(syn::Error::new(
                Span::call_site(),
                "missing route path literal",
            ));
        };

        Ok(Self {
            codec: codec.unwrap_or(Codec::Json),
            method,
            path,
            not_batchable,
            transactional,
            no_ws,
            operation_id,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ParamKind {
    Dep,
    Database,
    Query,
    Path,
    Req,
    Body,
}

pub(crate) fn default_operation_id(fn_ident: &syn::Ident) -> LitStr {
    let mut id = String::new();
    let mut capitalize_next = false;
    for ch in fn_ident.to_string().chars() {
        if ch == '_' {
            capitalize_next = !id.is_empty();
        } else if capitalize_next {
            id.extend(ch.to_uppercase());
            capitalize_next = false;
        } else {
            id.push(ch);
        }
    }
    LitStr::new(&id, fn_ident.span())
}

pub(crate) fn expand(args: TokenStream, mut func: ItemFn) -> syn::Result<TokenStream> {
    let args = syn::parse2::<RouteArgs>(args)?;
    let guards = take_route_guards(&mut func)?;
    let fn_vis = &func.vis;
    let fn_ident = &func.sig.ident;
    let is_async = func.sig.asyncness.is_some();

    let method_expr = match args.method.to_string().as_str() {
        "get" => quote!(::appframe::api::Method::GET),
        "post" => quote!(::appframe::api::Method::POST),
        "put" => quote!(::appframe::api::Method::PUT),
        "patch" => quote!(::appframe::api::Method::PATCH),
        "delete" => quote!(::appframe::api::Method::DELETE),
        _ => unreachable!(),
    };

    let mut slots = Vec::new();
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
                "`#[http_route]` does not support `self` parameters",
            ));
        };

        let kind = take_param_kind(pat_type)?;
        let ty = &pat_type.ty;
        let param_name = param_ident(pat_type)?;

        match kind {
            ParamKind::Database => {
                dep_bounds.push(quote!(#ty: ::appframe::db::DatabaseBinding<S>));
                slots.push(quote!(<#ty as ::appframe::db::DatabaseBinding<S>>::SLOT));
                call_args
                    .push(quote!(<#ty as ::appframe::db::DatabaseBinding<S>>::extract(&w.inner)));
            }
            ParamKind::Dep => {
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
            ParamKind::Req => {
                let is_ref = matches!(&**ty, Type::Reference(_));
                if is_ref {
                    call_args.push(quote!(&req));
                } else {
                    call_args.push(quote!(req.clone()));
                }
            }
            ParamKind::Query => {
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
            ParamKind::Path => {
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
            ParamKind::Body => {
                let var = format_ident!("__arg_{index}");
                if body_schema_ty.is_none() && args.codec == Codec::Json {
                    body_schema_ty = Some((**ty).clone());
                }
                let parser = match args.codec {
                    Codec::Json => {
                        quote!(::appframe::api::respond::parse_json_body::<#ty>(&req.body)?)
                    }
                    Codec::Text => {
                        quote!(::appframe::api::respond::parse_text_body::<#ty>(&req.body)?)
                    }
                };
                extract_stmts.push(quote! {
                    let #var = #parser;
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

    let fn_lifetimes: Vec<_> = func.sig.generics.lifetimes().collect();
    let fn_params: Vec<_> = func
        .sig
        .generics
        .params
        .iter()
        .filter(|p| !matches!(p, syn::GenericParam::Lifetime(_)))
        .collect();
    let fn_where_preds: Vec<_> = func
        .sig
        .generics
        .where_clause
        .iter()
        .flat_map(|wc| wc.predicates.iter())
        .collect();
    let (_, fn_ty_generics, _) = func.sig.generics.split_for_impl();
    let fn_turbofish = fn_ty_generics.as_turbofish();

    let call_expr = if is_async {
        quote!(super::#fn_ident #fn_turbofish (#(#call_args),*).await)
    } else {
        quote!(super::#fn_ident #fn_turbofish (#(#call_args),*))
    };

    let respond_expr = match args.codec {
        Codec::Json => quote! {
            {
                use ::appframe::api::respond::*;
                let __wrap = ::appframe::api::respond::Wrap::new(__result);
                (&&&&&&&__wrap).respond_json()
            }
        },
        Codec::Text => quote! {
            {
                use ::appframe::api::respond::*;
                let __wrap = ::appframe::api::respond::Wrap::new(__result);
                (&&&&&__wrap).respond_text()
            }
        },
    };

    let path_lit = &args.path;
    let op_id = args
        .operation_id
        .unwrap_or_else(|| default_operation_id(fn_ident));
    let batchable = !args.not_batchable;
    let transactional = args.transactional || !slots.is_empty();
    let ws_rpc = !args.no_ws;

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

    let output_meta = match extract_output_type(&func.sig.output) {
        Some(ty) => quote! {
            {
                #[allow(unused_imports)]
                use ::appframe::schema::FallbackSchema as _;
                #[allow(unused_imports)]
                use ::appframe::schema::HasSchema as _;
                meta.output_schema =
                    (&&::appframe::schema::SchemaProbe::<#ty>::new()).probe_opt_schema();
            }
        },
        None => quote!(),
    };

    Ok(quote! {
        #func

        #fn_vis mod #fn_ident {
            #[allow(unused_imports)]
            use super::*;

            pub fn route<#(#fn_lifetimes,)* S, #(#fn_params,)* #(#dep_generics),*>()
                -> ::appframe::api::Route<S, ::appframe::state::WithCtx<::appframe::api::Validated<#validated_tuple_ty>, S>>
            where
                S: ::core::clone::Clone + ::core::marker::Send + ::core::marker::Sync + 'static,
                #(#fn_where_preds,)*
                #(#guard_bounds,)*
                #(#dep_bounds,)*
            {
                let middleware = ::appframe::api::Middleware::provide_sync(
                    |_state: &S, req: &::appframe::api::Request| -> ::appframe::api::ApiResult<::appframe::api::Validated<#validated_tuple_ty>> {
                        #(#extract_stmts)*
                        ::core::result::Result::Ok(::appframe::api::Validated(#validated_tuple_expr))
                    },
                );

                let handle: ::appframe::api::Handler<::appframe::state::WithCtx<::appframe::api::Validated<#validated_tuple_ty>, S>> =
                    ::std::sync::Arc::new(|w, req| {
                        ::std::boxed::Box::pin(async move {
                            let _ = &req;
                            #validated_destruct
                            let __result = #call_expr;
                            #respond_expr
                        })
                    });

                ::appframe::api::Route::http(#method_expr, #path_lit, middleware, handle)
                    .with_operation_id(#op_id)
                    .with_batchable(#batchable)
                    .with_transactional(#transactional)
                    .with_ws_rpc(#ws_rpc)
                    .with_meta(|mut meta| {
                        #(meta.database_slots.push(#slots);)*
                        #query_meta
                        #body_meta
                        #output_meta
                        meta
                    })
                    #(#guard_after)*
                    #(#guard_before)*
            }
        }
    })
}

fn take_param_kind(pat_type: &mut PatType) -> syn::Result<ParamKind> {
    let mut found = None;
    let mut kept = Vec::with_capacity(pat_type.attrs.len());

    for attr in pat_type.attrs.drain(..) {
        let kind = if attr.path().is_ident("dep") {
            Some(ParamKind::Dep)
        } else if attr.path().is_ident("database") {
            Some(ParamKind::Database)
        } else if attr.path().is_ident("query") {
            Some(ParamKind::Query)
        } else if attr.path().is_ident("path") {
            Some(ParamKind::Path)
        } else if attr.path().is_ident("req") {
            Some(ParamKind::Req)
        } else if attr.path().is_ident("body") {
            Some(ParamKind::Body)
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
                    "a parameter may have at most one `http_route` source attribute",
                ));
            }
            found = Some(kind);
        } else {
            kept.push(attr);
        }
    }

    pat_type.attrs = kept;
    Ok(found.unwrap_or(ParamKind::Body))
}

fn param_ident(pat_type: &PatType) -> syn::Result<&syn::Ident> {
    match &*pat_type.pat {
        Pat::Ident(pat_ident) => Ok(&pat_ident.ident),
        other => Err(syn::Error::new_spanned(
            other,
            "`#[http_route]` parameters must be simple identifiers",
        )),
    }
}

fn extract_output_type(output: &syn::ReturnType) -> Option<Type> {
    let syn::ReturnType::Type(_, ty) = output else {
        return Some(syn::parse_quote!(()));
    };
    let unwrapped = unwrap_result_ok(ty);
    let unwrapped = unwrap_status_tuple(unwrapped);
    if matches_ident(unwrapped, "StatusCode") || matches_ident(unwrapped, "Response") {
        return None;
    }
    Some(unwrapped.clone())
}

fn unwrap_result_ok(ty: &Type) -> &Type {
    let Type::Path(path) = ty else {
        return ty;
    };
    let Some(seg) = path.path.segments.last() else {
        return ty;
    };
    if seg.ident != "Result" && seg.ident != "ApiResult" {
        return ty;
    }
    let syn::PathArguments::AngleBracketed(args) = &seg.arguments else {
        return ty;
    };
    match args.args.first() {
        Some(syn::GenericArgument::Type(inner)) => inner,
        _ => ty,
    }
}

fn unwrap_status_tuple(ty: &Type) -> &Type {
    let Type::Tuple(tuple) = ty else {
        return ty;
    };
    if tuple.elems.len() == 2 && matches_ident(&tuple.elems[0], "StatusCode") {
        return &tuple.elems[1];
    }
    ty
}

fn matches_ident(ty: &Type, name: &str) -> bool {
    matches!(
        ty,
        Type::Path(path) if path.path.segments.last().is_some_and(|s| s.ident == name)
    )
}
