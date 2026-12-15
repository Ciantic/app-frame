use crate::auth::HeaderAuthenticator;
use crate::auth::UserSession;
use crate::models::Building;
use crate::models::Estate;
use dbkit::Db;
use httpkit::Auth;
use httpkit::Router;
use httpkit::Stateful;
use httpkit::WithCtx;
use httpkit::authenticate;
use httpkit::delete_route;
use httpkit::insert_route;
use httpkit::patch_route;
use httpkit::public_insert_route;
use httpkit::query_route;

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
