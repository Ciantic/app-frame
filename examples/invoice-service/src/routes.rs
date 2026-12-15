use crate::db::models::invoice::InvoiceId;
use appframe::http::ApiResult;
use appframe::http::StatusCode;
use appframe::http::http_route;
use serde::Deserialize;
use serde::Serialize;
use user_service::OwnerTenantIds;
use user_service::db::models::tenant::TenantId;
use user_service::tenant_permission;

#[derive(Debug, Clone, Serialize, Deserialize, OwnerTenantIds)]
pub struct SendInvoice {
    pub id: InvoiceId,
    pub tenant_id: TenantId,
}

// TODO: We need a way to derive the schema
impl appframe::schema::Schema for SendInvoice {
    fn schema() -> appframe::schema::SchemaExpr {
        appframe::schema::SchemaExpr::obj(
            vec![
                appframe::schema::SchemaField::new(
                    "id",
                    <InvoiceId as appframe::schema::Schema>::schema(),
                    false,
                ),
                appframe::schema::SchemaField::new(
                    "tenant_id",
                    <TenantId as appframe::schema::Schema>::schema(),
                    false,
                ),
            ],
            None,
        )
    }
}

#[tenant_permission("invoice:send")]
#[http_route(post, "/api/invoices/send")]
pub async fn send_invoice(_invoices: Vec<SendInvoice>) -> ApiResult<StatusCode> {
    Ok(StatusCode::OK)
}
