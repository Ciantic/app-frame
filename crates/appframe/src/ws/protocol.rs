//! Multiplexed WebSocket JSON frame definitions and `ApiError` / `Response` rendering.

use crate::api::ApiError;
use crate::api::Response;
use serde::Deserialize;
use serde::Serialize;
use serde_json::json;
use std::collections::HashMap;

/// Incoming frame sent by a WebSocket client.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ClientFrame {
    Request {
        id: String,
        #[serde(rename = "operationId")]
        operation_id: String,
        #[serde(default)]
        params: HashMap<String, String>,
        #[serde(default)]
        query: String,
        #[serde(default)]
        body: Option<serde_json::Value>,
    },
    Subscribe {
        id: String,
        #[serde(rename = "operationId")]
        operation_id: String,
        #[serde(default)]
        params: HashMap<String, String>,
        #[serde(default)]
        query: String,
        #[serde(default)]
        body: Option<serde_json::Value>,
    },
    Unsubscribe {
        id: String,
    },
    StreamMessage {
        id: String,
        body: serde_json::Value,
    },
    Ping {
        #[serde(default)]
        id: Option<String>,
    },
}

/// Outgoing frame sent by the WebSocket server.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ServerFrame {
    Response {
        id: String,
        status: u16,
        #[serde(skip_serializing_if = "Option::is_none")]
        body: Option<serde_json::Value>,
    },
    Subscribed {
        id: String,
    },
    Event {
        id: String,
        data: serde_json::Value,
    },
    StreamEnd {
        id: String,
    },
    StreamError {
        id: String,
        status: u16,
        #[serde(skip_serializing_if = "Option::is_none")]
        body: Option<serde_json::Value>,
    },
    Pong {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    Error {
        status: u16,
        body: serde_json::Value,
    },
}

pub(crate) fn api_error_parts(error: ApiError) -> (u16, serde_json::Value) {
    match error {
        ApiError::BadRequest { detail } => (
            400,
            json!({ "title": "Bad Request", "status": 400, "detail": detail }),
        ),
        ApiError::Unauthorized => (401, json!({ "title": "Unauthorized", "status": 401 })),
        ApiError::Forbidden => (403, json!({ "title": "Forbidden", "status": 403 })),
        ApiError::NotFound => (404, json!({ "title": "Not Found", "status": 404 })),
        ApiError::Conflict { detail } => (
            409,
            json!({ "title": "Conflict", "status": 409, "detail": detail }),
        ),
        ApiError::Unprocessable { detail } => (
            422,
            json!({ "title": "Unprocessable Entity", "status": 422, "detail": detail }),
        ),
        ApiError::Validation { errors } => (
            422,
            json!({
                "title": "Unprocessable Entity",
                "status": 422,
                "detail": errors.to_string(),
                "errors": errors,
            }),
        ),
        ApiError::Internal { source } => {
            tracing::error!(error = %source, "ws internal error");
            (
                500,
                json!({ "title": "Internal Server Error", "status": 500 }),
            )
        }
    }
}

pub(crate) fn response_body_json(res: &Response) -> Option<serde_json::Value> {
    if res.body.is_empty() {
        return None;
    }
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&res.body) {
        return Some(value);
    }
    Some(serde_json::Value::String(
        String::from_utf8_lossy(&res.body).into_owned(),
    ))
}
