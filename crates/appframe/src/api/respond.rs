//! Autoref-specialized response converters and request parameter parsers for `#[http_route]`.

use crate::api::ApiError;
use crate::api::ApiResult;
use crate::api::Request;
use crate::api::Response;
use crate::api::StatusCode;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::cell::Cell;
use std::str::FromStr;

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
