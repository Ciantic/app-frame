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
use appframe::api::http_route;
use appframe::crud::QueryAuthorizer;
use appframe::db::Bind;
use appframe::db::DbModel;
use appframe::db::Filter;
use appframe::db::WriteGuardRow;
use appframe::http::CompiledRouter;
use appframe::state::Auth;
use appframe::state::Stateful;
use appframe::state::WithCtx;
use serde::Deserialize;
use serde::Serialize;
use user_service::OwnerTenantIds;
use user_service::db::models::tenant::TenantId;
use user_service::global_permission;
use user_service::permissions::Permission;
use user_service::permissions::TenantAuth;
use user_service::permissions::TenantScope;
use user_service::permissions::TenantSession;
use user_service::permissions::authorize_query;
use user_service::permissions::authorize_rows;
use user_service::permissions::tenant_scope;
use user_service::tenant_permission;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[sqlx(transparent)]
pub struct WidgetId(pub Uuid);

#[derive(Debug, Clone, Serialize, Deserialize, DbModel, appframe::db::DbQuery)]
#[db(table = "widget")]
pub struct Widget {
    #[db(primary_key)]
    #[db(pgtype = "uuid")]
    #[db(query_ops(eq, any))]
    pub id: WidgetId,

    #[db(write_guard)]
    #[db(pgtype = "uuid")]
    #[db(query_ops(eq, any))]
    pub tenant_id: TenantId,

    #[db(pgtype = "text")]
    #[db(query_ops(eq))]
    pub name: String,
}

fn tenant(value: u128) -> TenantId {
    TenantId(Uuid::from_u128(value))
}

fn widget() -> WidgetId {
    WidgetId(Uuid::from_u128(99))
}

struct TestSession {
    tenants: Vec<TenantId>,
}

impl TenantSession for TestSession {
    fn has_permission(&self, permission: &Permission<'_>) -> bool {
        match permission {
            Permission::Global { .. } => true,
            Permission::Tenant { tenant_id, .. } => self.tenants.contains(tenant_id),
        }
    }
}

#[test]
fn no_tenant_filter_is_global() {
    let query = Widget::query().filters([Widget::columns().name.eq("sample")]);

    assert_eq!(
        tenant_scope(query.filter_nodes(), "tenant_id").unwrap(),
        TenantScope::Global
    );
}

#[test]
fn tenant_eq_is_a_tenant_scope() {
    let query = Widget::query().filters([Widget::columns().tenant_id.eq(tenant(1))]);

    assert_eq!(
        tenant_scope(query.filter_nodes(), "tenant_id").unwrap(),
        TenantScope::Tenants(vec![tenant(1)])
    );
}

#[test]
fn tenant_any_is_every_named_tenant() {
    let query = Widget::query().filters([Widget::columns().tenant_id.any([tenant(1), tenant(2)])]);

    assert_eq!(
        tenant_scope(query.filter_nodes(), "tenant_id").unwrap(),
        TenantScope::Tenants(vec![tenant(1), tenant(2)])
    );
}

#[test]
fn tenant_under_or_is_rejected() {
    let query = Widget::query().filters([Filter::or([
        Widget::columns().tenant_id.eq(tenant(1)),
        Widget::columns().id.eq(widget()),
    ])]);

    assert!(tenant_scope(query.filter_nodes(), "tenant_id").is_err());
}

#[test]
fn tenant_with_a_non_scope_operator_is_rejected() {
    let query = Widget::query().filters([Widget::columns().tenant_id.is_null()]);

    assert!(tenant_scope(query.filter_nodes(), "tenant_id").is_err());
}

#[test]
fn an_empty_tenant_any_is_rejected() {
    let query = Widget::query().filters([Widget::columns().tenant_id.any(Vec::<TenantId>::new())]);

    assert!(tenant_scope(query.filter_nodes(), "tenant_id").is_err());
}

#[test]
fn every_tenant_must_be_allowed() {
    let query = Widget::query().filters([Widget::columns().tenant_id.any([tenant(1), tenant(2)])]);
    let session = TestSession {
        tenants: vec![tenant(1)],
    };

    let error = authorize_query(
        &session,
        &query,
        &appframe::db::QueryGraph::new(),
        Some("tenant_id"),
        "widget",
        "read",
    )
    .unwrap_err();

    assert!(matches!(error, ApiError::Forbidden));
}

#[test]
fn a_query_without_a_tenant_filter_uses_global_permission() {
    let query = Widget::query().filters([Widget::columns().name.eq("sample")]);
    let session = TestSession { tenants: vec![] };

    assert!(
        authorize_query(
            &session,
            &query,
            &appframe::db::QueryGraph::new(),
            Some("tenant_id"),
            "widget",
            "read",
        )
        .is_ok()
    );
}

struct Row {
    tenant_id: Option<TenantId>,
}

impl WriteGuardRow for Row {
    fn write_guard(&self, column: &str) -> Option<&dyn Bind> {
        match column {
            "tenant_id" => self.tenant_id.as_ref().map(|v| v as &dyn Bind),
            _ => None,
        }
    }
}

#[test]
fn rows_outside_the_session_tenant_are_forbidden() {
    let session = TestSession {
        tenants: vec![tenant(1)],
    };

    let error = authorize_rows(
        &session,
        &[Row {
            tenant_id: Some(tenant(2)),
        }],
        Some("tenant_id"),
        "widget",
        "update",
    )
    .unwrap_err();

    assert!(matches!(error, ApiError::Forbidden));
}

#[test]
fn rows_without_guard_value_require_global_permission() {
    let tenant_only = ScopedSession {
        allowed: vec![(Some(tenant(1)), "widget", "update")],
    };
    let error = authorize_rows(
        &tenant_only,
        &[Row { tenant_id: None }],
        Some("tenant_id"),
        "widget",
        "update",
    )
    .unwrap_err();
    assert!(matches!(error, ApiError::Forbidden));

    let global = ScopedSession {
        allowed: vec![(None, "widget", "update")],
    };
    assert!(
        authorize_rows(
            &global,
            &[Row { tenant_id: None }],
            Some("tenant_id"),
            "widget",
            "update",
        )
        .is_ok()
    );
}

#[test]
fn rows_inside_the_session_tenant_are_allowed() {
    let session = TestSession {
        tenants: vec![tenant(1)],
    };

    assert!(
        authorize_rows(
            &session,
            &[Row {
                tenant_id: Some(tenant(1)),
            }],
            Some("tenant_id"),
            "widget",
            "update",
        )
        .is_ok()
    );
}

#[derive(
    Debug,
    Clone,
    serde::Serialize,
    serde::Deserialize,
    sqlx::FromRow,
    appframe::db::DbModel,
    appframe::db::DbQuery,
)]
#[db(table = "gadget")]
#[db(query_permission("gadget:custom_read"))]
struct Gadget {
    #[db(primary_key, pgtype = "uuid")]
    #[db(query_ops(eq))]
    id: Uuid,

    #[db(pgtype = "uuid")]
    #[db(query_ops(eq))]
    widget_id: WidgetId,
}

#[derive(Clone)]
struct ScopedSession {
    allowed: Vec<(Option<TenantId>, &'static str, &'static str)>,
}

impl TenantSession for ScopedSession {
    fn has_permission(&self, permission: &Permission<'_>) -> bool {
        match permission {
            Permission::Global { scope, action } => self
                .allowed
                .iter()
                .any(|(t, s, a)| t.is_none() && s == scope && a == action),
            Permission::Tenant {
                tenant_id,
                scope,
                action,
            } => self
                .allowed
                .iter()
                .any(|(t, s, a)| t.as_ref() == Some(tenant_id) && s == scope && a == action),
        }
    }
}

#[test]
fn include_aware_permissions_enforce_target_model_permissions() {
    const GADGET_REL: appframe::db::Relation<Widget, Gadget> = appframe::db::Relation::new(
        "gadgets",
        appframe::db::Cardinality::Many,
        &["id"],
        &["widget_id"],
    );
    let graph = appframe::db::QueryGraph::new().with_relation(GADGET_REL);
    let query = appframe::db::Query::<Widget>::parse_with(
        r#"{"filters":{"tenant_id":"00000000-0000-0000-0000-000000000001"},"include":{"gadgets":{}}}"#,
        &graph,
        &appframe::db::QueryLimits::default(),
    )
    .unwrap();

    let missing_target = ScopedSession {
        allowed: vec![(Some(tenant(1)), "widget", "read")],
    };
    let err = authorize_query(
        &missing_target,
        &query,
        &graph,
        Some("tenant_id"),
        "widget",
        "read",
    )
    .unwrap_err();
    assert!(matches!(err, ApiError::Forbidden));

    let allowed = ScopedSession {
        allowed: vec![
            (Some(tenant(1)), "widget", "read"),
            (Some(tenant(1)), "gadget", "custom_read"),
        ],
    };
    assert!(
        authorize_query(
            &allowed,
            &query,
            &graph,
            Some("tenant_id"),
            "widget",
            "read",
        )
        .is_ok()
    );
}

#[derive(Clone, Stateful)]
struct AppState {
    _tag: (),
}

#[derive(Clone)]
struct HeaderAuth;

impl Authenticator<AppState> for HeaderAuth {
    type Session = TenantAuth<ScopedSession>;

    fn authenticate<'a>(
        &'a self,
        _state: &'a AppState,
        req: &'a Request,
    ) -> BoxFuture<'a, Result<Self::Session, ApiError>> {
        Box::pin(async move {
            let session = match req.header(&header::AUTHORIZATION) {
                Some("global") => ScopedSession {
                    allowed: vec![(None, "invoice", "send"), (None, "widget", "create")],
                },
                Some("tenant1") => ScopedSession {
                    allowed: vec![(Some(tenant(1)), "widget", "create")],
                },
                Some("empty") => ScopedSession { allowed: vec![] },
                _ => return Err(ApiError::Unauthorized),
            };
            Ok(TenantAuth(session))
        })
    }
}

#[derive(Debug, Deserialize, OwnerTenantIds)]
struct CreateWidget {
    tenant_id: TenantId,
    name: String,
}

#[derive(Debug, Deserialize, OwnerTenantIds)]
struct CustomOwnerInput {
    #[tenant]
    owner: Option<TenantId>,
}

#[global_permission("invoice:send")]
#[http_route(post, "/invoices/send")]
async fn send_invoices(_ids: Vec<u64>) -> ApiResult<StatusCode> {
    Ok(StatusCode::OK)
}

#[tenant_permission("widget:create")]
#[http_route(post, "/widgets")]
async fn create_widget(input: CreateWidget) -> ApiResult<String> {
    Ok(input.name)
}

#[tenant_permission("widget:create", from = payload)]
#[http_route(post, "/widgets/multi")]
async fn create_widget_multi(
    #[dep] _state: &AppState,
    #[query] _q: serde_json::Value,
    payload: CustomOwnerInput,
) -> ApiResult<StatusCode> {
    let _ = payload;
    Ok(StatusCode::CREATED)
}

type RequestState = WithCtx<Auth<TenantAuth<ScopedSession>>, AppState>;

#[tokio::test]
async fn permission_attributes_enforce_global_and_tenant_checks_and_emit_metadata() {
    let router = Router::<RequestState>::new()
        .add_route(send_invoices::route())
        .add_route(create_widget::route())
        .add_route(create_widget_multi::route())
        .with_middleware(authenticate(HeaderAuth));

    assert_eq!(
        router.routes()[0].metadata.permissions,
        vec!["invoice:send"]
    );
    assert!(router.routes()[0].metadata.scoped_permissions.is_empty());
    assert!(router.routes()[1].metadata.permissions.is_empty());
    assert_eq!(
        router.routes()[1].metadata.scoped_permissions,
        vec!["widget:create"]
    );

    let compiled = CompiledRouter::from_router(&router);
    let state = AppState { _tag: () };

    let res = compiled
        .call(
            &state,
            Request::post("/invoices/send")
                .with_header(header::AUTHORIZATION, "tenant1")
                .with_body(serde_json::to_vec(&vec![1_u64]).unwrap()),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let res = compiled
        .call(
            &state,
            Request::post("/invoices/send")
                .with_header(header::AUTHORIZATION, "global")
                .with_body(serde_json::to_vec(&vec![1_u64]).unwrap()),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);

    let body_t1 = serde_json::json!({ "tenant_id": tenant(1), "name": "Alpha" });
    let body_t2 = serde_json::json!({ "tenant_id": tenant(2), "name": "Beta" });

    let res = compiled
        .call(
            &state,
            Request::post("/widgets")
                .with_header(header::AUTHORIZATION, "tenant1")
                .with_body(serde_json::to_vec(&body_t1).unwrap()),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);

    let res = compiled
        .call(
            &state,
            Request::post("/widgets")
                .with_header(header::AUTHORIZATION, "tenant1")
                .with_body(serde_json::to_vec(&body_t2).unwrap()),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let res = compiled
        .call(
            &state,
            Request::post("/widgets")
                .with_header(header::AUTHORIZATION, "global")
                .with_body(serde_json::to_vec(&body_t2).unwrap()),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);

    let empty_owner = serde_json::json!({ "owner": null });
    let res = compiled
        .call(
            &state,
            Request::post("/widgets/multi")
                .with_query("q=1")
                .with_header(header::AUTHORIZATION, "tenant1")
                .with_body(serde_json::to_vec(&empty_owner).unwrap()),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let res = compiled
        .call(
            &state,
            Request::post("/widgets/multi")
                .with_query("q=1")
                .with_header(header::AUTHORIZATION, "global")
                .with_body(serde_json::to_vec(&empty_owner).unwrap()),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED);
}

#[test]
fn tenant_auth_updates_query_route_metadata() {
    let mut meta = RouteMeta::default();
    <TenantAuth<ScopedSession> as QueryAuthorizer<AppState, Widget>>::update_meta(
        &mut meta,
        &appframe::db::QueryGraph::new(),
    );
    assert_eq!(meta.scoped_permissions, vec!["widget:read"]);
}
