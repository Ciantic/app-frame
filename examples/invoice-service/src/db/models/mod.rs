pub mod customer;
pub mod customer_invoice_summary;
pub mod invoice;
pub mod invoice_row;
pub mod invoice_row_sent;
pub mod invoice_sent;
pub mod seller;

use appframe::db::TableMeta;
use std::sync::LazyLock;

appframe::service_schema! {
    pub InvoiceSchema<B> {
        tables: [
            customer::Customer,
            invoice::Invoice,
            invoice_row::InvoiceRow,
            seller::Seller,
            invoice_sent::InvoiceSent,
            invoice_row_sent::InvoiceRowSent,
        ],
        subqueries: [customer_invoice_summary::CustomerInvoiceSummary => [invoice::Invoice]]
    }
}

pub static MODELS: LazyLock<Vec<TableMeta>> = LazyLock::new(InvoiceSchema::tables);
