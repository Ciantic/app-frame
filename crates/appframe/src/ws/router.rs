//! WebSocket configuration and compiled route index built from an [`api::Router`].

use crate::api::Handler;
use crate::api::RouteKind;
use crate::api::Router;
use crate::api::StreamHandler;
use crate::api::StreamKind;
use std::collections::HashMap;

/// Configuration for [`CompiledRouter`] and [`crate::ws::serve`].
#[derive(Debug, Clone)]
pub struct WsConfig {
    pub allow_http_rpc: bool,
    pub max_in_flight_requests: usize,
    pub max_subscriptions: usize,
    pub outbound_buffer: usize,
    pub allowed_origins: Option<Vec<String>>,
}

impl Default for WsConfig {
    fn default() -> Self {
        Self {
            allow_http_rpc: true,
            max_in_flight_requests: 64,
            max_subscriptions: 64,
            outbound_buffer: 256,
            allowed_origins: None,
        }
    }
}

impl WsConfig {
    /// Creates a config that exposes pure stream routes and non-HTTP RPC routes only, disabling HTTP-bound RPCs.
    pub fn streams_only() -> Self {
        Self {
            allow_http_rpc: false,
            ..Self::default()
        }
    }

    pub fn allow_http_rpc(mut self, allow: bool) -> Self {
        self.allow_http_rpc = allow;
        self
    }

    pub fn max_in_flight_requests(mut self, max: usize) -> Self {
        self.max_in_flight_requests = max;
        self
    }

    pub fn max_subscriptions(mut self, max: usize) -> Self {
        self.max_subscriptions = max;
        self
    }

    pub fn outbound_buffer(mut self, size: usize) -> Self {
        self.outbound_buffer = size;
        self
    }

    pub fn allowed_origins(mut self, origins: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.allowed_origins = Some(origins.into_iter().map(Into::into).collect());
        self
    }
}

pub(crate) struct StreamEntry<S> {
    pub(crate) handler: StreamHandler<S>,
    pub(crate) bidirectional: bool,
}

/// Compiled WebSocket router indexing RPC and stream routes by `operation_id`.
pub struct CompiledRouter<S> {
    pub(crate) config: WsConfig,
    pub(crate) rpc: HashMap<String, Handler<S>>,
    pub(crate) streams: HashMap<String, StreamEntry<S>>,
}

impl<S> CompiledRouter<S>
where
    S: Send + Sync + 'static,
{
    /// Compiles WebSocket-eligible routes from `router` according to `config`.
    pub fn from_router(router: &Router<S>, config: WsConfig) -> Self {
        let mut rpc = HashMap::new();
        let mut streams = HashMap::new();

        for route in router.routes() {
            let Some(op_id) = &route.metadata.operation_id else {
                continue;
            };

            match &route.kind {
                RouteKind::RequestResponse(_) => {
                    if !route.metadata.ws_rpc {
                        continue;
                    }
                    if !config.allow_http_rpc && route.http.is_some() {
                        continue;
                    }
                    if let Some(handler) = route.try_to_handler() {
                        rpc.insert(op_id.clone(), handler);
                    }
                }
                RouteKind::Stream(_) => {
                    if let Some(handler) = route.to_stream_handler() {
                        let bidirectional = route
                            .metadata
                            .stream
                            .as_ref()
                            .is_some_and(|s| s.kind == StreamKind::Bidirectional);
                        streams.insert(
                            op_id.clone(),
                            StreamEntry {
                                handler,
                                bidirectional,
                            },
                        );
                    }
                }
            }
        }

        Self {
            config,
            rpc,
            streams,
        }
    }

    pub fn config(&self) -> &WsConfig {
        &self.config
    }
}
