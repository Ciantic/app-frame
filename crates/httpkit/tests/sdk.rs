use dbkit::Db;
use dbkit::DbDelete;
use dbkit::DbInsert;
use dbkit::DbMerge;
use dbkit::DbModel;
use dbkit::DbPatch;
use dbkit::DbQuery;
use dbkit::DbType;
use dbkit::QueryGraph;
use dbkit::Schema;
use dbkit::SchemaExpr;
use dbkit::SchemaField;
use dbkit::SchemaRegistry;
use httpkit::Auth;
use httpkit::Authenticator;
use httpkit::Router;
use httpkit::Session;
use httpkit::SessionAuth;
use httpkit::Stateful;
use httpkit::WithCtx;
use httpkit::authenticate;
use httpkit::delete_route;
use httpkit::http::Request;
use httpkit::http_route;
use httpkit::insert_route;
use httpkit::merge_route;
use httpkit::patch_route;
use httpkit::query_route;
use httpkit::sdk::ApiSpec;
use httpkit::sdk::ApiSpecError;
use httpkit::sdk::QueryTsExtension;
use httpkit::sdk::TsOptions;
use httpkit::sdk::zod;
use uuid::Uuid;

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    sqlx::Type,
    DbType,
)]
#[db(pgtype = "uuid")]
#[db(pgdefault = "uuidv7()")]
#[sqlx(transparent)]
struct ItemId(Uuid);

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
    DbQuery,
)]
#[db(table = "item")]
struct Item {
    #[db(primary_key)]
    #[db(pgdefault = inherit)]
    #[db(query_ops(eq, any))]
    id: ItemId,

    #[db(pgtype = "text")]
    #[db(query_ops(eq, ilike))]
    name: String,

    #[db(pgtype = "text")]
    #[serde(skip_serializing_if = "Option::is_none")]
    notes: Option<String>,

    #[db(pgtype = "bigint")]
    #[db(orderable)]
    rank: i64,

    #[db(version)]
    #[db(pgtype = "bigint")]
    #[db(pgdefault = "0")]
    version: i64,
}

#[derive(Clone, Stateful)]
struct TestState {
    db: Db,
}

#[derive(Clone, SessionAuth)]
struct DummySession;

impl Session for DummySession {
    type TenantId = Uuid;

    fn has_permission(&self, _permission: &httpkit::Permission<Self::TenantId>) -> bool {
        true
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
        Box<dyn std::future::Future<Output = httpkit::ApiResult<Self::Session>> + Send + 'a>,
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
