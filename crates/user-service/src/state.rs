use dbkit::Db;
use httpkit::Stateful;

#[derive(Clone, Stateful)]
pub struct AppState {
    pub db: Db,
}

impl AppState {
    pub fn new(db: Db) -> Self {
        Self { db }
    }
}
