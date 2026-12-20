use appframe::db::Db;
use appframe::db::InsertError;
use appframe::db::InsertExecutor;
#[cfg(feature = "postgres")]
use appframe::db::PgDb;
use appframe::db::SqlDialect;
#[cfg(feature = "sqlite")]
use appframe::db::SqliteDb;
use invoice_service::db::models::customer::Customer;
use invoice_service::db::models::customer::CustomerId;
use invoice_service::db::models::customer::CustomerInsert;
use invoice_service::db::models::invoice::Invoice;
use invoice_service::db::models::invoice::InvoiceInsert;
use invoice_service::db::primitives::e_invoice_address::EInvoiceAddress;
use invoice_service::db::primitives::email_address::EmailAddress;
use invoice_service::db::primitives::language::Language;
use invoice_service::db::schema::SCHEMA;
#[cfg(feature = "postgres")]
use pgtest_server::PgtestServer;
use user_service::db::models::tenant::TenantId;
use uuid::Uuid;

fn email(text: &str) -> EmailAddress {
    EmailAddress(text.to_owned())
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

async fn customer(db: &impl appframe::db::QueryExecutor, id: CustomerId) -> Customer {
    Customer::query()
        .filters([Customer::columns().id.eq(id)])
        .fetch_one(db)
        .await
        .unwrap()
}

async fn check_customer_defaults(
    db: impl InsertExecutor<CustomerInsert> + appframe::db::QueryExecutor,
) {
    let tenant = TenantId(Uuid::from_u128(30));
    ensure_tenant(&db, tenant).await;

    let keys = Customer::insert([CustomerInsert::new(
        tenant,
        "Acme",
        email("billing@example.com"),
        "Street 1",
        "FI1234567",
    )
    .set_e_invoice_address(EInvoiceAddress("003712345678".to_owned()))
    .set_language(Language("fi".to_owned()))])
    .execute(&db)
    .await
    .unwrap();

    let customer = customer(&db, keys[0].id).await;

    assert_eq!(customer.name, "Acme");
    assert_eq!(customer.email, email("billing@example.com"));
    assert_eq!(
        customer.e_invoice_address,
        Some(EInvoiceAddress("003712345678".to_owned()))
    );
    assert!(customer.e_invoice_operator.is_none());
    assert_eq!(customer.language, Some(Language("fi".to_owned())));
    assert_eq!(customer.version, 0);
    assert!(customer.created_at <= chrono::Utc::now());
}

async fn check_cross_tenant_customer_fk(
    db: impl InsertExecutor<CustomerInsert>
    + InsertExecutor<InvoiceInsert>
    + appframe::db::QueryExecutor,
) {
    let tenant_a = TenantId(Uuid::from_u128(40));
    let tenant_b = TenantId(Uuid::from_u128(41));
    ensure_tenant(&db, tenant_a).await;
    ensure_tenant(&db, tenant_b).await;

    let keys = Customer::insert([CustomerInsert::new(
        tenant_a,
        "Acme",
        email("billing@example.com"),
        "Street 1",
        "FI1234567",
    )])
    .execute(&db)
    .await
    .unwrap();
    let customer_id = keys[0].id;

    let keys = Invoice::insert([InvoiceInsert::new(tenant_a).set_customer_id(customer_id)])
        .execute(&db)
        .await
        .unwrap();
    let invoice_id = keys[0].id;

    let invoice = Invoice::query()
        .filters([Invoice::columns().id.eq(invoice_id)])
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(invoice.customer_id, Some(customer_id));

    let error = Invoice::insert([InvoiceInsert::new(tenant_b).set_customer_id(customer_id)])
        .execute(&db)
        .await
        .unwrap_err();
    assert!(
        matches!(error, InsertError::ForeignKeyViolation { .. }),
        "{error}"
    );
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn a_customer_takes_database_defaults_and_keeps_optionals() {
    check_customer_defaults(database().await).await;
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn an_invoice_cannot_reference_another_tenants_customer() {
    check_cross_tenant_customer_fk(database().await).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_a_customer_takes_database_defaults_and_keeps_optionals() {
    check_customer_defaults(sqlite_database().await).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_an_invoice_cannot_reference_another_tenants_customer() {
    check_cross_tenant_customer_fk(sqlite_database().await).await;
}
