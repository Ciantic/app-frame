//! Composable HTTP router, function routes, middleware, auth, and error handling.

mod auth;
mod error;
mod middleware;
#[doc(hidden)]
pub mod respond;
mod route;
mod router;
mod server;
mod types;

pub use appframe_macros::http_route;
pub use auth::Authenticator;
pub use auth::authenticate;
pub use error::ApiError;
pub use error::ApiResult;
pub use middleware::ErrorSpec;
pub use middleware::ErrorVariant;
pub use middleware::Middleware;
pub use middleware::RouteMeta;
pub use route::IntoRoute;
pub use route::Route;
pub use route::Validated;
pub use router::CompiledRouter;
pub use router::Router;
pub use types::BoxFuture;
pub use types::Bytes;
pub use types::Handler;
pub use types::HeaderMap;
pub use types::HeaderName;
pub use types::HeaderValue;
pub use types::Method;
pub use types::Request;
pub use types::Response;
pub use types::StatusCode;
pub use types::header;
