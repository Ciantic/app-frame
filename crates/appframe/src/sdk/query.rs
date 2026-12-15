//! TypeScript SDK emitter extension for `query_route` routes (`{Entity}Fields`, `{Entity}Selected`, etc.).

use crate::schema::QueryEntitySpec;
use crate::schema::QueryRelationCardinality;
use crate::sdk::spec::ApiSpec;
use crate::sdk::spec::RouteSpec;
use crate::sdk::ts::TsExtension;
use crate::sdk::ts::TsOptions;
use crate::sdk::ts::TsRouteEmit;
use crate::sdk::ts::TsSchemasEmit;
use crate::sdk::ts::TsTypesEmit;
use crate::sdk::ts::append_unique;
use crate::sdk::ts::permission_descriptor_fields;
use crate::sdk::ts::render_ts_type;
use crate::sdk::ts::root_named;
use crate::sdk::zod::TimestampTarget;
use crate::sdk::zod::format_key;
use crate::sdk::zod::json_str;
use crate::sdk::zod::render_ref;

/// TypeScript SDK emitter extension for `httpkit::query_route` routes.
#[derive(Debug, Clone, Copy, Default)]
pub struct QueryTsExtension;

fn emit_query_entity_types(timestamp_target: TimestampTarget, entity: &QueryEntitySpec) -> String {
    let e = &entity.entity_name;
    let has_relations = !entity.relations.is_empty();
    let mut blocks = Vec::new();

    let field_type_lines: Vec<String> = entity
        .fields
        .iter()
        .map(|f| {
            let field_expr = f.projection_field_schema();
            let type_str = render_ts_type(&field_expr, timestamp_target);
            format!("  {}: {type_str};", format_key(&f.name))
        })
        .collect();
    blocks.push(format!(
        "export type {e}Fields = {{\n{}\n}};",
        field_type_lines.join("\n")
    ));

    if has_relations {
        let inc_terms: Vec<String> = entity
            .relations
            .iter()
            .map(|r| {
                let target = &r.target_entity;
                let child_query_ty = match r.cardinality {
                    QueryRelationCardinality::One | QueryRelationCardinality::OptionalOne => {
                        format!("{target}ReferenceInclude")
                    }
                    QueryRelationCardinality::Many => format!("{target}Query"),
                };
                let mk_selected = |arg: &str| match r.cardinality {
                    QueryRelationCardinality::One => format!("{target}Selected<{arg}>"),
                    QueryRelationCardinality::OptionalOne => {
                        format!("{target}Selected<{arg}> | null")
                    }
                    QueryRelationCardinality::Many => format!("{target}Selected<{arg}>[]"),
                };
                let k = format_key(&r.name);
                format!(
                    "(TInclude extends {{ readonly {k}: infer C extends {child_query_ty} }} ? {{ \
                     {k}: {} }} : TInclude extends {{ readonly {k}?: infer C extends \
                     {child_query_ty} | null | undefined }} ? {child_query_ty} extends \
                     NonNullable<C> ? {{ {k}?: {} }} : unknown : unknown)",
                    mk_selected("C"),
                    mk_selected("NonNullable<C>")
                )
            })
            .collect();
        blocks.push(format!(
            "export type {e}Included<TInclude extends {e}Include | null | undefined> = {};",
            inc_terms.join(" & ")
        ));
        blocks.push(format!(
            "export type {e}Selected<\n  TQuery extends {{\n    readonly select?: readonly {e}Field[] | null | undefined;\n    readonly include?: {e}Include | null | undefined;\n  }} | undefined = undefined,\n> =\n  SelectedFields<\n    {e}Fields,\n    TQuery extends {{ readonly select: infer S extends readonly {e}Field[] | null | undefined }}\n      ? S\n      : TQuery extends {{ readonly select?: infer S extends readonly {e}Field[] | null | undefined }}\n        ? (S extends readonly (infer K)[] ? ({e}Field extends K ? S : undefined) : undefined)\n        : undefined\n  > & (TQuery extends {{ readonly include: infer I extends {e}Include }}\n    ? {e}Included<I>\n    : TQuery extends {{ readonly include?: infer I extends {e}Include | null | undefined }}\n      ? ({e}Include extends NonNullable<I> ? {e}Included<NonNullable<I>> : unknown)\n      : unknown);"
        ));
    } else {
        blocks.push(format!(
                "export type {e}Selected<\n  TQuery extends {{\n    readonly select?: readonly \
                 {e}Field[] | null | undefined;\n  }} | undefined = undefined,\n> =\n  \
                 SelectedFields<\n    {e}Fields,\n    TQuery extends {{ readonly select: infer S \
                 extends readonly {e}Field[] | null | undefined }}\n      ? S\n      : TQuery \
                 extends {{ readonly select?: infer S extends readonly {e}Field[] | null | \
                 undefined }}\n        ? (S extends readonly (infer K)[] ? ({e}Field extends K ? \
                 S : undefined) : undefined)\n        : undefined\n  >;"
            ));
    }

    blocks.join("\n\n")
}

fn emit_query_entity_schemas(
    timestamp_target: TimestampTarget,
    all_entities: &[QueryEntitySpec],
    entity: &QueryEntitySpec,
) -> String {
    let e = &entity.entity_name;
    let has_relations = !entity.relations.is_empty();
    let mut blocks = Vec::new();

    let field_schema_lines: Vec<String> = entity
        .fields
        .iter()
        .map(|f| {
            let field_expr = f.projection_field_schema();
            let schema_str = render_ref(&field_expr, timestamp_target);
            format!("  {}: {schema_str},", format_key(&f.name))
        })
        .collect();
    blocks.push(format!(
        "export const {e}FieldSchemas = {{\n{}\n}} as const satisfies FieldSchemas<{e}Fields>;",
        field_schema_lines.join("\n")
    ));

    if has_relations {
        let inc_schema_lines: Vec<String> = entity
            .relations
            .iter()
            .map(|r| {
                let target = &r.target_entity;
                let target_has_rels = all_entities
                    .iter()
                    .find(|ent| ent.entity_name == *target)
                    .is_some_and(|ent| !ent.relations.is_empty());
                let inc_arg = if target_has_rels {
                    format!(", {target}IncludeSchemas")
                } else {
                    String::new()
                };
                let builder = match r.cardinality {
                    QueryRelationCardinality::One => format!(
                        "(subQuery: {target}ReferenceInclude) => \
                         buildProjectionSchema<{target}Projection>({target}FieldSchemas, \
                         subQuery{inc_arg})"
                    ),
                    QueryRelationCardinality::OptionalOne => format!(
                        "(subQuery: {target}ReferenceInclude) => \
                         buildProjectionSchema<{target}Projection>({target}FieldSchemas, \
                         subQuery{inc_arg}).nullable()"
                    ),
                    QueryRelationCardinality::Many => format!(
                        "(subQuery: {target}Query) => \
                         z.array(buildProjectionSchema<{target}Projection>({target}FieldSchemas, \
                         subQuery{inc_arg}))"
                    ),
                };
                format!("  {}: {builder},", format_key(&r.name))
            })
            .collect();
        blocks.push(format!(
            "export const {e}IncludeSchemas = {{\n{}\n}};",
            inc_schema_lines.join("\n")
        ));
    }

    blocks.join("\n\n")
}

fn collect_all_query_entities(spec: &ApiSpec) -> Vec<QueryEntitySpec> {
    let mut entities: Vec<QueryEntitySpec> = Vec::new();
    for r in &spec.routes {
        if let Some(qr) = &r.metadata.query_route {
            for e in &qr.entities {
                if !entities
                    .iter()
                    .any(|existing| existing.entity_name == e.entity_name)
                {
                    entities.push(e.clone());
                }
            }
        }
    }
    entities
}

impl TsExtension for QueryTsExtension {
    fn name(&self) -> &str {
        "httpkit.query_route"
    }

    fn emit_types(&self, spec: &ApiSpec, opts: &TsOptions) -> TsTypesEmit {
        let entities = collect_all_query_entities(spec);
        if entities.is_empty() {
            return TsTypesEmit::default();
        }
        let blocks = entities
            .iter()
            .map(|e| emit_query_entity_types(opts.zod.timestamp_target, e))
            .collect();
        TsTypesEmit {
            sdk_type_imports: vec!["SelectedFields".to_owned()],
            blocks,
        }
    }

    fn emit_schemas(&self, spec: &ApiSpec, opts: &TsOptions) -> TsSchemasEmit {
        let entities = collect_all_query_entities(spec);
        if entities.is_empty() {
            return TsSchemasEmit::default();
        }
        let needs_build_proj = entities.iter().any(|e| !e.relations.is_empty());
        let sdk_value_imports = if needs_build_proj {
            vec!["buildProjectionSchema".to_owned()]
        } else {
            Vec::new()
        };
        let type_imports = entities
            .iter()
            .map(|e| format!("{}Fields", e.entity_name))
            .collect();
        let blocks = entities
            .iter()
            .map(|e| emit_query_entity_schemas(opts.zod.timestamp_target, &entities, e))
            .collect();
        TsSchemasEmit {
            sdk_value_imports,
            sdk_type_imports: vec!["FieldSchemas".to_owned()],
            type_imports,
            blocks,
        }
    }

    fn emit_route(
        &self,
        _spec: &ApiSpec,
        opts: &TsOptions,
        op_id: &str,
        r: &RouteSpec,
    ) -> Option<TsRouteEmit> {
        let qr = r.metadata.query_route.as_ref()?;
        let root = qr.find_entity(&qr.root_entity)?;
        let e = &root.entity_name;
        let has_relations = !root.relations.is_empty();
        let mut local_decls = Vec::new();
        let mut err_schema_refs = Vec::new();
        let mut err_types = Vec::new();
        let mut value_imports = vec![format!("{e}FieldSchemas"), format!("{e}QuerySchema")];
        if has_relations {
            value_imports.push(format!("{e}IncludeSchemas"));
        }
        let mut type_imports = vec![format!("{e}Query"), format!("{e}Selected")];

        for (i, err) in r.metadata.errors.iter().enumerate() {
            append_unique(
                &mut value_imports,
                err.schema
                    .collect_direct_refs()
                    .into_iter()
                    .map(|n| format!("{n}Schema")),
            );
            append_unique(&mut type_imports, err.schema.collect_direct_refs());
            if let Some(name) = root_named(&err.schema) {
                err_schema_refs.push(format!("{name}Schema"));
                err_types.push(name.to_owned());
            } else {
                let local_name = format!("{op_id}Error{i}Schema");
                let rendered = render_ref(&err.schema, opts.zod.timestamp_target);
                local_decls.push(format!("const {local_name} = {rendered};"));
                err_schema_refs.push(local_name);
                err_types.push(render_ts_type(&err.schema, opts.zod.timestamp_target));
            }
        }

        let err_type = if err_types.is_empty() {
            "never".to_owned()
        } else {
            err_types.join(" | ")
        };
        let err_schemas = err_schema_refs.join(", ");
        let batchable_str = if r.metadata.batchable {
            "true"
        } else {
            "false"
        };
        let transactional_str = if r.metadata.transactional {
            "true"
        } else {
            "false"
        };
        let ws_rpc_str = if r.ws_rpc { "true" } else { "false" };

        let (type_params, query_param, selected_type, proj_schema_call) = if has_relations {
            (
                format!(
                    "<\n  const TSelect extends {e}Query[\"select\"] = undefined,\n  const \
                     TInclude extends {e}Query[\"include\"] = undefined,\n>"
                ),
                format!(
                    "query?: {e}Query & {{ select?: TSelect; include?: TInclude }},\n  options?: \
                     OperationOptions"
                ),
                format!("{e}Selected<QueryShape<TSelect, TInclude>>[]"),
                format!(
                    "z.array(buildProjectionSchema<{e}Selected<QueryShape<TSelect, \
                     TInclude>>>({e}FieldSchemas, query, {e}IncludeSchemas))"
                ),
            )
        } else {
            (
                format!("<const TSelect extends {e}Query[\"select\"] = undefined>"),
                format!("query?: {e}Query & {{ select?: TSelect }},\n  options?: OperationOptions"),
                format!("{e}Selected<QueryShape<TSelect>>[]"),
                format!(
                    "z.array(buildProjectionSchema<{e}Selected<QueryShape<TSelect>>>({e}FieldSchemas, query))"
                ),
            )
        };

        let mut body_lines = vec![
            "    kind: \"request\",".to_owned(),
            format!("    operationId: {},", json_str(op_id)),
            format!("    method: {},", json_str(&r.method.to_uppercase())),
            format!("    path: {},", json_str(&r.path)),
            format!("    batchable: {batchable_str},"),
            format!("    transactional: {transactional_str},"),
            format!("    wsRpc: {ws_rpc_str},"),
        ];
        for l in permission_descriptor_fields(r) {
            body_lines.push(format!("    {l}"));
        }
        body_lines.push(format!(
            "    query: encodeQueryJson(query, {e}QuerySchema),"
        ));
        body_lines.push(format!("    responseSchema: {proj_schema_call},"));
        body_lines.push(format!("    errors: [{err_schemas}],"));
        body_lines.push("    ...(options?.id !== undefined ? { id: options.id } : {}),".to_owned());

        let return_type = format!(
            "HttpOperation<{selected_type}, {err_type}, {batchable_str}, {transactional_str}>"
        );
        let fn_str = format!(
            "export function {op_id}{type_params}(\n  {query_param},\n): {return_type} {{\n  \
             return {{\n{}\n  }};\n}}",
            body_lines.join("\n")
        );
        let code = if local_decls.is_empty() {
            fn_str
        } else {
            format!("{}\n{fn_str}", local_decls.join("\n"))
        };

        Some(TsRouteEmit {
            uses_zod: true,
            sdk_imports: vec![
                "buildProjectionSchema".to_owned(),
                "encodeQueryJson".to_owned(),
                "type QueryShape".to_owned(),
            ],
            schema_imports: value_imports,
            type_imports,
            code,
        })
    }
}
