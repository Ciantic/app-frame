use crate::auth::DevHeaderAuthenticator;
use crate::auth::DevSession;
use appframe::crud::delete_route;
use appframe::crud::insert_route;
use appframe::crud::merge_route;
use appframe::crud::patch_route;
use appframe::crud::query_route;
use appframe::db::Db;
use appframe::http::Router;
use appframe::http::authenticate;
use appframe::http::http_route;
use appframe::state::Auth;
use appframe::state::Stateful;
use appframe::state::WithCtx;
use invoice_service::db::models::customer::Customer;
use invoice_service::db::models::customer_invoice_summary::CustomerInvoiceSummary;
use invoice_service::db::models::invoice::Invoice;
use invoice_service::db::models::invoice_row::InvoiceRow;
use invoice_service::db::models::seller::Seller;
use invoice_service::routes::send_invoice;
use user_service::permissions::TenantAuth;

#[derive(Clone, Stateful)]
pub struct AppState {
    pub db: Db,
}

type RequestState = WithCtx<Auth<TenantAuth<DevSession>>, AppState>;

#[http_route(text, get, "/health", not_batchable)]
pub fn health() -> &'static str {
    "ok"
}

pub fn build_router(auth: DevHeaderAuthenticator) -> Router<AppState> {
    Router::<RequestState>::new()
        .add_route(query_route::<Invoice>("/api/invoices"))
        .add_route(query_route::<Customer>("/api/customers"))
        .add_route(query_route::<InvoiceRow>("/api/invoice-rows"))
        .add_route(query_route::<Seller>("/api/sellers"))
        .add_route(query_route::<CustomerInvoiceSummary>(
            "/api/customer-invoice-summaries",
        ))
        .add_route(insert_route::<Invoice>("/api/invoices"))
        .add_route(insert_route::<Customer>("/api/customers"))
        .add_route(insert_route::<InvoiceRow>("/api/invoice-rows"))
        .add_route(insert_route::<Seller>("/api/sellers"))
        .add_route(patch_route::<Invoice>("/api/invoices"))
        .add_route(patch_route::<Customer>("/api/customers"))
        .add_route(patch_route::<InvoiceRow>("/api/invoice-rows"))
        .add_route(patch_route::<Seller>("/api/sellers"))
        .add_route(merge_route::<Invoice>("/api/invoices"))
        .add_route(merge_route::<Customer>("/api/customers"))
        .add_route(merge_route::<InvoiceRow>("/api/invoice-rows"))
        .add_route(merge_route::<Seller>("/api/sellers"))
        .add_route(delete_route::<Invoice>("/api/invoices"))
        .add_route(delete_route::<Customer>("/api/customers"))
        .add_route(delete_route::<InvoiceRow>("/api/invoice-rows"))
        .add_route(delete_route::<Seller>("/api/sellers"))
        .add_route(send_invoice::route())
        .with_middleware(authenticate(auth))
        .add_route(health::route())
}
