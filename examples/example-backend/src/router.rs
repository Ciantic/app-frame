use crate::auth::DevHeaderAuthenticator;
use crate::schema::BusinessDb;
use appframe::api::Router;
use appframe::api::authenticate;
use appframe::api::http_route;
use appframe::api::ws_route;
use appframe::db::Database;
use appframe::schema::Schema;
use appframe::state::Stateful;
use invoice_service::db::schema::InvoiceSchema;
use serde::Serialize;
use std::pin::Pin;
use std::task::Context;
use std::task::Poll;
use std::time::Duration;
use user_service::db::schema::UserSchema;

#[derive(Clone, Stateful)]
pub struct AppState {
    #[state(services(UserSchema, InvoiceSchema))]
    pub business: Database<BusinessDb>,
}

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
    invoice_service::router::build_router()
        .add_route(clock::route())
        .with_middleware(authenticate(auth))
        .add_route(health::route())
}
