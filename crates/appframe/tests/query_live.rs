use appframe::db::Db;
use appframe::db::DbModel;
use appframe::db::DbQuery;
use appframe::db::Filter;
use appframe::db::Query;
use appframe::db::Selected;
use chrono::DateTime;
use chrono::Utc;
use pgtest_server::PgtestServer;
use sqlx::AssertSqlSafe;
use uuid::Uuid;

#[derive(DbModel, DbQuery, sqlx::FromRow)]
#[expect(
    dead_code,
    reason = "the fields exist only to derive the table metadata"
)]
#[db(table = "orders_live")]
struct OrderLive {
    #[db(primary_key, pgtype = "uuid", pgdefault = "uuidv7()")]
    #[db(query_ops(eq))]
    id: Uuid,

    #[db(pgtype = "varchar(20)")]
    #[db(query_ops(eq, any, not_any, ilike))]
    #[db(orderable)]
    status: String,

    #[db(pgtype = "int8")]
    #[db(query_ops(eq, gte, lt, between))]
    #[db(orderable)]
    total: i64,

    #[db(pgtype = "bool")]
    #[db(query_ops(eq))]
    vip: bool,

    #[db(pgtype = "text[]")]
    #[db(query_ops(contains, overlaps, contains_all, not_contains))]
    tags: Vec<String>,

    #[db(pgtype = "timestamptz")]
    #[db(query_ops(eq, neq))]
    deleted_at: Option<DateTime<Utc>>,
}

/// A model whose rows come from a query rather than a table.
#[derive(DbModel, DbQuery, sqlx::FromRow)]
#[db(subquery = "SELECT status, max(total) AS total FROM orders_live GROUP BY status")]
struct StatusTotal {
    #[db(pgtype = "varchar(20)")]
    #[db(query_ops(eq))]
    #[db(orderable)]
    status: String,

    #[db(pgtype = "int8")]
    #[db(query_ops(gte))]
    #[db(orderable)]
    total: i64,
}

const SCHEMA: &str = r#"
    create table "orders_live" (
        "id" uuid not null default uuidv7(),
        "status" varchar(20) not null,
        "total" int8 not null,
        "vip" bool not null default false,
        "tags" text[] not null default '{}',
        "deleted_at" timestamptz
    )
"#;

async fn database() -> Db {
    let db = Db::from(PgtestServer::start().await.database().await);

    sqlx::raw_sql(AssertSqlSafe(SCHEMA.to_owned()))
        .execute(&db)
        .await
        .unwrap();

    db
}

/// The rows the fixtures insert, in the order a test expects them back.
async fn seeded() -> Db {
    let db = database().await;

    let statements = [
        r#"insert into "orders_live" ("status", "total", "vip", "tags", "deleted_at") values
            ('open', 100, true, '{rust,sql}', null),
            ('open', 250, false, '{rust}', null),
            ('paid', 500, true, '{go}', now()),
            ('void', 500, false, '{}', null)"#,
    ];

    for statement in statements {
        sqlx::raw_sql(AssertSqlSafe(statement.to_owned()))
            .execute(&db)
            .await
            .unwrap();
    }

    db
}

/// Runs the query and returns the `total` of every row, in table order.
async fn totals(db: &Db, query: &Query<OrderLive>) -> Vec<i64> {
    query
        .build()
        .unwrap()
        .fetch_all(db)
        .await
        .unwrap()
        .iter()
        .map(|row| row.total)
        .collect()
}

fn c() -> OrderLiveColumns {
    OrderLive::columns()
}

#[tokio::test]
async fn a_filter_returns_the_expected_rows() {
    let db = seeded().await;

    let query =
        OrderLive::query().filters([c().status.any(["open", "paid"]), c().deleted_at.is_null()]);

    assert_eq!(totals(&db, &query).await, [100, 250]);
}

#[tokio::test]
async fn a_disjunction_is_not_flattened() {
    let db = seeded().await;

    let query = OrderLive::query().filters([
        c().vip.eq(true),
        Filter::or([c().total.lt(200), c().status.eq("void")]),
    ]);

    // Only the void row is both not a vip and `status = void`, so `total < 200` is the only way in.
    assert_eq!(totals(&db, &query).await, [100]);
}

#[tokio::test]
async fn a_list_length_does_not_change_the_statement() {
    let db = seeded().await;

    let two = OrderLive::query().filters([c().status.any(["open", "paid"])]);
    let fifty: Vec<String> = (0..50).map(|index| format!("status{index}")).collect();
    let many = OrderLive::query().filters([c().status.any(fifty)]);

    assert_eq!(
        two.render().unwrap().sql,
        many.render().unwrap().sql,
        "one statement shape, whatever the list holds"
    );
    // Both open rows and the paid one.
    assert_eq!(totals(&db, &two).await, [100, 250, 500]);
    assert!(totals(&db, &many).await.is_empty());
}

#[tokio::test]
async fn paging_binds_its_parameters() {
    let db = seeded().await;

    let first = OrderLive::query()
        .filters([c().status.any(["open", "paid"])])
        .limit(2);
    let second = OrderLive::query()
        .filters([c().status.any(["open", "paid"])])
        .limit(2)
        .offset(2);

    assert_eq!(totals(&db, &first).await, [100, 250]);
    // The `any` list holds two statuses, so the third matching row is the void one, which the list excludes.
    assert_eq!(totals(&db, &second).await, [500]);

    let none = OrderLive::query().limit(0);

    assert!(matches!(
        none.render(),
        Err(appframe::db::query::Error::Limit)
    ));
}

#[tokio::test]
async fn the_array_operators_compare_elements() {
    let db = seeded().await;

    assert_eq!(
        totals(
            &db,
            &OrderLive::query().filters([c().tags.contains("rust")])
        )
        .await,
        [100, 250]
    );
    assert_eq!(
        totals(
            &db,
            &OrderLive::query().filters([c().tags.overlaps(["sql", "go"])])
        )
        .await,
        [100, 500]
    );
    assert_eq!(
        totals(
            &db,
            &OrderLive::query().filters([c().tags.contains_all(["rust", "sql"])])
        )
        .await,
        [100]
    );
    assert_eq!(
        totals(
            &db,
            &OrderLive::query().filters([c().tags.not_contains("rust")])
        )
        .await,
        [500, 500]
    );
}

#[tokio::test]
async fn every_scalar_type_binds() {
    let db = seeded().await;

    let id = Uuid::now_v7();
    sqlx::raw_sql(AssertSqlSafe(format!(
        r#"insert into "orders_live" ("id", "status", "total", "tags") values
            ('{id}', 'refunded', 700, '{{x}}')"#
    )))
    .execute(&db)
    .await
    .unwrap();

    assert_eq!(
        totals(&db, &OrderLive::query().filters([c().id.eq(id)])).await,
        [700]
    );
    assert_eq!(
        totals(&db, &OrderLive::query().filters([c().status.ilike("REF%")])).await,
        [700]
    );
    assert_eq!(
        totals(
            &db,
            &OrderLive::query().filters([c().deleted_at.neq(
                DateTime::parse_from_rfc3339("2024-01-01T00:00:00Z")
                    .unwrap()
                    .with_timezone(&Utc),
            )])
        )
        .await,
        [500]
    );
    assert_eq!(
        totals(&db, &OrderLive::query().filters([c().vip.eq(true)])).await,
        [100, 500]
    );
}

#[tokio::test]
async fn a_sparse_selection_returns_its_columns() {
    let db = seeded().await;

    let query = OrderLive::query()
        .select([OrderLiveColumn::Status, OrderLiveColumn::Total])
        .filters([c().total.eq(100)]);

    assert_eq!(
        query.render().unwrap().sql,
        "SELECT \"status\", \"total\" FROM \"orders_live\" WHERE \"total\" = $1 ORDER BY \"id\" \
         ASC"
    );

    let row: OrderLiveSelect = query
        .build_selected()
        .unwrap()
        .fetch_one(&db)
        .await
        .unwrap();

    assert_eq!(row.status, Selected::Set("open".to_owned()));
    assert_eq!(row.total, Selected::Set(100));
}

#[tokio::test]
async fn the_handles_build_a_projection_that_runs() {
    let db = seeded().await;

    let query = OrderLive::query()
        .select(c().status)
        .filters([c().total.eq(100)]);

    assert_eq!(
        query.render().unwrap().sql,
        "SELECT \"status\" FROM \"orders_live\" WHERE \"total\" = $1 ORDER BY \"id\" ASC"
    );

    let row: OrderLiveSelect = query
        .build_selected()
        .unwrap()
        .fetch_one(&db)
        .await
        .unwrap();

    assert_eq!(row.status, Selected::Set("open".to_owned()));
}

#[tokio::test]
async fn a_projected_row_reports_the_columns_it_lacks() {
    let db = seeded().await;

    let row: OrderLiveSelect = OrderLive::query()
        .select([c().status.column(), c().total.column()])
        .build_selected()
        .unwrap()
        .fetch_one(&db)
        .await
        .unwrap();

    assert!(row.status.is_set());
    assert!(row.total.is_set());
    assert!(row.id.is_absent(), "the projection left it out");
    assert!(row.tags.is_absent());
}

#[tokio::test]
async fn the_json_face_and_the_rust_face_agree() {
    let db = seeded().await;

    let payload =
        r#"{"filters":{"status__any":["open","paid"],"or":[{"total__lt":200},{"vip":true}]}}"#;
    let parsed = Query::<OrderLive>::parse(payload).unwrap();
    let rust = OrderLive::query().filters([
        c().status.any(["open", "paid"]),
        Filter::or([c().total.lt(200), c().vip.eq(true)]),
    ]);

    assert_eq!(parsed, rust);
    assert_eq!(totals(&db, &parsed).await, [100, 500]);
    assert_eq!(totals(&db, &rust).await, [100, 500]);
}

#[tokio::test]
async fn build_returns_a_query_that_decodes_selected_rows() {
    let db = seeded().await;

    let rows: Vec<OrderLiveSelect> = OrderLive::query()
        .select([c().status.column(), c().total.column()])
        .filters([c().status.eq("open")])
        .build_selected()
        .unwrap()
        .fetch_all(&db)
        .await
        .unwrap();

    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].total, Selected::Set(100));
    assert_eq!(rows[1].total, Selected::Set(250));
    assert!(rows[0].id.is_absent(), "the projection left it out");
    assert!(rows[0].tags.is_absent());
}

#[tokio::test]
async fn a_subquery_model_reads_the_rows_its_query_produces() {
    let db = seeded().await;
    let columns = StatusTotal::columns();

    let mut rows: Vec<StatusTotal> = StatusTotal::query()
        .filters([columns.total.gte(400)])
        .build()
        .unwrap()
        .fetch_all(&db)
        .await
        .unwrap();
    rows.sort_by(|left, right| left.status.cmp(&right.status));

    let summary: Vec<(&str, i64)> = rows
        .iter()
        .map(|row| (row.status.as_str(), row.total))
        .collect();

    assert_eq!(summary, [("paid", 500), ("void", 500)]);
    assert_eq!(
        StatusTotal::query()
            .filters([columns.status.eq("open")])
            .build()
            .unwrap()
            .fetch_one(&db)
            .await
            .unwrap()
            .total,
        250
    );
}

#[tokio::test]
async fn ordering_sorts_the_rows_it_matches() {
    let db = seeded().await;

    let rows: Vec<OrderLive> = OrderLive::query()
        .filters([c().deleted_at.is_null()])
        .order_by([c().total.desc(), c().status.asc()])
        .build()
        .unwrap()
        .fetch_all(&db)
        .await
        .unwrap();

    assert_eq!(
        rows.iter().map(|row| row.total).collect::<Vec<_>>(),
        [500, 250, 100],
        "the null-deleted rows by total, descending"
    );

    let rows: Vec<OrderLive> = OrderLive::query()
        .filters([c().deleted_at.is_null()])
        .order_by([c().total.asc()])
        .limit(2)
        .build()
        .unwrap()
        .fetch_all(&db)
        .await
        .unwrap();

    assert_eq!(
        rows.iter().map(|row| row.total).collect::<Vec<_>>(),
        [100, 250],
        "ordering applies before the limit"
    );
}

#[tokio::test]
async fn a_subquery_model_orders_by_its_output_columns() {
    let db = seeded().await;
    let columns = StatusTotal::columns();

    let rows: Vec<StatusTotal> = StatusTotal::query()
        .order_by([columns.total.desc(), columns.status.asc()])
        .build()
        .unwrap()
        .fetch_all(&db)
        .await
        .unwrap();

    let summary: Vec<(&str, i64)> = rows
        .iter()
        .map(|row| (row.status.as_str(), row.total))
        .collect();

    // `open` is 250 before narrowing, so it sorts last; the two 500s tie on `total` and fall back to the second term.
    assert_eq!(summary, [("paid", 500), ("void", 500), ("open", 250)]);
}

#[tokio::test]
async fn a_subquery_model_projects_and_pages_like_a_table() {
    let db = seeded().await;
    let columns = StatusTotal::columns();

    let query = StatusTotal::query()
        .select(columns.status)
        .filters([columns.total.gte(250)])
        .limit(1);

    assert_eq!(
        query.render().unwrap().sql,
        "SELECT \"status\" FROM (SELECT status, max(total) AS total FROM orders_live GROUP BY \
         status) AS \"subquery\" WHERE \"total\" >= $1 LIMIT $2"
    );

    let row: StatusTotalSelect = query
        .build_selected()
        .unwrap()
        .fetch_one(&db)
        .await
        .unwrap();

    assert!(row.status.is_set());
    assert!(row.total.is_absent(), "the projection left it out");
}

#[tokio::test]
async fn build_decodes_the_whole_row_into_the_model() {
    let db = seeded().await;

    let rows: Vec<OrderLive> = OrderLive::query()
        .filters([c().status.eq("open")])
        .build()
        .unwrap()
        .fetch_all(&db)
        .await
        .unwrap();

    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].total, 100);
    assert_eq!(rows[1].total, 250);
    assert!(rows[0].deleted_at.is_none(), "the column is `NULL`");
}

#[tokio::test]
async fn build_selected_rejects_a_query_without_a_selection() {
    let Err(error) = OrderLive::query().build_selected() else {
        panic!("the query reads every column");
    };

    assert_eq!(
        error.to_string(),
        "`build_selected` decodes a projection; the query has no `select`, so call `build` or \
         name the columns"
    );
}

#[tokio::test]
async fn a_selection_of_every_column_sets_every_field() {
    let db = seeded().await;

    let rows: Vec<OrderLiveSelect> = OrderLive::query()
        .select(appframe::db::Columns::<OrderLiveColumn>::all())
        .limit(1)
        .build_selected()
        .unwrap()
        .fetch_all(&db)
        .await
        .unwrap();

    assert_eq!(rows.len(), 1);
    assert!(rows[0].id.is_set());
    assert!(rows[0].deleted_at.is_set(), "selected, and `NULL`");
    assert_eq!(rows[0].deleted_at, Selected::Set(None));
}

#[tokio::test]
async fn the_query_can_be_held_before_it_runs() {
    let db = seeded().await;

    let query = OrderLive::query()
        .select(c().total)
        .filters([c().total.eq(250)])
        .build_selected()
        .unwrap();

    // The value owns its SQL and arguments, so it outlives the builder.
    let row: OrderLiveSelect = query.fetch_one(&db).await.unwrap();

    assert_eq!(row.total, Selected::Set(250));
}

#[tokio::test]
async fn fetch_one_errors_and_fetch_optional_reports_none() {
    let db = seeded().await;

    let missing = OrderLive::query()
        .select(c().total)
        .filters([c().total.eq(-1)])
        .build_selected()
        .unwrap()
        .fetch_one(&db)
        .await;

    assert!(
        matches!(missing, Err(sqlx::Error::RowNotFound)),
        "{missing:?}"
    );

    let optional: Option<OrderLiveSelect> = OrderLive::query()
        .select(c().total)
        .filters([c().total.eq(-1)])
        .build_selected()
        .unwrap()
        .fetch_optional(&db)
        .await
        .unwrap();

    assert!(optional.is_none());
}

#[tokio::test]
async fn the_query_runs_a_filter_and_paging() {
    let db = seeded().await;

    let rows: Vec<OrderLiveSelect> = OrderLive::query()
        .select(c().total)
        .filters([c().status.any(["open", "paid"])])
        .limit(2)
        .offset(1)
        .build_selected()
        .unwrap()
        .fetch_all(&db)
        .await
        .unwrap();

    assert_eq!(
        rows.iter().map(|row| row.total).collect::<Vec<_>>(),
        [Selected::Set(250), Selected::Set(500)]
    );
}

#[tokio::test]
async fn build_surfaces_the_render_error_before_any_sql_runs() {
    let db = seeded().await;

    // `QueryAs` is not `Debug`, so the error is matched rather than unwrapped.
    let Err(error) = OrderLive::query()
        .select(appframe::db::Columns::default())
        .build_selected()
    else {
        panic!("the projection is empty");
    };

    assert_eq!(
        error.to_string(),
        "a selection needs at least one column; omit `select` to read every column"
    );

    let _ = db;
}

#[tokio::test]
async fn the_query_takes_a_transaction_and_a_connection() {
    let db = seeded().await;

    let in_transaction: Vec<OrderLiveSelect> = db
        .transaction(|tx| async move {
            OrderLive::query()
                .select(c().total)
                .filters([c().total.eq(100)])
                .build_selected()
                .unwrap()
                .fetch_all(&tx)
                .await
        })
        .await
        .unwrap();

    assert_eq!(in_transaction[0].total, Selected::Set(100));

    let mut connection = db.pool().unwrap().acquire().await.unwrap();
    let on_connection: Vec<OrderLiveSelect> = OrderLive::query()
        .select(c().total)
        .filters([c().total.eq(250)])
        .build_selected()
        .unwrap()
        .fetch_all(&mut *connection)
        .await
        .unwrap();

    assert_eq!(on_connection[0].total, Selected::Set(250));
}

#[allow(dead_code)]
#[derive(Debug, Clone, DbModel, DbQuery, sqlx::FromRow)]
#[db(table = "customers_live")]
struct CustomerLive {
    #[db(primary_key, pgtype = "uuid")]
    #[db(query_ops(eq))]
    id: Uuid,

    #[db(write_guard, pgtype = "uuid")]
    #[db(query_ops(eq))]
    tenant_id: Uuid,

    #[db(pgtype = "text")]
    #[db(query_ops(eq))]
    name: String,
}

#[allow(dead_code)]
#[derive(Debug, Clone, DbModel, DbQuery, sqlx::FromRow)]
#[db(table = "invoices_live")]
struct InvoiceLive {
    #[db(primary_key, pgtype = "uuid")]
    #[db(query_ops(eq))]
    id: Uuid,

    #[db(write_guard, pgtype = "uuid")]
    #[db(query_ops(eq))]
    tenant_id: Uuid,

    #[db(pgtype = "uuid")]
    customer_id: Option<Uuid>,

    #[db(pgtype = "text")]
    #[db(orderable)]
    number: String,
}

#[allow(dead_code)]
#[derive(Debug, Clone, DbModel, DbQuery, sqlx::FromRow)]
#[db(table = "invoice_items_live")]
struct InvoiceItemLive {
    #[db(primary_key, pgtype = "uuid")]
    #[db(query_ops(eq))]
    id: Uuid,

    #[db(write_guard, pgtype = "uuid")]
    #[db(query_ops(eq))]
    tenant_id: Uuid,

    #[db(pgtype = "uuid")]
    invoice_id: Uuid,

    #[db(pgtype = "text")]
    #[db(query_ops(eq, starts_with))]
    description: String,

    #[db(pgtype = "int8")]
    #[db(orderable)]
    amount: i64,
}

const INV_CUSTOMER: appframe::db::Relation<InvoiceLive, CustomerLive> = appframe::db::Relation::new(
    "customer",
    appframe::db::Cardinality::OptionalOne,
    &["tenant_id", "customer_id"],
    &["tenant_id", "id"],
);

const INV_ITEMS: appframe::db::Relation<InvoiceLive, InvoiceItemLive> = appframe::db::Relation::new(
    "items",
    appframe::db::Cardinality::Many,
    &["tenant_id", "id"],
    &["tenant_id", "invoice_id"],
);

const CUST_INVOICES: appframe::db::Relation<CustomerLive, InvoiceLive> =
    INV_CUSTOMER.inverse("invoices", appframe::db::Cardinality::Many);

#[derive(Debug, appframe::db::DbProjection)]
#[db(model = CustomerLive)]
struct CustomerSummaryDto {
    name: String,
}

#[derive(Debug, appframe::db::DbProjection)]
#[db(model = InvoiceItemLive)]
struct InvoiceItemDto {
    description: String,
    amount: i64,
}

#[derive(Debug, appframe::db::DbProjection)]
#[db(model = InvoiceLive)]
struct InvoiceDto {
    number: String,
    #[db(relation = INV_CUSTOMER)]
    customer: Option<CustomerSummaryDto>,
    #[db(relation = INV_ITEMS)]
    items: Vec<InvoiceItemDto>,
}

async fn seeded_relations() -> Db {
    let db = Db::from(PgtestServer::start().await.database().await);
    sqlx::raw_sql(
        r#"
        CREATE TABLE customers_live (
            id uuid NOT NULL,
            tenant_id uuid NOT NULL,
            name text NOT NULL,
            PRIMARY KEY (id)
        );
        CREATE TABLE invoices_live (
            id uuid NOT NULL,
            tenant_id uuid NOT NULL,
            customer_id uuid,
            number text NOT NULL,
            PRIMARY KEY (id)
        );
        CREATE TABLE invoice_items_live (
            id uuid NOT NULL,
            tenant_id uuid NOT NULL,
            invoice_id uuid NOT NULL,
            description text NOT NULL,
            amount int8 NOT NULL,
            PRIMARY KEY (id)
        );

        INSERT INTO customers_live (id, tenant_id, name) VALUES
            ('00000000-0000-0000-0000-000000000010', '00000000-0000-0000-0000-000000000001', 'Acme');
        INSERT INTO invoices_live (id, tenant_id, customer_id, number) VALUES
            ('00000000-0000-0000-0000-000000000100', '00000000-0000-0000-0000-000000000001', '00000000-0000-0000-0000-000000000010', 'INV-001'),
            ('00000000-0000-0000-0000-000000000101', '00000000-0000-0000-0000-000000000001', NULL, 'INV-002');
        INSERT INTO invoice_items_live (id, tenant_id, invoice_id, description, amount) VALUES
            ('00000000-0000-0000-0000-000000001001', '00000000-0000-0000-0000-000000000001', '00000000-0000-0000-0000-000000000100', 'Consulting', 300),
            ('00000000-0000-0000-0000-000000001002', '00000000-0000-0000-0000-000000000001', '00000000-0000-0000-0000-000000000100', 'Hosting', 100),
            ('00000000-0000-0000-0000-000000001003', '00000000-0000-0000-0000-000000000001', '00000000-0000-0000-0000-000000000100', 'Support', 200),
            ('00000000-0000-0000-0000-000000001004', '00000000-0000-0000-0000-000000000001', '00000000-0000-0000-0000-000000000101', 'Setup', 50);
        "#,
    )
    .execute(&db)
    .await
    .unwrap();
    db
}

#[tokio::test]
async fn live_includes_composite_keys_per_parent_paging_and_nested_includes() {
    let db = seeded_relations().await;
    let graph = appframe::db::QueryGraph::new()
        .with_relation(INV_CUSTOMER)
        .with_relation(INV_ITEMS)
        .with_relation(CUST_INVOICES);
    let limits = appframe::db::QueryLimits::default();

    let ic = InvoiceLive::columns();
    let cc = CustomerLive::columns();
    let itc = InvoiceItemLive::columns();

    // 1. Dynamic projection with select + composite-key OptionalOne + per-parent paged Many
    let query = InvoiceLive::query()
        .select(ic.number)
        .order_by([ic.number.asc()])
        .include_ref(INV_CUSTOMER, Some(cc.name), [])
        .include_many(
            INV_ITEMS,
            InvoiceItemLive::query()
                .select([itc.description.column(), itc.amount.column()])
                .order_by([itc.amount.desc()])
                .limit(2),
        );

    let rows = query
        .plan_projections(&graph, &limits)
        .unwrap()
        .execute(&db)
        .await
        .unwrap();

    assert_eq!(rows.len(), 2);
    // Join-only columns (`tenant_id`, `customer_id`, `id`) must remain Absent on the projection.
    assert!(rows[0].tenant_id.is_absent());
    assert!(rows[0].customer_id.is_absent());
    assert_eq!(rows[0].number, Selected::Set("INV-001".to_owned()));
    assert_eq!(
        rows[0].included["customer"],
        serde_json::json!({"name": "Acme"})
    );
    assert_eq!(
        rows[0].included["items"],
        serde_json::json!([
            {"description": "Consulting", "amount": 300},
            {"description": "Support", "amount": 200}
        ])
    );

    assert_eq!(rows[1].number, Selected::Set("INV-002".to_owned()));
    assert_eq!(rows[1].included["customer"], serde_json::Value::Null);
    assert_eq!(
        rows[1].included["items"],
        serde_json::json!([{"description": "Setup", "amount": 50}])
    );

    // 2. 2-level nested include: Customer -> invoices -> items
    let nested = appframe::db::Query::<CustomerLive>::parse_with(
        r#"{"select":["name"],"include":{"invoices":{"select":["number"],"include":{"items":{"select":["description"],"filters":{"description__starts_with":"Con"}}}}}}"#,
        &graph,
        &limits,
    )
    .unwrap();
    let cust_rows = nested
        .plan_projections(&graph, &limits)
        .unwrap()
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(cust_rows.len(), 1);
    assert_eq!(
        cust_rows[0].included["invoices"][0]["items"],
        serde_json::json!([{"description": "Consulting"}])
    );

    // 3. Static typed DTO projection (`#[derive(DbProjection)]`)
    let dtos = InvoiceLive::query()
        .order_by([ic.number.asc()])
        .include_many(
            INV_ITEMS,
            InvoiceItemLive::query()
                .order_by([itc.amount.asc()])
                .limit(2),
        )
        .plan_into::<InvoiceDto>(&limits)
        .unwrap()
        .execute(&db)
        .await
        .unwrap();

    assert_eq!(dtos.len(), 2);
    assert_eq!(dtos[0].number, "INV-001");
    assert_eq!(dtos[0].customer.as_ref().unwrap().name, "Acme");
    assert_eq!(dtos[0].items.len(), 2);
    assert_eq!(dtos[0].items[0].description, "Hosting");
    assert_eq!(dtos[0].items[0].amount, 100);
    assert_eq!(dtos[0].items[1].description, "Support");
    assert_eq!(dtos[0].items[1].amount, 200);
    assert_eq!(dtos[1].number, "INV-002");
    assert!(dtos[1].customer.is_none());
    assert_eq!(dtos[1].items.len(), 1);
}
