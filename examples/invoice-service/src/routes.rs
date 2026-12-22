use crate::db::models::invoice::InvoiceId;
use crate::db::schema::InvoiceDb;
use appframe::api::http_route;
use appframe::db::SQLITE_UUIDV7_EXPR;
use appframe::db::db_model;
use appframe::schema::Schema;
use serde::Deserialize;
use serde::Serialize;
use user_service::OwnerTenantIds;
use user_service::db::models::tenant::TenantId;
use user_service::tenant_permission;
use uuid::Uuid;

db_model! {
    pub type InvoiceSentId(Uuid) as postgres("uuid" = "uuidv7()") and sqlite("text" = SQLITE_UUIDV7_EXPR);
}

#[derive(Debug, Clone, Serialize, Deserialize, OwnerTenantIds, Schema)]
pub struct SendInvoice {
    pub id: InvoiceId,
    pub tenant_id: TenantId,
}

#[tenant_permission("invoice:send")]
#[http_route(post, "/api/invoices/send")]
pub fn send_invoice(#[database] _db: InvoiceDb, invoices: Vec<SendInvoice>) -> Vec<InvoiceSentId> {
    let placeholder = InvoiceSentId(uuid::uuid!("01950000-0000-7000-8000-000000000000"));
    vec![placeholder; invoices.len()]
}
