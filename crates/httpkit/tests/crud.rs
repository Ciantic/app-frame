use dbkit::DbDelete;
use dbkit::DbInsert;
use dbkit::DbModel;
use dbkit::DbPatch;
use dbkit::DbSelect;
use httpkit::ApiError;
use httpkit::Auth;
use httpkit::Authenticator;
use httpkit::Permission;
use httpkit::Router;
use httpkit::Session;
use httpkit::Stateful;
use httpkit::WithCtx;
use httpkit::authenticate;
use httpkit::delete_route;
use httpkit::http::BoxFuture;
use httpkit::http::Request;
use httpkit::http::StatusCode;
use httpkit::http::header;
use httpkit::insert_route;
use httpkit::patch_route;
use httpkit::query_route;
use serde::Deserialize;
use serde::Serialize;
use uuid::Uuid;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, garde::Validate,
)]
#[sqlx(transparent)]
pub struct WidgetId(#[garde(skip)] pub Uuid);

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, garde::Validate,
)]
#[sqlx(transparent)]
pub struct TenantId(#[garde(skip)] pub Uuid);

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    sqlx::FromRow,
    DbModel,
    DbInsert,
    DbPatch,
    DbDelete,
    DbSelect,
)]
#[db(table = "widget")]
pub struct Widget {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(query_ops(eq, any))]
    pub id: WidgetId,

    #[db(tenant)]
    #[db(pgtype = "uuid")]
    #[db(query_ops(eq, any))]
    pub tenant_id: TenantId,

    #[db(pgtype = "text")]
    pub name: String,

    #[db(version)]
    #[db(pgtype = "bigint")]
    #[db(pgdefault = "0")]
    pub version: i64,
}

#[derive(Clone, Stateful)]
struct TestState {
    db: sqlx::PgPool,
}

#[derive(Clone)]
struct TestSession {
    allow: bool,
}

impl Session for TestSession {
    type TenantId = TenantId;

    fn has_permission(&self, _permission: &Permission<TenantId>) -> bool {
        self.allow
    }
}

#[derive(Clone, Copy)]
struct HeaderAuth;

impl Authenticator<TestState> for HeaderAuth {
    type Session = TestSession;

    fn authenticate<'a>(
        &'a self,
        _state: &'a TestState,
        req: &'a Request,
    ) -> BoxFuture<'a, Result<Self::Session, ApiError>> {
        Box::pin(async move {
            match req.header(&header::AUTHORIZATION) {
                Some("allow") => Ok(TestSession { allow: true }),
                Some("deny") => Ok(TestSession { allow: false }),
                _ => Err(ApiError::Unauthorized),
            }
        })
    }
}

fn state() -> TestState {
    TestState {
        db: sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://localhost/none")
            .unwrap(),
    }
}

#[tokio::test]
async fn the_full_router_builds_with_metadata() {
    let router = Router::<WithCtx<Auth<TestSession>, TestState>>::new()
        .add_route(query_route::<Widget>("/widgets").permission("widget", "read"))
        .add_route(insert_route::<Widget>("/widgets").permission("widget", "create"))
        .add_route(patch_route::<Widget>("/widgets").permission("widget", "update"))
        .add_route(delete_route::<Widget>("/widgets").permission("widget", "delete"))
        .with_middleware(authenticate(HeaderAuth));

    assert_eq!(router.routes().len(), 4);
    assert!(router.routes()[0].metadata.require_auth);
    assert_eq!(
        router.routes()[0].metadata.tenant_permissions,
        vec!["widget:read"]
    );
    assert!(router.routes()[0].metadata.transactional);
    let query_route_spec = router.routes()[0]
        .metadata
        .query_route
        .as_ref()
        .expect("query_route spec is attached");
    assert_eq!(query_route_spec.root_entity, "Widget");
    assert!(query_route_spec.find_entity("Widget").is_some());
}

#[tokio::test]
async fn omitted_operations_return_405_and_auth_guards_reject_unauthenticated_or_forbidden() {
    let router = Router::<WithCtx<Auth<TestSession>, TestState>>::new()
        .add_route(query_route::<Widget>("/widgets-readonly"))
        .with_middleware(authenticate(HeaderAuth))
        .compile();

    let unauth = router
        .call(&state(), Request::get("/widgets-readonly"))
        .await;
    assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);

    let forbidden = router
        .call(
            &state(),
            Request::get("/widgets-readonly").with_header(header::AUTHORIZATION, "deny"),
        )
        .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);

    let method_not_allowed = router
        .call(
            &state(),
            Request::post("/widgets-readonly").with_header(header::AUTHORIZATION, "allow"),
        )
        .await;
    assert_eq!(method_not_allowed.status, StatusCode::METHOD_NOT_ALLOWED);
}
