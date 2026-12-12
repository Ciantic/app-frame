use crate::auth::DevHeaderAuthenticator;
use crate::auth::DevSession;
use dbkit::QueryGraph;
use httpkit::Auth;
use httpkit::Router;
use httpkit::Stateful;
use httpkit::WithCtx;
use httpkit::authenticate;
use httpkit::delete_route;
use httpkit::http_route;
use httpkit::insert_route;
use httpkit::merge_route;
use httpkit::patch_route;
use httpkit::query_route;
use invoice_service::db::models::customer::Customer;
use invoice_service::db::models::customer_invoice_summary::CustomerInvoiceSummary;
use invoice_service::db::models::invoice::Invoice;
use invoice_service::db::models::invoice_row::InvoiceRow;
use invoice_service::db::models::seller::Seller;
use sqlx::PgPool;

#[derive(Clone, Stateful)]
pub struct AppState {
    pub db: PgPool,
}

#[http_route(text, get, "/health", not_batchable)]
pub fn health() -> &'static str {
    "ok"
}

pub fn build_router(auth: DevHeaderAuthenticator) -> Router<AppState> {
    let graph = QueryGraph::new()
        .add_model::<Invoice>()
        .add_model::<Customer>()
        .add_model::<InvoiceRow>()
        .add_model::<Seller>()
        .add_model::<CustomerInvoiceSummary>();

    Router::<WithCtx<Auth<DevSession>, AppState>>::new()
        .add_route(query_route::<Invoice>("/api/invoices").graph(graph.clone()))
        .add_route(query_route::<Customer>("/api/customers").graph(graph.clone()))
        .add_route(query_route::<InvoiceRow>("/api/invoice-rows").graph(graph.clone()))
        .add_route(query_route::<Seller>("/api/sellers").graph(graph.clone()))
        .add_route(
            query_route::<CustomerInvoiceSummary>("/api/customer-invoice-summaries")
                .graph(graph)
                // The model overrides the required permissions; this names the route's primary scope in the SDK.
                .permission("invoice", "read")
                // A subquery row carries no `#[db(tenant)]`, so the scope column is named explicitly.
                .tenant_column(Some("tenant_id")),
        )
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
        .with_middleware(authenticate(auth))
        .add_route(health::route())
}
