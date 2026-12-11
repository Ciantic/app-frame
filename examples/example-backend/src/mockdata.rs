use chrono::DateTime;
use chrono::Utc;
use invoice_service::db::models::customer::Customer;
use invoice_service::db::models::customer::CustomerId;
use invoice_service::db::models::customer::CustomerInsert;
use invoice_service::db::models::invoice::Invoice;
use invoice_service::db::models::invoice::InvoiceId;
use invoice_service::db::models::invoice::InvoiceInsert;
use invoice_service::db::models::invoice_row::InvoiceRow;
use invoice_service::db::models::invoice_row::InvoiceRowId;
use invoice_service::db::models::invoice_row::InvoiceRowInsert;
use invoice_service::db::models::seller::Seller;
use invoice_service::db::models::seller::SellerId;
use invoice_service::db::models::seller::SellerInsert;
use invoice_service::db::primitives::email_address::EmailAddress;
use invoice_service::db::primitives::money::Money;
use invoice_service::db::primitives::quantity::Quantity;
use invoice_service::db::primitives::tax_rate::TaxRate;
use invoice_service::db::primitives::unit::Unit;
use invoice_service::db::schema::SCHEMA;
use rust_decimal::Decimal;
use sqlx::PgPool;
use user_service::db::models::tenant::TenantId;
use uuid::Uuid;

#[derive(Debug, Clone, Copy)]
pub struct SeedIds {
    pub tenant_id: TenantId,
    pub customer_id: CustomerId,
    pub seller_id: SellerId,
    pub invoice1_id: InvoiceId,
    pub invoice2_id: InvoiceId,
    pub invoice3_id: InvoiceId,
}

fn default_seed_ids() -> SeedIds {
    SeedIds {
        tenant_id: TenantId(Uuid::parse_str("01950000-0000-7000-8000-000000000001").unwrap()),
        customer_id: CustomerId(Uuid::parse_str("01950000-0000-7000-8000-000000000010").unwrap()),
        seller_id: SellerId(Uuid::parse_str("01950000-0000-7000-8000-000000000020").unwrap()),
        invoice1_id: InvoiceId(Uuid::parse_str("01950000-0000-7000-8000-000000000101").unwrap()),
        invoice2_id: InvoiceId(Uuid::parse_str("01950000-0000-7000-8000-000000000102").unwrap()),
        invoice3_id: InvoiceId(Uuid::parse_str("01950000-0000-7000-8000-000000000103").unwrap()),
    }
}

fn timestamp(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .expect("valid seed timestamp")
        .with_timezone(&Utc)
}

pub async fn init_schema(db: &PgPool) -> sqlx::Result<()> {
    SCHEMA.apply(db).await
}

pub async fn seed_mockdata(
    db: &PgPool,
) -> Result<SeedIds, Box<dyn std::error::Error + Send + Sync>> {
    let ids = default_seed_ids();
    let customer_time = timestamp("2026-01-01T00:00:00Z");
    let invoice1_time = timestamp("2026-01-10T10:00:00Z");
    let invoice2_time = timestamp("2026-01-12T10:00:00Z");
    let invoice3_time = timestamp("2025-12-01T10:00:00Z");
    let deleted_time = timestamp("2026-01-05T00:00:00Z");
    let vat_25 = TaxRate(Decimal::new(25, 2));

    let mut tx = db.begin().await?;

    sqlx::query(
        r#"INSERT INTO "tenant" ("id", "name") VALUES ($1, $2) ON CONFLICT ("id") DO NOTHING"#,
    )
    .bind(ids.tenant_id)
    .bind("Acme Corp")
    .execute(&mut *tx)
    .await?;

    Seller::insert([
        SellerInsert::new(ids.tenant_id, "Acme Invoicing Oy", "7654321-0")
            .set_id(ids.seller_id)
            .set_created_at(customer_time)
            .set_updated_at(customer_time),
    ])
    .execute(&mut *tx)
    .await?;

    Customer::insert([CustomerInsert::new(
        ids.tenant_id,
        "Nordic Widgets Oy",
        EmailAddress("billing@nordicwidgets.example".to_owned()),
        "Mannerheimintie 1, Helsinki",
        "1234567-8",
    )
    .set_id(ids.customer_id)
    .set_created_at(customer_time)
    .set_updated_at(customer_time)])
    .execute(&mut *tx)
    .await?;

    Invoice::insert([
        InvoiceInsert::new(ids.tenant_id)
            .set_id(ids.invoice1_id)
            .set_number("INV-2026-001")
            .set_customer_id(ids.customer_id)
            .set_seller_id(ids.seller_id)
            .set_notes("Standard widget order")
            .set_created_at(invoice1_time)
            .set_updated_at(invoice1_time),
        InvoiceInsert::new(ids.tenant_id)
            .set_id(ids.invoice2_id)
            .set_number("INV-2026-VIP")
            .set_customer_id(ids.customer_id)
            .set_seller_id(ids.seller_id)
            .set_notes("Priority VIP contract")
            .set_created_at(invoice2_time)
            .set_updated_at(invoice2_time),
        InvoiceInsert::new(ids.tenant_id)
            .set_id(ids.invoice3_id)
            .set_number("INV-2025-OLD")
            .set_customer_id(ids.customer_id)
            .set_seller_id(ids.seller_id)
            .set_notes("Archived invoice")
            .set_created_at(invoice3_time)
            .set_updated_at(invoice3_time)
            .set_deleted_at(deleted_time),
    ])
    .execute(&mut *tx)
    .await?;

    let row_specs = [
        (
            "01950000-0000-7000-8000-000000001001",
            ids.invoice1_id,
            "Consulting hours",
            2,
            "h",
            100,
            invoice1_time,
        ),
        (
            "01950000-0000-7000-8000-000000001002",
            ids.invoice1_id,
            "Widget pack",
            1,
            "pcs",
            100,
            invoice1_time,
        ),
        (
            "01950000-0000-7000-8000-000000001003",
            ids.invoice1_id,
            "Shipping fee",
            1,
            "pcs",
            50,
            invoice1_time,
        ),
        (
            "01950000-0000-7000-8000-000000001004",
            ids.invoice2_id,
            "Annual enterprise license",
            1,
            "yr",
            800,
            invoice2_time,
        ),
        (
            "01950000-0000-7000-8000-000000001005",
            ids.invoice2_id,
            "Dedicated onboarding",
            4,
            "h",
            100,
            invoice2_time,
        ),
        (
            "01950000-0000-7000-8000-000000001006",
            ids.invoice3_id,
            "Legacy support",
            1,
            "mo",
            250,
            invoice3_time,
        ),
    ];

    let rows: Vec<InvoiceRowInsert> = row_specs
        .into_iter()
        .map(|(id, invoice_id, description, qty, unit, price, ts)| {
            InvoiceRowInsert::new(ids.tenant_id, invoice_id)
                .set_id(InvoiceRowId(Uuid::parse_str(id).unwrap()))
                .set_description(description)
                .set_quantity(Quantity(Decimal::new(qty, 0)))
                .set_unit(Unit(unit.to_owned()))
                .set_unit_price(Money(Decimal::new(price, 0)))
                .set_tax_rate(vat_25)
                .set_created_at(ts)
                .set_updated_at(ts)
        })
        .collect();

    InvoiceRow::insert(rows).execute(&mut *tx).await?;

    tx.commit().await?;
    Ok(ids)
}

pub async fn setup_db(db: &PgPool) -> Result<SeedIds, Box<dyn std::error::Error + Send + Sync>> {
    init_schema(db).await?;
    seed_mockdata(db).await
}
