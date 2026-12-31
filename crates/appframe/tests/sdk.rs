use appframe::api::ApiResult;
use appframe::api::Authenticator;
use appframe::api::BoxFuture;
use appframe::api::Request;
use appframe::api::RouteMeta;
use appframe::api::Router;
use appframe::api::authenticate;
use appframe::api::http_route;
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
use appframe::crud::query_route;
use appframe::db::AnyDb;
use appframe::db::DbDelete;
use appframe::db::DbInsert;
use appframe::db::DbMerge;
use appframe::db::DbModel;
use appframe::db::DbPatch;
use appframe::db::DbQuery;
use appframe::db::DbType;
use appframe::db::QueryGraph;
use appframe::payload;
use appframe::schema::Schema;
use appframe::schema::SchemaExpr;
use appframe::schema::SchemaField;
use appframe::schema::SchemaRegistry;
use appframe::sdk::ApiSpec;
use appframe::sdk::ApiSpecError;
use appframe::sdk::QueryTsExtension;
use appframe::sdk::TsOptions;
use appframe::sdk::zod;
use appframe::state::Auth;
use appframe::state::Stateful;
use appframe::state::WithCtx;
use uuid::Uuid;

#[payload]
#[derive(Copy, Hash, sqlx::Type, DbType)]
#[db(pgtype = "uuid")]
#[db(sqlite_type = "text")]
#[db(pgdefault = "uuidv7()")]
#[db(sqlite_default = appframe::db::SQLITE_UUIDV7_EXPR)]
#[sqlx(transparent)]
struct ItemId(Uuid);

#[payload(skip(PartialEq))]
#[derive(sqlx::FromRow, DbModel, DbInsert, DbPatch, DbMerge, DbDelete, DbQuery)]
#[db(table = "item")]
struct Item {
    #[db(primary_key)]
    #[db(pgdefault = inherit)]
    #[db(query_ops(eq, any))]
    id: ItemId,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    #[db(query_ops(eq, ilike))]
    name: String,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    notes: Option<String>,

    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    #[db(orderable)]
    rank: i64,

    #[db(version)]
    #[db(pgtype = "bigint")]
    #[db(sqlite_type = "integer")]
    #[db(pgdefault = "0")]
    #[db(sqlite_default = "0")]
    version: i64,
}

#[derive(Clone, Stateful)]
struct TestState {
    #[state(db)]
    db: AnyDb,
}

#[derive(Clone)]
struct DummySession;

impl<S: Sync> QueryAuthorizer<S, Item> for DummySession {
    fn authorize<'a>(
        &'a self,
        _s: &'a S,
        _c: QueryAuthContext<'a, Item>,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async { Ok(()) })
    }

    fn update_meta(meta: &mut RouteMeta, _graph: &QueryGraph) {
        meta.add_permission("item:read".to_owned());
    }
}

impl<S: Sync> InsertAuthorizer<S, Item> for DummySession {
    fn authorize<'a>(
        &'a self,
        _s: &'a S,
        _e: &'a [<Item as appframe::db::Insertable>::Insert],
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async { Ok(()) })
    }

    fn update_meta(meta: &mut RouteMeta) {
        meta.add_permission("item:create".to_owned());
    }
}

impl<S: Sync> PatchAuthorizer<S, Item> for DummySession {
    fn authorize<'a>(
        &'a self,
        _s: &'a S,
        _e: &'a [<Item as appframe::db::Patchable>::Patch],
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async { Ok(()) })
    }

    fn update_meta(meta: &mut RouteMeta) {
        meta.add_permission("item:patch".to_owned());
    }
}

impl<S: Sync> MergeAuthorizer<S, Item> for DummySession {
    fn authorize<'a>(
        &'a self,
        _s: &'a S,
        _e: &'a [<Item as appframe::db::Mergeable>::Merge],
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async { Ok(()) })
    }

    fn update_meta(meta: &mut RouteMeta) {
        meta.add_permission("item:merge".to_owned());
    }
}

impl<S: Sync> DeleteAuthorizer<S, Item> for DummySession {
    fn authorize<'a>(
        &'a self,
        _s: &'a S,
        _e: &'a [<Item as appframe::db::Deletable>::DeleteKey],
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async { Ok(()) })
    }

    fn update_meta(meta: &mut RouteMeta) {
        meta.add_permission("item:delete".to_owned());
    }
}

#[derive(Clone)]
struct DummyAuth;

impl Authenticator<TestState> for DummyAuth {
    type Session = DummySession;

    fn authenticate<'a>(
        &'a self,
        _state: &'a TestState,
        _req: &'a Request,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = appframe::api::ApiResult<Self::Session>> + Send + 'a>,
    > {
        Box::pin(async { Ok(DummySession) })
    }
}

#[http_route(text, get, "/health", not_batchable)]
fn health() -> &'static str {
    "ok"
}

#[test]
fn sdk_extracts_routes_and_emits_ts_files() {
    let graph = QueryGraph::new().add_model::<Item>();
    let router: Router<TestState> = Router::<WithCtx<Auth<DummySession>, TestState>>::new()
        .add_route(query_route::<Item>("/api/items").graph(graph))
        .add_route(insert_route::<Item>("/api/items"))
        .add_route(patch_route::<Item>("/api/items"))
        .add_route(merge_route::<Item>("/api/items"))
        .add_route(delete_route::<Item>("/api/items"))
        .with_middleware(authenticate(DummyAuth))
        .add_route(health::route());

    let spec = ApiSpec::from_router(&router).expect("spec extraction");
    assert_eq!(spec.routes.len(), 6);

    let files = spec.emit_ts(&TsOptions::default(), &[&QueryTsExtension]);
    assert!(
        files
            .types_ts
            .contains("export type ItemId = string & $brand<\"ItemId\">;")
    );
    assert!(files.types_ts.contains("export type ItemQuery = {"));
    assert!(files.types_ts.contains("order_by?: ItemOrderBy[] | null;"));
    assert!(files.types_ts.contains("export type ItemFields = {"));
    assert!(
        files
            .schemas_ts
            .contains("export const ItemIdSchema = z.uuidv7().brand<\"ItemId\">()")
    );
    assert!(
        files
            .schemas_ts
            .contains("export const ItemFieldSchemas = {")
    );
    assert!(files.operations_ts.contains(
        "export function queryItem<const TSelect extends ItemQuery[\"select\"] = undefined>("
    ));
    assert!(files.operations_ts.contains("export function insertItem("));
    assert!(files.operations_ts.contains("export function health("));
    assert!(
        files
            .index_ts
            .contains("export * from \"./operations.ts\";")
    );
}

#[test]
fn duplicate_operation_id_is_rejected() {
    let router: Router<TestState> = Router::<TestState>::new()
        .add_route(health::route())
        .add_route(health::route());

    let err = ApiSpec::from_router(&router).unwrap_err();
    assert!(matches!(err, ApiSpecError::DuplicateOperationId { .. }));
}

#[test]
fn cyclic_schemas_use_lazy_zod_type_annotation() {
    let mut reg = SchemaRegistry::empty();
    let node = SchemaExpr::named(
        "TreeNode",
        SchemaExpr::obj(
            vec![
                SchemaField::new("value", SchemaExpr::String, false),
                SchemaField::new(
                    "children",
                    SchemaExpr::array(SchemaExpr::recursive_ref("TreeNode")),
                    true,
                ),
            ],
            None,
        ),
        None,
    );
    reg.register(&node).unwrap();
    reg.validate_refs().unwrap();

    let out = zod::emit_schemas_module(&zod::EmitOptions::default(), "./types.ts", &reg, &[]);
    assert!(out.contains("export const TreeNodeSchema: z.ZodType<TreeNode, unknown> = z.object({"));
    assert!(out.contains("z.lazy(() => TreeNodeSchema)"));
}

#[test]
fn non_nullable_patch_fields_reject_null_in_schema() {
    let expr = ItemPatch::schema();
    let rendered = zod::render(&expr, zod::TimestampTarget::Date);
    assert!(rendered.contains("name: z.exactOptional(z.string()),"));
    assert!(rendered.contains("notes: z.exactOptional(z.string().nullable()),"));
}

#[derive(
    Debug,
    Clone,
    serde::Serialize,
    serde::Deserialize,
    sqlx::FromRow,
    DbModel,
    DbInsert,
    DbPatch,
    DbMerge,
    DbDelete,
    appframe::schema::Schema,
)]
#[db(table = "guarded_device")]
struct GuardedDevice {
    #[db(primary_key, pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    id: Uuid,

    #[db(write_guard, pgtype = "uuid")]
    #[db(sqlite_type = "text")]
    #[serde(skip_serializing_if = "Option::is_none")]
    space_id: Option<Uuid>,

    #[db(pgtype = "text")]
    #[db(sqlite_type = "text")]
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

#[test]
fn nullable_write_guard_schemas_are_optional_non_null_across_mutations() {
    for expr in [
        GuardedDeviceInsert::schema(),
        GuardedDevicePatch::schema(),
        GuardedDeviceMerge::schema(),
        GuardedDeviceDelete::schema(),
    ] {
        let z = zod::render(&expr, zod::TimestampTarget::Date);
        let ts = appframe::sdk::render_ts_type(expr.unwrap_nominal(), zod::TimestampTarget::Date);
        assert!(z.contains("space_id: z.exactOptional(z.uuid()),"), "{z}");
        assert!(ts.contains("space_id?: string;"), "{ts}");
        assert!(!ts.contains("space_id?: string | null;"), "{ts}");
    }

    let patch_z = zod::render(&GuardedDevicePatch::schema(), zod::TimestampTarget::Date);
    assert!(
        patch_z.contains("note: z.exactOptional(z.string().nullable()),"),
        "{patch_z}"
    );
}

#[appframe::api::http_route(text, get, "/ping-http-only", no_ws)]
fn ping_http_only() -> &'static str {
    "pong"
}

#[appframe::api::ws_route("tickEvents", event = String)]
async fn tick_events() -> impl futures_core::Stream<Item = String> + Send + 'static {
    struct Empty;
    impl futures_core::Stream for Empty {
        type Item = String;

        fn poll_next(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Self::Item>> {
            std::task::Poll::Ready(None)
        }
    }
    Empty
}

#[test]
fn emit_ts_includes_ws_rpc_and_stream_operations() {
    let router = Router::<()>::new()
        .add_route(ping_http_only::route())
        .add_route(tick_events::route());
    let files = appframe::sdk::emit_ts(&router, &appframe::sdk::TsOptions::default(), &[]).unwrap();

    assert!(files.operations_ts.contains("type HttpOperation"));
    assert!(files.operations_ts.contains("type StreamOperation"));
    assert!(files.operations_ts.contains("wsRpc: false,"));
    assert!(files.operations_ts.contains("export function tickEvents("));
    assert!(files.operations_ts.contains("kind: \"stream\","));
    assert!(files.operations_ts.contains("streamKind: \"server_push\","));
}
