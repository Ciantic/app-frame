use httpkit::Stateful;
use sqlx::PgPool;

#[derive(Clone, Stateful)]
pub struct AppState {
    pub db: PgPool,
}

impl AppState {
    pub fn new(db: PgPool) -> Self {
        Self { db }
    }
}
