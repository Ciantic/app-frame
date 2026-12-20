use appframe::db::Db;
use appframe::db::InsertError;
use appframe::db::InsertExecutor;
#[cfg(feature = "postgres")]
use appframe::db::PgDb;
use appframe::db::SqlDialect;
#[cfg(feature = "sqlite")]
use appframe::db::SqliteDb;
use invoice_service::db::models::invoice::Invoice;
use invoice_service::db::models::invoice::InvoiceInsert;
use invoice_service::db::models::seller::Seller;
use invoice_service::db::models::seller::SellerInsert;
use invoice_service::db::primitives::e_invoice_address::EInvoiceAddress;
use invoice_service::db::primitives::language::Language;
use invoice_service::db::schema::SCHEMA;
#[cfg(feature = "postgres")]
use pgtest_server::PgtestServer;
use user_service::db::models::tenant::TenantId;
use uuid::Uuid;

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

async fn check_seller_defaults(
    db: impl InsertExecutor<SellerInsert> + appframe::db::QueryExecutor,
) {
    let tenant = TenantId(Uuid::from_u128(50));
    ensure_tenant(&db, tenant).await;

    let keys = Seller::insert([SellerInsert::new(tenant, "Acme Oy", "FI1234567")
        .set_e_invoice_address(EInvoiceAddress("003712345678".to_owned()))
        .set_language(Language("fi".to_owned()))])
    .execute(&db)
    .await
    .unwrap();

    let seller = Seller::query()
        .filters([Seller::columns().id.eq(keys[0].id)])
        .fetch_one(&db)
        .await
        .unwrap();

    assert_eq!(seller.name, "Acme Oy");
    assert_eq!(seller.business_id, "FI1234567");
    assert_eq!(
        seller.e_invoice_address,
        Some(EInvoiceAddress("003712345678".to_owned()))
    );
    assert!(seller.e_invoice_operator.is_none());
    assert_eq!(seller.language, Some(Language("fi".to_owned())));
    assert_eq!(seller.version, 0);
    assert!(seller.created_at <= chrono::Utc::now());
}

async fn check_cross_tenant_seller_fk(
    db: impl InsertExecutor<SellerInsert> + InsertExecutor<InvoiceInsert>,
) {
    let tenant_a = TenantId(Uuid::from_u128(60));
    let tenant_b = TenantId(Uuid::from_u128(61));
    ensure_tenant(&db, tenant_a).await;
    ensure_tenant(&db, tenant_b).await;

    let keys = Seller::insert([SellerInsert::new(tenant_a, "Acme Oy", "FI1234567")])
        .execute(&db)
        .await
        .unwrap();
    let seller_id = keys[0].id;

    Invoice::insert([InvoiceInsert::new(tenant_a).set_seller_id(seller_id)])
        .execute(&db)
        .await
        .unwrap();

    let error = Invoice::insert([InvoiceInsert::new(tenant_b).set_seller_id(seller_id)])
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
async fn a_seller_takes_database_defaults_and_keeps_optionals() {
    check_seller_defaults(database().await).await;
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn an_invoice_cannot_reference_another_tenants_seller() {
    check_cross_tenant_seller_fk(database().await).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_a_seller_takes_database_defaults_and_keeps_optionals() {
    check_seller_defaults(sqlite_database().await).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_an_invoice_cannot_reference_another_tenants_seller() {
    check_cross_tenant_seller_fk(sqlite_database().await).await;
}
