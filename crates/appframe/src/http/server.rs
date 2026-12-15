//! HTTP/1.1 server adapter built on `hyper` and `matchit`.

use crate::api::Bytes;
use crate::api::Request;
use crate::api::Response;
use crate::api::Router;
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
        let router = Arc::new(self);

        loop {
            let (stream, _) = listener.accept().await?;
            let router = router.clone();
            let state = state.clone();

            tokio::spawn(async move {
                let io = TokioIo::new(stream);
                let service = service_fn(move |req: hyper::Request<Incoming>| {
                    let router = router.clone();
                    let state = state.clone();
                    async move {
                        let req = from_hyper_request(req).await;
                        let res = router.call(&state, req).await;
                        Ok::<_, Infallible>(to_hyper_response(res))
                    }
                });

                let _ = http1::Builder::new().serve_connection(io, service).await;
            });
        }
    }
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
