//! HTTP/1.1 server adapter built on `hyper` and `matchit`.

use crate::api::BoxFuture;
use crate::api::Bytes;
use crate::api::Method;
use crate::api::Request;
use crate::api::Response;
use crate::api::Router;
use crate::api::header;
use crate::http::CompiledRouter;
use http_body_util::BodyExt;
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use std::convert::Infallible;
use std::sync::Arc;
use tokio::net::TcpListener;

/// Callback invoked for HTTP upgrade requests matching the configured upgrade path.
pub type UpgradeHandler<S> = Arc<
    dyn Fn(S, hyper::Request<Incoming>) -> BoxFuture<'static, hyper::Response<Full<Bytes>>>
        + Send
        + Sync,
>;

/// Compiles `router` for HTTP and serves HTTP/1.1 connections on `listener`.
pub async fn serve<S>(router: &Router<S>, state: S, listener: TcpListener) -> std::io::Result<()>
where
    S: Clone + Send + Sync + 'static,
{
    CompiledRouter::from_router(router)
        .serve(state, listener)
        .await
}

impl<S> CompiledRouter<S>
where
    S: Clone + Send + Sync + 'static,
{
    /// Serves HTTP/1.1 connections on `listener`.
    pub async fn serve(self, state: S, listener: TcpListener) -> std::io::Result<()> {
        self.serve_inner(state, listener, None).await
    }

    /// Serves HTTP/1.1 connections on `listener` and delegates WebSocket upgrades on `upgrade_path`.
    pub async fn serve_with_upgrade(
        self,
        state: S,
        listener: TcpListener,
        upgrade_path: impl Into<String>,
        on_upgrade: UpgradeHandler<S>,
    ) -> std::io::Result<()> {
        self.serve_inner(
            state,
            listener,
            Some((Arc::new(upgrade_path.into()), on_upgrade)),
        )
        .await
    }

    async fn serve_inner(
        self,
        state: S,
        listener: TcpListener,
        upgrade: Option<(Arc<String>, UpgradeHandler<S>)>,
    ) -> std::io::Result<()> {
        let router = Arc::new(self);

        loop {
            let (stream, _) = listener.accept().await?;
            let router = router.clone();
            let state = state.clone();
            let upgrade = upgrade.clone();

            tokio::spawn(async move {
                let io = TokioIo::new(stream);
                let service = service_fn(move |req: hyper::Request<Incoming>| {
                    let router = router.clone();
                    let state = state.clone();
                    let upgrade = upgrade.clone();
                    async move {
                        if let Some((upgrade_path, on_upgrade)) = upgrade
                            && req.method() == Method::GET
                            && req.uri().path() == upgrade_path.as_str()
                            && is_websocket_upgrade(&req)
                        {
                            return Ok::<_, Infallible>(on_upgrade(state, req).await);
                        }
                        let req = from_hyper_request(req).await;
                        let res = router.call(&state, req).await;
                        Ok::<_, Infallible>(to_hyper_response(res))
                    }
                });

                let _ = http1::Builder::new()
                    .serve_connection(io, service)
                    .with_upgrades()
                    .await;
            });
        }
    }
}

fn is_websocket_upgrade(req: &hyper::Request<Incoming>) -> bool {
    let has_upgrade = req
        .headers()
        .get(header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
    let has_connection = req
        .headers()
        .get(header::CONNECTION)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',')
                .any(|p| p.trim().eq_ignore_ascii_case("upgrade"))
        });
    has_upgrade && has_connection
}

async fn from_hyper_request(req: hyper::Request<Incoming>) -> Request {
    let (parts, body) = req.into_parts();
    let bytes = body
        .collect()
        .await
        .map(|collected| collected.to_bytes())
        .unwrap_or_default();

    Request {
        method: parts.method,
        path: parts.uri.path().to_owned(),
        query: parts.uri.query().unwrap_or("").to_owned(),
        headers: parts.headers,
        body: bytes,
        path_params: Vec::new(),
    }
}

fn to_hyper_response(res: Response) -> hyper::Response<Full<Bytes>> {
    let mut out = hyper::Response::new(Full::new(res.body));
    *out.status_mut() = res.status;
    *out.headers_mut() = res.headers;
    out
}
