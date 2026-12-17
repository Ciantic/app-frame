use proc_macro::TokenStream;
use quote::quote;
use syn::Ident;
use syn::Result;
use syn::Token;
use syn::Visibility;
use syn::braced;
use syn::bracketed;
use syn::parenthesized;
use syn::parse::Parse;
use syn::parse::ParseStream;
use syn::punctuated::Punctuated;

struct Declaration {
    vis: Visibility,
    name: Ident,
    schema: Ident,
    read: Ident,
    crud: Ident,
    resources: Vec<Resource>,
}

struct Resource {
    model: Ident,
    id: Ident,
    parents: Vec<(Ident, Ident)>,
    optional: bool,
    reveal: bool,
    visible: bool,
    membership: bool,
    insert: Vec<Ident>,
    patch: Vec<Ident>,
    delete: Ident,
}

fn keyword(input: ParseStream, expected: &str) -> Result<()> {
    let key: Ident = input.parse()?;
    if key != expected {
        return Err(syn::Error::new(key.span(), format!("expected {expected}")));
    }
    Ok(())
}

impl Parse for Declaration {
    fn parse(input: ParseStream) -> Result<Self> {
        let vis = input.parse()?;
        let name = input.parse()?;
        let body;
        braced!(body in input);
        let setting = |key| -> Result<Ident> {
            keyword(&body, key)?;
            body.parse::<Token![:]>()?;
            let value = body.parse()?;
            body.parse::<Token![,]>()?;
            Ok(value)
        };
        let schema = setting("schema")?;
        let read = setting("read_role")?;
        let crud = setting("crud_role")?;
        let mut resources = Vec::new();
        while !body.is_empty() {
            keyword(&body, "resource")?;
            let model = body.parse()?;
            let key;
            parenthesized!(key in body);
            let id = key.parse()?;
            if !key.is_empty() {
                return Err(key.error("expected a single ID type"));
            }
            let fields;
            braced!(fields in body);
            let mut r = Resource {
                model,
                id,
                parents: vec![],
                optional: false,
                reveal: false,
                visible: false,
                membership: true,
                insert: vec![],
                patch: vec![],
                delete: Ident::new("Default", fields.span()),
            };
            let mut seen = std::collections::HashSet::new();
            while !fields.is_empty() {
                let field: Ident = fields.parse()?;
                if !seen.insert(field.to_string()) {
                    return Err(syn::Error::new(field.span(), "duplicate setting"));
                }
                match field.to_string().as_str() {
                    "root" => (),
                    "reveal_parent" => r.reveal = true,
                    "inherit_visible" => r.visible = true,
                    "inherited_only" => r.membership = false,
                    "parent" | "optional_one_of" => {
                        fields.parse::<Token![:]>()?;
                        r.optional = field == "optional_one_of";
                        let list;
                        bracketed!(list in fields);
                        while !list.is_empty() {
                            let parent = list.parse()?;
                            let fk;
                            parenthesized!(fk in list);
                            r.parents.push((parent, fk.parse()?));
                            if !fk.is_empty() {
                                return Err(fk.error("expected a single column"));
                            }
                            if !list.is_empty() {
                                list.parse::<Token![,]>()?;
                            }
                        }
                        if r.parents.is_empty() || (!r.optional && r.parents.len() != 1) {
                            return Err(list.error("invalid parent count"));
                        }
                    }
                    "insert" | "patch" => {
                        fields.parse::<Token![:]>()?;
                        let list;
                        bracketed!(list in fields);
                        let columns = Punctuated::<Ident, Token![,]>::parse_terminated(&list)?
                            .into_iter()
                            .collect();
                        if field == "patch" {
                            r.patch = columns;
                        } else {
                            r.insert = columns;
                        }
                    }
                    "delete_requires" => {
                        fields.parse::<Token![:]>()?;
                        r.delete = fields.parse()?;
                        if !matches!(
                            r.delete.to_string().as_str(),
                            "ManageSelf" | "ManageParent" | "Admin" | "Deny"
                        ) {
                            return Err(syn::Error::new(
                                r.delete.span(),
                                "expected ManageSelf, ManageParent, Admin or Deny",
                            ));
                        }
                    }
                    _ => return Err(syn::Error::new(field.span(), "unknown resource setting")),
                }
                if !fields.is_empty() {
                    fields.parse::<Token![,]>()?;
                }
            }
            if ["root", "parent", "optional_one_of"]
                .iter()
                .filter(|k| seen.contains(**k))
                .count()
                != 1
            {
                return Err(fields.error("declare exactly one of root, parent or optional_one_of"));
            }
            resources.push(r);
        }
        Ok(Self {
            vis,
            name,
            schema,
            read,
            crud,
            resources,
        })
    }
}

#[proc_macro]
pub fn permissions(input: TokenStream) -> TokenStream {
    let Declaration {
        vis,
        name,
        schema,
        read,
        crud,
        resources,
    } = syn::parse_macro_input!(input as Declaration);
    let mut bindings = vec![];
    let mut models = vec![];
    for Resource {
        model,
        id,
        parents,
        optional,
        reveal,
        visible,
        membership,
        insert,
        patch,
        delete,
    } in resources
    {
        let (targets, columns): (Vec<_>, Vec<_>) = parents.into_iter().unzip();
        let grant =
            membership.then(|| quote!(impl ::hierarchy_perms::Grantable<#model> for #name {}));
        bindings.push(quote! {
            impl ::hierarchy_perms::Resource<#model> for #name {
                type Id=#id;
                const INSERT:&'static [&'static str]=&[#(stringify!(#insert)),*];
                const PATCH:&'static [&'static str]=&[#(stringify!(#patch)),*];
            }
            const _:fn(&#model)->&#id=|row| &row.id;
            #grant
        });
        models.push(quote!{
            ::hierarchy_perms::Node {
                table:<#model as ::appframe::db::Model>::meta().into_table(),
                parents:vec![#((<#targets as ::appframe::db::Model>::meta().into_table().table,stringify!(#columns))),*],
                optional:#optional,reveal:#reveal,visible:#visible,membership:#membership,
                insert:<Self as ::hierarchy_perms::Resource<#model>>::INSERT,
                patch:<Self as ::hierarchy_perms::Resource<#model>>::PATCH,
                delete: ::hierarchy_perms::Delete::#delete,
            }
        });
    }
    quote! {
        #[derive(Clone,Copy)]
        #vis struct #name;
        impl ::hierarchy_perms::Policy for #name {
            const SCHEMA:&'static str=stringify!(#schema);
            const READ:&'static str=stringify!(#read);
            const CRUD:&'static str=stringify!(#crud);
            fn nodes()->Vec<::hierarchy_perms::Node>{vec![#(#models),*]}
        }
        #(#bindings)*
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::Declaration;

    #[test]
    fn rejects_ambiguous_or_unknown_rules() {
        for rule in [
            "root, parent: [Other(other_id)]",
            "root, patch: [name], patch: [state]",
            "parent: []",
            "root, delete_requires: Anyone",
            "root, allow_all",
        ] {
            let input = format!(
                "Policy {{schema: perms, read_role: reader, crud_role: writer, resource \
                 Item(ItemId) {{ {rule} }} }}"
            );
            assert!(syn::parse_str::<Declaration>(&input).is_err(), "{rule}");
        }
    }
}
