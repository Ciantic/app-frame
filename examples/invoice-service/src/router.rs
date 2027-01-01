use crate::db::models::customer::Customer;
use crate::db::models::customer_invoice_summary::CustomerInvoiceSummary;
use crate::db::models::invoice::Invoice;
use crate::db::models::invoice_row::InvoiceRow;
use crate::db::models::seller::Seller;
use crate::db::schema::InvoiceSchema;
use crate::operations::invoice::send_invoices;
use appframe::api::Router;
use appframe::crud::delete_route;
use appframe::crud::insert_route;
use appframe::crud::merge_route;
use appframe::crud::patch_route;
use appframe::crud::query_route;
use appframe::db::AnyDb;
use appframe::state::HasAuth;
use appframe::state::HasDb;
use user_service::permissions::TenantSession;
use user_service::permissions::TenantUserAuth;

pub fn build_router<S, Sess>() -> Router<S>
where
    S: HasDb<InvoiceSchema, Db = AnyDb>
        + HasAuth<Auth = TenantUserAuth<Sess>>
        + Clone
        + Send
        + Sync
        + 'static,
    Sess: TenantSession + Send + Sync + 'static,
{
    Router::<S>::new()
        .add_route(query_route::<Invoice>("/api/invoices").service::<InvoiceSchema>())
        .add_route(query_route::<Customer>("/api/customers").service::<InvoiceSchema>())
        .add_route(query_route::<InvoiceRow>("/api/invoice-rows").service::<InvoiceSchema>())
        .add_route(query_route::<Seller>("/api/sellers").service::<InvoiceSchema>())
        .add_route(
            query_route::<CustomerInvoiceSummary>("/api/customer-invoice-summaries")
                .service::<InvoiceSchema>(),
        )
        .add_route(insert_route::<Invoice>("/api/invoices").service::<InvoiceSchema>())
        .add_route(insert_route::<Customer>("/api/customers").service::<InvoiceSchema>())
        .add_route(insert_route::<InvoiceRow>("/api/invoice-rows").service::<InvoiceSchema>())
        .add_route(insert_route::<Seller>("/api/sellers").service::<InvoiceSchema>())
        .add_route(patch_route::<Invoice>("/api/invoices").service::<InvoiceSchema>())
        .add_route(patch_route::<Customer>("/api/customers").service::<InvoiceSchema>())
        .add_route(patch_route::<InvoiceRow>("/api/invoice-rows").service::<InvoiceSchema>())
        .add_route(patch_route::<Seller>("/api/sellers").service::<InvoiceSchema>())
        .add_route(merge_route::<Invoice>("/api/invoices").service::<InvoiceSchema>())
        .add_route(merge_route::<Customer>("/api/customers").service::<InvoiceSchema>())
        .add_route(merge_route::<InvoiceRow>("/api/invoice-rows").service::<InvoiceSchema>())
        .add_route(merge_route::<Seller>("/api/sellers").service::<InvoiceSchema>())
        .add_route(delete_route::<Invoice>("/api/invoices").service::<InvoiceSchema>())
        .add_route(delete_route::<Customer>("/api/customers").service::<InvoiceSchema>())
        .add_route(delete_route::<InvoiceRow>("/api/invoice-rows").service::<InvoiceSchema>())
        .add_route(delete_route::<Seller>("/api/sellers").service::<InvoiceSchema>())
        .add_route(send_invoices::route())
}
