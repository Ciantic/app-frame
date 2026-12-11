pub mod models;
pub mod primitives;
pub mod schema;

/// Service-level query graph connecting `Invoice`, `Customer`, and `InvoiceRow`.
pub fn query_graph() -> dbkit::QueryGraph {
    dbkit::QueryGraph::new()
        .with_relation(models::invoice::Invoice::CUSTOMER)
        .with_relation(models::invoice::Invoice::ROWS)
        .with_relation(models::customer::Customer::INVOICES)
}
