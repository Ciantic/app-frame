//! Optional WebSocket transport adapter supporting multiplexed RPC and stream routes.

mod connection;
mod protocol;
mod router;
mod upgrade;

pub use protocol::ClientFrame;
pub use protocol::ServerFrame;
pub use router::CompiledRouter;
pub use router::WsConfig;
pub use upgrade::serve;
pub use upgrade::upgrade_handler;
