//! Autoref-specialized response converters and request parameter parsers for `#[http_route]`.

use crate::http::ApiError;
use crate::http::Request;
use crate::http::Response;
use crate::http::StatusCode;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::cell::Cell;
use std::str::FromStr;

/// Wrapper enabling autoref-specialized conversion of handler return values into `Response`.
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
    fn respond_json(&self) -> Response;
}

impl RespondJsonDirect for &&&&&&&Wrap<Response> {
    fn respond_json(&self) -> Response {
        self.take()
    }
}

pub trait RespondJsonResultResponse {
    fn respond_json(&self) -> Response;
}

impl<E: Into<ApiError>> RespondJsonResultResponse for &&&&&&Wrap<Result<Response, E>> {
    fn respond_json(&self) -> Response {
        match self.take() {
            Ok(response) => response,
            Err(error) => error.into().into_response(),
        }
    }
}

pub trait RespondJsonStatus {
    fn respond_json(&self) -> Response;
}

impl RespondJsonStatus for &&&&&Wrap<StatusCode> {
    fn respond_json(&self) -> Response {
        Response::empty(self.take())
    }
}

pub trait RespondJsonResultStatus {
    fn respond_json(&self) -> Response;
}

impl<E: Into<ApiError>> RespondJsonResultStatus for &&&&Wrap<Result<StatusCode, E>> {
    fn respond_json(&self) -> Response {
        match self.take() {
            Ok(status) => Response::empty(status),
            Err(error) => error.into().into_response(),
        }
    }
}

pub trait RespondJsonResultStatusBody {
    fn respond_json(&self) -> Response;
}

impl<T: Serialize, E: Into<ApiError>> RespondJsonResultStatusBody
    for &&&Wrap<Result<(StatusCode, T), E>>
{
    fn respond_json(&self) -> Response {
        match self.take() {
            Ok((status, body)) => Response::json(status, &body),
            Err(error) => error.into().into_response(),
        }
    }
}

pub trait RespondJsonStatusBody {
    fn respond_json(&self) -> Response;
}

impl<T: Serialize> RespondJsonStatusBody for &&Wrap<(StatusCode, T)> {
    fn respond_json(&self) -> Response {
        let (status, body) = self.take();
        Response::json(status, &body)
    }
}

pub trait RespondJsonResultBody {
    fn respond_json(&self) -> Response;
}

impl<T: Serialize, E: Into<ApiError>> RespondJsonResultBody for &Wrap<Result<T, E>> {
    fn respond_json(&self) -> Response {
        match self.take() {
            Ok(body) => Response::json(StatusCode::OK, &body),
            Err(error) => error.into().into_response(),
        }
    }
}

pub trait RespondJsonBody {
    fn respond_json(&self) -> Response;
}

impl<T: Serialize> RespondJsonBody for Wrap<T> {
    fn respond_json(&self) -> Response {
        Response::json(StatusCode::OK, &self.take())
    }
}

pub trait RespondTextDirect {
    fn respond_text(&self) -> Response;
}

impl RespondTextDirect for &&&&&Wrap<Response> {
    fn respond_text(&self) -> Response {
        self.take()
    }
}

pub trait RespondTextResultResponse {
    fn respond_text(&self) -> Response;
}

impl<E: Into<ApiError>> RespondTextResultResponse for &&&&Wrap<Result<Response, E>> {
    fn respond_text(&self) -> Response {
        match self.take() {
            Ok(response) => response,
            Err(error) => error.into().into_response(),
        }
    }
}

pub trait RespondTextStatus {
    fn respond_text(&self) -> Response;
}

impl RespondTextStatus for &&&Wrap<StatusCode> {
    fn respond_text(&self) -> Response {
        Response::empty(self.take())
    }
}

pub trait RespondTextResultStatus {
    fn respond_text(&self) -> Response;
}

impl<E: Into<ApiError>> RespondTextResultStatus for &&Wrap<Result<StatusCode, E>> {
    fn respond_text(&self) -> Response {
        match self.take() {
            Ok(status) => Response::empty(status),
            Err(error) => error.into().into_response(),
        }
    }
}

pub trait RespondTextResultBody {
    fn respond_text(&self) -> Response;
}

impl<T: Into<String>, E: Into<ApiError>> RespondTextResultBody for &Wrap<Result<T, E>> {
    fn respond_text(&self) -> Response {
        match self.take() {
            Ok(body) => Response::text(StatusCode::OK, body.into()),
            Err(error) => error.into().into_response(),
        }
    }
}

pub trait RespondTextBody {
    fn respond_text(&self) -> Response;
}

impl<T: Into<String>> RespondTextBody for Wrap<T> {
    fn respond_text(&self) -> Response {
        Response::text(StatusCode::OK, self.take().into())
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
