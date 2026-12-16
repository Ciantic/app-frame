//! TypeScript types, Zod v4 schemas, and operation descriptor emitters for `ApiSpec`.

use crate::api::RouteMeta;
use crate::api::StreamKind;
use crate::schema::NamedSchemaDef;
use crate::schema::SchemaExpr;
use crate::schema::SchemaRegistry;
use crate::sdk::spec::ApiSpec;
use crate::sdk::spec::ApiSpecError;
use crate::sdk::spec::RouteSpec;
use crate::sdk::spec::StreamRouteSpec;
use crate::sdk::zod;
use crate::sdk::zod::EmitOptions;
use crate::sdk::zod::TimestampTarget;
use crate::sdk::zod::format_key;
use crate::sdk::zod::indent_str;
use crate::sdk::zod::json_str;
use std::path::Path;

/// Configuration options for emitting TypeScript SDK files (`types.ts`, `schemas.ts`, `operations.ts`, `index.ts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsOptions {
    pub zod: EmitOptions,
    pub sdk_import: String,
    pub types_import: String,
    pub schemas_import: String,
    pub exclude_operation_ids: Vec<String>,
}

impl Default for TsOptions {
    fn default() -> Self {
        Self {
            zod: EmitOptions::default(),
            sdk_import: "../operations.ts".to_owned(),
            types_import: "./types.ts".to_owned(),
            schemas_import: "./schemas.ts".to_owned(),
            exclude_operation_ids: vec!["batch".to_owned()],
        }
    }
}

/// Generated TypeScript SDK file contents for a `Router` or `ApiSpec`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsFiles {
    pub types_ts: String,
    pub schemas_ts: String,
    pub operations_ts: String,
    pub index_ts: String,
}

/// Output produced by a `TsExtension` when emitting a custom operation in `operations.ts`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TsRouteEmit {
    pub uses_zod: bool,
    pub sdk_imports: Vec<String>,
    pub schema_imports: Vec<String>,
    pub type_imports: Vec<String>,
    pub code: String,
}

/// Output produced by a `TsExtension` when emitting extra type declarations in `types.ts`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TsTypesEmit {
    pub sdk_type_imports: Vec<String>,
    pub blocks: Vec<String>,
}

/// Output produced by a `TsExtension` when emitting extra schema declarations in `schemas.ts`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TsSchemasEmit {
    pub sdk_value_imports: Vec<String>,
    pub sdk_type_imports: Vec<String>,
    pub type_imports: Vec<String>,
    pub blocks: Vec<String>,
}

/// Pluggable TypeScript SDK emitter extension for feature-specific route metadata.
pub trait TsExtension {
    fn name(&self) -> &str;

    fn emit_types(&self, _spec: &ApiSpec, _opts: &TsOptions) -> TsTypesEmit {
        TsTypesEmit::default()
    }

    fn emit_schemas(&self, _spec: &ApiSpec, _opts: &TsOptions) -> TsSchemasEmit {
        TsSchemasEmit::default()
    }

    fn emit_route(
        &self,
        _spec: &ApiSpec,
        _opts: &TsOptions,
        _op_id: &str,
        _route: &RouteSpec,
    ) -> Option<TsRouteEmit> {
        None
    }
}

fn format_jsdoc(desc: &str) -> String {
    let escaped = desc.replace("*/", "*\\/");
    let lines: Vec<&str> = escaped.split('\n').collect();
    if lines.len() == 1 {
        format!("/** {} */", lines[0])
    } else {
        let body: Vec<String> = lines
            .into_iter()
            .map(|l| {
                if l.is_empty() {
                    " *".to_owned()
                } else {
                    format!(" * {l}")
                }
            })
            .collect();
        format!("/**\n{}\n */", body.join("\n"))
    }
}

fn uses_codec_in_registry_aux(
    reg: &SchemaRegistry,
    target: TimestampTarget,
    visited: &mut Vec<String>,
    expr: &SchemaExpr,
) -> bool {
    match expr {
        SchemaExpr::BigIntString { .. } => true,
        SchemaExpr::IsoDatetime { offset: true } => target != TimestampTarget::IsoString,
        SchemaExpr::Regex { inner, .. }
        | SchemaExpr::Min { inner, .. }
        | SchemaExpr::Max { inner, .. }
        | SchemaExpr::Nullable(inner)
        | SchemaExpr::Optional(inner)
        | SchemaExpr::ExactOptional(inner)
        | SchemaExpr::Array(inner)
        | SchemaExpr::Brand { inner, .. }
        | SchemaExpr::Named {
            definition: inner, ..
        } => uses_codec_in_registry_aux(reg, target, visited, inner),
        SchemaExpr::RecursiveRef(name) => {
            if visited.contains(name) {
                false
            } else if let Some(defn) = reg.find(name) {
                visited.push(name.clone());
                uses_codec_in_registry_aux(reg, target, visited, &defn.definition)
            } else {
                false
            }
        }
        SchemaExpr::Record { key, value } => {
            uses_codec_in_registry_aux(reg, target, visited, key)
                || uses_codec_in_registry_aux(reg, target, visited, value)
        }
        SchemaExpr::Tuple(elems)
        | SchemaExpr::Union(elems)
        | SchemaExpr::DiscriminatedUnion { members: elems, .. } => elems
            .iter()
            .any(|el| uses_codec_in_registry_aux(reg, target, visited, el)),
        SchemaExpr::Object { fields, catchall } => {
            fields
                .iter()
                .any(|f| uses_codec_in_registry_aux(reg, target, visited, &f.schema))
                || catchall
                    .as_deref()
                    .is_some_and(|ca| uses_codec_in_registry_aux(reg, target, visited, ca))
        }
        _ => false,
    }
}

fn expr_has_brand(expr: &SchemaExpr) -> bool {
    match expr {
        SchemaExpr::Brand { .. } => true,
        SchemaExpr::Regex { inner, .. }
        | SchemaExpr::Min { inner, .. }
        | SchemaExpr::Max { inner, .. }
        | SchemaExpr::Nullable(inner)
        | SchemaExpr::Optional(inner)
        | SchemaExpr::ExactOptional(inner)
        | SchemaExpr::Array(inner)
        | SchemaExpr::Named {
            definition: inner, ..
        } => expr_has_brand(inner),
        SchemaExpr::Record { key, value } => expr_has_brand(key) || expr_has_brand(value),
        SchemaExpr::Tuple(elems)
        | SchemaExpr::Union(elems)
        | SchemaExpr::DiscriminatedUnion { members: elems, .. } => elems.iter().any(expr_has_brand),
        SchemaExpr::Object { fields, catchall } => {
            fields.iter().any(|f| expr_has_brand(&f.schema))
                || catchall.as_deref().is_some_and(expr_has_brand)
        }
        _ => false,
    }
}

fn registry_has_brand(reg: &SchemaRegistry) -> bool {
    reg.defs.iter().any(|d| expr_has_brand(&d.definition))
}

fn render_ts_type_aux(target: TimestampTarget, indent: usize, expr: &SchemaExpr) -> String {
    match expr {
        SchemaExpr::String
        | SchemaExpr::Email
        | SchemaExpr::Uuid
        | SchemaExpr::UuidV7
        | SchemaExpr::IsoDate
        | SchemaExpr::IsoTime => "string".to_owned(),
        SchemaExpr::IsoDatetime { offset: true } => match target {
            TimestampTarget::Date => "globalThis.Date".to_owned(),
            TimestampTarget::TemporalInstant => "Temporal.Instant".to_owned(),
            TimestampTarget::IsoString => "string".to_owned(),
        },
        SchemaExpr::IsoDatetime { offset: false } => "string".to_owned(),
        SchemaExpr::Number | SchemaExpr::Int => "number".to_owned(),
        SchemaExpr::BigIntString { .. } => "bigint".to_owned(),
        SchemaExpr::Boolean => "boolean".to_owned(),
        SchemaExpr::Null => "null".to_owned(),
        SchemaExpr::Unknown => "unknown".to_owned(),
        SchemaExpr::Literal(v) => json_str(v),
        SchemaExpr::Enum(vals) => vals
            .iter()
            .map(|v| json_str(v))
            .collect::<Vec<_>>()
            .join(" | "),
        SchemaExpr::Regex { inner, .. }
        | SchemaExpr::Min { inner, .. }
        | SchemaExpr::Max { inner, .. } => render_ts_type_aux(target, indent, inner),
        SchemaExpr::Brand { inner, name } => {
            let s = render_ts_type_aux(target, indent, inner);
            if s.contains('|') {
                format!("({s}) & $brand<{}>", json_str(name))
            } else {
                format!("{s} & $brand<{}>", json_str(name))
            }
        }
        SchemaExpr::Nullable(inner) => {
            format!("{} | null", render_ts_type_aux(target, indent, inner))
        }
        SchemaExpr::Optional(inner) => {
            format!("{} | undefined", render_ts_type_aux(target, indent, inner))
        }
        SchemaExpr::ExactOptional(inner) => render_ts_type_aux(target, indent, inner),
        SchemaExpr::Array(elem) => {
            let s = render_ts_type_aux(target, indent, elem);
            if s.contains('|') || s.contains('&') || s.contains(' ') {
                format!("({s})[]")
            } else {
                format!("{s}[]")
            }
        }
        SchemaExpr::Record { key, value } => format!(
            "Record<{}, {}>",
            render_ts_type_aux(target, indent, key),
            render_ts_type_aux(target, indent, value)
        ),
        SchemaExpr::Tuple(elems) => {
            let items: Vec<String> = elems
                .iter()
                .map(|el| render_ts_type_aux(target, indent, el))
                .collect();
            format!("[{}]", items.join(", "))
        }
        SchemaExpr::Object { fields, catchall } => {
            let child_indent = indent + 1;
            let prefix = indent_str(child_indent);
            let mut lines: Vec<String> = fields
                .iter()
                .map(|f| match &f.schema {
                    SchemaExpr::ExactOptional(inner) => format!(
                        "{prefix}{}?: {};",
                        format_key(&f.name),
                        render_ts_type_aux(target, child_indent, inner)
                    ),
                    SchemaExpr::Optional(inner) => format!(
                        "{prefix}{}?: {} | undefined;",
                        format_key(&f.name),
                        render_ts_type_aux(target, child_indent, inner)
                    ),
                    other => {
                        let opt_mark = if f.optional { "?" } else { "" };
                        format!(
                            "{prefix}{}{opt_mark}: {};",
                            format_key(&f.name),
                            render_ts_type_aux(target, child_indent, other)
                        )
                    }
                })
                .collect();
            if let Some(ca) = catchall {
                lines.push(format!(
                    "{prefix}[key: string]: {};",
                    render_ts_type_aux(target, child_indent, ca)
                ));
            }
            if lines.is_empty() {
                "{}".to_owned()
            } else {
                format!("{{\n{}\n{}}}", lines.join("\n"), indent_str(indent))
            }
        }
        SchemaExpr::Union(members) | SchemaExpr::DiscriminatedUnion { members, .. } => members
            .iter()
            .map(|el| render_ts_type_aux(target, indent, el))
            .collect::<Vec<_>>()
            .join(" | "),
        SchemaExpr::Named { name, .. } | SchemaExpr::RecursiveRef(name) => name.clone(),
    }
}

/// Renders a `SchemaExpr` as a pure TypeScript type expression.
pub fn render_ts_type(expr: &SchemaExpr, timestamp_target: TimestampTarget) -> String {
    render_ts_type_aux(timestamp_target, 0, expr)
}

fn render_ts_wire_type_aux(
    reg: &SchemaRegistry,
    target: TimestampTarget,
    indent: usize,
    expr: &SchemaExpr,
) -> String {
    match expr {
        SchemaExpr::String
        | SchemaExpr::Email
        | SchemaExpr::Uuid
        | SchemaExpr::UuidV7
        | SchemaExpr::IsoDate
        | SchemaExpr::IsoTime
        | SchemaExpr::IsoDatetime { .. }
        | SchemaExpr::BigIntString { .. } => "string".to_owned(),
        SchemaExpr::Number | SchemaExpr::Int => "number".to_owned(),
        SchemaExpr::Boolean => "boolean".to_owned(),
        SchemaExpr::Null => "null".to_owned(),
        SchemaExpr::Unknown => "unknown".to_owned(),
        SchemaExpr::Literal(v) => json_str(v),
        SchemaExpr::Enum(vals) => vals
            .iter()
            .map(|v| json_str(v))
            .collect::<Vec<_>>()
            .join(" | "),
        SchemaExpr::Regex { inner, .. }
        | SchemaExpr::Min { inner, .. }
        | SchemaExpr::Max { inner, .. }
        | SchemaExpr::Brand { inner, .. } => render_ts_wire_type_aux(reg, target, indent, inner),
        SchemaExpr::Nullable(inner) => {
            format!(
                "{} | null",
                render_ts_wire_type_aux(reg, target, indent, inner)
            )
        }
        SchemaExpr::Optional(inner) => format!(
            "{} | undefined",
            render_ts_wire_type_aux(reg, target, indent, inner)
        ),
        SchemaExpr::ExactOptional(inner) => render_ts_wire_type_aux(reg, target, indent, inner),
        SchemaExpr::Array(elem) => {
            let s = render_ts_wire_type_aux(reg, target, indent, elem);
            if s.contains('|') || s.contains('&') || s.contains(' ') {
                format!("({s})[]")
            } else {
                format!("{s}[]")
            }
        }
        SchemaExpr::Record { key, value } => format!(
            "Record<{}, {}>",
            render_ts_wire_type_aux(reg, target, indent, key),
            render_ts_wire_type_aux(reg, target, indent, value)
        ),
        SchemaExpr::Tuple(elems) => {
            let items: Vec<String> = elems
                .iter()
                .map(|el| render_ts_wire_type_aux(reg, target, indent, el))
                .collect();
            format!("[{}]", items.join(", "))
        }
        SchemaExpr::Object { fields, catchall } => {
            let child_indent = indent + 1;
            let prefix = indent_str(child_indent);
            let mut lines: Vec<String> = fields
                .iter()
                .map(|f| match &f.schema {
                    SchemaExpr::ExactOptional(inner) => format!(
                        "{prefix}{}?: {};",
                        format_key(&f.name),
                        render_ts_wire_type_aux(reg, target, child_indent, inner)
                    ),
                    SchemaExpr::Optional(inner) => format!(
                        "{prefix}{}?: {} | undefined;",
                        format_key(&f.name),
                        render_ts_wire_type_aux(reg, target, child_indent, inner)
                    ),
                    other => {
                        let opt_mark = if f.optional { "?" } else { "" };
                        format!(
                            "{prefix}{}{opt_mark}: {};",
                            format_key(&f.name),
                            render_ts_wire_type_aux(reg, target, child_indent, other)
                        )
                    }
                })
                .collect();
            if let Some(ca) = catchall {
                lines.push(format!(
                    "{prefix}[key: string]: {};",
                    render_ts_wire_type_aux(reg, target, child_indent, ca)
                ));
            }
            if lines.is_empty() {
                "{}".to_owned()
            } else {
                format!("{{\n{}\n{}}}", lines.join("\n"), indent_str(indent))
            }
        }
        SchemaExpr::Union(members) | SchemaExpr::DiscriminatedUnion { members, .. } => members
            .iter()
            .map(|el| render_ts_wire_type_aux(reg, target, indent, el))
            .collect::<Vec<_>>()
            .join(" | "),
        SchemaExpr::Named { name, .. } | SchemaExpr::RecursiveRef(name) => {
            if let Some(defn) = reg.find(name) {
                let mut visited = vec![name.clone()];
                if uses_codec_in_registry_aux(reg, target, &mut visited, &defn.definition) {
                    format!("{name}Wire")
                } else {
                    name.clone()
                }
            } else {
                name.clone()
            }
        }
    }
}

fn emit_type_def(
    opts: &EmitOptions,
    reg: &SchemaRegistry,
    has_codec: bool,
    d: &NamedSchemaDef,
) -> String {
    let mut lines = Vec::new();
    if opts.emit_js_doc
        && let Some(desc) = &d.description
    {
        lines.push(format_jsdoc(desc));
    }
    let ts_type = render_ts_type_aux(opts.timestamp_target, 0, &d.definition);
    lines.push(format!("export type {} = {ts_type};", d.name));
    if opts.emit_wire_types && has_codec {
        let wire_type = render_ts_wire_type_aux(reg, opts.timestamp_target, 0, &d.definition);
        lines.push(format!("export type {}Wire = {wire_type};", d.name));
    }
    lines.join("\n")
}

/// Emits a pure TypeScript module containing type definitions for all named schemas in `reg`.
pub fn emit_ts_types_module(opts: &EmitOptions, reg: &SchemaRegistry) -> String {
    let mut preamble = Vec::new();
    if let Some(h) = &opts.header {
        preamble.push(h.clone());
    }
    if registry_has_brand(reg) {
        preamble.push(format!(
            "import type {{ $brand }} from {};",
            json_str(&opts.zod_import)
        ));
    }
    if reg.is_empty() {
        if preamble.is_empty() {
            return "export {};\n".to_owned();
        }
        return format!("{}\n", preamble.join("\n"));
    }
    let head = preamble.join("\n");
    let body: Vec<String> = reg
        .defs
        .iter()
        .map(|d| {
            let mut visited = vec![d.name.clone()];
            let has_codec =
                uses_codec_in_registry_aux(reg, opts.timestamp_target, &mut visited, &d.definition);
            emit_type_def(opts, reg, has_codec, d)
        })
        .collect();
    format!("{head}\n\n{}\n", body.join("\n\n"))
}

pub(crate) fn append_unique(acc: &mut Vec<String>, items: impl IntoIterator<Item = String>) {
    for item in items {
        if !acc.contains(&item) {
            acc.push(item);
        }
    }
}

pub(crate) fn root_named(expr: &SchemaExpr) -> Option<&str> {
    match expr {
        SchemaExpr::Named { name, .. } => Some(name.as_str()),
        _ => None,
    }
}

fn collect_meta_schema_imports(meta: &RouteMeta) -> Vec<String> {
    let mut imports = Vec::new();
    for expr in meta
        .query_schema
        .iter()
        .chain(meta.body_schema.iter())
        .chain(meta.output_schema.iter())
        .chain(meta.stream.iter().map(|s| &s.event_schema))
        .chain(
            meta.stream
                .iter()
                .filter_map(|s| s.client_message_schema.as_ref()),
        )
        .chain(meta.errors.iter().map(|e| &e.schema))
    {
        append_unique(
            &mut imports,
            expr.collect_direct_refs()
                .into_iter()
                .map(|n| format!("{n}Schema")),
        );
    }
    imports
}

fn collect_meta_type_imports(meta: &RouteMeta) -> Vec<String> {
    let mut refs = Vec::new();
    for expr in meta
        .query_schema
        .iter()
        .chain(meta.body_schema.iter())
        .chain(meta.output_schema.iter())
        .chain(meta.stream.iter().map(|s| &s.event_schema))
        .chain(
            meta.stream
                .iter()
                .filter_map(|s| s.client_message_schema.as_ref()),
        )
        .chain(meta.errors.iter().map(|e| &e.schema))
    {
        append_unique(&mut refs, expr.collect_direct_refs());
    }
    refs
}

fn meta_uses_zod(meta: &RouteMeta, has_output: bool) -> bool {
    let query_uses = meta.query_schema.as_ref().is_some_and(zod::ref_uses_zod);
    let body_uses = meta.body_schema.as_ref().is_some_and(zod::ref_uses_zod);
    let out_uses = if has_output {
        meta.output_schema.as_ref().map_or(true, zod::ref_uses_zod)
    } else {
        false
    };
    let stream_uses = meta.stream.as_ref().is_some_and(|s| {
        zod::ref_uses_zod(&s.event_schema)
            || s.client_message_schema
                .as_ref()
                .is_some_and(zod::ref_uses_zod)
    });
    let err_uses = meta.errors.iter().any(|e| zod::ref_uses_zod(&e.schema));
    query_uses || body_uses || out_uses || stream_uses || err_uses
}

fn jsdoc_escape(s: &str) -> String {
    s.replace("*/", "*\\/")
}

fn jsdoc_list(items: &[String]) -> String {
    items
        .iter()
        .map(|item| format!("`{}`", jsdoc_escape(item)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn meta_jsdoc(heading_text: &str, meta: &RouteMeta) -> String {
    let heading = format!("`{}`", jsdoc_escape(heading_text));
    let mut sections = vec![vec![heading]];
    let mut access = Vec::new();
    if meta.require_auth {
        access.push("Requires authentication (`401` when unauthenticated).".to_owned());
    }
    if !meta.permissions.is_empty() {
        access.push(format!(
            "Global permissions: {}.",
            jsdoc_list(&meta.permissions)
        ));
    }
    if !meta.scoped_permissions.is_empty() {
        access.push(format!(
            "Scoped permissions: {} (held globally or for every target scope).",
            jsdoc_list(&meta.scoped_permissions)
        ));
    }
    if !access.is_empty() {
        sections.push(access);
    }
    let content = sections
        .into_iter()
        .map(|ls| ls.join("\n"))
        .collect::<Vec<_>>()
        .join("\n\n");
    let lines: Vec<String> = content
        .split('\n')
        .map(|l| {
            if l.is_empty() {
                " *".to_owned()
            } else {
                format!(" * {l}")
            }
        })
        .collect();
    format!("/**\n{}\n */", lines.join("\n"))
}

fn operation_jsdoc(r: &RouteSpec) -> String {
    let route = format!("{} {}", r.method.to_uppercase(), r.path);
    meta_jsdoc(&route, &r.metadata)
}

fn permission_descriptor_fields_for_meta(meta: &RouteMeta) -> Vec<String> {
    let mut fields = Vec::new();
    if meta.require_auth {
        fields.push("requireAuth: true,".to_owned());
    }
    if !meta.permissions.is_empty() {
        let items: Vec<String> = meta.permissions.iter().map(|p| json_str(p)).collect();
        fields.push(format!("permissions: [{}],", items.join(", ")));
    }
    if !meta.scoped_permissions.is_empty() {
        let items: Vec<String> = meta
            .scoped_permissions
            .iter()
            .map(|p| json_str(p))
            .collect();
        fields.push(format!("scopedPermissions: [{}],", items.join(", ")));
    }
    fields
}

/// TypeScript descriptor fields mirroring `RouteMeta.require_auth` and permission metadata.
pub fn permission_descriptor_fields(r: &RouteSpec) -> Vec<String> {
    permission_descriptor_fields_for_meta(&r.metadata)
}

fn insert_operation_doc(doc: &str, op_id: &str, code: &str) -> String {
    let marker = format!("export function {op_id}");
    if code.starts_with(&marker) {
        format!("{doc}\n{code}")
    } else {
        let line_marker = format!("\n{marker}");
        if let Some((before, after)) = code.split_once(&line_marker) {
            format!("{before}\n{doc}{line_marker}{after}")
        } else {
            format!("{doc}\n{code}")
        }
    }
}

struct ResolvedSchemaRef {
    schema_ref: String,
    ts_type: String,
    local_decl: Option<String>,
}

fn resolve_schema_ref(
    timestamp_target: TimestampTarget,
    local_name: String,
    expr: &SchemaExpr,
) -> ResolvedSchemaRef {
    match expr {
        SchemaExpr::Named { name, .. } => ResolvedSchemaRef {
            schema_ref: format!("{name}Schema"),
            ts_type: name.clone(),
            local_decl: None,
        },
        other => ResolvedSchemaRef {
            schema_ref: local_name.clone(),
            ts_type: render_ts_type(other, timestamp_target),
            local_decl: Some(format!(
                "const {local_name} = {};",
                zod::render_ref(other, timestamp_target)
            )),
        },
    }
}

fn emit_default_operation_fn(
    timestamp_target: TimestampTarget,
    op_id: &str,
    r: &RouteSpec,
) -> TsRouteEmit {
    let mut local_decls = Vec::new();
    let query_ref = r
        .metadata
        .query_schema
        .as_ref()
        .map(|q| resolve_schema_ref(timestamp_target, format!("{op_id}QuerySchema"), q));
    if let Some(q) = &query_ref
        && let Some(d) = &q.local_decl
    {
        local_decls.push(d.clone());
    }

    let body_ref = r
        .metadata
        .body_schema
        .as_ref()
        .map(|b| resolve_schema_ref(timestamp_target, format!("{op_id}BodySchema"), b));
    if let Some(b) = &body_ref
        && let Some(d) = &b.local_decl
    {
        local_decls.push(d.clone());
    }

    let out_ref = r
        .metadata
        .output_schema
        .as_ref()
        .map(|o| resolve_schema_ref(timestamp_target, format!("{op_id}ResponseSchema"), o));
    if let Some(o) = &out_ref
        && let Some(d) = &o.local_decl
    {
        local_decls.push(d.clone());
    }
    let (res_schema, res_type) = match &out_ref {
        Some(o) => (o.schema_ref.clone(), o.ts_type.clone()),
        None => ("z.unknown()".to_owned(), "unknown".to_owned()),
    };

    let mut err_schema_refs = Vec::new();
    let mut err_types = Vec::new();
    for (i, err) in r.metadata.errors.iter().enumerate() {
        let res = resolve_schema_ref(
            timestamp_target,
            format!("{op_id}Error{i}Schema"),
            &err.schema,
        );
        if let Some(d) = res.local_decl {
            local_decls.push(d);
        }
        err_schema_refs.push(res.schema_ref);
        err_types.push(res.ts_type);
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

    let (params, extra_fields) = match (&r.metadata.query_schema, &query_ref, &body_ref) {
        (None, _, None) => ("options?: OperationOptions".to_owned(), Vec::new()),
        (None, _, Some(b)) => (
            format!("body: {},\n  options?: OperationOptions", b.ts_type),
            vec!["body,".to_owned(), format!("bodySchema: {},", b.schema_ref)],
        ),
        (Some(q_expr), Some(q), None) => {
            let opt_mark = if q_expr.is_all_optional_object() {
                "?"
            } else {
                ""
            };
            (
                format!(
                    "query{opt_mark}: {},\n  options?: OperationOptions",
                    q.ts_type
                ),
                vec![format!(
                    "query: encodeQueryParams(query, {}),",
                    q.schema_ref
                )],
            )
        }
        (Some(q_expr), Some(q), Some(b)) => {
            let q_opt_mark = if q_expr.is_all_optional_object() {
                "?"
            } else {
                ""
            };
            (
                format!(
                    "input: {{ readonly query{q_opt_mark}: {}; readonly body: {} }},\n  options?: \
                     OperationOptions",
                    q.ts_type, b.ts_type
                ),
                vec![
                    format!("query: encodeQueryParams(input.query, {}),", q.schema_ref),
                    "body: input.body,".to_owned(),
                    format!("bodySchema: {},", b.schema_ref),
                ],
            )
        }
        _ => ("options?: OperationOptions".to_owned(), Vec::new()),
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
    for line in permission_descriptor_fields(r) {
        body_lines.push(format!("    {line}"));
    }
    for line in extra_fields {
        body_lines.push(format!("    {line}"));
    }
    body_lines.push(format!("    responseSchema: {res_schema},"));
    body_lines.push(format!("    errors: [{err_schemas}],"));
    body_lines.push("    ...(options?.id !== undefined ? { id: options.id } : {}),".to_owned());

    let return_type =
        format!("HttpOperation<{res_type}, {err_type}, {batchable_str}, {transactional_str}>");
    let header_sig = if params.contains('\n') {
        format!("export function {op_id}(\n  {params},\n): {return_type} {{")
    } else {
        format!("export function {op_id}({params}): {return_type} {{")
    };
    let fn_str = format!(
        "{header_sig}\n  return {{\n{}\n  }};\n}}",
        body_lines.join("\n")
    );
    let code = if local_decls.is_empty() {
        fn_str
    } else {
        format!("{}\n{fn_str}", local_decls.join("\n"))
    };

    TsRouteEmit {
        uses_zod: meta_uses_zod(&r.metadata, true),
        sdk_imports: if r.metadata.query_schema.is_some() {
            vec!["encodeQueryParams".to_owned()]
        } else {
            Vec::new()
        },
        schema_imports: collect_meta_schema_imports(&r.metadata),
        type_imports: collect_meta_type_imports(&r.metadata),
        code,
    }
}

fn emit_stream_operation_fn(timestamp_target: TimestampTarget, s: &StreamRouteSpec) -> TsRouteEmit {
    let op_id = &s.operation_id;
    let mut local_decls = Vec::new();

    let query_ref = s
        .metadata
        .query_schema
        .as_ref()
        .map(|q| resolve_schema_ref(timestamp_target, format!("{op_id}QuerySchema"), q));
    if let Some(q) = &query_ref
        && let Some(d) = &q.local_decl
    {
        local_decls.push(d.clone());
    }

    let body_ref = s
        .metadata
        .body_schema
        .as_ref()
        .map(|b| resolve_schema_ref(timestamp_target, format!("{op_id}BodySchema"), b));
    if let Some(b) = &body_ref
        && let Some(d) = &b.local_decl
    {
        local_decls.push(d.clone());
    }

    let event_ref = resolve_schema_ref(
        timestamp_target,
        format!("{op_id}EventSchema"),
        &s.stream.event_schema,
    );
    if let Some(d) = &event_ref.local_decl {
        local_decls.push(d.clone());
    }

    let client_msg_ref =
        s.stream.client_message_schema.as_ref().map(|c| {
            resolve_schema_ref(timestamp_target, format!("{op_id}ClientMessageSchema"), c)
        });
    if let Some(c) = &client_msg_ref
        && let Some(d) = &c.local_decl
    {
        local_decls.push(d.clone());
    }
    let (client_msg_type, client_msg_schema) = match &client_msg_ref {
        Some(c) => (c.ts_type.clone(), Some(c.schema_ref.clone())),
        None => ("never".to_owned(), None),
    };

    let mut err_schema_refs = Vec::new();
    let mut err_types = Vec::new();
    for (i, err) in s.metadata.errors.iter().enumerate() {
        let res = resolve_schema_ref(
            timestamp_target,
            format!("{op_id}Error{i}Schema"),
            &err.schema,
        );
        if let Some(d) = res.local_decl {
            local_decls.push(d);
        }
        err_schema_refs.push(res.schema_ref);
        err_types.push(res.ts_type);
    }

    let err_type = if err_types.is_empty() {
        "never".to_owned()
    } else {
        err_types.join(" | ")
    };
    let err_schemas = err_schema_refs.join(", ");

    let stream_kind_str = match s.stream.kind {
        StreamKind::ServerPush => "server_push",
        StreamKind::Bidirectional => "bidirectional",
    };

    let (params, extra_fields) = match (&s.metadata.query_schema, &query_ref, &body_ref) {
        (None, _, None) => ("options?: OperationOptions".to_owned(), Vec::new()),
        (None, _, Some(b)) => (
            format!("body: {},\n  options?: OperationOptions", b.ts_type),
            vec!["body,".to_owned(), format!("bodySchema: {},", b.schema_ref)],
        ),
        (Some(q_expr), Some(q), None) => {
            let opt_mark = if q_expr.is_all_optional_object() {
                "?"
            } else {
                ""
            };
            (
                format!(
                    "query{opt_mark}: {},\n  options?: OperationOptions",
                    q.ts_type
                ),
                vec![format!(
                    "query: encodeQueryParams(query, {}),",
                    q.schema_ref
                )],
            )
        }
        (Some(q_expr), Some(q), Some(b)) => {
            let q_opt_mark = if q_expr.is_all_optional_object() {
                "?"
            } else {
                ""
            };
            (
                format!(
                    "input: {{ readonly query{q_opt_mark}: {}; readonly body: {} }},\n  options?: \
                     OperationOptions",
                    q.ts_type, b.ts_type
                ),
                vec![
                    format!("query: encodeQueryParams(input.query, {}),", q.schema_ref),
                    "body: input.body,".to_owned(),
                    format!("bodySchema: {},", b.schema_ref),
                ],
            )
        }
        _ => ("options?: OperationOptions".to_owned(), Vec::new()),
    };

    let mut body_lines = vec![
        "    kind: \"stream\",".to_owned(),
        format!("    streamKind: {},", json_str(stream_kind_str)),
        format!("    operationId: {},", json_str(op_id)),
    ];
    for line in permission_descriptor_fields_for_meta(&s.metadata) {
        body_lines.push(format!("    {line}"));
    }
    for line in extra_fields {
        body_lines.push(format!("    {line}"));
    }
    body_lines.push(format!("    eventSchema: {},", event_ref.schema_ref));
    if let Some(schema_ref) = client_msg_schema {
        body_lines.push(format!("    clientMessageSchema: {schema_ref},"));
    }
    body_lines.push(format!("    errors: [{err_schemas}],"));
    body_lines.push("    ...(options?.id !== undefined ? { id: options.id } : {}),".to_owned());

    let return_type = format!(
        "StreamOperation<{}, {client_msg_type}, {err_type}, {}>",
        event_ref.ts_type,
        json_str(stream_kind_str)
    );
    let header_sig = if params.contains('\n') {
        format!("export function {op_id}(\n  {params},\n): {return_type} {{")
    } else {
        format!("export function {op_id}({params}): {return_type} {{")
    };
    let fn_str = format!(
        "{header_sig}\n  return {{\n{}\n  }};\n}}",
        body_lines.join("\n")
    );
    let code = if local_decls.is_empty() {
        fn_str
    } else {
        format!("{}\n{fn_str}", local_decls.join("\n"))
    };

    TsRouteEmit {
        uses_zod: meta_uses_zod(&s.metadata, false),
        sdk_imports: if s.metadata.query_schema.is_some() {
            vec!["encodeQueryParams".to_owned()]
        } else {
            Vec::new()
        },
        schema_imports: collect_meta_schema_imports(&s.metadata),
        type_imports: collect_meta_type_imports(&s.metadata),
        code,
    }
}

fn emit_operations_module(
    spec: &ApiSpec,
    opts: &TsOptions,
    extensions: &[&dyn TsExtension],
) -> String {
    let routes: Vec<(&str, &RouteSpec)> = spec
        .routes
        .iter()
        .filter_map(|r| {
            let op_id = r.metadata.operation_id.as_deref()?;
            if opts.exclude_operation_ids.iter().any(|ex| ex == op_id) {
                None
            } else {
                Some((op_id, r))
            }
        })
        .collect();
    let streams: Vec<&StreamRouteSpec> = spec
        .streams
        .iter()
        .filter(|s| {
            !opts
                .exclude_operation_ids
                .iter()
                .any(|ex| ex == &s.operation_id)
        })
        .collect();

    let mut preamble = Vec::new();
    if let Some(h) = &opts.zod.header {
        preamble.push(h.clone());
    }
    if routes.is_empty() && streams.is_empty() {
        preamble.push("export {};".to_owned());
        return format!("{}\n", preamble.join("\n"));
    }

    let has_routes = !routes.is_empty();
    let has_streams = !streams.is_empty();

    let mut emitted: Vec<TsRouteEmit> = routes
        .into_iter()
        .map(|(op_id, r)| {
            let mut emit = extensions
                .iter()
                .find_map(|ext| ext.emit_route(spec, opts, op_id, r))
                .unwrap_or_else(|| emit_default_operation_fn(opts.zod.timestamp_target, op_id, r));
            emit.code = insert_operation_doc(&operation_jsdoc(r), op_id, &emit.code);
            emit
        })
        .collect();
    for s in streams {
        let mut emit = emit_stream_operation_fn(opts.zod.timestamp_target, s);
        let heading = format!("WS {}", s.operation_id);
        emit.code = insert_operation_doc(
            &meta_jsdoc(&heading, &s.metadata),
            &s.operation_id,
            &emit.code,
        );
        emitted.push(emit);
    }

    if emitted.iter().any(|e| e.uses_zod) {
        preamble.push(format!(
            "import {{ z }} from {};",
            json_str(&opts.zod.zod_import)
        ));
    }

    let mut sdk_value_specifiers = Vec::new();
    let mut sdk_type_specifiers = vec!["type OperationOptions".to_owned()];
    if has_routes {
        sdk_type_specifiers.push("type HttpOperation".to_owned());
    }
    if has_streams {
        sdk_type_specifiers.push("type StreamOperation".to_owned());
    }
    for e in &emitted {
        for imp in &e.sdk_imports {
            if imp.starts_with("type ") {
                append_unique(&mut sdk_type_specifiers, [imp.clone()]);
            } else {
                append_unique(&mut sdk_value_specifiers, [imp.clone()]);
            }
        }
    }
    sdk_value_specifiers.sort();
    sdk_type_specifiers.sort();
    let sdk_lines: Vec<String> = sdk_value_specifiers
        .into_iter()
        .chain(sdk_type_specifiers)
        .map(|s| format!("  {s},"))
        .collect();
    preamble.push(format!(
        "import {{\n{}\n}} from {};",
        sdk_lines.join("\n"),
        json_str(&opts.sdk_import)
    ));

    let mut schema_refs = Vec::new();
    let mut type_refs = Vec::new();
    for e in &emitted {
        append_unique(&mut schema_refs, e.schema_imports.clone());
        append_unique(&mut type_refs, e.type_imports.clone());
    }
    schema_refs.sort();
    type_refs.sort();

    if !schema_refs.is_empty() {
        let lines: Vec<String> = schema_refs.iter().map(|n| format!("  {n},")).collect();
        preamble.push(format!(
            "import {{\n{}\n}} from {};",
            lines.join("\n"),
            json_str(&opts.schemas_import)
        ));
    }

    if !type_refs.is_empty() {
        let lines: Vec<String> = type_refs.iter().map(|n| format!("  {n},")).collect();
        preamble.push(format!(
            "import type {{\n{}\n}} from {};",
            lines.join("\n"),
            json_str(&opts.types_import)
        ));
    }

    let fns: Vec<&str> = emitted.iter().map(|e| e.code.as_str()).collect();
    format!("{}\n\n{}\n", preamble.join("\n"), fns.join("\n\n"))
}

fn insert_after_preamble(base: &str, extra_line: &str) -> String {
    if base == "export {};\n" {
        return format!("{extra_line}\n");
    }
    if let Some((head, rest)) = base.split_once("\n\n") {
        if rest.is_empty() {
            format!("{}\n{extra_line}\n", base.trim_end())
        } else {
            format!("{head}\n{extra_line}\n\n{rest}")
        }
    } else {
        format!("{}\n{extra_line}\n", base.trim_end())
    }
}

fn emit_types_module(spec: &ApiSpec, opts: &TsOptions, extensions: &[&dyn TsExtension]) -> String {
    let base_types = emit_ts_types_module(&opts.zod, &spec.registry);
    let mut sdk_type_imports = Vec::new();
    let mut extra_blocks = Vec::new();
    for ext in extensions {
        let res = ext.emit_types(spec, opts);
        append_unique(&mut sdk_type_imports, res.sdk_type_imports);
        extra_blocks.extend(res.blocks);
    }

    if extra_blocks.is_empty() && sdk_type_imports.is_empty() {
        return base_types;
    }

    let with_import = if sdk_type_imports.is_empty() {
        base_types
    } else {
        sdk_type_imports.sort();
        let spec_lines: Vec<String> = sdk_type_imports.iter().map(|s| format!("  {s},")).collect();
        let sdk_import_block = format!(
            "import type {{\n{}\n}} from {};",
            spec_lines.join("\n"),
            json_str(&opts.sdk_import)
        );
        insert_after_preamble(&base_types, &sdk_import_block)
    };

    if extra_blocks.is_empty() {
        with_import
    } else {
        format!(
            "{}\n\n{}\n",
            with_import.trim_end(),
            extra_blocks.join("\n\n")
        )
    }
}

fn emit_schemas_module(
    spec: &ApiSpec,
    opts: &TsOptions,
    extensions: &[&dyn TsExtension],
) -> String {
    let mut sdk_value_imports = Vec::new();
    let mut sdk_type_imports = Vec::new();
    let mut ext_type_imports = Vec::new();
    let mut extra_blocks = Vec::new();
    for ext in extensions {
        let res = ext.emit_schemas(spec, opts);
        append_unique(&mut sdk_value_imports, res.sdk_value_imports);
        append_unique(
            &mut sdk_type_imports,
            res.sdk_type_imports
                .into_iter()
                .map(|s| format!("type {s}")),
        );
        append_unique(&mut ext_type_imports, res.type_imports);
        extra_blocks.extend(res.blocks);
    }

    let base_schemas = zod::emit_schemas_module(
        &opts.zod,
        &opts.types_import,
        &spec.registry,
        &ext_type_imports,
    );

    if extra_blocks.is_empty() && sdk_value_imports.is_empty() && sdk_type_imports.is_empty() {
        return base_schemas;
    }

    sdk_value_imports.sort();
    sdk_type_imports.sort();
    let sdk_specifiers: Vec<String> = sdk_value_imports
        .into_iter()
        .chain(sdk_type_imports)
        .collect();

    let with_import = if sdk_specifiers.is_empty() {
        base_schemas
    } else {
        let sdk_lines: Vec<String> = sdk_specifiers.iter().map(|s| format!("  {s},")).collect();
        let sdk_import_block = format!(
            "import {{\n{}\n}} from {};",
            sdk_lines.join("\n"),
            json_str(&opts.sdk_import)
        );
        let zod_import_line = format!("import {{ z }} from {};", json_str(&opts.zod.zod_import));
        base_schemas.replacen(
            &zod_import_line,
            &format!("{zod_import_line}\n{sdk_import_block}"),
            1,
        )
    };

    if extra_blocks.is_empty() {
        with_import
    } else {
        format!(
            "{}\n\n{}\n",
            with_import.trim_end(),
            extra_blocks.join("\n\n")
        )
    }
}

fn emit_index_module(opts: &TsOptions) -> String {
    let mut lines = Vec::new();
    if let Some(h) = &opts.zod.header {
        lines.push(h.clone());
    }
    lines.push(format!("export * from {};", json_str(&opts.types_import)));
    lines.push(format!("export * from {};", json_str(&opts.schemas_import)));
    lines.push("export * from \"./operations.ts\";".to_owned());
    format!("{}\n", lines.join("\n"))
}

impl ApiSpec {
    pub fn emit_ts_operations(&self, opts: &TsOptions, extensions: &[&dyn TsExtension]) -> String {
        emit_operations_module(self, opts, extensions)
    }

    pub fn emit_ts(&self, opts: &TsOptions, extensions: &[&dyn TsExtension]) -> TsFiles {
        TsFiles {
            types_ts: emit_types_module(self, opts, extensions),
            schemas_ts: emit_schemas_module(self, opts, extensions),
            operations_ts: emit_operations_module(self, opts, extensions),
            index_ts: emit_index_module(opts),
        }
    }

    pub fn write_ts_with(
        &self,
        out_dir: impl AsRef<Path>,
        opts: &TsOptions,
        extensions: &[&dyn TsExtension],
    ) -> std::io::Result<()> {
        let files = self.emit_ts(opts, extensions);
        let out_dir = out_dir.as_ref();
        std::fs::create_dir_all(out_dir)?;
        std::fs::write(out_dir.join("types.ts"), files.types_ts)?;
        std::fs::write(out_dir.join("schemas.ts"), files.schemas_ts)?;
        std::fs::write(out_dir.join("operations.ts"), files.operations_ts)?;
        std::fs::write(out_dir.join("index.ts"), files.index_ts)?;
        Ok(())
    }

    pub fn write_ts(&self, out_dir: impl AsRef<Path>, opts: &TsOptions) -> std::io::Result<()> {
        let query_ext = crate::sdk::query::QueryTsExtension;
        self.write_ts_with(out_dir, opts, &[&query_ext])
    }
}

pub fn emit_ts<S>(
    router: &crate::api::Router<S>,
    opts: &TsOptions,
    extensions: &[&dyn TsExtension],
) -> Result<TsFiles, ApiSpecError>
where
    S: Send + Sync + 'static,
{
    ApiSpec::from_router(router).map(|spec| spec.emit_ts(opts, extensions))
}

pub fn write_ts<S>(
    router: &crate::api::Router<S>,
    out_dir: impl AsRef<Path>,
    opts: &TsOptions,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>>
where
    S: Send + Sync + 'static,
{
    let spec = ApiSpec::from_router(router)?;
    spec.write_ts(out_dir, opts)?;
    Ok(())
}
