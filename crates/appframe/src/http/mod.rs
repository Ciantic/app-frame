//! HTTP transport adapter: `matchit` router, Hyper HTTP/1.1 server, and RFC 9457 error rendering.

pub(crate) mod error;
mod router;
mod server;

pub use error::error_to_response;
pub use router::CompiledRouter;
pub use server::UpgradeHandler;
pub use server::serve;
