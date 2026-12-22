pub mod customer;
pub mod customer_invoice_summary;
pub mod invoice;
pub mod invoice_row;
pub mod seller;

use appframe::db::TableMeta;
use std::sync::LazyLock;

appframe::service_schema! {
    pub InvoiceSchema<B> {
        tables: [customer::Customer, invoice::Invoice, invoice_row::InvoiceRow, seller::Seller], subqueries: [customer_invoice_summary::CustomerInvoiceSummary => [invoice::Invoice]]
    }
}

pub static MODELS: LazyLock<Vec<TableMeta>> = LazyLock::new(InvoiceSchema::tables);
