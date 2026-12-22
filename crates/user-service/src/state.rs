use crate::db::schema::UserSchema;
use appframe::db::Database;
use appframe::db::Db;
use appframe::db::database;
use appframe::state::Stateful;

database! { pub UserStore<B> { UserSchema } }

#[derive(Clone, Stateful)]
pub struct AppState<D: Db> {
    #[state(services(UserSchema))]
    pub db: Database<UserStore<D::Dialect>>,
}

impl<D: Db> AppState<D> {
    pub fn new(db: D) -> Self {
        Self {
            db: Database::new(db).expect("invalid user schema"),
        }
    }
}
