//! State-erased API specification extracted from `Router` for SDK/OpenAPI generation.

use crate::api::ErrorSpec;
use crate::api::Route;
use crate::api::RouteKind;
use crate::api::RouteMeta;
use crate::api::Router;
use crate::api::StreamSpec;
use crate::schema::Schema;
use crate::schema::SchemaRegistry;
use crate::schema::SchemaRegistryError;
use std::fmt;

/// Errors raised when extracting an `ApiSpec` from routes and routers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiSpecError {
    SchemaConflict(SchemaRegistryError),
    DuplicateOperationId {
        operation_id: String,
        first_method: String,
        first_path: String,
        second_method: String,
        second_path: String,
    },
    DuplicateErrorCode {
        code: String,
        method: String,
        path: String,
    },
}

impl fmt::Display for ApiSpecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SchemaConflict(err) => err.fmt(f),
            Self::DuplicateOperationId {
                operation_id,
                first_method,
                first_path,
                second_method,
                second_path,
            } => write!(
                f,
                "Duplicate operationId '{operation_id}' on routes '{first_method} {first_path}' \
                 and '{second_method} {second_path}'"
            ),
            Self::DuplicateErrorCode { code, method, path } => {
                write!(
                    f,
                    "Duplicate error code '{code}' on route '{method} {path}'"
                )
            }
        }
    }
}

impl std::error::Error for ApiSpecError {}

/// State-erased snapshot of a single HTTP route (method, path, and metadata).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteSpec {
    pub method: String,
    pub path: String,
    pub ws_rpc: bool,
    pub metadata: RouteMeta,
}

impl RouteSpec {
    pub fn of_route<SOut, SIn>(route: &Route<SOut, SIn>) -> Option<Self> {
        let http = route.http.as_ref()?;
        Some(Self {
            method: http.method.as_str().to_owned(),
            path: http.path.clone(),
            ws_rpc: route.metadata.ws_rpc,
            metadata: route.metadata.clone(),
        })
    }
}

/// State-erased snapshot of a pure WebSocket stream route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamRouteSpec {
    pub operation_id: String,
    pub stream: StreamSpec,
    pub metadata: RouteMeta,
}

impl StreamRouteSpec {
    pub fn of_route<SOut, SIn>(route: &Route<SOut, SIn>) -> Option<Self> {
        if !matches!(route.kind, RouteKind::Stream(_)) {
            return None;
        }
        let operation_id = route.metadata.operation_id.clone()?;
        let stream = route.metadata.stream.clone()?;
        Some(Self {
            operation_id,
            stream,
            metadata: route.metadata.clone(),
        })
    }
}

fn register_route_meta_schemas(
    reg: &mut SchemaRegistry,
    meta: &RouteMeta,
) -> Result<(), SchemaRegistryError> {
    reg.register_all(&meta.extra_schemas)?;
    if let Some(q) = &meta.query_schema {
        reg.register(q)?;
    }
    if let Some(b) = &meta.body_schema {
        reg.register(b)?;
    }
    if let Some(o) = &meta.output_schema {
        reg.register(o)?;
    }
    if let Some(stream) = &meta.stream {
        reg.register(&stream.event_schema)?;
        if let Some(client_msg) = &stream.client_message_schema {
            reg.register(client_msg)?;
        }
    }
    for err in &meta.errors {
        reg.register(&err.schema)?;
    }
    Ok(())
}

/// State-erased API specification holding deduplicated named schemas and per-route specs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApiSpec {
    pub registry: SchemaRegistry,
    pub routes: Vec<RouteSpec>,
    pub streams: Vec<StreamRouteSpec>,
}

impl ApiSpec {
    pub fn empty() -> Self {
        Self::default()
    }

    /// Adds a single `RouteSpec`, checking for duplicate `operation_id`s, error codes, and schema conflicts.
    pub fn add_route_spec(&mut self, spec: RouteSpec) -> Result<(), ApiSpecError> {
        if let Some(op_id) = &spec.metadata.operation_id {
            if let Some(existing) = self
                .routes
                .iter()
                .find(|r| r.metadata.operation_id.as_deref() == Some(op_id.as_str()))
            {
                return Err(ApiSpecError::DuplicateOperationId {
                    operation_id: op_id.clone(),
                    first_method: existing.method.clone(),
                    first_path: existing.path.clone(),
                    second_method: spec.method.clone(),
                    second_path: spec.path.clone(),
                });
            }
            if self.streams.iter().any(|s| s.operation_id == *op_id) {
                return Err(ApiSpecError::DuplicateOperationId {
                    operation_id: op_id.clone(),
                    first_method: "WS".to_owned(),
                    first_path: op_id.clone(),
                    second_method: spec.method.clone(),
                    second_path: spec.path.clone(),
                });
            }
        }

        let mut seen_codes: Vec<&str> = Vec::new();
        for ErrorSpec { variants, .. } in &spec.metadata.errors {
            for v in variants {
                if seen_codes.contains(&v.code.as_str()) {
                    return Err(ApiSpecError::DuplicateErrorCode {
                        code: v.code.clone(),
                        method: spec.method.clone(),
                        path: spec.path.clone(),
                    });
                }
                seen_codes.push(&v.code);
            }
        }

        register_route_meta_schemas(&mut self.registry, &spec.metadata)
            .map_err(ApiSpecError::SchemaConflict)?;
        self.routes.push(spec);
        Ok(())
    }

    /// Adds a single `StreamRouteSpec`, checking for duplicate `operation_id`s and schema conflicts.
    pub fn add_stream_spec(&mut self, spec: StreamRouteSpec) -> Result<(), ApiSpecError> {
        if let Some(existing) = self
            .routes
            .iter()
            .find(|r| r.metadata.operation_id.as_deref() == Some(spec.operation_id.as_str()))
        {
            return Err(ApiSpecError::DuplicateOperationId {
                operation_id: spec.operation_id.clone(),
                first_method: existing.method.clone(),
                first_path: existing.path.clone(),
                second_method: "WS".to_owned(),
                second_path: spec.operation_id.clone(),
            });
        }
        if self
            .streams
            .iter()
            .any(|s| s.operation_id == spec.operation_id)
        {
            return Err(ApiSpecError::DuplicateOperationId {
                operation_id: spec.operation_id.clone(),
                first_method: "WS".to_owned(),
                first_path: spec.operation_id.clone(),
                second_method: "WS".to_owned(),
                second_path: spec.operation_id.clone(),
            });
        }

        register_route_meta_schemas(&mut self.registry, &spec.metadata)
            .map_err(ApiSpecError::SchemaConflict)?;
        self.streams.push(spec);
        Ok(())
    }

    pub fn add_route<SOut, SIn>(&mut self, route: &Route<SOut, SIn>) -> Result<(), ApiSpecError> {
        if let Some(spec) = RouteSpec::of_route(route) {
            self.add_route_spec(spec)?;
        }
        if let Some(stream_spec) = StreamRouteSpec::of_route(route) {
            self.add_stream_spec(stream_spec)?;
        }
        Ok(())
    }

    pub fn add_router<S>(&mut self, router: &Router<S>) -> Result<(), ApiSpecError>
    where
        S: Send + Sync + 'static,
    {
        for route in router.routes() {
            self.add_route(route)?;
        }
        Ok(())
    }

    pub fn from_router<S>(router: &Router<S>) -> Result<Self, ApiSpecError>
    where
        S: Send + Sync + 'static,
    {
        let mut spec = Self::empty();
        spec.add_router(router)?;
        Ok(spec)
    }

    pub fn register_type<T: Schema>(&mut self) -> Result<(), ApiSpecError> {
        self.registry
            .register_type::<T>()
            .map_err(ApiSpecError::SchemaConflict)
    }

    pub fn merge(&mut self, other: ApiSpec) -> Result<(), ApiSpecError> {
        for route in other.routes {
            self.add_route_spec(route)?;
        }
        for stream in other.streams {
            self.add_stream_spec(stream)?;
        }
        self.registry
            .merge(other.registry)
            .map_err(ApiSpecError::SchemaConflict)
    }
}
