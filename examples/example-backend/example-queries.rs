use appframe::db::AnyDb;
use appframe::db::DbProjection;
use appframe::db::QueryLimits;
use clap::Parser;
use example_backend::mockdata;
use invoice_service::db::models::customer::Customer;
use invoice_service::db::models::customer::CustomerId;
use invoice_service::db::models::invoice::Invoice;
use invoice_service::db::models::invoice::InvoiceId;
use invoice_service::db::models::invoice_row::InvoiceRow;
use invoice_service::db::models::invoice_row::InvoiceRowId;
use invoice_service::db::primitives::money::Money;
use invoice_service::db::primitives::quantity::Quantity;
#[cfg(feature = "postgres")]
use pgtest_server::PgtestServer;

/// Fields included with an invoice as its customer.
#[derive(Debug, serde::Serialize, DbProjection)]
#[db(model = Customer)]
struct CustomerSummary {
    id: CustomerId,
    name: String,
}

/// Fields included with an invoice as one of its rows.
#[derive(Debug, serde::Serialize, DbProjection)]
#[db(model = InvoiceRow)]
struct InvoiceRowSummary {
    id: InvoiceRowId,
    description: Option<String>,
    quantity: Option<Quantity>,
    total_amount: Money,
}

/// A single invoice together with its customer and rows.
#[derive(Debug, serde::Serialize, DbProjection)]
#[db(model = Invoice)]
struct InvoiceDetails {
    id: InvoiceId,
    number: Option<String>,
    total_amount: Money,

    #[db(relation = Invoice::CUSTOMER)]
    customer: Option<CustomerSummary>,

    #[db(relation = Invoice::ROWS)]
    rows: Vec<InvoiceRowSummary>,
}

#[derive(Parser)]
#[command(name = "example-queries")]
struct Cli {
    #[arg(long, env = "DATABASE_URL")]
    database_url: Option<String>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let cli = Cli::parse();
    let pool = match cli.database_url {
        Some(url) => AnyDb::connect(&url).await?,
        #[cfg(feature = "postgres")]
        None => AnyDb::from(PgtestServer::start().await.database().await),
        #[cfg(not(feature = "postgres"))]
        None => AnyDb::from(appframe::db::SqliteDb::connect_memory().await?),
    };
    let ids = mockdata::setup_db(&pool).await?;
    let graph = appframe::db::QueryGraph::new().add_model::<Invoice>();
    let limits = QueryLimits::default();

    let ic = Invoice::columns();
    let rc = InvoiceRow::columns();

    // Rows are ordered by a nested `include_many` query; the DTO loads every relation it declares.
    let details: Vec<InvoiceDetails> = Invoice::query()
        .filters([ic.id.eq(ids.invoice1_id)])
        .include_many(
            Invoice::ROWS,
            InvoiceRow::query().order_by([rc.total_amount.desc()]),
        )
        .plan_into(&pool, &limits)?
        .execute(&pool)
        .await?;

    println!("== DTO ==");
    println!("{}", serde_json::to_string_pretty(&details)?);

    let query = Invoice::query()
        .select([ic.id.column(), ic.number.column(), ic.total_amount.column()])
        .filters([ic.tenant_id.eq(ids.tenant_id), ic.deleted_at.is_null()])
        .order_by([ic.created_at.desc()])
        .include_many(
            Invoice::ROWS,
            InvoiceRow::query().select([
                rc.description.column(),
                rc.quantity.column(),
                rc.unit_price.column(),
                rc.total_amount.column(),
            ]),
        );

    let plan = query.plan_projections(&pool, &graph, &limits)?;
    println!("== Dynamic projection ==");
    println!("{plan}");
    let rows = plan.execute(&pool).await?;
    println!("{}", serde_json::to_string_pretty(&rows)?);

    let json = format!(
        r#"{{
  "select": ["id", "number", "total_amount"],
  "filters": {{"tenant_id": "{}", "deleted_at__is_null": true}},
  "order_by": ["created_at desc"],
  "include": {{
    "rows": {{
      "select": ["description", "quantity", "unit_price", "total_amount"]
    }}
  }}
}}"#,
        ids.tenant_id.0
    );

    // Tenant filters are added by the HTTP middleware; a direct query states them explicitly.
    let query = appframe::db::Query::<Invoice>::parse_with(&json, &graph, &limits)?;
    let plan = query.plan_projections(&pool, &graph, &limits)?;
    println!("== JSON ==");
    println!("{plan}");
    let rows = plan.execute(&pool).await?;
    println!("{}", serde_json::to_string_pretty(&rows)?);

    Ok(())
}
