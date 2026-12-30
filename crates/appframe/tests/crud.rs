use appframe::api::ApiError;
use appframe::api::ApiResult;
use appframe::api::Authenticator;
use appframe::api::BoxFuture;
use appframe::api::Request;
use appframe::api::RouteMeta;
use appframe::api::Router;
use appframe::api::StatusCode;
use appframe::api::authenticate;
use appframe::api::header;
use appframe::crud::DeleteAuthorizer;
use appframe::crud::InsertAuthorizer;
use appframe::crud::MergeAuthorizer;
use appframe::crud::PatchAuthorizer;
use appframe::crud::QueryAuthContext;
use appframe::crud::QueryAuthorizer;
use appframe::crud::delete_route;
use appframe::crud::insert_route;
use appframe::crud::merge_route;
use appframe::crud::patch_route;
use appframe::crud::public_insert_route;
use appframe::crud::public_merge_route;
use appframe::crud::public_query_route;
use appframe::crud::query_route;
use appframe::db::AnyDb;
use appframe::db::Db;
use appframe::db::DbDelete;
use appframe::db::DbInsert;
use appframe::db::DbMerge;
use appframe::db::DbModel;
use appframe::db::DbPatch;
use appframe::db::DbQuery;
use appframe::db::Deletable;
use appframe::db::InsertExecutor;
use appframe::db::Insertable;
use appframe::db::MergeExecutor;
use appframe::db::Mergeable;
use appframe::db::Patchable;
use appframe::db::QueryGraph;
use appframe::http::CompiledRouter;
use appframe::state::Auth;
use appframe::state::HasDb;
use appframe::state::Stateful;
use appframe::state::WithCtx;
#[cfg(feature = "postgres")]
use pgtest_server::PgtestServer;
use serde::Deserialize;
use serde::Serialize;
use uuid::Uuid;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, appframe::db::DbCodec,
)]
#[sqlx(transparent)]
pub struct WidgetId(pub Uuid);

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, appframe::db::DbCodec,
)]
#[sqlx(transparent)]
pub struct TenantId(pub Uuid);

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
    #[db(sqlite_type = "text")]
    #[db(query_ops(eq, any))]
    pub id: WidgetId,

    #[db(write_guard)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    #[db(query_ops(eq, any))]
    pub tenant_id: TenantId,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    pub name: String,

    #[db(version)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    #[db(pgdefault = "0")]
    #[db(sqlite_default = "0")]
    pub version: i64,
}

#[derive(Clone, Stateful)]
struct TestState<D: Db = AnyDb> {
    #[state(db)]
    db: D,
}

#[derive(Clone)]
struct TestSession {
    allow: bool,
}

impl TestSession {
    fn check(&self) -> ApiResult<()> {
        if self.allow {
            Ok(())
        } else {
            Err(ApiError::Forbidden)
        }
    }
}

impl<S: Sync> QueryAuthorizer<S, Widget> for TestSession {
    fn authorize<'a>(
        &'a self,
        _s: &'a S,
        _c: QueryAuthContext<'a, Widget>,
    ) -> BoxFuture<'a, ApiResult<()>> {
        let res = self.check();
        Box::pin(async move { res })
    }

    fn update_meta(meta: &mut RouteMeta, _graph: &QueryGraph) {
        meta.add_scoped_permission("widget:read".to_owned());
    }
}

impl<S: Sync> QueryAuthorizer<S, Gadget> for TestSession {
    fn authorize<'a>(
        &'a self,
        _s: &'a S,
        _c: QueryAuthContext<'a, Gadget>,
    ) -> BoxFuture<'a, ApiResult<()>> {
        let res = self.check();
        Box::pin(async move { res })
    }

    fn update_meta(meta: &mut RouteMeta, _graph: &QueryGraph) {
        meta.add_scoped_permission("gadget:read".to_owned());
        meta.add_scoped_permission("widget:read".to_owned());
    }
}

impl<S: Sync> InsertAuthorizer<S, Widget> for TestSession {
    fn authorize<'a>(
        &'a self,
        _s: &'a S,
        _e: &'a [<Widget as Insertable>::Insert],
    ) -> BoxFuture<'a, ApiResult<()>> {
        let res = self.check();
        Box::pin(async move { res })
    }

    fn update_meta(meta: &mut RouteMeta) {
        meta.add_scoped_permission("widget:create".to_owned());
    }
}

impl<S: Sync> PatchAuthorizer<S, Widget> for TestSession {
    fn authorize<'a>(
        &'a self,
        _s: &'a S,
        _e: &'a [<Widget as Patchable>::Patch],
    ) -> BoxFuture<'a, ApiResult<()>> {
        let res = self.check();
        Box::pin(async move { res })
    }

    fn update_meta(meta: &mut RouteMeta) {
        meta.add_scoped_permission("widget:patch".to_owned());
    }
}

impl<S: Sync> MergeAuthorizer<S, Widget> for TestSession {
    fn authorize<'a>(
        &'a self,
        _s: &'a S,
        _e: &'a [<Widget as Mergeable>::Merge],
    ) -> BoxFuture<'a, ApiResult<()>> {
        let res = self.check();
        Box::pin(async move { res })
    }

    fn update_meta(meta: &mut RouteMeta) {
        meta.add_scoped_permission("widget:merge".to_owned());
    }
}

impl<S: Sync> DeleteAuthorizer<S, Widget> for TestSession {
    fn authorize<'a>(
        &'a self,
        _s: &'a S,
        _e: &'a [<Widget as Deletable>::DeleteKey],
    ) -> BoxFuture<'a, ApiResult<()>> {
        let res = self.check();
        Box::pin(async move { res })
    }

    fn update_meta(meta: &mut RouteMeta) {
        meta.add_scoped_permission("widget:delete".to_owned());
    }
}

#[derive(Clone, Copy)]
struct HeaderAuth;

impl<D: Db> Authenticator<TestState<D>> for HeaderAuth {
    type Session = TestSession;

    fn authenticate<'a>(
        &'a self,
        _state: &'a TestState<D>,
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

fn state() -> TestState<AnyDb> {
    TestState {
        #[cfg(not(feature = "postgres"))]
        db: AnyDb::from(sqlx::SqlitePool::connect_lazy("sqlite::memory:").unwrap()),
        #[cfg(feature = "postgres")]
        db: AnyDb::from(
            sqlx::postgres::PgPoolOptions::new()
                .connect_lazy("postgres://localhost/none")
                .unwrap(),
        ),
    }
}

type SessionState = WithCtx<Auth<TestSession>, TestState>;

#[tokio::test]
async fn the_full_router_builds_with_metadata() {
    let router = Router::<SessionState>::new()
        .add_route(query_route::<Widget>("/widgets"))
        .add_route(insert_route::<Widget>("/widgets"))
        .add_route(patch_route::<Widget>("/widgets"))
        .add_route(merge_route::<Widget>("/widgets"))
        .add_route(delete_route::<Widget>("/widgets"))
        .with_middleware(authenticate(HeaderAuth));

    assert_eq!(router.routes().len(), 5);
    assert!(router.routes()[0].metadata.require_auth);
    assert_eq!(
        router.routes()[0].metadata.scoped_permissions,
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
    #[db(sqlite_type = "text")]
    id: WidgetId,

    #[db(write_guard)]
    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    tenant_id: TenantId,
}

#[test]
fn a_query_permission_override_is_what_the_route_declares() {
    let router = Router::<WithCtx<Auth<TestSession>, TestState>>::new()
        .add_route(query_route::<Gadget>("/gadgets"))
        .with_middleware(authenticate(HeaderAuth));

    assert_eq!(
        router.routes()[0].metadata.scoped_permissions,
        vec!["gadget:read", "widget:read"]
    );
}

#[tokio::test]
async fn omitted_operations_return_405_and_auth_guards_reject_unauthenticated_or_forbidden() {
    let raw_router = Router::<WithCtx<Auth<TestSession>, TestState>>::new()
        .add_route(query_route::<Widget>("/widgets-readonly"))
        .with_middleware(authenticate(HeaderAuth));
    let router = CompiledRouter::from_router(&raw_router);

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

async fn widget_database<D: Db>(db: D) -> D {
    use appframe::db::Model;
    let tables = [Widget::meta().into_table()];
    let sql = appframe::db::ddl::generate(&db, &tables, &tables).unwrap();
    db.execute_raw(&sql).await.unwrap();
    db
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn live_crud_routes_handle_merge_patch_delete_and_conflicts() {
    let db = widget_database(appframe::db::PgDb::from(
        PgtestServer::start().await.database().await,
    ))
    .await;

    let state = TestState { db };
    let raw_router = Router::<WithCtx<Auth<TestSession>, TestState<appframe::db::PgDb>>>::new()
        .add_route(query_route::<Widget>("/widgets"))
        .add_route(insert_route::<Widget>("/widgets"))
        .add_route(patch_route::<Widget>("/widgets"))
        .add_route(merge_route::<Widget>("/widgets"))
        .add_route(delete_route::<Widget>("/widgets"))
        .with_middleware(authenticate(HeaderAuth));
    let router = CompiledRouter::from_router(&raw_router);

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

#[cfg(feature = "postgres")]
#[tokio::test]
async fn multi_endpoint_dispatch_shares_outer_transaction_via_set_state() {
    let db = widget_database(appframe::db::PgDb::from(
        PgtestServer::start().await.database().await,
    ))
    .await;
    check_multi_endpoint_dispatch_shares_outer_transaction_via_set_state(db).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_multi_endpoint_dispatch_shares_outer_transaction_via_set_state() {
    let db = widget_database(appframe::db::SqliteDb::connect_memory().await.unwrap()).await;
    check_multi_endpoint_dispatch_shares_outer_transaction_via_set_state(db).await;
}

async fn check_multi_endpoint_dispatch_shares_outer_transaction_via_set_state<
    D: InsertExecutor<WidgetInsert> + appframe::db::QueryExecutor,
>(
    db: D,
) {
    let base_state = TestState { db: db.clone() };
    let raw_router = Router::<WithCtx<Auth<TestSession>, TestState<D>>>::new()
        .add_route(query_route::<Widget>("/widgets"))
        .add_route(insert_route::<Widget>("/widgets"))
        .with_middleware(authenticate(HeaderAuth));
    let router = CompiledRouter::from_router(&raw_router);

    let id1 = Uuid::from_u128(100);
    let tenant = Uuid::from_u128(200);

    let outcome: Result<(), sqlx::Error> = db
        .transaction(|tx| {
            let router = &router;
            let mut tx_state = base_state.clone();
            HasDb::set_db(&mut tx_state, tx);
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

#[derive(Clone)]
struct PlainActor {
    tenant: TenantId,
}

#[derive(Clone, Copy)]
struct PlainActorAuth;

impl<D: Db> Authenticator<TestState<D>> for PlainActorAuth {
    type Session = PlainActor;

    fn authenticate<'a>(
        &'a self,
        _state: &'a TestState<D>,
        req: &'a Request,
    ) -> BoxFuture<'a, Result<Self::Session, ApiError>> {
        Box::pin(async move {
            let raw = req
                .header(&header::AUTHORIZATION)
                .ok_or(ApiError::Unauthorized)?;
            let uuid = Uuid::parse_str(raw).map_err(|_| ApiError::Unauthorized)?;
            Ok(PlainActor {
                tenant: TenantId(uuid),
            })
        })
    }
}

type PlainActorState<D = AnyDb> = WithCtx<Auth<PlainActor>, TestState<D>>;

impl<D: Db> QueryAuthorizer<PlainActorState<D>, Widget> for PlainActor {
    fn authorize<'a>(
        &'a self,
        _state: &'a PlainActorState<D>,
        _ctx: QueryAuthContext<'a, Widget>,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async { Err(ApiError::Forbidden) })
    }

    fn update_meta(meta: &mut RouteMeta, _graph: &QueryGraph) {
        meta.add_permission("custom:widget:read".to_owned());
    }
}

impl<D: Db> InsertAuthorizer<PlainActorState<D>, Widget> for PlainActor {
    fn authorize<'a>(
        &'a self,
        _state: &'a PlainActorState<D>,
        _entries: &'a [<Widget as Insertable>::Insert],
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async { Err(ApiError::Forbidden) })
    }

    fn update_meta(meta: &mut RouteMeta) {
        meta.add_permission("custom:widget:create".to_owned());
    }
}

impl<D: Db> PatchAuthorizer<PlainActorState<D>, Widget> for PlainActor {
    fn authorize<'a>(
        &'a self,
        _state: &'a PlainActorState<D>,
        _entries: &'a [<Widget as Patchable>::Patch],
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async { Err(ApiError::Forbidden) })
    }

    fn update_meta(meta: &mut RouteMeta) {
        meta.add_permission("custom:widget:patch".to_owned());
    }
}

impl<D: Db> MergeAuthorizer<PlainActorState<D>, Widget> for PlainActor {
    fn authorize<'a>(
        &'a self,
        _state: &'a PlainActorState<D>,
        _entries: &'a [<Widget as Mergeable>::Merge],
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async { Err(ApiError::Forbidden) })
    }

    fn update_meta(meta: &mut RouteMeta) {
        meta.add_permission("custom:widget:merge".to_owned());
    }
}

impl<D: Db> DeleteAuthorizer<PlainActorState<D>, Widget> for PlainActor {
    fn authorize<'a>(
        &'a self,
        _state: &'a PlainActorState<D>,
        _entries: &'a [<Widget as Deletable>::DeleteKey],
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async { Err(ApiError::Forbidden) })
    }

    fn update_meta(meta: &mut RouteMeta) {
        meta.add_permission("custom:widget:delete".to_owned());
    }
}

#[test]
fn custom_authorizers_work_without_has_session_and_control_route_meta() {
    let router = Router::<PlainActorState>::new()
        .add_route(query_route::<Widget>("/widgets"))
        .add_route(insert_route::<Widget>("/widgets"))
        .add_route(patch_route::<Widget>("/widgets"))
        .add_route(merge_route::<Widget>("/widgets"))
        .add_route(delete_route::<Widget>("/widgets"))
        .add_route(public_query_route::<Widget>("/open"))
        .add_route(
            public_merge_route::<Widget>("/fn-merge")
                .authorize(|_state: &PlainActorState, _entries| async { Ok(()) }),
        )
        .with_middleware(authenticate(PlainActorAuth));

    assert_eq!(
        router.routes()[0].metadata.permissions,
        vec!["custom:widget:read"]
    );
    assert!(router.routes()[0].metadata.scoped_permissions.is_empty());
    assert_eq!(
        router.routes()[1].metadata.permissions,
        vec!["custom:widget:create"]
    );
    assert!(router.routes()[5].metadata.permissions.is_empty());
    assert!(router.routes()[5].metadata.scoped_permissions.is_empty());
    assert!(router.routes()[6].metadata.permissions.is_empty());
    assert!(router.routes()[6].metadata.scoped_permissions.is_empty());
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn query_authorize_closure_can_scope_queries_and_run_without_session_trait() {
    let db = widget_database(appframe::db::PgDb::from(
        PgtestServer::start().await.database().await,
    ))
    .await;
    check_query_authorize_closure_can_scope_queries_and_run_without_session_trait(db).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_query_authorize_closure_can_scope_queries_and_run_without_session_trait() {
    let db = widget_database(appframe::db::SqliteDb::connect_memory().await.unwrap()).await;
    check_query_authorize_closure_can_scope_queries_and_run_without_session_trait(db).await;
}

async fn check_query_authorize_closure_can_scope_queries_and_run_without_session_trait<
    D: InsertExecutor<WidgetInsert> + MergeExecutor<WidgetMerge> + appframe::db::QueryExecutor,
>(
    db: D,
) {
    let state = TestState { db };
    let tenant_a = Uuid::from_u128(10);
    let tenant_b = Uuid::from_u128(20);

    let router = Router::<PlainActorState<D>>::new()
        .add_route(public_insert_route::<Widget>("/widgets"))
        .add_route(public_merge_route::<Widget>("/widgets").authorize(
            |_state: &PlainActorState<D>, entries| {
                let deny = entries.iter().any(|e| e.name == "blocked");
                async move {
                    if deny {
                        Err(ApiError::Forbidden)
                    } else {
                        Ok(())
                    }
                }
            },
        ))
        .add_route(public_query_route::<Widget>("/widgets").authorize(
            |state: &PlainActorState<D>, query| {
                query.push_filter(Widget::columns().tenant_id.eq(state.ctx.0.tenant));
                async { Ok(()) }
            },
        ))
        .with_middleware(authenticate(PlainActorAuth));
    let router = CompiledRouter::from_router(&router);

    let insert_res = router
        .call(
            &state,
            Request::post("/widgets")
                .with_header(header::AUTHORIZATION, &tenant_a.to_string())
                .with_header(header::CONTENT_TYPE, "application/json")
                .with_body(
                    serde_json::to_vec(&serde_json::json!([
                        { "id": Uuid::from_u128(1), "tenant_id": tenant_a, "name": "A" },
                        { "id": Uuid::from_u128(2), "tenant_id": tenant_b, "name": "B" }
                    ]))
                    .unwrap(),
                ),
        )
        .await;
    assert_eq!(insert_res.status, StatusCode::CREATED);

    let blocked_merge = router
        .call(
            &state,
            Request::put("/widgets")
                .with_header(header::AUTHORIZATION, &tenant_a.to_string())
                .with_header(header::CONTENT_TYPE, "application/json")
                .with_body(
                    serde_json::to_vec(&serde_json::json!([
                        { "id": Uuid::from_u128(3), "tenant_id": tenant_a, "name": "blocked" }
                    ]))
                    .unwrap(),
                ),
        )
        .await;
    assert_eq!(blocked_merge.status, StatusCode::FORBIDDEN);

    let scoped_query = router
        .call(
            &state,
            Request::get("/widgets").with_header(header::AUTHORIZATION, &tenant_a.to_string()),
        )
        .await;
    assert_eq!(scoped_query.status, StatusCode::OK);
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&scoped_query.body).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["name"], "A");
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_live_crud_routes_handle_merge_patch_delete_and_conflicts() {
    let db = widget_database(appframe::db::SqliteDb::connect_memory().await.unwrap()).await;

    let state = TestState { db };
    let raw_router = Router::<WithCtx<Auth<TestSession>, TestState<appframe::db::SqliteDb>>>::new()
        .add_route(query_route::<Widget>("/widgets"))
        .add_route(insert_route::<Widget>("/widgets"))
        .add_route(patch_route::<Widget>("/widgets"))
        .add_route(merge_route::<Widget>("/widgets"))
        .add_route(delete_route::<Widget>("/widgets"))
        .with_middleware(authenticate(HeaderAuth));
    let router = CompiledRouter::from_router(&raw_router);
    let tenant = Uuid::from_u128(10);
    let widget_id = Uuid::from_u128(1);

    let inserted = router
        .call(
            &state,
            Request::post("/widgets")
                .with_header(header::AUTHORIZATION, "allow")
                .with_header(header::CONTENT_TYPE, "application/json")
                .with_body(
                    serde_json::to_vec(&serde_json::json!([
                        { "id": widget_id, "tenant_id": tenant, "name": "alpha" }
                    ]))
                    .unwrap(),
                ),
        )
        .await;
    assert_eq!(inserted.status, StatusCode::CREATED);

    let patched = router
        .call(
            &state,
            Request::patch("/widgets")
                .with_header(header::AUTHORIZATION, "allow")
                .with_header(header::CONTENT_TYPE, "application/json")
                .with_body(
                    serde_json::to_vec(&serde_json::json!([
                        { "id": widget_id, "tenant_id": tenant, "name": "beta", "version": 0 }
                    ]))
                    .unwrap(),
                ),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK);

    let conflict = router
        .call(
            &state,
            Request::patch("/widgets")
                .with_header(header::AUTHORIZATION, "allow")
                .with_header(header::CONTENT_TYPE, "application/json")
                .with_body(
                    serde_json::to_vec(&serde_json::json!([
                        { "id": widget_id, "tenant_id": tenant, "name": "stale", "version": 0 }
                    ]))
                    .unwrap(),
                ),
        )
        .await;
    assert_eq!(conflict.status, StatusCode::CONFLICT);

    let queried = router
        .call(
            &state,
            Request::get("/widgets").with_header(header::AUTHORIZATION, "allow"),
        )
        .await;
    assert_eq!(queried.status, StatusCode::OK);
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&queried.body).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["name"], "beta");
    assert_eq!(rows[0]["version"], 1);

    let merged = router
        .call(
            &state,
            Request::put("/widgets")
                .with_header(header::AUTHORIZATION, "allow")
                .with_header(header::CONTENT_TYPE, "application/json")
                .with_body(
                    serde_json::to_vec(&serde_json::json!([
                        { "id": widget_id, "tenant_id": tenant, "name": "gamma", "version": 1 }
                    ]))
                    .unwrap(),
                ),
        )
        .await;
    assert_eq!(merged.status, StatusCode::OK);

    let deleted = router
        .call(
            &state,
            Request::delete("/widgets")
                .with_header(header::AUTHORIZATION, "allow")
                .with_header(header::CONTENT_TYPE, "application/json")
                .with_body(
                    serde_json::to_vec(&serde_json::json!([
                        { "id": widget_id, "tenant_id": tenant, "version": 2 }
                    ]))
                    .unwrap(),
                ),
        )
        .await;
    assert_eq!(deleted.status, StatusCode::OK);

    let missing = router
        .call(
            &state,
            Request::delete("/widgets")
                .with_header(header::AUTHORIZATION, "allow")
                .with_header(header::CONTENT_TYPE, "application/json")
                .with_body(
                    serde_json::to_vec(&serde_json::json!([
                        { "id": widget_id, "tenant_id": tenant, "version": 2 }
                    ]))
                    .unwrap(),
                ),
        )
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

#[test]
fn mutation_problems_have_stable_types_and_safe_details() {
    use appframe::db::DeleteError;
    use appframe::db::InsertError;
    use appframe::db::MergeError;
    use appframe::db::PatchError;
    use appframe::http::error_to_response;
    let detail = || "private_table secret_value".to_owned();
    let cases: [(ApiError, u16, &str); 6] = [
        (
            InsertError::PermissionDenied { detail: detail() }.into(),
            403,
            "permission-denied",
        ),
        (
            InsertError::Conflict { detail: detail() }.into(),
            409,
            "unique-violation",
        ),
        (
            DeleteError::ForeignKeyViolation { detail: detail() }.into(),
            409,
            "foreign-key-violation",
        ),
        (
            PatchError::VersionConflict { detail: detail() }.into(),
            409,
            "version-conflict",
        ),
        (
            MergeError::CheckViolation { detail: detail() }.into(),
            422,
            "check-violation",
        ),
        (
            PatchError::NotNullViolation { detail: detail() }.into(),
            422,
            "not-null-violation",
        ),
    ];
    for (error, status, kind) in cases {
        let response = error_to_response(error);
        assert_eq!(response.status, status);
        let body: serde_json::Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(body["type"], format!("/problems/{kind}"));
        assert_eq!(body["status"], status);
        assert!(body["title"].is_string());
        assert!(body["detail"].is_string());
        assert!(!body.to_string().contains("private_table"));
        assert!(!body.to_string().contains("secret_value"));
    }
}
