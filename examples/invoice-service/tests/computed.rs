use appframe::db::AnyDb;
use appframe::db::Db;
use appframe::db::DeleteExecutor;
use appframe::db::InsertExecutor;
use appframe::db::PatchExecutor;
#[cfg(feature = "postgres")]
use appframe::db::PgDb;
use appframe::db::SqlDialect;
#[cfg(feature = "sqlite")]
use appframe::db::SqliteDb;
use invoice_service::db::models::invoice::Invoice;
use invoice_service::db::models::invoice::InvoiceDelete;
use invoice_service::db::models::invoice::InvoiceId;
use invoice_service::db::models::invoice::InvoiceInsert;
use invoice_service::db::models::invoice::InvoicePatch;
use invoice_service::db::models::invoice_row::InvoiceRow;
use invoice_service::db::models::invoice_row::InvoiceRowDelete;
use invoice_service::db::models::invoice_row::InvoiceRowId;
use invoice_service::db::models::invoice_row::InvoiceRowInsert;
use invoice_service::db::models::invoice_row::InvoiceRowPatch;
use invoice_service::db::primitives::money::Money;
use invoice_service::db::primitives::quantity::Quantity;
use invoice_service::db::primitives::tax_rate::TaxRate;
use invoice_service::db::primitives::unit::Unit;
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

async fn invoice(db: &impl appframe::db::QueryExecutor, id: InvoiceId) -> Invoice {
    Invoice::query()
        .filters([Invoice::columns().id.eq(id)])
        .fetch_one(db)
        .await
        .unwrap()
}

async fn invoice_row(db: &impl appframe::db::QueryExecutor, id: InvoiceRowId) -> InvoiceRow {
    InvoiceRow::query()
        .filters([InvoiceRow::columns().id.eq(id)])
        .fetch_one(db)
        .await
        .unwrap()
}

async fn check_computed_amounts(
    db: impl InsertExecutor<InvoiceInsert>
    + InsertExecutor<InvoiceRowInsert>
    + PatchExecutor<InvoiceRowPatch>
    + PatchExecutor<InvoicePatch>
    + DeleteExecutor<InvoiceRowDelete>
    + appframe::db::QueryExecutor,
) {
    let tenant = TenantId(Uuid::from_u128(10));
    ensure_tenant(&db, tenant).await;

    let keys = Invoice::insert([InvoiceInsert::new(tenant).set_number("INV-1")])
        .execute(&db)
        .await
        .unwrap();
    let invoice_id = keys[0].id;

    let keys = InvoiceRow::insert([InvoiceRowInsert::new(tenant, invoice_id)
        .set_description("Consulting")
        .set_quantity(Quantity(Decimal::new(2, 0)))
        .set_unit(Unit("h".to_owned()))
        .set_unit_price(money(1050, 2))
        .set_tax_rate(TaxRate(Decimal::new(2550, 4)))])
    .execute(&db)
    .await
    .unwrap();
    let row_id = keys[0].id;

    let row = invoice_row(&db, row_id).await;
    assert_eq!(row.net_amount, money(2100, 2));
    assert_eq!(row.tax_amount, money(536, 2));
    assert_eq!(row.total_amount, money(2636, 2));
    assert_eq!(row.version, 0);

    let header = invoice(&db, invoice_id).await;
    assert_eq!(header.net_amount, money(2100, 2));
    assert_eq!(header.tax_amount, money(536, 2));
    assert_eq!(header.total_amount, money(2636, 2));
    assert_eq!(header.version, 1);

    let returned = InvoiceRow::patch([InvoiceRowPatch::new(row_id, row.version)
        .set_tenant_id(tenant)
        .set_quantity(Quantity(Decimal::new(3, 0)))])
    .execute_one_returning(&db)
    .await
    .unwrap();

    let row = invoice_row(&db, row_id).await;
    assert_eq!(returned.total_amount, row.total_amount);
    assert_eq!(row.net_amount, money(3150, 2));
    assert_eq!(row.tax_amount, money(803, 2));
    assert_eq!(row.total_amount, money(3953, 2));
    assert_eq!(row.version, 1);

    let header = invoice(&db, invoice_id).await;
    assert_eq!(header.net_amount, money(3150, 2));
    assert_eq!(header.tax_amount, money(803, 2));
    assert_eq!(header.total_amount, money(3953, 2));
    assert_eq!(header.version, 2);

    Invoice::patch([InvoicePatch::new(invoice_id, header.version)
        .set_tenant_id(tenant)
        .set_notes("recalculated")])
    .execute(&db)
    .await
    .unwrap();

    let header = invoice(&db, invoice_id).await;
    assert_eq!(header.net_amount, money(3150, 2));
    assert_eq!(header.total_amount, money(3953, 2));
    assert_eq!(header.version, 3);

    InvoiceRow::delete([InvoiceRowDelete {
        id: row_id,
        tenant_id: Some(tenant),
        version: row.version,
    }])
    .execute(&db)
    .await
    .unwrap();

    let header = invoice(&db, invoice_id).await;
    assert_eq!(header.net_amount, money(0, 2));
    assert_eq!(header.tax_amount, money(0, 2));
    assert_eq!(header.total_amount, money(0, 2));
    assert_eq!(header.version, 4);

    let rows = InvoiceRow::query()
        .filters([InvoiceRow::columns().id.eq(row_id)])
        .fetch_all(&db)
        .await
        .unwrap();
    assert!(rows.is_empty());
}

async fn check_cascade_delete(
    db: impl InsertExecutor<InvoiceInsert>
    + InsertExecutor<InvoiceRowInsert>
    + DeleteExecutor<InvoiceDelete>
    + appframe::db::QueryExecutor,
) {
    let tenant = TenantId(Uuid::from_u128(20));
    ensure_tenant(&db, tenant).await;

    let keys = Invoice::insert([InvoiceInsert::new(tenant)])
        .execute(&db)
        .await
        .unwrap();
    let invoice_id = keys[0].id;

    let keys = InvoiceRow::insert([InvoiceRowInsert::new(tenant, invoice_id)])
        .execute(&db)
        .await
        .unwrap();
    let row_id = keys[0].id;

    let header = invoice(&db, invoice_id).await;
    Invoice::delete([InvoiceDelete {
        id: invoice_id,
        tenant_id: Some(tenant),
        version: header.version,
    }])
    .execute(&db)
    .await
    .unwrap();

    let invoices = Invoice::query()
        .filters([Invoice::columns().id.eq(invoice_id)])
        .fetch_all(&db)
        .await
        .unwrap();
    assert!(invoices.is_empty());

    let rows = InvoiceRow::query()
        .filters([InvoiceRow::columns().id.eq(row_id)])
        .fetch_all(&db)
        .await
        .unwrap();
    assert!(rows.is_empty());
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn computed_amounts_follow_row_writes() {
    check_computed_amounts(database().await).await;
}

#[cfg(feature = "postgres")]
#[tokio::test]
async fn deleting_an_invoice_cascades_its_rows() {
    check_cascade_delete(database().await).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_computed_amounts_follow_row_writes() {
    check_computed_amounts(sqlite_database().await).await;
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_deleting_an_invoice_cascades_its_rows() {
    check_cascade_delete(sqlite_database().await).await;
}

#[tokio::test]
async fn both_dialects_round_half_cents_away_from_zero_and_sum_exactly() {
    for db in [
        #[cfg(feature = "postgres")]
        AnyDb::from(database().await),
        #[cfg(feature = "sqlite")]
        AnyDb::from(sqlite_database().await),
    ] {
        let tenant = TenantId(Uuid::from_u128(10));
        ensure_tenant(&db, tenant).await;
        let id = Invoice::insert([InvoiceInsert::new(tenant)])
            .execute(&db)
            .await
            .unwrap()[0]
            .id;
        for sign in [1, -1] {
            let key = InvoiceRow::insert([InvoiceRowInsert::new(tenant, id)
                .set_quantity(Quantity(Decimal::new(sign * 1005, 3)))
                .set_unit_price(money(1, 0))
                .set_tax_rate(TaxRate(Decimal::new(5, 1)))])
            .execute(&db)
            .await
            .unwrap()[0]
                .id;
            let row = invoice_row(&db, key).await;
            assert_eq!(row.net_amount, money(sign * 101, 2));
            assert_eq!(row.tax_amount, money(sign * 51, 2));
            assert_eq!(row.total_amount, money(sign * 152, 2));
        }
        assert_eq!(invoice(&db, id).await.total_amount, money(0, 2));
        for price in [99_999_999_999_998, 1, -99_999_999_999_998, -2] {
            InvoiceRow::insert([InvoiceRowInsert::new(tenant, id)
                .set_quantity(Quantity(Decimal::ONE))
                .set_unit_price(money(price, 2))])
            .execute(&db)
            .await
            .unwrap();
        }
        assert_eq!(invoice(&db, id).await.total_amount, money(-1, 2));
    }
}
