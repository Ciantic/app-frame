//! HTTP problem-details rendering for [`ApiError`].

use crate::api::ApiError;
use crate::api::Bytes;
use crate::api::HeaderMap;
use crate::api::HeaderValue;
use crate::api::Response;
use crate::api::StatusCode;
use crate::api::header;
use serde::Serialize;

#[derive(Serialize)]
struct Problem {
    #[serde(rename = "type")]
    kind: &'static str,
    title: &'static str,
    status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

fn problem_parts(error: &ApiError) -> (StatusCode, Problem) {
    match error {
        ApiError::BadRequest { detail } => (
            StatusCode::BAD_REQUEST,
            Problem {
                kind: "about:blank",
                title: "Bad Request",
                status: 400,
                detail: Some(detail.clone()),
            },
        ),
        ApiError::Unauthorized => (
            StatusCode::UNAUTHORIZED,
            Problem {
                kind: "about:blank",
                title: "Unauthorized",
                status: 401,
                detail: None,
            },
        ),
        ApiError::Forbidden => (
            StatusCode::FORBIDDEN,
            Problem {
                kind: "about:blank",
                title: "Forbidden",
                status: 403,
                detail: None,
            },
        ),
        ApiError::NotFound => (
            StatusCode::NOT_FOUND,
            Problem {
                kind: "about:blank",
                title: "Not Found",
                status: 404,
                detail: None,
            },
        ),
        ApiError::Conflict { detail } => (
            StatusCode::CONFLICT,
            Problem {
                kind: "about:blank",
                title: "Conflict",
                status: 409,
                detail: Some(detail.clone()),
            },
        ),
        ApiError::Unprocessable { detail } => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Problem {
                kind: "about:blank",
                title: "Unprocessable Entity",
                status: 422,
                detail: Some(detail.clone()),
            },
        ),
        ApiError::Internal { .. } => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Problem {
                kind: "about:blank",
                title: "Internal Server Error",
                status: 500,
                detail: None,
            },
        ),
    }
}

/// Renders an `ApiError` into an RFC 9457 `application/problem+json` HTTP `Response`.
pub fn error_to_response(error: ApiError) -> Response {
    if let ApiError::Internal { source } = &error {
        tracing::error!(error = %source, "http internal error");
    }

    let (status, problem) = problem_parts(&error);
    let body = serde_json::to_vec(&problem).unwrap_or_else(|_| {
        br#"{"type":"about:blank","title":"Internal Server Error","status":500}"#.to_vec()
    });

    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    Response {
        status,
        headers,
        body: Bytes::from(body),
    }
}
