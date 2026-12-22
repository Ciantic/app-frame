use super::invoice_sent::InvoiceSentId;
use crate::db::primitives::money::Money;
use crate::db::primitives::quantity::Quantity;
use crate::db::primitives::tax_rate::TaxRate;
use crate::db::primitives::unit::Unit;
use appframe::db::SQLITE_UUIDV7_EXPR;
use appframe::db::db_model;
use user_service::db::models::tenant::TenantId;
use uuid::Uuid;

db_model! {
    pub type InvoiceRowSentId(Uuid) as postgres("uuid" = "uuidv7()") and sqlite("text" = SQLITE_UUIDV7_EXPR);

    pub table InvoiceRowSent("invoice_row_sent") {
        columns: {
            id: InvoiceRowSentId = inherit,
            tenant_id: TenantId,
            invoice_sent_id: InvoiceSentId,
            description: String as postgres("text") and sqlite("text"),
            quantity: Quantity,
            unit: Unit,
            unit_price: Money,
            tax_rate: TaxRate,
            net_amount: Money = inherit,
            tax_amount: Money = inherit,
            total_amount: Money = inherit,
        }

        primary_key: id,
        write_guards: tenant_id,

        foreign_keys: {
            tenant_id -> tenant(id),
            invoice_sent_id -> invoice_sent(id) [scope = tenant_id, on_delete = cascade],
        }

        indexes: [
            (invoice_sent_id),
        ]
    }
}
