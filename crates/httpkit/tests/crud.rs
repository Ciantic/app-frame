use dbkit::DbDelete;
use dbkit::DbInsert;
use dbkit::DbMerge;
use dbkit::DbModel;
use dbkit::DbPatch;
use dbkit::DbQuery;
use httpkit::ApiError;
use httpkit::Auth;
use httpkit::Authenticator;
use httpkit::Permission;
use httpkit::Router;
use httpkit::Session;
use httpkit::SetState;
use httpkit::Stateful;
use httpkit::WithCtx;
use httpkit::authenticate;
use httpkit::delete_route;
use httpkit::http::BoxFuture;
use httpkit::http::Request;
use httpkit::http::StatusCode;
use httpkit::http::header;
use httpkit::insert_route;
use httpkit::merge_route;
use httpkit::patch_route;
use httpkit::query_route;
use pgtest_server::PgtestServer;
use serde::Deserialize;
use serde::Serialize;
use sqlx::AssertSqlSafe;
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
    DbMerge,
    DbDelete,
    DbQuery,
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
    db: dbkit::Db,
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
        db: dbkit::Db::from(
            sqlx::postgres::PgPoolOptions::new()
                .connect_lazy("postgres://localhost/none")
                .unwrap(),
        ),
    }
}

#[tokio::test]
async fn the_full_router_builds_with_metadata() {
    let router = Router::<WithCtx<Auth<TestSession>, TestState>>::new()
        .add_route(query_route::<Widget>("/widgets").permission("widget", "read"))
        .add_route(insert_route::<Widget>("/widgets").permission("widget", "create"))
        .add_route(patch_route::<Widget>("/widgets").permission("widget", "patch"))
        .add_route(merge_route::<Widget>("/widgets").permission("widget", "merge"))
        .add_route(delete_route::<Widget>("/widgets").permission("widget", "delete"))
        .with_middleware(authenticate(HeaderAuth));

    assert_eq!(router.routes().len(), 5);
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

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow, DbModel, DbQuery)]
#[db(table = "gadget")]
#[db(query_permission("gadget:read", "widget:read"))]
struct Gadget {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    id: WidgetId,

    #[db(tenant)]
    #[db(pgtype = "uuid")]
    tenant_id: TenantId,
}

#[test]
fn a_query_permission_override_is_what_the_route_declares() {
    let router = Router::<WithCtx<Auth<TestSession>, TestState>>::new()
        .add_route(query_route::<Gadget>("/gadgets"))
        .with_middleware(authenticate(HeaderAuth));

    assert_eq!(
        router.routes()[0].metadata.tenant_permissions,
        vec!["gadget:read", "widget:read"]
    );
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

#[tokio::test]
async fn live_crud_routes_handle_merge_patch_delete_and_conflicts() {
    let db = dbkit::Db::from(PgtestServer::start().await.database().await);
    sqlx::raw_sql(AssertSqlSafe(
        r#"create table "widget" (
            "id" uuid primary key,
            "tenant_id" uuid not null,
            "name" text not null,
            "version" bigint not null default 0
        )"#
        .to_owned(),
    ))
    .execute(&db)
    .await
    .unwrap();

    let state = TestState { db };
    let router = Router::<WithCtx<Auth<TestSession>, TestState>>::new()
        .add_route(query_route::<Widget>("/widgets"))
        .add_route(insert_route::<Widget>("/widgets"))
        .add_route(patch_route::<Widget>("/widgets"))
        .add_route(merge_route::<Widget>("/widgets"))
        .add_route(delete_route::<Widget>("/widgets"))
        .with_middleware(authenticate(HeaderAuth))
        .compile();

    let id1 = Uuid::from_u128(1);
    let tenant = Uuid::from_u128(10);

    let merge_res = router
        .call(
            &state,
            Request::put("/widgets")
                .with_header(header::AUTHORIZATION, "allow")
                .with_header(header::CONTENT_TYPE, "application/json")
                .with_body(
                    serde_json::to_vec(&serde_json::json!([
                        { "id": id1, "tenant_id": tenant, "name": "Alpha" }
                    ]))
                    .unwrap(),
                ),
        )
        .await;
    assert_eq!(merge_res.status, StatusCode::OK);
    let outcomes: Vec<serde_json::Value> = serde_json::from_slice(&merge_res.body).unwrap();
    assert_eq!(outcomes[0]["action"], "inserted");
    assert_eq!(outcomes[0]["value"]["version"], 0);

    let empty_patch = router
        .call(
            &state,
            Request::patch("/widgets")
                .with_header(header::AUTHORIZATION, "allow")
                .with_header(header::CONTENT_TYPE, "application/json")
                .with_body(
                    serde_json::to_vec(&serde_json::json!([
                        { "id": id1, "tenant_id": tenant, "version": 0 }
                    ]))
                    .unwrap(),
                ),
        )
        .await;
    assert_eq!(empty_patch.status, StatusCode::BAD_REQUEST);

    let patch_res = router
        .call(
            &state,
            Request::patch("/widgets")
                .with_header(header::AUTHORIZATION, "allow")
                .with_header(header::CONTENT_TYPE, "application/json")
                .with_body(
                    serde_json::to_vec(&serde_json::json!([
                        { "id": id1, "tenant_id": tenant, "version": 0, "name": "Beta" }
                    ]))
                    .unwrap(),
                ),
        )
        .await;
    assert_eq!(patch_res.status, StatusCode::OK);
    let patched: Vec<serde_json::Value> = serde_json::from_slice(&patch_res.body).unwrap();
    assert_eq!(patched[0]["version"], 1);

    let stale_delete = router
        .call(
            &state,
            Request::delete("/widgets")
                .with_header(header::AUTHORIZATION, "allow")
                .with_header(header::CONTENT_TYPE, "application/json")
                .with_body(
                    serde_json::to_vec(&serde_json::json!([
                        { "id": id1, "tenant_id": tenant, "version": 0 }
                    ]))
                    .unwrap(),
                ),
        )
        .await;
    assert_eq!(stale_delete.status, StatusCode::CONFLICT);

    let delete_res = router
        .call(
            &state,
            Request::delete("/widgets")
                .with_header(header::AUTHORIZATION, "allow")
                .with_header(header::CONTENT_TYPE, "application/json")
                .with_body(
                    serde_json::to_vec(&serde_json::json!([
                        { "id": id1, "tenant_id": tenant, "version": 1 }
                    ]))
                    .unwrap(),
                ),
        )
        .await;
    assert_eq!(delete_res.status, StatusCode::OK);

    let missing_delete = router
        .call(
            &state,
            Request::delete("/widgets")
                .with_header(header::AUTHORIZATION, "allow")
                .with_header(header::CONTENT_TYPE, "application/json")
                .with_body(
                    serde_json::to_vec(&serde_json::json!([
                        { "id": id1, "tenant_id": tenant, "version": 1 }
                    ]))
                    .unwrap(),
                ),
        )
        .await;
    assert_eq!(missing_delete.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn multi_endpoint_dispatch_shares_outer_transaction_via_set_state() {
    let db = dbkit::Db::from(PgtestServer::start().await.database().await);
    sqlx::raw_sql(AssertSqlSafe(
        r#"create table "widget" (
            "id" uuid primary key,
            "tenant_id" uuid not null,
            "name" text not null,
            "version" bigint not null default 0
        )"#
        .to_owned(),
    ))
    .execute(&db)
    .await
    .unwrap();

    let base_state = TestState { db: db.clone() };
    let router = Router::<WithCtx<Auth<TestSession>, TestState>>::new()
        .add_route(query_route::<Widget>("/widgets"))
        .add_route(insert_route::<Widget>("/widgets"))
        .with_middleware(authenticate(HeaderAuth))
        .compile();

    let id1 = Uuid::from_u128(100);
    let tenant = Uuid::from_u128(200);

    let outcome: Result<(), sqlx::Error> = db
        .transaction(|tx| {
            let router = &router;
            let mut tx_state = base_state.clone();
            SetState::<dbkit::Db, _>::set_state(&mut tx_state, tx);
            async move {
                let insert_res = router
                    .call(
                        &tx_state,
                        Request::post("/widgets")
                            .with_header(header::AUTHORIZATION, "allow")
                            .with_header(header::CONTENT_TYPE, "application/json")
                            .with_body(
                                serde_json::to_vec(&serde_json::json!([
                                    { "id": id1, "tenant_id": tenant, "name": "alpha" }
                                ]))
                                .unwrap(),
                            ),
                    )
                    .await;
                assert_eq!(insert_res.status, StatusCode::CREATED);

                let query_res = router
                    .call(
                        &tx_state,
                        Request::get("/widgets").with_header(header::AUTHORIZATION, "allow"),
                    )
                    .await;
                assert_eq!(query_res.status, StatusCode::OK);
                let rows: Vec<serde_json::Value> = serde_json::from_slice(&query_res.body).unwrap();
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0]["name"], "alpha");

                Err(sqlx::Error::RowNotFound)
            }
        })
        .await;
    assert!(outcome.is_err());

    let after_res = router
        .call(
            &base_state,
            Request::get("/widgets").with_header(header::AUTHORIZATION, "allow"),
        )
        .await;
    assert_eq!(after_res.status, StatusCode::OK);
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&after_res.body).unwrap();
    assert!(rows.is_empty());
}
