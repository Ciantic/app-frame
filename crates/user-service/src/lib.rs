extern crate self as user_service;

pub mod auth;
pub mod db;
pub mod permissions;
pub mod state;

pub use user_service_macros::OwnerTenantIds;
pub use user_service_macros::global_permission;
pub use user_service_macros::tenant_permission;
