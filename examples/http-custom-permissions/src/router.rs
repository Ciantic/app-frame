use crate::auth::HeaderAuthenticator;
use crate::auth::UserSession;
use crate::models::Building;
use crate::models::Estate;
use crate::permissions::MembershipPolicy;
use dbkit::Db;
use httpkit::AllowAll;
use httpkit::Auth;
use httpkit::Crud;
use httpkit::Router;
use httpkit::Stateful;
use httpkit::WithCtx;
use httpkit::authenticate;

#[derive(Clone, Stateful)]
pub struct AppState {
    pub db: Db,
}

pub type RequestState = WithCtx<Auth<UserSession>, AppState>;

pub fn build_router() -> Router<AppState> {
    let crud = Crud::new(MembershipPolicy);

    Router::<RequestState>::new()
        .add_route(crud.query::<Estate>("/api/estates"))
        .add_route(crud.insert::<Estate>("/api/estates").authorizer(AllowAll))
        .add_route(crud.patch::<Estate>("/api/estates"))
        .add_route(crud.delete::<Estate>("/api/estates"))
        .add_route(crud.query::<Building>("/api/buildings"))
        .add_route(crud.insert::<Building>("/api/buildings"))
        .add_route(crud.patch::<Building>("/api/buildings"))
        .add_route(crud.delete::<Building>("/api/buildings"))
        .with_middleware(authenticate(HeaderAuthenticator))
}
