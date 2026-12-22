pub mod tenant;
pub mod user;
pub mod user_session;

use appframe::db::TableMeta;
use std::sync::LazyLock;

appframe::service_schema! {
    pub UserSchema<B> {
        tables: [user::User, user_session::UserSession, tenant::Tenant]
    }
}

pub static MODELS: LazyLock<Vec<TableMeta>> = LazyLock::new(UserSchema::tables);
