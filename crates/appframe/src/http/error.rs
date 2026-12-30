//! HTTP problem-details rendering for [`ApiError`].

use crate::api::ApiError;
use crate::api::Bytes;
use crate::api::HeaderMap;
use crate::api::HeaderValue;
use crate::api::Response;
use crate::api::StatusCode;
use crate::api::header;
use crate::validation::ValidationError;
use serde::Serialize;

#[derive(Serialize)]
pub(crate) struct Problem {
    #[serde(rename = "type")]
    kind: &'static str,
    title: &'static str,
    status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    errors: Option<Vec<ValidationError>>,
}

pub(crate) fn problem_parts(error: &ApiError) -> (StatusCode, Problem) {
    let (status, kind, title) = match error {
        ApiError::BadRequest { .. } => (StatusCode::BAD_REQUEST, "about:blank", "Bad Request"),
        ApiError::Unauthorized => (StatusCode::UNAUTHORIZED, "about:blank", "Unauthorized"),
        ApiError::Forbidden => (
            StatusCode::FORBIDDEN,
            "/problems/permission-denied",
            "Permission denied",
        ),
        ApiError::NotFound => (StatusCode::NOT_FOUND, "about:blank", "Not Found"),
        ApiError::Conflict { .. } => (StatusCode::CONFLICT, "about:blank", "Conflict"),
        ApiError::UniqueViolation => (
            StatusCode::CONFLICT,
            "/problems/unique-violation",
            "Unique constraint violation",
        ),
        ApiError::ForeignKeyViolation => (
            StatusCode::CONFLICT,
            "/problems/foreign-key-violation",
            "Foreign key violation",
        ),
        ApiError::VersionConflict => (
            StatusCode::CONFLICT,
            "/problems/version-conflict",
            "Version conflict",
        ),
        ApiError::CheckViolation => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "/problems/check-violation",
            "Check constraint violation",
        ),
        ApiError::NotNullViolation => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "/problems/not-null-violation",
            "Not-null constraint violation",
        ),
        ApiError::Unprocessable { .. } | ApiError::Validation { .. } => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "about:blank",
            "Unprocessable Entity",
        ),
        ApiError::Internal { .. } => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "about:blank",
            "Internal Server Error",
        ),
    };
    let detail = match error {
        ApiError::Unauthorized | ApiError::NotFound | ApiError::Internal { .. } => None,
        _ => Some(error.to_string()),
    };
    let errors = match error {
        ApiError::Validation { errors } => Some(errors.as_slice().to_vec()),
        _ => None,
    };
    (
        status,
        Problem {
            kind,
            title,
            status: status.as_u16(),
            detail,
            errors,
        },
    )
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
