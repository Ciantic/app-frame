use crate::auth::DevHeaderAuthenticator;
use crate::auth::DevSession;
use crate::schema::BusinessDb;
use appframe::api::Router;
use appframe::api::authenticate;
use appframe::api::http_route;
use appframe::api::ws_route;
use appframe::crud::delete_route;
use appframe::crud::insert_route;
use appframe::crud::merge_route;
use appframe::crud::patch_route;
use appframe::crud::query_route;
use appframe::db::Database;
use appframe::schema::Schema;
use appframe::state::Auth;
use appframe::state::Stateful;
use appframe::state::WithCtx;
use invoice_service::db::models::customer::Customer;
use invoice_service::db::models::customer_invoice_summary::CustomerInvoiceSummary;
use invoice_service::db::models::invoice::Invoice;
use invoice_service::db::models::invoice_row::InvoiceRow;
use invoice_service::db::models::seller::Seller;
use invoice_service::db::schema::InvoiceSchema;
use invoice_service::routes::send_invoice;
use serde::Serialize;
use std::pin::Pin;
use std::task::Context;
use std::task::Poll;
use std::time::Duration;
use user_service::db::schema::UserSchema;
use user_service::permissions::TenantUserAuth;

#[derive(Clone, Stateful)]
pub struct AppState {
    #[state(services(UserSchema, InvoiceSchema))]
    pub business: Database<BusinessDb>,
}

type RequestState = WithCtx<Auth<TenantUserAuth<DevSession>>, AppState>;

#[http_route(text, get, "/health", not_batchable, no_ws)]
pub fn health() -> &'static str {
    "ok"
}

#[derive(Serialize, Schema)]
pub struct ClockTick {
    pub now: String,
}

pub struct ClockStream {
    interval: tokio::time::Interval,
}

impl futures_core::Stream for ClockStream {
    type Item = ClockTick;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.interval.poll_tick(cx) {
            Poll::Ready(_) => Poll::Ready(Some(ClockTick {
                now: chrono::Utc::now().to_rfc3339(),
            })),
            Poll::Pending => Poll::Pending,
        }
    }
}

#[ws_route("clock", event = ClockTick)]
pub fn clock() -> ClockStream {
    ClockStream {
        interval: tokio::time::interval(Duration::from_secs(1)),
    }
}

pub fn build_router(auth: DevHeaderAuthenticator) -> Router<AppState> {
    Router::<RequestState>::new()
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
        .add_route(send_invoice::route())
        .add_route(clock::route())
        .with_middleware(authenticate(auth))
        .add_route(health::route())
}
