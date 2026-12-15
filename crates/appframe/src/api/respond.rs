//! Autoref-specialized response converters and request parameter parsers for `#[http_route]`.

use crate::api::ApiError;
use crate::api::ApiResult;
use crate::api::EventStream;
use crate::api::Request;
use crate::api::Response;
use crate::api::StatusCode;
use crate::api::StreamEvent;
use futures_core::Stream;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::cell::Cell;
use std::pin::Pin;
use std::str::FromStr;
use std::task::Context;
use std::task::Poll;

/// Wrapper enabling autoref-specialized conversion of handler return values into `ApiResult<Response>`.
pub struct Wrap<T>(Cell<Option<T>>);

impl<T> Wrap<T> {
    pub fn new(value: T) -> Self {
        Self(Cell::new(Some(value)))
    }

    fn take(&self) -> T {
        self.0.take().expect("response value already consumed")
    }
}

pub trait RespondJsonDirect {
    fn respond_json(&self) -> ApiResult<Response>;
}

impl RespondJsonDirect for &&&&&&&Wrap<Response> {
    fn respond_json(&self) -> ApiResult<Response> {
        Ok(self.take())
    }
}

pub trait RespondJsonResultResponse {
    fn respond_json(&self) -> ApiResult<Response>;
}

impl<E: Into<ApiError>> RespondJsonResultResponse for &&&&&&Wrap<Result<Response, E>> {
    fn respond_json(&self) -> ApiResult<Response> {
        self.take().map_err(Into::into)
    }
}

pub trait RespondJsonStatus {
    fn respond_json(&self) -> ApiResult<Response>;
}

impl RespondJsonStatus for &&&&&Wrap<StatusCode> {
    fn respond_json(&self) -> ApiResult<Response> {
        Ok(Response::empty(self.take()))
    }
}

pub trait RespondJsonResultStatus {
    fn respond_json(&self) -> ApiResult<Response>;
}

impl<E: Into<ApiError>> RespondJsonResultStatus for &&&&Wrap<Result<StatusCode, E>> {
    fn respond_json(&self) -> ApiResult<Response> {
        self.take().map(Response::empty).map_err(Into::into)
    }
}

pub trait RespondJsonResultStatusBody {
    fn respond_json(&self) -> ApiResult<Response>;
}

impl<T: Serialize, E: Into<ApiError>> RespondJsonResultStatusBody
    for &&&Wrap<Result<(StatusCode, T), E>>
{
    fn respond_json(&self) -> ApiResult<Response> {
        let (status, body) = self.take().map_err(Into::into)?;
        Response::json(status, &body)
    }
}

pub trait RespondJsonStatusBody {
    fn respond_json(&self) -> ApiResult<Response>;
}

impl<T: Serialize> RespondJsonStatusBody for &&Wrap<(StatusCode, T)> {
    fn respond_json(&self) -> ApiResult<Response> {
        let (status, body) = self.take();
        Response::json(status, &body)
    }
}

pub trait RespondJsonResultBody {
    fn respond_json(&self) -> ApiResult<Response>;
}

impl<T: Serialize, E: Into<ApiError>> RespondJsonResultBody for &Wrap<Result<T, E>> {
    fn respond_json(&self) -> ApiResult<Response> {
        let body = self.take().map_err(Into::into)?;
        Response::json(StatusCode::OK, &body)
    }
}

pub trait RespondJsonBody {
    fn respond_json(&self) -> ApiResult<Response>;
}

impl<T: Serialize> RespondJsonBody for Wrap<T> {
    fn respond_json(&self) -> ApiResult<Response> {
        Response::json(StatusCode::OK, &self.take())
    }
}

pub trait RespondTextDirect {
    fn respond_text(&self) -> ApiResult<Response>;
}

impl RespondTextDirect for &&&&&Wrap<Response> {
    fn respond_text(&self) -> ApiResult<Response> {
        Ok(self.take())
    }
}

pub trait RespondTextResultResponse {
    fn respond_text(&self) -> ApiResult<Response>;
}

impl<E: Into<ApiError>> RespondTextResultResponse for &&&&Wrap<Result<Response, E>> {
    fn respond_text(&self) -> ApiResult<Response> {
        self.take().map_err(Into::into)
    }
}

pub trait RespondTextStatus {
    fn respond_text(&self) -> ApiResult<Response>;
}

impl RespondTextStatus for &&&Wrap<StatusCode> {
    fn respond_text(&self) -> ApiResult<Response> {
        Ok(Response::empty(self.take()))
    }
}

pub trait RespondTextResultStatus {
    fn respond_text(&self) -> ApiResult<Response>;
}

impl<E: Into<ApiError>> RespondTextResultStatus for &&Wrap<Result<StatusCode, E>> {
    fn respond_text(&self) -> ApiResult<Response> {
        self.take().map(Response::empty).map_err(Into::into)
    }
}

pub trait RespondTextResultBody {
    fn respond_text(&self) -> ApiResult<Response>;
}

impl<T: Into<String>, E: Into<ApiError>> RespondTextResultBody for &Wrap<Result<T, E>> {
    fn respond_text(&self) -> ApiResult<Response> {
        let body = self.take().map_err(Into::into)?;
        Ok(Response::text(StatusCode::OK, body.into()))
    }
}

pub trait RespondTextBody {
    fn respond_text(&self) -> ApiResult<Response>;
}

impl<T: Into<String>> RespondTextBody for Wrap<T> {
    fn respond_text(&self) -> ApiResult<Response> {
        Ok(Response::text(StatusCode::OK, self.take().into()))
    }
}

pub fn parse_json_body<T: DeserializeOwned>(body: &[u8]) -> Result<T, ApiError> {
    serde_json::from_slice(body)
        .map_err(|error| ApiError::bad_request(format!("invalid JSON body: {error}")))
}

pub fn parse_text_body<T: From<String>>(body: &[u8]) -> Result<T, ApiError> {
    let text = std::str::from_utf8(body).map_err(|error| {
        ApiError::bad_request(format!("request body is not valid UTF-8: {error}"))
    })?;
    Ok(T::from(text.to_owned()))
}

pub fn parse_query_params<T: DeserializeOwned>(query: &str) -> Result<T, ApiError> {
    serde_urlencoded::from_str(query)
        .map_err(|error| ApiError::bad_request(format!("invalid query parameters: {error}")))
}

pub fn parse_path_param<T: FromStr>(req: &Request, name: &str) -> Result<T, ApiError>
where
    T::Err: std::fmt::Display,
{
    let raw = req
        .path_param(name)
        .ok_or_else(|| ApiError::bad_request(format!("missing path parameter `{name}`")))?;
    raw.parse::<T>()
        .map_err(|error| ApiError::bad_request(format!("invalid path parameter `{name}`: {error}")))
}

struct MapEventStream<St, F> {
    inner: Pin<Box<St>>,
    map: F,
}

impl<St, F> Stream for MapEventStream<St, F>
where
    St: Stream,
    F: FnMut(St::Item) -> ApiResult<StreamEvent> + Unpin,
{
    type Item = ApiResult<StreamEvent>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = &mut *self;
        match this.inner.as_mut().poll_next(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Ready(Some(item)) => Poll::Ready(Some((this.map)(item))),
        }
    }
}

pub trait RespondStreamDirect {
    fn respond_stream(&self) -> ApiResult<EventStream>;
}

impl RespondStreamDirect for &&&&&Wrap<EventStream> {
    fn respond_stream(&self) -> ApiResult<EventStream> {
        Ok(self.take())
    }
}

pub trait RespondStreamResultDirect {
    fn respond_stream(&self) -> ApiResult<EventStream>;
}

impl<E: Into<ApiError>> RespondStreamResultDirect for &&&&Wrap<Result<EventStream, E>> {
    fn respond_stream(&self) -> ApiResult<EventStream> {
        self.take().map_err(Into::into)
    }
}

pub trait RespondStreamResultFallible {
    fn respond_stream(&self) -> ApiResult<EventStream>;
}

impl<St, T, E1, E2> RespondStreamResultFallible for &&&Wrap<Result<St, E1>>
where
    St: Stream<Item = Result<T, E2>> + Send + 'static,
    T: Serialize,
    E1: Into<ApiError>,
    E2: Into<ApiError>,
{
    fn respond_stream(&self) -> ApiResult<EventStream> {
        let stream = self.take().map_err(Into::into)?;
        Ok(Box::pin(MapEventStream {
            inner: Box::pin(stream),
            map: |item: Result<T, E2>| item.map_err(Into::into).and_then(|v| StreamEvent::json(&v)),
        }))
    }
}

pub trait RespondStreamResultInfallible {
    fn respond_stream(&self) -> ApiResult<EventStream>;
}

impl<St, T, E> RespondStreamResultInfallible for &&Wrap<Result<St, E>>
where
    St: Stream<Item = T> + Send + 'static,
    T: Serialize,
    E: Into<ApiError>,
{
    fn respond_stream(&self) -> ApiResult<EventStream> {
        let stream = self.take().map_err(Into::into)?;
        Ok(Box::pin(MapEventStream {
            inner: Box::pin(stream),
            map: |item: T| StreamEvent::json(&item),
        }))
    }
}

pub trait RespondStreamFallible {
    fn respond_stream(&self) -> ApiResult<EventStream>;
}

impl<St, T, E> RespondStreamFallible for &Wrap<St>
where
    St: Stream<Item = Result<T, E>> + Send + 'static,
    T: Serialize,
    E: Into<ApiError>,
{
    fn respond_stream(&self) -> ApiResult<EventStream> {
        let stream = self.take();
        Ok(Box::pin(MapEventStream {
            inner: Box::pin(stream),
            map: |item: Result<T, E>| item.map_err(Into::into).and_then(|v| StreamEvent::json(&v)),
        }))
    }
}

pub trait RespondStreamInfallible {
    fn respond_stream(&self) -> ApiResult<EventStream>;
}

impl<St, T> RespondStreamInfallible for Wrap<St>
where
    St: Stream<Item = T> + Send + 'static,
    T: Serialize,
{
    fn respond_stream(&self) -> ApiResult<EventStream> {
        let stream = self.take();
        Ok(Box::pin(MapEventStream {
            inner: Box::pin(stream),
            map: |item: T| StreamEvent::json(&item),
        }))
    }
}
