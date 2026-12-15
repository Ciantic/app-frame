pub mod customer;
pub mod customer_invoice_summary;
pub mod invoice;
pub mod invoice_row;
pub mod seller;

use appframe::db::Model;
use appframe::db::TableMeta;
use std::sync::LazyLock;

pub static MODELS: LazyLock<Vec<TableMeta>> = LazyLock::new(|| {
    vec![
        customer::Customer::meta().into_table(),
        invoice::Invoice::meta().into_table(),
        invoice_row::InvoiceRow::meta().into_table(),
        seller::Seller::meta().into_table(),
    ]
});
