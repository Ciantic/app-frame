use crate::auth::HeaderAuthenticator;
use crate::auth::UserSession;
use crate::models::Building;
use crate::models::Estate;
use appframe::crud::delete_route;
use appframe::crud::insert_route;
use appframe::crud::patch_route;
use appframe::crud::public_insert_route;
use appframe::crud::query_route;
use appframe::db::Db;
use appframe::http::Router;
use appframe::http::authenticate;
use appframe::state::Auth;
use appframe::state::Stateful;
use appframe::state::WithCtx;

#[derive(Clone, Stateful)]
pub struct AppState {
    pub db: Db,
}

pub type RequestState = WithCtx<Auth<UserSession>, AppState>;

pub fn build_router() -> Router<AppState> {
    Router::<RequestState>::new()
        .add_route(query_route::<Estate>("/api/estates"))
        .add_route(public_insert_route::<Estate>("/api/estates"))
        .add_route(patch_route::<Estate>("/api/estates"))
        .add_route(delete_route::<Estate>("/api/estates"))
        .add_route(query_route::<Building>("/api/buildings"))
        .add_route(insert_route::<Building>("/api/buildings"))
        .add_route(patch_route::<Building>("/api/buildings"))
        .add_route(delete_route::<Building>("/api/buildings"))
        .with_middleware(authenticate(HeaderAuthenticator))
}
