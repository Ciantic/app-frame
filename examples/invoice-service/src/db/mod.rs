pub mod models;
pub mod primitives;
pub mod schema;

/// Service-level query graph connecting the invoice tables and the customer summary.
pub fn query_graph() -> dbkit::QueryGraph {
    dbkit::QueryGraph::new()
        .with_relation(models::invoice::Invoice::CUSTOMER)
        .with_relation(models::invoice::Invoice::ROWS)
        .with_relation(models::customer::Customer::INVOICES)
        .with_relation(models::customer_invoice_summary::CustomerInvoiceSummary::CUSTOMER)
        .with_relation(models::customer::Customer::INVOICE_SUMMARY)
}
