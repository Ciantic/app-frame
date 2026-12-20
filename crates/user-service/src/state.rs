use appframe::db::Db;
use appframe::state::Stateful;

#[derive(Clone, Stateful)]
pub struct AppState<D: Db> {
    #[state(db)]
    pub db: D,
}

impl<D: Db> AppState<D> {
    pub fn new(db: D) -> Self {
        Self { db }
    }
}
