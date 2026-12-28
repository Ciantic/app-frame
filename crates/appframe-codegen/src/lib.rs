pub mod annotations;
mod columns;
mod delete;
mod insert;
mod keys;
mod merge;
mod model;
mod patch;
mod query;

use annotations::Annotations;
use proc_macro2::TokenStream;
use syn::DeriveInput;
use syn::Expr;

pub(crate) fn optional<T: ToString>(name: Option<T>) -> Expr {
    match name {
        Some(name) => {
            let name = name.to_string();
            syn::parse_quote!(::core::option::Option::Some(#name))
        }
        None => syn::parse_quote!(::core::option::Option::None),
    }
}

fn storage_tokens(
    ty: &syn::Type,
    backend: Option<&syn::Ident>,
    types: &annotations::ColumnType,
    defaults: &annotations::ColumnDefault,
) -> [proc_macro2::TokenStream; 2] {
    use quote::quote;
    let inherited = if let Some(backend) = backend {
        let storage = quote!(<#ty as ::appframe::db::ColumnStorage<::appframe::db::#backend>>);
        let pair = |value: proc_macro2::TokenStream| {
            if backend == "Sqlite" {
                quote!(::appframe::db::DialectSql { postgres: "", sqlite: #value })
            } else {
                quote!(::appframe::db::DialectSql { postgres: #value, sqlite: "" })
            }
        };
        let default = pair(quote!(sql));
        [
            pair(quote!(#storage::SQL_TYPE)),
            quote!(#storage::DEFAULT_SQL.map(|sql| #default)),
        ]
    } else {
        [
            quote!(<#ty as ::appframe::db::DbType>::SQL_TYPE),
            quote!(<#ty as ::appframe::db::DbType>::DEFAULT_SQL),
        ]
    };
    let sql_type = match types {
        annotations::ColumnType::Declared(pg, sq) => {
            quote!(::appframe::db::DialectSql { postgres: #pg, sqlite: #sq })
        }
        annotations::ColumnType::Inherited => inherited[0].clone(),
    };
    let default_sql = match defaults {
        annotations::ColumnDefault::Declared(pg, sq) => quote!(
            ::core::option::Option::Some(::appframe::db::DialectSql { postgres: #pg, sqlite: #sq })
        ),
        annotations::ColumnDefault::Inherited => inherited[1].clone(),
        annotations::ColumnDefault::None => quote!(::core::option::Option::None),
    };
    [sql_type, default_sql]
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Model,
    Query,
    Insert,
    Patch,
    Merge,
    Delete,
}

pub fn derive(input: &DeriveInput, operation: Operation) -> syn::Result<TokenStream> {
    expand(input, &annotations::parse(input)?, &[operation])
}

fn expand(
    input: &DeriveInput,
    model: &Annotations,
    operations: &[Operation],
) -> syn::Result<TokenStream> {
    let mut output = TokenStream::new();
    for op in operations {
        output.extend(match op {
            Operation::Model => model::expand(input, model),
            Operation::Query => query::expand(input, model),
            Operation::Insert => insert::expand(input, model),
            Operation::Patch => patch::expand(input, model),
            Operation::Merge => merge::expand(input, model),
            Operation::Delete => delete::expand(input, model),
        }?);
    }
    Ok(output)
}

pub fn generate(
    mut input: DeriveInput,
    metadata: annotations::ModelInput,
    operations: &[Operation],
) -> syn::Result<TokenStream> {
    let model = annotations::resolve(&input, metadata)?;
    let implementations = expand(&input, &model, operations)?;
    let keep =
        |attr: &syn::Attribute| !attr.path().is_ident("db") && !attr.path().is_ident("db_backend");
    input.attrs.retain(keep);
    if let syn::Data::Struct(data) = &mut input.data {
        for field in &mut data.fields {
            field.attrs.retain(keep);
        }
    }
    let cfg: Vec<_> = input
        .attrs
        .iter()
        .filter(|a| a.path().is_ident("cfg"))
        .collect();
    if cfg.is_empty() {
        return Ok(quote::quote!(#input #implementations));
    }
    let items = syn::parse2::<syn::File>(implementations)?.items;
    let gates = quote::quote!(#(#cfg)*);
    Ok(quote::quote!(#input #(#gates #items)*))
}
