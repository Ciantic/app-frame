use crate::db::models::invoice::InvoiceId;
use httpkit::ApiResult;
use httpkit::http::StatusCode;
use httpkit::http_route;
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
impl dbkit::Schema for SendInvoice {
    fn schema() -> dbkit::SchemaExpr {
        dbkit::SchemaExpr::obj(
            vec![
                dbkit::SchemaField::new("id", <InvoiceId as dbkit::Schema>::schema(), false),
                dbkit::SchemaField::new("tenant_id", <TenantId as dbkit::Schema>::schema(), false),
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
