//! Transport-agnostic API router, routes, middleware, auth, and error handling.

mod auth;
mod error;
mod middleware;
#[doc(hidden)]
pub mod respond;
mod route;
mod router;
mod types;

pub use appframe_macros::http_route;
pub use appframe_macros::ws_route;
pub use auth::Authenticator;
pub use auth::authenticate;
pub use error::ApiError;
pub use error::ApiResult;
pub use middleware::ErrorSpec;
pub use middleware::ErrorVariant;
pub use middleware::Middleware;
pub use middleware::RouteMeta;
pub use middleware::StreamKind;
pub use middleware::StreamSpec;
pub use route::HttpEndpoint;
pub use route::IntoRoute;
pub use route::Route;
pub use route::RouteKind;
pub use route::Validated;
pub use router::Router;
pub use types::BoxFuture;
pub use types::Bytes;
pub use types::EventStream;
pub use types::Handler;
pub use types::HeaderMap;
pub use types::HeaderName;
pub use types::HeaderValue;
pub use types::Method;
pub use types::Request;
pub use types::Response;
pub use types::StatusCode;
pub use types::StreamContext;
pub use types::StreamEvent;
pub use types::StreamHandler;
pub use types::StreamIncoming;
pub use types::StreamSender;
pub use types::TaskStream;
pub use types::header;
pub use types::stream_task;
