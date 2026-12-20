use crate::schema::SCHEMA;
use appframe::db::Db;
use appframe::db::InsertExecutor;
use appframe::db::SqlDialect;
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
use rust_decimal::Decimal;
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

pub async fn init_schema(db: &impl Db) -> sqlx::Result<()> {
    SCHEMA.apply(db).await
}

pub async fn seed_mockdata(
    db: &(
         impl InsertExecutor<SellerInsert>
         + InsertExecutor<CustomerInsert>
         + InsertExecutor<InvoiceInsert>
         + InsertExecutor<InvoiceRowInsert>
     ),
) -> Result<SeedIds, Box<dyn std::error::Error + Send + Sync>> {
    let ids = default_seed_ids();
    let customer_time = timestamp("2026-01-01T00:00:00Z");
    let invoice1_time = timestamp("2026-01-10T10:00:00Z");
    let invoice2_time = timestamp("2026-01-12T10:00:00Z");
    let invoice3_time = timestamp("2025-12-01T10:00:00Z");
    let deleted_time = timestamp("2026-01-05T00:00:00Z");
    let vat_25 = TaxRate(Decimal::new(25, 2));

    db.transaction(|tx| async move {
        let mut tenant_args = tx.dialect().arguments();
        appframe::db::DbCodec::bind_db(&ids.tenant_id, &mut tenant_args)?;
        appframe::db::DbCodec::bind_db(&"Acme Corp".to_owned(), &mut tenant_args)?;
        let tenant_sql = format!(
            r#"INSERT INTO "tenant" ("id", "name") VALUES ({}, {}) ON CONFLICT ("id") DO NOTHING"#,
            tx.dialect().placeholder(1),
            tx.dialect().placeholder(2),
        );
        tx.execute_with(tenant_sql, tenant_args).await?;

        Seller::insert([Seller {
            id: ids.seller_id,
            tenant_id: ids.tenant_id,
            name: "Acme Invoicing Oy".to_owned(),
            business_id: "7654321-0".to_owned(),
            e_invoice_address: None,
            e_invoice_operator: None,
            language: None,
            created_at: customer_time,
            updated_at: customer_time,
            version: 0,
        }])
        .execute(&tx)
        .await?;

        Customer::insert([Customer {
            id: ids.customer_id,
            tenant_id: ids.tenant_id,
            name: "Nordic Widgets Oy".to_owned(),
            email: EmailAddress("billing@nordicwidgets.example".to_owned()),
            address: "Mannerheimintie 1, Helsinki".to_owned(),
            business_id: "1234567-8".to_owned(),
            e_invoice_address: None,
            e_invoice_operator: None,
            language: None,
            created_at: customer_time,
            updated_at: customer_time,
            version: 0,
        }])
        .execute(&tx)
        .await?;

        Invoice::insert([
            Invoice {
                id: ids.invoice1_id,
                tenant_id: ids.tenant_id,
                number: Some("INV-2026-001".to_owned()),
                customer_id: Some(ids.customer_id),
                seller_id: Some(ids.seller_id),
                language: None,
                issue_date: None,
                due_date: None,
                net_amount: Money(Decimal::ZERO),
                tax_amount: Money(Decimal::ZERO),
                total_amount: Money(Decimal::ZERO),
                notes: Some("Standard widget order".to_owned()),
                created_at: invoice1_time,
                updated_at: invoice1_time,
                deleted_at: None,
                version: 0,
            },
            Invoice {
                id: ids.invoice2_id,
                tenant_id: ids.tenant_id,
                number: Some("INV-2026-VIP".to_owned()),
                customer_id: Some(ids.customer_id),
                seller_id: Some(ids.seller_id),
                language: None,
                issue_date: None,
                due_date: None,
                net_amount: Money(Decimal::ZERO),
                tax_amount: Money(Decimal::ZERO),
                total_amount: Money(Decimal::ZERO),
                notes: Some("Priority VIP contract".to_owned()),
                created_at: invoice2_time,
                updated_at: invoice2_time,
                deleted_at: None,
                version: 0,
            },
            Invoice {
                id: ids.invoice3_id,
                tenant_id: ids.tenant_id,
                number: Some("INV-2025-OLD".to_owned()),
                customer_id: Some(ids.customer_id),
                seller_id: Some(ids.seller_id),
                language: None,
                issue_date: None,
                due_date: None,
                net_amount: Money(Decimal::ZERO),
                tax_amount: Money(Decimal::ZERO),
                total_amount: Money(Decimal::ZERO),
                notes: Some("Archived invoice".to_owned()),
                created_at: invoice3_time,
                updated_at: invoice3_time,
                deleted_at: Some(deleted_time),
                version: 0,
            },
        ])
        .execute(&tx)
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

        let rows: Vec<InvoiceRow> = row_specs
            .into_iter()
            .map(
                |(id, invoice_id, description, qty, unit, price, ts)| InvoiceRow {
                    id: InvoiceRowId(Uuid::parse_str(id).unwrap()),
                    tenant_id: ids.tenant_id,
                    invoice_id,
                    description: Some(description.to_owned()),
                    quantity: Some(Quantity(Decimal::new(qty, 0))),
                    unit: Some(Unit(unit.to_owned())),
                    unit_price: Some(Money(Decimal::new(price, 0))),
                    tax_rate: Some(vat_25),
                    net_amount: Money(Decimal::ZERO),
                    tax_amount: Money(Decimal::ZERO),
                    total_amount: Money(Decimal::ZERO),
                    created_at: ts,
                    updated_at: ts,
                    version: 0,
                },
            )
            .collect();

        InvoiceRow::insert(rows).execute(&tx).await?;

        Ok(ids)
    })
    .await
}

pub async fn setup_db(
    db: &(
         impl InsertExecutor<SellerInsert>
         + InsertExecutor<CustomerInsert>
         + InsertExecutor<InvoiceInsert>
         + InsertExecutor<InvoiceRowInsert>
     ),
) -> Result<SeedIds, Box<dyn std::error::Error + Send + Sync>> {
    init_schema(db).await?;
    seed_mockdata(db).await
}
