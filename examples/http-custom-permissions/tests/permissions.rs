use appframe::api::HeaderName;
use appframe::api::Request;
use appframe::api::StatusCode;
use appframe::db::AnyDb;
use appframe::db::Db;
#[cfg(feature = "sqlite")]
use appframe::db::SqliteDb;
use appframe::http::CompiledRouter;
use http_custom_permissions::models::BuildingId;
use http_custom_permissions::models::EstateId;
use http_custom_permissions::router::AppState;
use http_custom_permissions::router::build_router;
use http_custom_permissions::schema::SCHEMA;
#[cfg(feature = "postgres")]
use pgtest_server::PgtestServer;
use serde_json::Value;
use uuid::Uuid;

static X_USER_ID: HeaderName = HeaderName::from_static("x-user-id");

struct Fixture {
    user_a: Uuid,
    user_b: Uuid,
    estate_a: EstateId,
    estate_b: EstateId,
    estate_c: EstateId,
    building_a: BuildingId,
    building_b: BuildingId,
}

fn id(value: u128) -> Uuid {
    Uuid::from_u128(value)
}

#[cfg(feature = "postgres")]
async fn setup() -> (CompiledRouter<AppState>, AppState, Fixture) {
    setup_with(AnyDb::from(PgtestServer::start().await.database().await)).await
}

#[cfg(not(feature = "postgres"))]
use setup_sqlite as setup;

#[cfg(feature = "sqlite")]
async fn setup_sqlite() -> (CompiledRouter<AppState>, AppState, Fixture) {
    setup_with(SqliteDb::connect_memory().await.unwrap().into()).await
}

async fn setup_with(db: AnyDb) -> (CompiledRouter<AppState>, AppState, Fixture) {
    SCHEMA.apply(&db).await.unwrap();

    let fixture = Fixture {
        user_a: id(1),
        user_b: id(2),
        estate_a: EstateId(id(10)),
        estate_b: EstateId(id(11)),
        estate_c: EstateId(id(12)),
        building_a: BuildingId(id(100)),
        building_b: BuildingId(id(200)),
    };

    let ph = |n| {
        if db.dialect().is_sqlite() {
            "?".to_owned()
        } else {
            format!("${n}")
        }
    };

    for (estate, name) in [
        (fixture.estate_a, "Estate A"),
        (fixture.estate_b, "Estate B"),
        (fixture.estate_c, "Estate C"),
    ] {
        let mut args = appframe::db::DbArguments::for_dialect(db.dialect());
        appframe::db::DbCodec::bind_db(&estate.0, &mut args).unwrap();
        appframe::db::DbCodec::bind_db(&name.to_owned(), &mut args).unwrap();
        db.execute_with(
            format!(
                r#"insert into "estate" ("id", "name") values ({}, {})"#,
                ph(1),
                ph(2)
            ),
            args,
        )
        .await
        .unwrap();
    }

    for (building, estate, name) in [
        (fixture.building_a, fixture.estate_a, "Building A"),
        (fixture.building_b, fixture.estate_b, "Building B"),
    ] {
        let mut args = appframe::db::DbArguments::for_dialect(db.dialect());
        appframe::db::DbCodec::bind_db(&building.0, &mut args).unwrap();
        appframe::db::DbCodec::bind_db(&estate.0, &mut args).unwrap();
        appframe::db::DbCodec::bind_db(&name.to_owned(), &mut args).unwrap();
        db.execute_with(
            format!(
                r#"insert into "building" ("id", "estate_id", "name") values ({}, {}, {})"#,
                ph(1),
                ph(2),
                ph(3)
            ),
            args,
        )
        .await
        .unwrap();
    }

    let mut args = appframe::db::DbArguments::for_dialect(db.dialect());
    appframe::db::DbCodec::bind_db(&fixture.user_a, &mut args).unwrap();
    appframe::db::DbCodec::bind_db(&fixture.estate_a.0, &mut args).unwrap();
    db.execute_with(
        format!(
            r#"insert into "estate_member" ("user_id", "estate_id") values ({}, {})"#,
            ph(1),
            ph(2)
        ),
        args,
    )
    .await
    .unwrap();
    let mut args = appframe::db::DbArguments::for_dialect(db.dialect());
    appframe::db::DbCodec::bind_db(&fixture.user_a, &mut args).unwrap();
    appframe::db::DbCodec::bind_db(&fixture.estate_c.0, &mut args).unwrap();
    db.execute_with(
        format!(
            r#"insert into "estate_member" ("user_id", "estate_id") values ({}, {})"#,
            ph(1),
            ph(2)
        ),
        args,
    )
    .await
    .unwrap();
    let mut args = appframe::db::DbArguments::for_dialect(db.dialect());
    appframe::db::DbCodec::bind_db(&fixture.user_b, &mut args).unwrap();
    appframe::db::DbCodec::bind_db(&fixture.building_b.0, &mut args).unwrap();
    db.execute_with(
        format!(
            r#"insert into "building_member" ("user_id", "building_id") values ({}, {})"#,
            ph(1),
            ph(2)
        ),
        args,
    )
    .await
    .unwrap();

    let raw_router = build_router();
    let router = CompiledRouter::from_router(&raw_router);
    (router, AppState { db }, fixture)
}

fn with_user(req: Request, user: Uuid) -> Request {
    req.with_header(X_USER_ID.clone(), &user.to_string())
}

fn query_with_filter(column: &str, value: Uuid) -> String {
    let mut filters = serde_json::Map::new();
    filters.insert(column.to_owned(), serde_json::json!(value));
    let query = serde_json::json!({ "filters": filters }).to_string();
    serde_urlencoded::to_string([("q", query)]).unwrap()
}

#[tokio::test]
async fn unauthenticated_requests_are_rejected() {
    let (router, state, _) = setup().await;

    let response = router.call(&state, Request::get("/api/estates")).await;
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn custom_routes_do_not_declare_default_rbac_metadata() {
    let router = build_router();
    for route in router.routes() {
        assert!(route.metadata.require_auth);
        assert!(route.metadata.permissions.is_empty());
        assert!(route.metadata.scoped_permissions.is_empty());
    }
}

#[tokio::test]
async fn estate_queries_scope_to_memberships_and_reject_forbidden_filters() {
    let (router, state, fixture) = setup().await;

    let scoped_a = router
        .call(
            &state,
            with_user(Request::get("/api/estates"), fixture.user_a),
        )
        .await;
    assert_eq!(scoped_a.status, StatusCode::OK);
    let rows_a: Vec<Value> = serde_json::from_slice(&scoped_a.body).unwrap();
    assert_eq!(rows_a.len(), 2);

    let scoped_b = router
        .call(
            &state,
            with_user(Request::get("/api/estates"), fixture.user_b),
        )
        .await;
    assert_eq!(scoped_b.status, StatusCode::OK);
    let rows_b: Vec<Value> = serde_json::from_slice(&scoped_b.body).unwrap();
    assert!(rows_b.is_empty());

    let allowed = router
        .call(
            &state,
            with_user(
                Request::get("/api/estates")
                    .with_query(query_with_filter("id", fixture.estate_a.0)),
                fixture.user_a,
            ),
        )
        .await;
    assert_eq!(allowed.status, StatusCode::OK);
    let rows: Vec<Value> = serde_json::from_slice(&allowed.body).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["name"], "Estate A");

    let forbidden = router
        .call(
            &state,
            with_user(
                Request::get("/api/estates")
                    .with_query(query_with_filter("id", fixture.estate_b.0)),
                fixture.user_a,
            ),
        )
        .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn building_queries_scope_to_building_or_estate_memberships() {
    let (router, state, fixture) = setup().await;

    let scoped_a = router
        .call(
            &state,
            with_user(Request::get("/api/buildings"), fixture.user_a),
        )
        .await;
    assert_eq!(scoped_a.status, StatusCode::OK);
    let rows_a: Vec<Value> = serde_json::from_slice(&scoped_a.body).unwrap();
    assert_eq!(rows_a.len(), 1);
    assert_eq!(rows_a[0]["name"], "Building A");

    let scoped_b = router
        .call(
            &state,
            with_user(Request::get("/api/buildings"), fixture.user_b),
        )
        .await;
    assert_eq!(scoped_b.status, StatusCode::OK);
    let rows_b: Vec<Value> = serde_json::from_slice(&scoped_b.body).unwrap();
    assert_eq!(rows_b.len(), 1);
    assert_eq!(rows_b[0]["name"], "Building B");

    let allowed = router
        .call(
            &state,
            with_user(
                Request::get("/api/buildings")
                    .with_query(query_with_filter("estate_id", fixture.estate_a.0)),
                fixture.user_a,
            ),
        )
        .await;
    assert_eq!(allowed.status, StatusCode::OK);
    let rows: Vec<Value> = serde_json::from_slice(&allowed.body).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["name"], "Building A");

    let forbidden = router
        .call(
            &state,
            with_user(
                Request::get("/api/buildings")
                    .with_query(query_with_filter("estate_id", fixture.estate_b.0)),
                fixture.user_a,
            ),
        )
        .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn estate_writes_require_membership() {
    let (router, state, fixture) = setup().await;

    let created = router
        .call(
            &state,
            with_user(
                Request::post("/api/estates").with_json(&serde_json::json!([
                    { "id": id(13), "name": "Estate D" }
                ])),
                fixture.user_a,
            ),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED);

    let patched = router
        .call(
            &state,
            with_user(
                Request::patch("/api/estates").with_json(&serde_json::json!([
                    { "id": fixture.estate_a.0, "name": "Renamed" }
                ])),
                fixture.user_a,
            ),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK);

    let forbidden_patch = router
        .call(
            &state,
            with_user(
                Request::patch("/api/estates").with_json(&serde_json::json!([
                    { "id": fixture.estate_b.0, "name": "Renamed" }
                ])),
                fixture.user_a,
            ),
        )
        .await;
    assert_eq!(forbidden_patch.status, StatusCode::FORBIDDEN);

    let deleted = router
        .call(
            &state,
            with_user(
                Request::delete("/api/estates").with_json(&serde_json::json!([
                    { "id": fixture.estate_c.0 }
                ])),
                fixture.user_a,
            ),
        )
        .await;
    assert_eq!(deleted.status, StatusCode::OK);

    let forbidden_delete = router
        .call(
            &state,
            with_user(
                Request::delete("/api/estates").with_json(&serde_json::json!([
                    { "id": fixture.estate_b.0 }
                ])),
                fixture.user_a,
            ),
        )
        .await;
    assert_eq!(forbidden_delete.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn building_insert_requires_membership_in_the_target_estate() {
    let (router, state, fixture) = setup().await;

    let allowed = router
        .call(
            &state,
            with_user(
                Request::post("/api/buildings").with_json(&serde_json::json!([
                    {
                        "id": id(101),
                        "estate_id": fixture.estate_c.0,
                        "name": "Building C"
                    }
                ])),
                fixture.user_a,
            ),
        )
        .await;
    assert_eq!(allowed.status, StatusCode::CREATED);

    let forbidden = router
        .call(
            &state,
            with_user(
                Request::post("/api/buildings").with_json(&serde_json::json!([
                    {
                        "id": id(201),
                        "estate_id": fixture.estate_b.0,
                        "name": "Forbidden"
                    }
                ])),
                fixture.user_a,
            ),
        )
        .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn building_patch_requires_building_or_estate_membership() {
    let (router, state, fixture) = setup().await;

    let by_estate_member = router
        .call(
            &state,
            with_user(
                Request::patch("/api/buildings").with_json(&serde_json::json!([
                    { "id": fixture.building_a.0, "name": "Building A Renamed" }
                ])),
                fixture.user_a,
            ),
        )
        .await;
    assert_eq!(by_estate_member.status, StatusCode::OK);

    let by_building_member = router
        .call(
            &state,
            with_user(
                Request::patch("/api/buildings").with_json(&serde_json::json!([
                    { "id": fixture.building_b.0, "name": "Building B Renamed" }
                ])),
                fixture.user_b,
            ),
        )
        .await;
    assert_eq!(by_building_member.status, StatusCode::OK);

    let forbidden = router
        .call(
            &state,
            with_user(
                Request::patch("/api/buildings").with_json(&serde_json::json!([
                    { "id": fixture.building_b.0, "name": "Forbidden" }
                ])),
                fixture.user_a,
            ),
        )
        .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);

    let forbidden_move = router
        .call(
            &state,
            with_user(
                Request::patch("/api/buildings").with_json(&serde_json::json!([
                    { "id": fixture.building_b.0, "estate_id": fixture.estate_a.0 }
                ])),
                fixture.user_b,
            ),
        )
        .await;
    assert_eq!(forbidden_move.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn building_delete_requires_building_or_estate_membership() {
    let (router, state, fixture) = setup().await;
    check_building_delete(router, state, fixture).await;
}

async fn check_building_delete(
    router: CompiledRouter<AppState>,
    state: AppState,
    fixture: Fixture,
) {
    let forbidden = router
        .call(
            &state,
            with_user(
                Request::delete("/api/buildings").with_json(&serde_json::json!([
                    { "id": fixture.building_b.0 }
                ])),
                fixture.user_a,
            ),
        )
        .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);

    let allowed = router
        .call(
            &state,
            with_user(
                Request::delete("/api/buildings").with_json(&serde_json::json!([
                    { "id": fixture.building_b.0 }
                ])),
                fixture.user_b,
            ),
        )
        .await;
    assert_eq!(allowed.status, StatusCode::OK);
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_custom_permissions_end_to_end() {
    let (router, state, fixture) = setup_sqlite().await;

    let unauth = router.call(&state, Request::get("/api/estates")).await;
    assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);

    let estates_a = router
        .call(
            &state,
            with_user(Request::get("/api/estates"), fixture.user_a),
        )
        .await;
    assert_eq!(estates_a.status, StatusCode::OK);
    let rows_a: Vec<Value> = serde_json::from_slice(&estates_a.body).unwrap();
    assert_eq!(rows_a.len(), 2);

    let forbidden = router
        .call(
            &state,
            with_user(
                Request::get("/api/estates")
                    .with_query(query_with_filter("id", fixture.estate_b.0)),
                fixture.user_a,
            ),
        )
        .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);

    let buildings_b = router
        .call(
            &state,
            with_user(Request::get("/api/buildings"), fixture.user_b),
        )
        .await;
    assert_eq!(buildings_b.status, StatusCode::OK);
    let rows_b: Vec<Value> = serde_json::from_slice(&buildings_b.body).unwrap();
    assert_eq!(rows_b.len(), 1);
    assert_eq!(rows_b[0]["name"], "Building B");

    let created = router
        .call(
            &state,
            with_user(
                Request::post("/api/estates").with_json(&serde_json::json!([
                    { "id": id(13), "name": "Estate D" }
                ])),
                fixture.user_a,
            ),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED);

    let forbidden_insert = router
        .call(
            &state,
            with_user(
                Request::post("/api/buildings").with_json(&serde_json::json!([
                    { "id": id(201), "estate_id": fixture.estate_b.0, "name": "Forbidden" }
                ])),
                fixture.user_a,
            ),
        )
        .await;
    assert_eq!(forbidden_insert.status, StatusCode::FORBIDDEN);

    let patched = router
        .call(
            &state,
            with_user(
                Request::patch("/api/buildings").with_json(&serde_json::json!([
                    { "id": fixture.building_b.0, "name": "Building B Renamed" }
                ])),
                fixture.user_b,
            ),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK);

    let forbidden_move = router
        .call(
            &state,
            with_user(
                Request::patch("/api/buildings").with_json(&serde_json::json!([
                    { "id": fixture.building_b.0, "estate_id": fixture.estate_a.0 }
                ])),
                fixture.user_b,
            ),
        )
        .await;
    assert_eq!(forbidden_move.status, StatusCode::FORBIDDEN);

    check_building_delete(router, state, fixture).await;
}
