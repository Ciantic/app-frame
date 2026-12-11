use httpkit::Router;
use httpkit::Stateful;
use httpkit::http_route;

#[derive(Clone, Stateful)]
struct AppState {
    _db: String,
}

#[http_route(post, "/secret", permission = "secret:read")]
fn secret() -> &'static str {
    "hidden"
}

fn main() {
    let _router = Router::<AppState>::new().add_route(secret::route());
}
