use crate::db::models::invoice::InvoiceId;
use appframe::api::ApiResult;
use appframe::api::StatusCode;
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

pub type InvoiceDb<B = appframe::db::AnyDialect> =
    appframe::db::DbFor<crate::db::schema::InvoiceSchema, B>;

#[tenant_permission("invoice:send")]
#[http_route(post, "/api/invoices/send")]
pub async fn send_invoice(
    #[database] _db: InvoiceDb,
    _invoices: Vec<SendInvoice>,
) -> ApiResult<StatusCode> {
    Ok(StatusCode::OK)
}
