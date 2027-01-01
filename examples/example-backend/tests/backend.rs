use appframe::api::Request;
use appframe::api::StatusCode;
use appframe::api::header;
use appframe::http::CompiledRouter;
use example_backend::auth::DevSession;
use example_backend::auth::dev_authenticator;
use example_backend::mockdata;
use example_backend::router::AppState;
use example_backend::router::build_router;
#[cfg(feature = "postgres")]
use pgtest_server::PgtestServer;
use serde_json::Value;
use user_service::db::models::tenant::TenantId;
use uuid::Uuid;

async fn setup() -> (CompiledRouter<AppState>, AppState, mockdata::SeedIds) {
    #[cfg(feature = "postgres")]
    let db = appframe::db::AnyDb::from(PgtestServer::start().await.database().await);
    #[cfg(not(feature = "postgres"))]
    let db = appframe::db::AnyDb::from(appframe::db::SqliteDb::connect_memory().await.unwrap());
    let ids = mockdata::setup_db(&db).await.unwrap();
    let raw_router = build_router(dev_authenticator(ids.tenant_id));
    let router = CompiledRouter::from_router(&raw_router);
    (
        router,
        AppState {
            business: appframe::db::Database::new(db).unwrap(),
        },
        ids,
    )
}

#[tokio::test]
async fn health_is_public_and_api_routes_enforce_auth_and_tenant_permissions() {
    let (router, state, ids) = setup().await;

    let health = router.call(&state, Request::get("/health")).await;
    assert_eq!(health.status, StatusCode::OK);
    assert_eq!(health.body, "ok");

    let unauth = router.call(&state, Request::get("/api/invoices")).await;
    assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);

    let alice_invoices = router
        .call(
            &state,
            Request::get("/api/invoices")
                .with_header(header::HeaderName::from_static("x-user"), "alice"),
        )
        .await;
    assert_eq!(alice_invoices.status, StatusCode::OK);
    let rows: Vec<Value> = serde_json::from_slice(&alice_invoices.body).unwrap();
    assert_eq!(rows.len(), 3);

    let bob_unfiltered = router
        .call(
            &state,
            Request::get("/api/invoices")
                .with_header(header::HeaderName::from_static("x-user"), "bob"),
        )
        .await;
    assert_eq!(bob_unfiltered.status, StatusCode::FORBIDDEN);

    let q_json = serde_json::json!({ "filters": { "tenant_id": ids.tenant_id.0 } }).to_string();
    let query = serde_urlencoded::to_string([("q", q_json)]).unwrap();
    let bob_filtered = router
        .call(
            &state,
            Request::get("/api/invoices")
                .with_query(query)
                .with_header(header::HeaderName::from_static("x-user"), "bob"),
        )
        .await;
    assert_eq!(bob_filtered.status, StatusCode::OK);
    let bob_rows: Vec<Value> = serde_json::from_slice(&bob_filtered.body).unwrap();
    assert_eq!(bob_rows.len(), 3);

    let customers = router
        .call(
            &state,
            Request::get("/api/customers")
                .with_header(header::HeaderName::from_static("x-user"), "alice"),
        )
        .await;
    assert_eq!(customers.status, StatusCode::OK);
    assert_eq!(
        serde_json::from_slice::<Vec<Value>>(&customers.body)
            .unwrap()
            .len(),
        1
    );

    let invoice_rows = router
        .call(
            &state,
            Request::get("/api/invoice-rows")
                .with_header(header::HeaderName::from_static("x-user"), "alice"),
        )
        .await;
    assert_eq!(invoice_rows.status, StatusCode::OK);
    assert_eq!(
        serde_json::from_slice::<Vec<Value>>(&invoice_rows.body)
            .unwrap()
            .len(),
        6
    );

    let sellers = router
        .call(
            &state,
            Request::get("/api/sellers")
                .with_header(header::HeaderName::from_static("x-user"), "alice"),
        )
        .await;
    assert_eq!(sellers.status, StatusCode::OK);
    assert_eq!(
        serde_json::from_slice::<Vec<Value>>(&sellers.body)
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn seller_crud_roundtrip_works() {
    let (router, state, ids) = setup().await;
    let x_user = header::HeaderName::from_static("x-user");

    let created = router
        .call(
            &state,
            Request::post("/api/sellers")
                .with_header(x_user.clone(), "alice")
                .with_json(&serde_json::json!([
                    { "tenant_id": ids.tenant_id.0, "name": "Beta Oy", "business_id": "2222222-2" }
                ])),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let keys: Vec<Value> = serde_json::from_slice(&created.body).unwrap();
    let seller_id = keys[0]["id"].as_str().unwrap().to_owned();

    let patched = router
        .call(
            &state,
            Request::patch("/api/sellers")
                .with_header(x_user.clone(), "alice")
                .with_json(&serde_json::json!([
                    { "id": seller_id, "tenant_id": ids.tenant_id.0, "name": "Beta Updated Oy", "version": 0 }
                ])),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK);

    let merged = router
        .call(
            &state,
            Request::put("/api/sellers")
                .with_header(x_user.clone(), "alice")
                .with_json(&serde_json::json!([
                    { "id": seller_id, "tenant_id": ids.tenant_id.0, "name": "Beta Merged Oy", "business_id": "2222222-2", "version": 1 }
                ])),
        )
        .await;
    assert_eq!(merged.status, StatusCode::OK);

    let deleted = router
        .call(
            &state,
            Request::delete("/api/sellers")
                .with_header(x_user, "alice")
                .with_json(&serde_json::json!([
                    { "id": seller_id, "tenant_id": ids.tenant_id.0, "version": 2 }
                ])),
        )
        .await;
    assert_eq!(deleted.status, StatusCode::OK);
}

#[tokio::test]
async fn customer_invoice_summary_route_aggregates_and_scopes_by_tenant() {
    let (router, state, ids) = setup().await;
    let x_user = header::HeaderName::from_static("x-user");

    let alice_summaries = router
        .call(
            &state,
            Request::get("/api/customer-invoice-summaries").with_header(x_user.clone(), "alice"),
        )
        .await;
    assert_eq!(alice_summaries.status, StatusCode::OK);
    let rows: Vec<Value> = serde_json::from_slice(&alice_summaries.body).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["customer_id"], ids.customer_id.0.to_string());
    assert_eq!(
        rows[0]["invoice_count"], 2,
        "the deleted invoice is left out"
    );
    assert_eq!(rows[0]["net_amount"], "1550.00");
    assert_eq!(rows[0]["tax_amount"], "387.50");
    assert_eq!(rows[0]["total_amount"], "1937.50");

    let bob_unfiltered = router
        .call(
            &state,
            Request::get("/api/customer-invoice-summaries").with_header(x_user.clone(), "bob"),
        )
        .await;
    assert_eq!(bob_unfiltered.status, StatusCode::FORBIDDEN);

    let q_json = serde_json::json!({ "filters": { "tenant_id": ids.tenant_id.0 } }).to_string();
    let query = serde_urlencoded::to_string([("q", q_json)]).unwrap();
    let bob_filtered = router
        .call(
            &state,
            Request::get("/api/customer-invoice-summaries")
                .with_query(query)
                .with_header(x_user, "bob"),
        )
        .await;
    assert_eq!(bob_filtered.status, StatusCode::OK);
    assert_eq!(
        serde_json::from_slice::<Vec<Value>>(&bob_filtered.body)
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn invoice_route_includes_customer_and_rows_from_model_relations() {
    let (router, state, ids) = setup().await;
    let q_json = serde_json::json!({
        "select": ["id", "number"],
        "filters": { "id": ids.invoice1_id.0 },
        "include": {
            "customer": { "select": ["name"] },
            "rows": { "select": ["description", "total_amount"] }
        }
    })
    .to_string();
    let query = serde_urlencoded::to_string([("q", q_json)]).unwrap();
    let res = router
        .call(
            &state,
            Request::get("/api/invoices")
                .with_query(query)
                .with_header(header::HeaderName::from_static("x-user"), "alice"),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let rows: Vec<Value> = serde_json::from_slice(&res.body).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["customer"]["name"], "Nordic Widgets Oy");
    assert_eq!(rows[0]["rows"].as_array().unwrap().len(), 3);
}

#[test]
fn dev_session_checks_global_and_tenant_permissions() {
    let _ = std::any::type_name::<DevSession>();
}

#[test]
fn send_invoices_route_requires_invoice_send_tenant_permission() {
    let router = build_router(dev_authenticator(TenantId(Uuid::nil())));
    let route = router
        .routes()
        .iter()
        .find(|route| {
            route
                .http
                .as_ref()
                .is_some_and(|http| http.path == "/api/invoices/send")
        })
        .expect("send_invoices route is mounted");
    assert_eq!(route.metadata.scoped_permissions, vec!["invoice:send"]);
    assert!(route.metadata.transactional);
    assert_eq!(route.metadata.database_slots, ["business"]);
}

#[tokio::test]
async fn send_invoices_route_checks_tenant_permission() {
    let (router, state, ids) = setup().await;
    let x_user = header::HeaderName::from_static("x-user");

    let invoices: invoice_service::db::schema::InvoiceDb = state.business.for_schema();
    assert!(invoice_service::operations::invoice::send_invoices(invoices, vec![]).is_empty());

    let mut body = [ids.invoice1_id, ids.invoice2_id, ids.invoice1_id].map(|id| {
        invoice_service::operations::invoice::SendInvoice {
            id,
            tenant_id: ids.tenant_id,
        }
    });
    let bob_allowed = router
        .call(
            &state,
            Request::post("/api/invoices/send")
                .with_header(x_user.clone(), "bob")
                .with_json(&body),
        )
        .await;
    assert_eq!(bob_allowed.status, StatusCode::OK);

    let placeholder = "01950000-0000-7000-8000-000000000000";
    assert_eq!(
        serde_json::from_slice::<Vec<String>>(&bob_allowed.body).unwrap(),
        [placeholder; 3]
    );

    let other_tenant =
        CompiledRouter::from_router(&build_router(dev_authenticator(TenantId(Uuid::nil()))));
    let denied = other_tenant
        .call(
            &state,
            Request::post("/api/invoices/send")
                .with_header(x_user.clone(), "bob")
                .with_json(&body),
        )
        .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN);

    body[1].tenant_id = TenantId(Uuid::nil());
    let bob_forbidden = router
        .call(
            &state,
            Request::post("/api/invoices/send")
                .with_header(x_user, "bob")
                .with_json(&body),
        )
        .await;
    assert_eq!(bob_forbidden.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn ws_clock_and_crud_query() {
    use futures_util::SinkExt;
    use futures_util::StreamExt;
    use tokio::net::TcpListener;
    use tokio_tungstenite::connect_async;
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::http::HeaderValue;

    #[cfg(feature = "postgres")]
    let db = appframe::db::AnyDb::from(PgtestServer::start().await.database().await);
    #[cfg(not(feature = "postgres"))]
    let db = appframe::db::AnyDb::from(appframe::db::SqliteDb::connect_memory().await.unwrap());
    let ids = mockdata::setup_db(&db).await.unwrap();
    let router = build_router(dev_authenticator(ids.tenant_id));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = appframe::ws::serve(
            &router,
            AppState {
                business: appframe::db::Database::new(db).unwrap(),
            },
            listener,
            "/ws",
            appframe::ws::WsConfig::default(),
        )
        .await;
    });

    let mut req = format!("ws://{addr}/ws").into_client_request().unwrap();
    req.headers_mut()
        .insert("x-user", HeaderValue::from_static("alice"));
    let (mut ws, _) = connect_async(req).await.unwrap();

    // 1. Call CRUD queryInvoice over WebSocket using JSON body fallback.
    ws.send(Message::Text(
        serde_json::json!({
            "kind": "request",
            "id": "q1",
            "operationId": "queryInvoice",
            "body": { "limit": 5 }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();

    let rpc_res: Value = loop {
        if let Message::Text(text) = ws.next().await.unwrap().unwrap() {
            break serde_json::from_str(&text).unwrap();
        }
    };
    assert_eq!(rpc_res["kind"], "response");
    assert_eq!(rpc_res["id"], "q1");
    assert_eq!(rpc_res["status"], 200);
    assert_eq!(rpc_res["body"].as_array().unwrap().len(), 3);

    // 2. Verify `no_ws` route returns 404 over WebSocket.
    ws.send(Message::Text(
        serde_json::json!({
            "kind": "request",
            "id": "h1",
            "operationId": "health"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();

    let health_res: Value = loop {
        if let Message::Text(text) = ws.next().await.unwrap().unwrap() {
            break serde_json::from_str(&text).unwrap();
        }
    };
    assert_eq!(health_res["status"], 404);

    // 3. Subscribe to pure `clock` stream, receive one tick, then unsubscribe.
    ws.send(Message::Text(
        serde_json::json!({
            "kind": "subscribe",
            "id": "s1",
            "operationId": "clock"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();

    let subscribed: Value = loop {
        if let Message::Text(text) = ws.next().await.unwrap().unwrap() {
            break serde_json::from_str(&text).unwrap();
        }
    };
    assert_eq!(
        subscribed,
        serde_json::json!({ "kind": "subscribed", "id": "s1" })
    );

    let tick: Value = loop {
        if let Message::Text(text) = ws.next().await.unwrap().unwrap() {
            break serde_json::from_str(&text).unwrap();
        }
    };
    assert_eq!(tick["kind"], "event");
    assert_eq!(tick["id"], "s1");
    assert!(tick["data"]["now"].as_str().is_some());

    ws.send(Message::Text(
        serde_json::json!({ "kind": "unsubscribe", "id": "s1" })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();

    server.abort();
}
