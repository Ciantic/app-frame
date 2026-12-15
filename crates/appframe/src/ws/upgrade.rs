//! HTTP/1.1 WebSocket upgrade handler and combined HTTP + WS server entry point.

use crate::api::Bytes;
use crate::api::HeaderValue;
use crate::api::Router;
use crate::api::StatusCode;
use crate::api::header;
use crate::http::CompiledRouter as HttpCompiledRouter;
use crate::http::UpgradeHandler;
use crate::ws::CompiledRouter;
use crate::ws::WsConfig;
use http_body_util::Full;
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;

/// Builds a [`crate::http::UpgradeHandler`] that upgrades matching requests into `ws_router`.
pub fn upgrade_handler<S>(ws_router: Arc<CompiledRouter<S>>) -> UpgradeHandler<S>
where
    S: Clone + Send + Sync + 'static,
{
    Arc::new(move |state: S, mut req: hyper::Request<Incoming>| {
        let ws_router = ws_router.clone();
        Box::pin(async move {
            if let Some(allowed) = &ws_router.config().allowed_origins {
                let origin = req
                    .headers()
                    .get(header::ORIGIN)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if !allowed.iter().any(|entry| entry == origin) {
                    return empty_response(StatusCode::FORBIDDEN);
                }
            }

            let Some(key) = req
                .headers()
                .get(header::SEC_WEBSOCKET_KEY)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
            else {
                return empty_response(StatusCode::BAD_REQUEST);
            };

            let accept = derive_accept_key(key.as_bytes());
            let handshake_headers = req.headers().clone();

            tokio::spawn(async move {
                match hyper::upgrade::on(&mut req).await {
                    Ok(upgraded) => {
                        let io = TokioIo::new(upgraded);
                        let ws_stream =
                            WebSocketStream::from_raw_socket(io, Role::Server, None).await;
                        ws_router
                            .handle_socket(state, ws_stream, handshake_headers)
                            .await;
                    }
                    Err(error) => {
                        tracing::debug!(%error, "websocket upgrade failed");
                    }
                }
            });

            let mut res = empty_response(StatusCode::SWITCHING_PROTOCOLS);
            res.headers_mut()
                .insert(header::UPGRADE, HeaderValue::from_static("websocket"));
            res.headers_mut()
                .insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
            if let Ok(value) = HeaderValue::from_str(&accept) {
                res.headers_mut()
                    .insert(header::SEC_WEBSOCKET_ACCEPT, value);
            }
            res
        })
    })
}

/// Compiles `router` for both HTTP and WebSocket and serves them together on `listener`.
pub async fn serve<S>(
    router: &Router<S>,
    state: S,
    listener: TcpListener,
    ws_path: impl Into<String>,
    config: WsConfig,
) -> std::io::Result<()>
where
    S: Clone + Send + Sync + 'static,
{
    let http_router = HttpCompiledRouter::from_router(router);
    let ws_router = Arc::new(CompiledRouter::from_router(router, config));
    http_router
        .serve_with_upgrade(state, listener, ws_path, upgrade_handler(ws_router))
        .await
}

fn empty_response(status: StatusCode) -> hyper::Response<Full<Bytes>> {
    let mut res = hyper::Response::new(Full::new(Bytes::new()));
    *res.status_mut() = status;
    res
}
