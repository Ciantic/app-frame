//! Generation of a model's `<Model>Column` enum and its serde, driven by the model's annotations.

use super::annotations;
use super::annotations::Column;
use proc_macro2::TokenStream;
use quote::format_ident;
use quote::quote;
use syn::DeriveInput;
use syn::Ident;

pub(crate) fn expand(
    input: &DeriveInput,
    annotations: &annotations::Annotations,
) -> syn::Result<TokenStream> {
    if !input.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &input.generics,
            "`DbQuery` cannot generate a column enum for a struct with generic parameters; the \
             column list is one `static` per type",
        ));
    }

    let name = &input.ident;
    let visibility = &input.vis;
    let columns = format_ident!("{name}Column");

    let mut variants = Vec::new();
    let mut names = Vec::new();
    let mut types = Vec::new();
    let mut sqlite_types = Vec::new();
    let mut sqlite_defaults = Vec::new();
    let mut defaults = Vec::new();
    let mut nullability = Vec::new();
    let mut generated = Vec::new();
    let mut operators = Vec::new();
    let mut orderability = Vec::new();
    let mut trigger_lists = Vec::new();
    let mut scalar_schemas = Vec::new();
    let mut elem_schemas = Vec::new();
    let mut json_scalar_decoders = Vec::new();
    let mut json_list_decoders = Vec::new();
    let mut json_elem_decoders = Vec::new();
    let mut literals = Vec::new();
    let mut flattened = Vec::new();
    let mut tags = Vec::new();
    let mut handles = Vec::new();

    for column in &annotations.columns {
        match column {
            Column::Scalar {
                name: field,
                ty,
                nullable,
                pg_type,
                pg_default,
                query_ops,
                orderable,
                generated: generated_expression,
                identity: _,
                triggers,
            } => {
                let variant = variant(field);
                let literal = column_name(field);
                let ty = annotations::underlying(ty);
                let declared = query_ops;
                let [pg_type, sqlite_type, pg_default, sqlite_default] =
                    super::storage_tokens(ty, pg_type, pg_default);
                let query_ops: Vec<TokenStream> = query_ops
                    .iter()
                    .map(|operator| {
                        let operator =
                            Ident::new(operator.variant(), proc_macro2::Span::call_site());
                        quote!(::appframe::schema::FilterOperator::#operator)
                    })
                    .collect();

                let tag = tag(name, &variant);
                let capabilities: Vec<Ident> = declared
                    .iter()
                    .filter_map(|operator| capability(*operator))
                    .map(|capability| Ident::new(capability, proc_macro2::Span::call_site()))
                    .collect();

                let order = if *orderable {
                    quote!(impl<C: ::appframe::db::Column> ::appframe::db::HasOrder<C> for #tag {})
                } else {
                    quote!()
                };

                // A tag is generic over the column enum, because a fragment's column is spliced into its parent.
                tags.push(quote! {
                    #[doc(hidden)]
                    #visibility struct #tag;

                    #(impl<C: ::appframe::db::Column> ::appframe::db::#capabilities<C> for #tag {})*
                    #order
                });
                handles.push((
                    field.clone(),
                    quote!(::appframe::db::ColumnRef<#tag, C, #ty>),
                    quote!(::appframe::db::ColumnRef::new(map(#columns::#variant))),
                ));

                variants.push(quote!(#variant));
                names.push(quote!(Self::#variant => #literal));
                literals.push(quote!(#literal => ::core::option::Option::Some(Self::#variant)));
                sqlite_types.push(quote!(Self::#variant => #sqlite_type));
                sqlite_defaults.push(quote!(Self::#variant => #sqlite_default));
                types.push(quote!(Self::#variant => #pg_type));
                defaults.push(quote!(Self::#variant => #pg_default));
                nullability.push(quote!(Self::#variant => #nullable));
                let generated_expression = match generated_expression {
                    Some([pg, sq]) => {
                        quote!(::core::option::Option::Some(::appframe::db::DialectSql { postgres: #pg, sqlite: #sq }))
                    }
                    None => quote!(::core::option::Option::None),
                };
                generated.push(quote!(Self::#variant => #generated_expression));
                operators.push(quote!(Self::#variant => &[#(#query_ops),*]));
                orderability.push(quote!(Self::#variant => #orderable));
                let triggers: Vec<TokenStream> = triggers
                    .iter()
                    .map(|trigger| {
                        let name = &trigger.name;
                        let table = &trigger.table;
                        quote! {
                            ::appframe::db::TriggerRef {
                                name: #name,
                                table: #table,
                            }
                        }
                    })
                    .collect();
                trigger_lists.push(quote!(Self::#variant => &[#(#triggers),*]));

                scalar_schemas.push(quote! {
                    Self::#variant => {
                        #[allow(unused_imports)]
                        use ::appframe::schema::FallbackSchema as _;
                        #[allow(unused_imports)]
                        use ::appframe::schema::HasSchema as _;
                        (&&::appframe::schema::SchemaProbe::<#ty>::new()).probe_schema()
                    }
                });

                let vec_elem = vec_element_type(ty);
                if let Some(elem) = vec_elem {
                    elem_schemas.push(quote! {
                        Self::#variant => {
                            #[allow(unused_imports)]
                            use ::appframe::schema::FallbackSchema as _;
                            #[allow(unused_imports)]
                            use ::appframe::schema::HasSchema as _;
                            ::core::option::Option::Some(
                                (&&::appframe::schema::SchemaProbe::<#elem>::new()).probe_schema(),
                            )
                        }
                    });
                } else {
                    elem_schemas.push(quote!(Self::#variant => ::core::option::Option::None));
                }

                let has_non_nullary = declared.iter().any(|op| {
                    !matches!(
                        op,
                        annotations::FilterOperator::IsNull
                            | annotations::FilterOperator::IsNotNull
                    )
                });
                let has_list = declared.iter().any(|op| {
                    matches!(
                        op,
                        annotations::FilterOperator::Any
                            | annotations::FilterOperator::NotAny
                            | annotations::FilterOperator::Overlaps
                            | annotations::FilterOperator::NotOverlaps
                            | annotations::FilterOperator::ContainsAll
                            | annotations::FilterOperator::NotContainsAll
                    )
                });
                let vec_elem = vec_element_type(ty);
                let has_elem = vec_elem.is_some()
                    && declared.iter().any(|op| {
                        matches!(
                            op,
                            annotations::FilterOperator::Contains
                                | annotations::FilterOperator::NotContains
                        )
                    });

                if has_non_nullary {
                    json_scalar_decoders.push(quote! {
                        Self::#variant => ::appframe::db::query::decode_json_scalar::<#ty>(
                            ::appframe::db::Column::name(self),
                            ::appframe::db::Column::pg_type(self),
                            value,
                        )
                    });
                }
                if has_list {
                    let list_elem = vec_elem.unwrap_or(ty);
                    json_list_decoders.push(quote! {
                        Self::#variant => ::appframe::db::query::decode_json_list::<#list_elem>(
                            ::appframe::db::Column::name(self),
                            ::appframe::db::Column::pg_type(self),
                            operator,
                            value,
                        )
                    });
                }
                if has_elem && let Some(elem) = vec_elem {
                    json_elem_decoders.push(quote! {
                        Self::#variant => {
                            let elem_pg = ::appframe::db::Column::pg_type(self)
                                .trim()
                                .strip_suffix("[]")
                                .unwrap_or(::appframe::db::Column::pg_type(self))
                                .trim();
                            ::appframe::db::query::decode_json_scalar::<#elem>(
                                ::appframe::db::Column::name(self),
                                elem_pg,
                                value,
                            )
                        }
                    });
                }
            }
            Column::Flattened { name: field, ty } => {
                let variant = variant(field);
                let handle = handle_type(ty);
                let ty = column_type(ty);

                handles.push((
                    field.clone(),
                    quote!(#handle<C>),
                    quote!(<#handle<D>>::map(|column| map(#columns::#variant(column)))),
                ));

                variants.push(quote!(#variant(#ty)));
                names.push(quote!(Self::#variant(inner) => ::appframe::db::Column::name(inner)));
                sqlite_types.push(
                    quote!(Self::#variant(inner) => ::appframe::db::Column::sqlite_type(inner)),
                );
                sqlite_defaults.push(
                    quote!(Self::#variant(inner) => ::appframe::db::Column::sqlite_default(inner)),
                );
                types.push(quote!(Self::#variant(inner) => ::appframe::db::Column::pg_type(inner)));
                defaults.push(
                    quote!(Self::#variant(inner) => ::appframe::db::Column::pg_default(inner)),
                );
                nullability
                    .push(quote!(Self::#variant(inner) => ::appframe::db::Column::nullable(inner)));
                generated.push(
                    quote!(Self::#variant(inner) => ::appframe::db::Column::generated(inner)),
                );
                operators.push(
                    quote!(Self::#variant(inner) => ::appframe::db::Column::query_ops(inner)),
                );
                orderability.push(
                    quote!(Self::#variant(inner) => ::appframe::db::Column::orderable(inner)),
                );
                trigger_lists
                    .push(quote!(Self::#variant(inner) => ::appframe::db::Column::triggers(inner)));
                scalar_schemas.push(
                    quote!(Self::#variant(inner) => ::appframe::db::Column::scalar_schema(inner)),
                );
                elem_schemas.push(
                    quote!(Self::#variant(inner) => ::appframe::db::Column::elem_schema(inner)),
                );
                json_scalar_decoders.push(quote! {
                    Self::#variant(inner) => ::appframe::db::Column::decode_json_scalar(inner, value)
                });
                json_list_decoders.push(quote! {
                    Self::#variant(inner) => ::appframe::db::Column::decode_json_list(inner, operator, value)
                });
                json_elem_decoders.push(quote! {
                    Self::#variant(inner) => ::appframe::db::Column::decode_json_elem(inner, value)
                });
                flattened.push((variant, ty));
            }
        }
    }

    let nested_lookups: Vec<TokenStream> = flattened
        .iter()
        .map(|(variant, ty)| {
            quote! {
                if let ::core::option::Option::Some(inner) =
                    <#ty as ::appframe::db::Column>::from_name(name)
                {
                    return ::core::option::Option::Some(Self::#variant(inner));
                }
            }
        })
        .collect();

    let all = all_function(&columns, &annotations.columns);

    let doc = format!("A selectable column of [`{name}`].");
    let all_doc = "Every column, in declaration order, with a flattened field's columns at the \
                   field's position.";
    let name_doc = "The column name as the database spells it.";
    let from_name_doc = "The column of that name, or `None` when the model has no such column.";
    let type_doc = "The column type as DDL spells it.";
    let default_doc = "The column default as DDL spells it, or `None` when the column has none.";
    let nullable_doc = "Whether the column is nullable.";
    let generated_doc = "The generated-column expression, or `None` when the column is ordinary.";
    let ops_doc = "The comparisons the column may be queried with, in declaration order.";
    let orderable_doc = "Whether the column may appear in `ORDER BY`.";
    let triggers_doc = "Triggers that fill the column, in declaration order.";

    let handles_type = format_ident!("{name}Columns");
    let handle_doc =
        format!("The typed handles of [`{name}`], one per column, for building a `Query`.");
    let map_doc = "The same handles, with every column replaced by `map(column)`; a model that \
                   flattens this one splices its own column enum in.";
    let handle_fields: Vec<&Ident> = handles.iter().map(|(field, _, _)| field).collect();
    let handle_types: Vec<&TokenStream> = handles.iter().map(|(_, ty, _)| ty).collect();
    let handle_inits: Vec<&TokenStream> = handles.iter().map(|(_, _, init)| init).collect();

    Ok(quote! {
        #(#tags)*

        #[doc = #handle_doc]
        #visibility struct #handles_type<C: ::appframe::db::Column = #columns> {
            #(pub #handle_fields: #handle_types),*
        }

        impl<C: ::appframe::db::Column> #handles_type<C> {
            #[doc = #map_doc]
            pub fn map<D: ::appframe::db::Column>(
                map: impl ::core::ops::Fn(#columns) -> D,
            ) -> #handles_type<D> {
                #handles_type::<D> {
                    #(#handle_fields: #handle_inits),*
                }
            }
        }

        impl #name {
            #[doc = #handle_doc]
            pub fn columns() -> #handles_type<#columns> {
                <#handles_type<#columns>>::map(|column| column)
            }

            #[doc = "A query of this table, with no filters."]
            pub fn query() -> ::appframe::db::Query<#name> {
                ::appframe::db::Query::new()
            }
        }

        #[doc = #doc]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #visibility enum #columns {
            #(#variants),*
        }

        impl #columns {
            #[doc = #all_doc]
            #all

            #[doc = #name_doc]
            pub fn name(self) -> &'static str {
                match self {
                    #(#names),*
                }
            }

            #[doc = #from_name_doc]
            pub fn from_name(name: &str) -> ::core::option::Option<Self> {
                #(#nested_lookups)*

                match name {
                    #(#literals,)*
                    _ => ::core::option::Option::None,
                }
            }

            #[doc = #type_doc]
            pub fn pg_type(self) -> &'static str {
                match self {
                    #(#types),*
                }
            }

            #[doc = #default_doc]
            pub fn pg_default(self) -> ::core::option::Option<&'static str> {
                match self {
                    #(#defaults),*
                }
            }


            pub fn sqlite_type(self) -> &'static str {
                match self {
                    #(#sqlite_types),*
                }
            }


            pub fn sqlite_default(self) -> ::core::option::Option<&'static str> {
                match self {
                    #(#sqlite_defaults),*
                }
            }

            #[doc = #nullable_doc]
            pub fn nullable(self) -> bool {
                match self {
                    #(#nullability),*
                }
            }

            #[doc = #generated_doc]
            pub fn generated(self) -> ::core::option::Option<::appframe::db::DialectSql> {
                match self {
                    #(#generated),*
                }
            }

            #[doc = #ops_doc]
            pub fn query_ops(self) -> &'static [::appframe::schema::FilterOperator] {
                match self {
                    #(#operators),*
                }
            }

            #[doc = #orderable_doc]
            pub fn orderable(self) -> bool {
                match self {
                    #(#orderability),*
                }
            }

            #[doc = #triggers_doc]
            pub fn triggers(self) -> &'static [::appframe::db::TriggerRef] {
                match self {
                    #(#trigger_lists),*
                }
            }

            pub fn scalar_schema(self) -> ::appframe::schema::SchemaExpr {
                match self {
                    #(#scalar_schemas),*
                }
            }

            pub fn elem_schema(self) -> ::core::option::Option<::appframe::schema::SchemaExpr> {
                match self {
                    #(#elem_schemas),*
                }
            }
        }

        impl ::appframe::db::Column for #columns {
            type Model = #name;

            fn all() -> &'static [Self] {
                #columns::all()
            }

            fn name(self) -> &'static str {
                #columns::name(self)
            }

            fn from_name(name: &str) -> ::core::option::Option<Self> {
                #columns::from_name(name)
            }

            fn pg_type(self) -> &'static str {
                #columns::pg_type(self)
            }

            fn pg_default(self) -> ::core::option::Option<&'static str> {
                #columns::pg_default(self)
            }

            fn sqlite_type(self) -> &'static str {
                #columns::sqlite_type(self)
            }

            fn sqlite_default(self) -> ::core::option::Option<&'static str> {
                #columns::sqlite_default(self)
            }

            fn nullable(self) -> bool {
                #columns::nullable(self)
            }

            fn generated(self) -> ::core::option::Option<::appframe::db::DialectSql> {
                #columns::generated(self)
            }

            fn query_ops(self) -> &'static [::appframe::schema::FilterOperator] {
                #columns::query_ops(self)
            }

            fn orderable(self) -> bool {
                #columns::orderable(self)
            }

            fn triggers(self) -> &'static [::appframe::db::TriggerRef] {
                #columns::triggers(self)
            }

            fn scalar_schema(self) -> ::appframe::schema::SchemaExpr {
                #columns::scalar_schema(self)
            }

            fn elem_schema(self) -> ::core::option::Option<::appframe::schema::SchemaExpr> {
                #columns::elem_schema(self)
            }

            fn decode_json_scalar(
                self,
                value: &::appframe::db::serde_json::Value,
            ) -> ::core::result::Result<
                ::std::sync::Arc<dyn ::appframe::db::Bind>,
                ::appframe::db::query::Error,
            > {
                match self {
                    #(#json_scalar_decoders,)*
                    _ => ::core::result::Result::Err(::appframe::db::query::Error::UnsupportedType {
                        column: ::appframe::db::Column::name(self),
                        pg_type: ::appframe::db::Column::pg_type(self).into(),
                    }),
                }
            }

            fn decode_json_list(
                self,
                operator: ::appframe::schema::FilterOperator,
                value: &::appframe::db::serde_json::Value,
            ) -> ::core::result::Result<
                (::std::sync::Arc<dyn ::appframe::db::BindList>, usize),
                ::appframe::db::query::Error,
            > {
                match self {
                    #(#json_list_decoders,)*
                    _ => ::core::result::Result::Err(::appframe::db::query::Error::UnsupportedType {
                        column: ::appframe::db::Column::name(self),
                        pg_type: ::appframe::db::Column::pg_type(self).into(),
                    }),
                }
            }

            fn decode_json_elem(
                self,
                value: &::appframe::db::serde_json::Value,
            ) -> ::core::result::Result<
                ::std::sync::Arc<dyn ::appframe::db::Bind>,
                ::appframe::db::query::Error,
            > {
                match self {
                    #(#json_elem_decoders,)*
                    _ => ::core::result::Result::Err(::appframe::db::query::Error::UnsupportedType {
                        column: ::appframe::db::Column::name(self),
                        pg_type: ::appframe::db::Column::pg_type(self).into(),
                    }),
                }
            }
        }

        impl ::serde::Serialize for #columns {
            fn serialize<S: ::serde::Serializer>(
                &self,
                serializer: S,
            ) -> ::core::result::Result<S::Ok, S::Error> {
                serializer.serialize_str(self.name())
            }
        }

        impl<'de> ::serde::Deserialize<'de> for #columns {
            fn deserialize<D: ::serde::Deserializer<'de>>(
                deserializer: D,
            ) -> ::core::result::Result<Self, D::Error> {
                struct ColumnVisitor;

                impl<'de> ::serde::de::Visitor<'de> for ColumnVisitor {
                    type Value = #columns;

                    fn expecting(
                        &self,
                        formatter: &mut ::core::fmt::Formatter<'_>,
                    ) -> ::core::fmt::Result {
                        formatter.write_str("a column name")
                    }

                    fn visit_str<E: ::serde::de::Error>(
                        self,
                        name: &str,
                    ) -> ::core::result::Result<#columns, E> {
                        #columns::from_name(name).ok_or_else(|| {
                            let known: ::std::vec::Vec<&'static str> = #columns::all()
                                .iter()
                                .map(|column| ::appframe::db::Column::name(*column))
                                .collect();

                            E::custom(::std::format_args!(
                                "unknown column `{name}`; expected one of: {}",
                                known.join(", "),
                            ))
                        })
                    }
                }

                deserializer.deserialize_str(ColumnVisitor)
            }
        }
    })
}

/// `all()` is a promoted slice unless a flattened field forces a cached `Vec` appended at run time.
fn all_function(columns: &Ident, annotations: &[Column]) -> TokenStream {
    let flattened = annotations
        .iter()
        .any(|column| matches!(column, Column::Flattened { .. }));

    if !flattened {
        let variants: Vec<TokenStream> = annotations
            .iter()
            .filter_map(|column| match column {
                Column::Scalar { name, .. } => Some(variant(name)),
                Column::Flattened { .. } => None,
            })
            .map(|variant| quote!(#columns::#variant))
            .collect();

        return quote! {
            pub fn all() -> &'static [Self] {
                &[#(#variants),*]
            }
        };
    }

    let entries: Vec<TokenStream> = annotations
        .iter()
        .map(|column| match column {
            Column::Scalar { name, .. } => {
                let variant = variant(name);
                quote!(all.push(#columns::#variant);)
            }
            Column::Flattened { name, ty } => {
                let variant = variant(name);
                let ty = column_type(ty);
                quote! {
                    all.extend(
                        <#ty as ::appframe::db::Column>::all().iter().copied().map(#columns::#variant),
                    );
                }
            }
        })
        .collect();

    quote! {
        pub fn all() -> &'static [Self] {
            static ALL: ::std::sync::OnceLock<::std::vec::Vec<#columns>> =
                ::std::sync::OnceLock::new();

            ALL.get_or_init(|| {
                let mut all: ::std::vec::Vec<#columns> = ::std::vec::Vec::new();
                #(#entries)*
                all
            })
        }
    }
}

/// The handle struct of a flattened field's type: its last path segment plus `Columns`.
fn handle_type(ty: &syn::Type) -> syn::Type {
    rename(ty, "Columns")
}

/// The zero-sized tag type of one column, unique per model, so `Order` and `status` name `OrderStatusTag`.
fn tag(model: &Ident, variant: &Ident) -> Ident {
    format_ident!("{model}{variant}Tag")
}

/// The capability trait an operator method is gated on, or `None` when the operator takes no value.
fn capability(operator: annotations::FilterOperator) -> Option<&'static str> {
    use annotations::FilterOperator::*;

    Some(match operator {
        Eq => "HasEq",
        Neq => "HasNeq",
        Gt => "HasGt",
        Gte => "HasGte",
        Lt => "HasLt",
        Lte => "HasLte",
        Like => "HasLike",
        ILike => "HasILike",
        NotLike => "HasNotLike",
        NotILike => "HasNotILike",
        StartsWith => "HasStartsWith",
        EndsWith => "HasEndsWith",
        NotStartsWith => "HasNotStartsWith",
        NotEndsWith => "HasNotEndsWith",
        Any => "HasAny",
        NotAny => "HasNotAny",
        Contains => "HasContains",
        NotContains => "HasNotContains",
        Overlaps => "HasOverlaps",
        NotOverlaps => "HasNotOverlaps",
        ContainsAll => "HasContainsAll",
        NotContainsAll => "HasNotContainsAll",
        IsNull | IsNotNull => return None,
        Between => "HasBetween",
        NotBetween => "HasNotBetween",
    })
}

/// The element type `E` when `ty` is `Vec<E>`, or `None` otherwise.
fn vec_element_type(ty: &syn::Type) -> Option<&syn::Type> {
    let syn::Type::Path(path) = ty else {
        return None;
    };
    let segment = path.path.segments.last()?;
    if segment.ident != "Vec" {
        return None;
    }
    let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
        return None;
    };
    args.args.iter().find_map(|arg| match arg {
        syn::GenericArgument::Type(inner) => Some(inner),
        _ => None,
    })
}

/// The column enum of a flattened field's type: its last path segment plus `Column`.
fn column_type(ty: &syn::Type) -> syn::Type {
    let syn::Type::Path(path) = ty else {
        return ty.clone();
    };

    rename(&syn::Type::Path(path.clone()), "Column")
}

/// The type with `suffix` appended to its last path segment, when it is a path.
fn rename(ty: &syn::Type, suffix: &str) -> syn::Type {
    let syn::Type::Path(path) = ty else {
        return ty.clone();
    };

    let mut path = path.clone();
    if let Some(segment) = path.path.segments.last_mut() {
        segment.ident = format_ident!("{}{}", segment.ident, suffix);
    }

    syn::Type::Path(path)
}

/// The column name as the database spells it, without a raw-identifier prefix.
fn column_name(column: &Ident) -> String {
    column.to_string().trim_start_matches("r#").to_owned()
}

/// `email_verified_at` becomes `EmailVerifiedAt`.
pub(crate) fn variant(column: &Ident) -> Ident {
    let span = column.span();
    let column = column_name(column);
    let mut variant = String::with_capacity(column.len());
    let mut capitalize = true;

    for character in column.chars() {
        if character == '_' {
            capitalize = true;
        } else if capitalize {
            variant.extend(character.to_uppercase());
            capitalize = false;
        } else {
            variant.push(character);
        }
    }

    Ident::new(&variant, span)
}
