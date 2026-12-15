//! Core request, response, and handler types.

use crate::api::ApiError;
use crate::api::ApiResult;
pub use bytes::Bytes;
use futures_core::Stream;
pub use http::HeaderMap;
pub use http::HeaderName;
pub use http::HeaderValue;
pub use http::Method;
pub use http::StatusCode;
pub use http::header;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Context;
use std::task::Poll;

/// Boxed future returned by handlers and middlewares.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Type-erased handler taking state `S` and a `Request`, returning `ApiResult<Response>`.
pub type Handler<S> =
    Arc<dyn Fn(S, Request) -> BoxFuture<'static, ApiResult<Response>> + Send + Sync>;

/// Single serialized item emitted by a stream route.
#[derive(Debug, Clone)]
pub struct StreamEvent {
    pub data: Bytes,
}

impl StreamEvent {
    pub fn bytes(data: impl Into<Bytes>) -> Self {
        Self { data: data.into() }
    }

    pub fn json<T: Serialize>(value: &T) -> ApiResult<Self> {
        let bytes = serde_json::to_vec(value).map_err(ApiError::internal)?;
        Ok(Self {
            data: Bytes::from(bytes),
        })
    }
}

/// Boxed stream of `ApiResult<StreamEvent>` returned by stream routes.
pub type EventStream = Pin<Box<dyn Stream<Item = ApiResult<StreamEvent>> + Send + 'static>>;

/// Cancellation and optional bidirectional input handle passed to a `StreamHandler`.
pub struct StreamContext {
    cancelled: tokio::sync::watch::Receiver<bool>,
    incoming: Option<tokio::sync::mpsc::Receiver<Bytes>>,
}

impl StreamContext {
    pub fn new(
        cancelled: tokio::sync::watch::Receiver<bool>,
        incoming: Option<tokio::sync::mpsc::Receiver<Bytes>>,
    ) -> Self {
        Self {
            cancelled,
            incoming,
        }
    }

    pub fn is_cancelled(&self) -> bool {
        *self.cancelled.borrow()
    }

    pub async fn cancelled(&mut self) {
        if *self.cancelled.borrow() {
            return;
        }
        let _ = self.cancelled.changed().await;
    }

    pub fn take_incoming(&mut self) -> Option<tokio::sync::mpsc::Receiver<Bytes>> {
        self.incoming.take()
    }

    pub fn incoming_mut(&mut self) -> Option<&mut tokio::sync::mpsc::Receiver<Bytes>> {
        self.incoming.as_mut()
    }

    /// Takes the incoming channel as a typed JSON receiver, returning an error if unavailable.
    pub fn incoming_json<T: DeserializeOwned>(&mut self) -> ApiResult<StreamIncoming<T>> {
        let rx = self
            .incoming
            .take()
            .ok_or_else(|| ApiError::internal(std::io::Error::other("missing incoming channel")))?;
        Ok(StreamIncoming {
            rx,
            _marker: PhantomData,
        })
    }
}

/// Typed JSON receiver for incoming messages on a bidirectional stream.
pub struct StreamIncoming<T> {
    rx: tokio::sync::mpsc::Receiver<Bytes>,
    _marker: PhantomData<fn() -> T>,
}

impl<T: DeserializeOwned> StreamIncoming<T> {
    /// Receives and JSON-deserializes the next client message, or returns `None` when closed.
    pub async fn recv(&mut self) -> Option<ApiResult<T>> {
        let raw = self.rx.recv().await?;
        Some(
            serde_json::from_slice(&raw)
                .map_err(|error| ApiError::bad_request(format!("invalid stream message: {error}"))),
        )
    }
}

/// Sender handle passed to a `stream_task` closure to emit stream items.
pub struct StreamSender<T> {
    tx: tokio::sync::mpsc::Sender<ApiResult<T>>,
}

impl<T> Clone for StreamSender<T> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
        }
    }
}

impl<T> StreamSender<T> {
    /// Sends an item to the stream, returning `Err(item)` if the receiver was dropped.
    pub async fn send(&self, item: T) -> Result<(), T> {
        self.tx.send(Ok(item)).await.map_err(|err| match err.0 {
            Ok(item) => item,
            Err(_) => unreachable!(),
        })
    }
}

/// `Stream` backed by a spawned task that is aborted automatically when dropped.
pub struct TaskStream<T> {
    rx: tokio::sync::mpsc::Receiver<ApiResult<T>>,
    handle: tokio::task::JoinHandle<()>,
}

impl<T> Drop for TaskStream<T> {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

impl<T> Stream for TaskStream<T> {
    type Item = ApiResult<T>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

/// Spawns an async task that emits items into a `Stream`; returning `Err` ends it with that error.
pub fn stream_task<T, F, Fut>(buffer: usize, f: F) -> TaskStream<T>
where
    T: Send + 'static,
    F: FnOnce(StreamSender<T>) -> Fut,
    Fut: Future<Output = ApiResult<()>> + Send + 'static,
{
    let (tx, rx) = tokio::sync::mpsc::channel(buffer.max(1));
    let sender = StreamSender { tx: tx.clone() };
    let fut = f(sender);
    let handle = tokio::spawn(async move {
        if let Err(err) = fut.await {
            let _ = tx.send(Err(err)).await;
        }
    });
    TaskStream { rx, handle }
}

/// Type-erased handler taking state `S`, subscribe `Request`, and `StreamContext`, returning `ApiResult<EventStream>`.
pub type StreamHandler<S> = Arc<
    dyn Fn(S, Request, StreamContext) -> BoxFuture<'static, ApiResult<EventStream>> + Send + Sync,
>;

/// Incoming request passed to routes and middlewares.
#[derive(Debug, Clone)]
pub struct Request {
    pub method: Method,
    pub path: String,
    pub query: String,
    pub headers: HeaderMap,
    pub body: Bytes,
    pub path_params: Vec<(String, String)>,
}

impl Request {
    pub fn new(method: Method, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            query: String::new(),
            headers: HeaderMap::new(),
            body: Bytes::new(),
            path_params: Vec::new(),
        }
    }

    pub fn get(path: impl Into<String>) -> Self {
        Self::new(Method::GET, path)
    }

    pub fn post(path: impl Into<String>) -> Self {
        Self::new(Method::POST, path)
    }

    pub fn put(path: impl Into<String>) -> Self {
        Self::new(Method::PUT, path)
    }

    pub fn patch(path: impl Into<String>) -> Self {
        Self::new(Method::PATCH, path)
    }

    pub fn delete(path: impl Into<String>) -> Self {
        Self::new(Method::DELETE, path)
    }

    pub fn with_query(mut self, query: impl Into<String>) -> Self {
        self.query = query.into();
        self
    }

    pub fn with_header(mut self, name: HeaderName, value: &str) -> Self {
        if let Ok(value) = HeaderValue::from_str(value) {
            self.headers.insert(name, value);
        }
        self
    }

    pub fn with_body(mut self, body: impl Into<Bytes>) -> Self {
        self.body = body.into();
        self
    }

    pub fn with_json<T: Serialize>(mut self, value: &T) -> Self {
        let bytes = serde_json::to_vec(value).expect("serialize request JSON");
        self.headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        self.body = Bytes::from(bytes);
        self
    }

    pub fn header(&self, name: &HeaderName) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    pub fn path_param(&self, name: &str) -> Option<&str> {
        self.path_params
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// Outgoing response returned by routes and middlewares.
#[derive(Debug, Clone)]
pub struct Response {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Response {
    pub fn empty(status: StatusCode) -> Self {
        Self {
            status,
            headers: HeaderMap::new(),
            body: Bytes::new(),
        }
    }

    pub fn text(status: StatusCode, body: impl Into<Bytes>) -> Self {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        );
        Self {
            status,
            headers,
            body: body.into(),
        }
    }

    pub fn json<T: Serialize>(status: StatusCode, value: &T) -> ApiResult<Self> {
        let bytes = serde_json::to_vec(value).map_err(ApiError::internal)?;
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        Ok(Self {
            status,
            headers,
            body: Bytes::from(bytes),
        })
    }
}
