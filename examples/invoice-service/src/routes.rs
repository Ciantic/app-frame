use crate::db::models::invoice::InvoiceId;
use crate::db::models::invoice_sent::InvoiceSentId;
use crate::db::schema::InvoiceDb;
use appframe::api::http_route;
use appframe::schema::Schema;
use serde::Deserialize;
use serde::Serialize;
use user_service::OwnerTenantIds;
use user_service::db::models::tenant::TenantId;
use user_service::tenant_permission;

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
