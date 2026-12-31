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
use appframe::payload;
use appframe::state::Auth;
use appframe::state::Stateful;
use appframe::state::WithCtx;
use serde::Deserialize;
use user_service::OwnerTenantIds;
use user_service::db::models::tenant::TenantId;
use user_service::db::models::user::UserId;
use user_service::global_permission;
use user_service::permissions::GuardScope;
use user_service::permissions::Permission;
use user_service::permissions::TenantScope;
use user_service::permissions::TenantSession;
use user_service::permissions::TenantUserAuth;
use user_service::permissions::authorize_query;
use user_service::permissions::authorize_rows;
use user_service::permissions::tenant_scope;
use user_service::tenant_permission;
use uuid::Uuid;

#[payload]
#[derive(Copy, sqlx::Type, appframe::db::DbCodec)]
#[sqlx(transparent)]
pub struct WidgetId(pub Uuid);

#[payload(skip(PartialEq))]
#[derive(DbModel, appframe::db::DbQuery)]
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
            Permission::User { .. } | Permission::TenantUser { .. } => false,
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
        GuardScope::Tenant,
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
            GuardScope::Tenant,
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
        GuardScope::Tenant,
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
        GuardScope::Tenant,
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
            GuardScope::Tenant,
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
            GuardScope::Tenant,
            "widget",
            "update",
        )
        .is_ok()
    );
}

#[payload(skip(PartialEq))]
#[derive(sqlx::FromRow, appframe::db::DbModel, appframe::db::DbQuery)]
#[db(table = "gadget")]
#[db(query_permission("gadget:custom_read"))]
struct Gadget {
    #[db(primary_key, pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    #[db(query_ops(eq))]
    id: Uuid,

    #[db(pgtype = "uuid")]
    #[db(sqlite_type = "text")]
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
            Permission::User { .. } | Permission::TenantUser { .. } => false,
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
        GuardScope::Tenant,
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
            GuardScope::Tenant,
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
    type Session = TenantUserAuth<ScopedSession>;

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
            Ok(TenantUserAuth(session))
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

type RequestState = WithCtx<Auth<TenantUserAuth<ScopedSession>>, AppState>;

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
fn tenant_user_auth_updates_query_route_metadata() {
    let mut meta = RouteMeta::default();
    <TenantUserAuth<ScopedSession> as QueryAuthorizer<AppState, Widget>>::update_meta(
        &mut meta,
        &appframe::db::QueryGraph::new(),
    );
    assert_eq!(meta.scoped_permissions, vec!["widget:read"]);
}

fn user(n: u128) -> UserId {
    UserId(Uuid::from_u128(n))
}

#[payload(skip(PartialEq))]
#[derive(DbModel, appframe::db::DbQuery)]
#[db(table = "user_pref")]
struct UserPref {
    #[db(primary_key, pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,
    #[db(write_guard, query_ops(eq, any))]
    user_id: UserId,
}

#[payload(skip(PartialEq))]
#[derive(DbModel, appframe::db::DbQuery)]
#[db(table = "personal_note")]
struct PersonalNote {
    #[db(primary_key, pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,
    #[db(write_guard, query_ops(eq, any))]
    tenant_id: TenantId,
    #[db(write_guard, query_ops(eq, any))]
    user_id: UserId,
}

#[payload(skip(PartialEq))]
#[derive(DbModel, appframe::db::DbQuery)]
#[db(table = "unsupported_guard")]
struct UnsupportedGuard {
    #[db(primary_key, pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,
    #[db(write_guard, pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    org_id: Uuid,
}

struct FullSession {
    global: bool,
    tenants: Vec<TenantId>,
    users: Vec<UserId>,
    tenant_users: Vec<(TenantId, UserId)>,
}

impl TenantSession for FullSession {
    fn has_permission(&self, permission: &Permission<'_>) -> bool {
        match permission {
            Permission::Global { .. } => self.global,
            Permission::Tenant { tenant_id, .. } => self.global || self.tenants.contains(tenant_id),
            Permission::User { user_id, .. } => self.global || self.users.contains(user_id),
            Permission::TenantUser {
                tenant_id, user_id, ..
            } => {
                self.global
                    || self.tenants.contains(tenant_id)
                    || self.tenant_users.contains(&(*tenant_id, *user_id))
            }
        }
    }
}

struct CompositeRow {
    tenant_id: Option<TenantId>,
    user_id: Option<UserId>,
}

impl WriteGuardRow for CompositeRow {
    fn write_guard(&self, column: &str) -> Option<&dyn Bind> {
        match column {
            "tenant_id" => self.tenant_id.as_ref().map(|v| v as &dyn Bind),
            "user_id" => self.user_id.as_ref().map(|v| v as &dyn Bind),
            _ => None,
        }
    }
}

#[test]
fn user_only_guard_checks_user_or_global_permission() {
    assert_eq!(
        GuardScope::from_model::<UserPref>().unwrap(),
        GuardScope::User
    );

    let own = FullSession {
        global: false,
        tenants: vec![],
        users: vec![user(1)],
        tenant_users: vec![],
    };

    let q_own = UserPref::query().filters([UserPref::columns().user_id.eq(user(1))]);
    let q_other = UserPref::query().filters([UserPref::columns().user_id.eq(user(2))]);
    let q_all = UserPref::query();
    let graph = appframe::db::QueryGraph::new();

    assert!(authorize_query(&own, &q_own, &graph, GuardScope::User, "user_pref", "read").is_ok());
    assert!(matches!(
        authorize_query(
            &own,
            &q_other,
            &graph,
            GuardScope::User,
            "user_pref",
            "read"
        ),
        Err(ApiError::Forbidden)
    ));
    assert!(matches!(
        authorize_query(&own, &q_all, &graph, GuardScope::User, "user_pref", "read"),
        Err(ApiError::Forbidden)
    ));

    assert!(
        authorize_rows(
            &own,
            &[CompositeRow {
                tenant_id: None,
                user_id: Some(user(1)),
            }],
            GuardScope::User,
            "user_pref",
            "patch",
        )
        .is_ok()
    );
    assert!(matches!(
        authorize_rows(
            &own,
            &[CompositeRow {
                tenant_id: None,
                user_id: None,
            }],
            GuardScope::User,
            "user_pref",
            "patch",
        ),
        Err(ApiError::Forbidden)
    ));
}

#[test]
fn tenant_user_guard_enforces_all_four_combinations() {
    assert_eq!(
        GuardScope::from_model::<PersonalNote>().unwrap(),
        GuardScope::TenantUser
    );

    let member = FullSession {
        global: false,
        tenants: vec![],
        users: vec![],
        tenant_users: vec![(tenant(1), user(1))],
    };
    let tenant_admin = FullSession {
        global: false,
        tenants: vec![tenant(1)],
        users: vec![],
        tenant_users: vec![],
    };

    let own_row = [CompositeRow {
        tenant_id: Some(tenant(1)),
        user_id: Some(user(1)),
    }];
    let tenant_wide_row = [CompositeRow {
        tenant_id: Some(tenant(1)),
        user_id: None,
    }];
    let user_wide_row = [CompositeRow {
        tenant_id: None,
        user_id: Some(user(1)),
    }];
    let global_row = [CompositeRow {
        tenant_id: None,
        user_id: None,
    }];

    assert!(authorize_rows(&member, &own_row, GuardScope::TenantUser, "note", "patch").is_ok());
    assert!(matches!(
        authorize_rows(
            &member,
            &tenant_wide_row,
            GuardScope::TenantUser,
            "note",
            "patch"
        ),
        Err(ApiError::Forbidden)
    ));
    assert!(matches!(
        authorize_rows(
            &member,
            &user_wide_row,
            GuardScope::TenantUser,
            "note",
            "patch"
        ),
        Err(ApiError::Forbidden)
    ));
    assert!(matches!(
        authorize_rows(
            &member,
            &global_row,
            GuardScope::TenantUser,
            "note",
            "patch"
        ),
        Err(ApiError::Forbidden)
    ));

    assert!(
        authorize_rows(
            &tenant_admin,
            &own_row,
            GuardScope::TenantUser,
            "note",
            "patch"
        )
        .is_ok()
    );
    assert!(
        authorize_rows(
            &tenant_admin,
            &tenant_wide_row,
            GuardScope::TenantUser,
            "note",
            "patch"
        )
        .is_ok()
    );
    assert!(matches!(
        authorize_rows(
            &tenant_admin,
            &global_row,
            GuardScope::TenantUser,
            "note",
            "patch"
        ),
        Err(ApiError::Forbidden)
    ));
}

#[test]
#[should_panic(expected = "TenantUserAuth does not support write_guards")]
fn unsupported_write_guard_panics_on_update_meta() {
    assert!(GuardScope::from_model::<UnsupportedGuard>().is_err());
    let mut meta = RouteMeta::default();
    <TenantUserAuth<ScopedSession> as QueryAuthorizer<AppState, UnsupportedGuard>>::update_meta(
        &mut meta,
        &appframe::db::QueryGraph::new(),
    );
}

#[payload(skip(PartialEq))]
#[derive(
    DbModel,
    appframe::db::DbInsert,
    appframe::db::DbPatch,
    appframe::db::DbMerge,
    appframe::db::DbDelete,
)]
#[db(table = "hybrid_resource")]
struct HybridResource {
    #[db(primary_key, pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,
    #[db(write_guard)]
    #[serde(skip_serializing_if = "Option::is_none")]
    tenant_id: Option<TenantId>,
    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    name: String,
}

#[test]
fn nullable_tenant_write_guard_authorizes_scoped_and_global_rows() {
    assert_eq!(
        GuardScope::from_model::<HybridResource>().unwrap(),
        GuardScope::Tenant
    );

    let tenant_only = FullSession {
        global: false,
        tenants: vec![tenant(1)],
        users: vec![],
        tenant_users: vec![],
    };
    let global_admin = FullSession {
        global: true,
        tenants: vec![],
        users: vec![],
        tenant_users: vec![],
    };

    let row_id = Uuid::from_u128(1);
    let scoped_insert = [HybridResourceInsert::new(row_id, "a").set_tenant_id(tenant(1))];
    let global_insert = [HybridResourceInsert::new(row_id, "a")];
    assert!(
        authorize_rows(
            &tenant_only,
            &scoped_insert,
            GuardScope::Tenant,
            "hybrid_resource",
            "create"
        )
        .is_ok()
    );
    assert!(matches!(
        authorize_rows(
            &tenant_only,
            &global_insert,
            GuardScope::Tenant,
            "hybrid_resource",
            "create"
        ),
        Err(ApiError::Forbidden)
    ));
    assert!(
        authorize_rows(
            &global_admin,
            &global_insert,
            GuardScope::Tenant,
            "hybrid_resource",
            "create"
        )
        .is_ok()
    );

    let scoped_merge = [HybridResourceMerge {
        id: row_id,
        tenant_id: Some(tenant(1)),
        name: "a".to_owned(),
    }];
    let global_merge = [HybridResourceMerge {
        id: row_id,
        tenant_id: None,
        name: "a".to_owned(),
    }];
    assert!(
        authorize_rows(
            &tenant_only,
            &scoped_merge,
            GuardScope::Tenant,
            "hybrid_resource",
            "merge"
        )
        .is_ok()
    );
    assert!(matches!(
        authorize_rows(
            &tenant_only,
            &global_merge,
            GuardScope::Tenant,
            "hybrid_resource",
            "merge"
        ),
        Err(ApiError::Forbidden)
    ));
    assert!(
        authorize_rows(
            &global_admin,
            &global_merge,
            GuardScope::Tenant,
            "hybrid_resource",
            "merge"
        )
        .is_ok()
    );

    let scoped_patch = [HybridResourcePatch::new(row_id)
        .set_tenant_id(tenant(1))
        .set_name("b")];
    let global_patch = [HybridResourcePatch::new(row_id).set_name("b")];
    assert!(
        authorize_rows(
            &tenant_only,
            &scoped_patch,
            GuardScope::Tenant,
            "hybrid_resource",
            "patch"
        )
        .is_ok()
    );
    assert!(matches!(
        authorize_rows(
            &tenant_only,
            &global_patch,
            GuardScope::Tenant,
            "hybrid_resource",
            "patch"
        ),
        Err(ApiError::Forbidden)
    ));

    let scoped_delete = [HybridResourceDelete {
        id: row_id,
        tenant_id: Some(tenant(1)),
    }];
    let global_delete = [HybridResourceDelete {
        id: row_id,
        tenant_id: None,
    }];
    assert!(
        authorize_rows(
            &tenant_only,
            &scoped_delete,
            GuardScope::Tenant,
            "hybrid_resource",
            "delete"
        )
        .is_ok()
    );
    assert!(matches!(
        authorize_rows(
            &tenant_only,
            &global_delete,
            GuardScope::Tenant,
            "hybrid_resource",
            "delete"
        ),
        Err(ApiError::Forbidden)
    ));
}
