use appframe::db::Db;
use appframe::db::InsertExecutor;
use appframe::db::Model;
#[cfg(feature = "postgres")]
use appframe::db::PgDb;
use appframe::db::QueryLimits;
use appframe::db::SqlDialect;
#[cfg(feature = "sqlite")]
use appframe::db::SqliteDb;
use invoice_service::db::models::customer::Customer;
use invoice_service::db::models::customer::CustomerId;
use invoice_service::db::models::customer::CustomerInsert;
use invoice_service::db::models::customer_invoice_summary::CustomerInvoiceSummary;
use invoice_service::db::models::invoice::Invoice;
use invoice_service::db::models::invoice::InvoiceId;
use invoice_service::db::models::invoice::InvoiceInsert;
use invoice_service::db::models::invoice_row::InvoiceRow;
use invoice_service::db::models::invoice_row::InvoiceRowInsert;
use invoice_service::db::primitives::email_address::EmailAddress;
use invoice_service::db::primitives::money::Money;
use invoice_service::db::primitives::quantity::Quantity;
use invoice_service::db::primitives::tax_rate::TaxRate;
use invoice_service::db::schema::SCHEMA;
#[cfg(feature = "postgres")]
use pgtest_server::PgtestServer;
use rust_decimal::Decimal;
use user_service::db::models::tenant::TenantId;
use uuid::Uuid;

fn money(value: i64, scale: u32) -> Money {
    Money(Decimal::new(value, scale))
}

async fn database_with<D: Db>(db: D) -> D {
    SCHEMA.apply(&db).await.unwrap();
    db
}

#[cfg(feature = "postgres")]
async fn database() -> PgDb {
    database_with(PgDb::from(PgtestServer::start().await.database().await)).await
}

#[cfg(feature = "sqlite")]
async fn sqlite_database() -> SqliteDb {
    database_with(SqliteDb::connect_memory().await.unwrap()).await
}

async fn ensure_tenant(db: &impl Db, id: TenantId) {
    let mut args = db.dialect().arguments();
    appframe::db::DbCodec::bind_db(&id, &mut args).unwrap();
    appframe::db::DbCodec::bind_db(&"test".to_owned(), &mut args).unwrap();
    let sql = format!(
        r#"INSERT INTO "tenant" ("id", "name") VALUES ({}, {}) ON CONFLICT ("id") DO NOTHING"#,
        db.dialect().placeholder(1),
        db.dialect().placeholder(2),
    );
    db.execute_with(sql, args).await.unwrap();
}

async fn add_customer(
    db: &impl InsertExecutor<CustomerInsert>,
    tenant: TenantId,
    name: &str,
) -> CustomerId {
    let keys = Customer::insert([CustomerInsert::new(
        tenant,
        name,
        EmailAddress(format!("billing@{name}.example")),
        "Street 1",
        "FI1234567",
    )])
    .execute(db)
    .await
    .unwrap();
    keys[0].id
}

async fn add_invoice(
    db: &impl InsertExecutor<InvoiceInsert>,
    tenant: TenantId,
    customer: Option<CustomerId>,
    number: &str,
    deleted: bool,
) -> InvoiceId {
    let mut insert = InvoiceInsert::new(tenant).set_number(number);
    if let Some(customer) = customer {
        insert = insert.set_customer_id(customer);
    }
    if deleted {
        insert = insert.set_deleted_at(chrono::Utc::now());
    }
    Invoice::insert([insert]).execute(db).await.unwrap()[0].id
}

async fn add_row(
    db: &impl InsertExecutor<InvoiceRowInsert>,
    tenant: TenantId,
    invoice: InvoiceId,
    quantity: i64,
    unit_price: i64,
    tax_rate: Option<i64>,
) {
    let mut insert = InvoiceRowInsert::new(tenant, invoice)
        .set_quantity(Quantity(Decimal::new(quantity, 0)))
        .set_unit_price(money(unit_price, 2));
    if let Some(basis_points) = tax_rate {
        insert = insert.set_tax_rate(TaxRate(Decimal::new(basis_points, 4)));
    }
    InvoiceRow::insert([insert]).execute(db).await.unwrap();
}

/// Seeds customer A (2 live, 1 deleted), customer B (1 live), and 1 live invoice without a customer.
#[cfg(feature = "postgres")]
async fn seeded() -> (PgDb, TenantId, CustomerId, CustomerId) {
    seeded_with(database().await).await
}

#[cfg(feature = "sqlite")]
async fn sqlite_seeded() -> (SqliteDb, TenantId, CustomerId, CustomerId) {
    seeded_with(sqlite_database().await).await
}

async fn seeded_with<
    D: InsertExecutor<CustomerInsert>
        + InsertExecutor<InvoiceInsert>
        + InsertExecutor<InvoiceRowInsert>,
>(
    db: D,
) -> (D, TenantId, CustomerId, CustomerId) {
    let tenant = TenantId(Uuid::from_u128(50));
    ensure_tenant(&db, tenant).await;

    let customer_a = add_customer(&db, tenant, "alpha").await;
    let customer_b = add_customer(&db, tenant, "beta").await;

    let invoice = add_invoice(&db, tenant, Some(customer_a), "INV-A-1", false).await;
    add_row(&db, tenant, invoice, 2, 1050, Some(2550)).await;

    let invoice = add_invoice(&db, tenant, Some(customer_a), "INV-A-2", false).await;
    add_row(&db, tenant, invoice, 1, 500, None).await;

    let invoice = add_invoice(&db, tenant, Some(customer_a), "INV-A-3", true).await;
    add_row(&db, tenant, invoice, 10, 10000, None).await;

    let invoice = add_invoice(&db, tenant, Some(customer_b), "INV-B-1", false).await;
    add_row(&db, tenant, invoice, 3, 200, Some(1000)).await;

    let invoice = add_invoice(&db, tenant, None, "INV-N-1", false).await;
    add_row(&db, tenant, invoice, 1, 100, None).await;

    (db, tenant, customer_a, customer_b)
}

async fn summaries(
    db: &impl appframe::db::QueryExecutor,
    tenant: TenantId,
) -> Vec<CustomerInvoiceSummary> {
    let columns = CustomerInvoiceSummary::columns();
    let mut rows: Vec<CustomerInvoiceSummary> = CustomerInvoiceSummary::query()
        .filters([columns.tenant_id.eq(tenant)])
        .fetch_all(db)
        .await
        .unwrap();
    rows.sort_by_key(|row| row.customer_id.0);
    rows
}

#[test]
fn summary_declares_its_order_and_permissions() {
    let meta = CustomerInvoiceSummary::meta();
    let subquery = meta.subquery().expect("a subquery model");

    assert_eq!(meta.write_guards(), &["tenant_id"]);
    assert_eq!(subquery.tiebreaker, &["tenant_id", "customer_id"][..]);
    assert_eq!(
        subquery.query_permissions,
        &["invoice:read", "customer:read"][..]
    );
}

async fn check_summary_aggregates(
    db: impl appframe::db::QueryExecutor,
    tenant: TenantId,
    customer_a: CustomerId,
    customer_b: CustomerId,
) {
    let rows = summaries(&db, tenant).await;

    assert_eq!(
        rows.len(),
        2,
        "deleted and uncustomer invoices are left out"
    );

    let a = rows
        .iter()
        .find(|row| row.customer_id == customer_a)
        .expect("customer A");
    assert_eq!(a.invoice_count, 2);
    assert_eq!(a.net_amount, money(2600, 2));
    assert_eq!(a.tax_amount, money(536, 2));
    assert_eq!(a.total_amount, money(3136, 2));

    let b = rows
        .iter()
        .find(|row| row.customer_id == customer_b)
        .expect("customer B");
    assert_eq!(b.invoice_count, 1);
    assert_eq!(b.net_amount, money(600, 2));
    assert_eq!(b.tax_amount, money(60, 2));
    assert_eq!(b.total_amount, money(660, 2));

    let matching: Vec<CustomerInvoiceSummary> = CustomerInvoiceSummary::query()
        .filters([CustomerInvoiceSummary::columns()
            .total_amount
            .between(money(660, 2), money(3136, 2))])
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(matching.len(), 2, "filters apply to the aggregated columns");
}

async fn check_summary_orders(db: impl appframe::db::QueryExecutor) {
    let columns = CustomerInvoiceSummary::columns();
    let query = CustomerInvoiceSummary::query().order_by([columns.total_amount.desc()]);
    let sql = query.render(&db).unwrap().sql;
    assert!(
        sql.ends_with("ORDER BY \"total_amount\" DESC, \"tenant_id\" ASC, \"customer_id\" ASC")
            || sql.ends_with(
                "ORDER BY CAST(\"total_amount\" AS TEXT) COLLATE appframe_decimal DESC, \
                 \"tenant_id\" ASC, \"customer_id\" ASC"
            ),
        "{sql}"
    );

    let rows: Vec<CustomerInvoiceSummary> = query.fetch_all(&db).await.unwrap();
    let totals: Vec<Money> = rows.iter().map(|row| row.total_amount).collect();
    assert_eq!(totals, [money(3136, 2), money(660, 2)]);
}

async fn check_summary_relations(db: impl appframe::db::QueryExecutor, tenant: TenantId) {
    let graph = appframe::db::QueryGraph::new().add_model::<CustomerInvoiceSummary>();
    let limits = QueryLimits::default();

    let summary_columns = CustomerInvoiceSummary::columns();
    let customer_columns = Customer::columns();

    let rows = CustomerInvoiceSummary::query()
        .filters([summary_columns.tenant_id.eq(tenant)])
        .include_ref(
            CustomerInvoiceSummary::CUSTOMER,
            Some(customer_columns.name),
            [],
        )
        .plan_projections(&db, &graph, &limits)
        .unwrap()
        .execute(&db)
        .await
        .unwrap();
    let names: Vec<&str> = rows
        .iter()
        .map(|row| row.included["customer"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 2);
    assert!(
        names.contains(&"alpha") && names.contains(&"beta"),
        "{names:?}"
    );

    let rows = Customer::query()
        .filters([customer_columns.tenant_id.eq(tenant)])
        .include_ref(
            Customer::INVOICE_SUMMARY,
            Some(summary_columns.invoice_count),
            [],
        )
        .plan_projections(&db, &graph, &limits)
        .unwrap()
        .execute(&db)
        .await
        .unwrap();
    let counts: Vec<u64> = rows
        .iter()
        .map(|row| {
            row.included["invoice_summary"]["invoice_count"]
                .as_u64()
                .unwrap()
        })
        .collect();
    assert_eq!(counts.len(), 2);
    assert!(counts.contains(&1) && counts.contains(&2), "{counts:?}");
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn summary_aggregates_live_invoices_per_customer() {
    let (db, tenant, customer_a, customer_b) = seeded().await;
    check_summary_aggregates(db, tenant, customer_a, customer_b).await;
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn summary_orders_by_aggregates_with_the_declared_tiebreaker() {
    let (db, _, _, _) = seeded().await;
    check_summary_orders(db).await;
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn summary_relates_to_its_customer_both_ways() {
    let (db, tenant, _, _) = seeded().await;
    check_summary_relations(db, tenant).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_summary_aggregates_live_invoices_per_customer() {
    let (db, tenant, customer_a, customer_b) = sqlite_seeded().await;
    check_summary_aggregates(db, tenant, customer_a, customer_b).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_summary_orders_by_aggregates_with_the_declared_tiebreaker() {
    let (db, _, _, _) = sqlite_seeded().await;
    check_summary_orders(db).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_summary_relates_to_its_customer_both_ways() {
    let (db, tenant, _, _) = sqlite_seeded().await;
    check_summary_relations(db, tenant).await;
}
