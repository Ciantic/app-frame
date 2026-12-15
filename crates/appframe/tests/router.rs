use appframe::http::ApiError;
use appframe::http::ApiResult;
use appframe::http::Authenticator;
use appframe::http::BoxFuture;
use appframe::http::Middleware;
use appframe::http::Request;
use appframe::http::Router;
use appframe::http::StatusCode;
use appframe::http::authenticate;
use appframe::http::header;
use appframe::http::http_route;
use appframe::state::Auth;
use appframe::state::HasAuth;
use appframe::state::Stateful;
use appframe::state::WithCtx;
use serde::Deserialize;
use serde::Serialize;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::net::TcpStream;

#[derive(Clone, Stateful)]
struct AppState {
    prefix: String,
    multiplier: i64,
}

#[derive(Clone)]
struct UserSession {
    can_send: bool,
}

fn require_send<S>(scope: &'static str, action: &'static str) -> Middleware<S, S>
where
    S: HasAuth<Auth = UserSession> + Clone + Send + Sync + 'static,
{
    Middleware::guard(move |state: &S, _req: &Request| {
        let allowed = state.auth().can_send;
        async move { (!allowed).then(|| ApiError::Forbidden.into_response()) }
    })
    .with_meta(move |mut meta| {
        meta.add_permission(format!("{scope}:{action}"));
        meta
    })
}

#[derive(Clone, Copy)]
struct TokenAuth;

impl Authenticator<AppState> for TokenAuth {
    type Session = UserSession;

    fn authenticate<'a>(
        &'a self,
        _state: &'a AppState,
        req: &'a Request,
    ) -> BoxFuture<'a, Result<Self::Session, ApiError>> {
        Box::pin(async move {
            match req.header(&header::AUTHORIZATION) {
                Some("Bearer admin") => Ok(UserSession { can_send: true }),
                Some("Bearer guest") => Ok(UserSession { can_send: false }),
                _ => Err(ApiError::Unauthorized),
            }
        })
    }
}

#[http_route(text, get, "/health", not_batchable)]
fn health() -> &'static str {
    "ok"
}

#[derive(Deserialize)]
struct SearchParams {
    q: String,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
struct EchoResult {
    label: String,
    scaled: i64,
}

#[http_route(get, "/items/{id}")]
async fn get_item(
    #[dep] prefix: String,
    #[dep] multiplier: &i64,
    #[path] id: i64,
    #[query] params: SearchParams,
) -> ApiResult<EchoResult> {
    Ok(EchoResult {
        label: format!("{prefix}:{}:{id}", params.q),
        scaled: id * *multiplier,
    })
}

#[http_route(post, "/invoices/send", transactional)]
#[http_route_guard(
    where(S: HasAuth<Auth = UserSession>),
    before(require_send("invoice", "send"))
)]
async fn send_invoices(
    #[dep] session: UserSession,
    ids: Vec<u64>,
) -> ApiResult<(StatusCode, Vec<u64>)> {
    let _ = session;
    Ok((StatusCode::CREATED, ids))
}

#[test]
fn route_functions_remain_directly_callable() {
    assert_eq!(health(), "ok");
}

#[tokio::test]
async fn dispatches_bare_params_deps_path_query_and_permissions() {
    let state = AppState {
        prefix: "v1".to_owned(),
        multiplier: 3,
    };

    let protected = Router::<WithCtx<Auth<UserSession>, AppState>>::new()
        .add_route(get_item::route())
        .add_route(send_invoices::route());

    let router = Router::<AppState>::new()
        .scope(authenticate(TokenAuth), protected)
        .add_route(health::route())
        .compile();

    let health_res = router.call(&state, Request::get("/health")).await;
    assert_eq!(health_res.status, StatusCode::OK);
    assert_eq!(health_res.body.as_ref(), b"ok");

    let item_res = router
        .call(
            &state,
            Request::get("/items/7")
                .with_query("q=abc")
                .with_header(header::AUTHORIZATION, "Bearer guest"),
        )
        .await;
    assert_eq!(item_res.status, StatusCode::OK);
    let parsed: EchoResult = serde_json::from_slice(&item_res.body).unwrap();
    assert_eq!(
        parsed,
        EchoResult {
            label: "v1:abc:7".to_owned(),
            scaled: 21,
        }
    );

    let forbidden = router
        .call(
            &state,
            Request::post("/invoices/send")
                .with_header(header::AUTHORIZATION, "Bearer guest")
                .with_json(&vec![1_u64, 2]),
        )
        .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);

    let allowed = router
        .call(
            &state,
            Request::post("/invoices/send")
                .with_header(header::AUTHORIZATION, "Bearer admin")
                .with_json(&vec![1_u64, 2]),
        )
        .await;
    assert_eq!(allowed.status, StatusCode::CREATED);
    let sent: Vec<u64> = serde_json::from_slice(&allowed.body).unwrap();
    assert_eq!(sent, vec![1, 2]);
}

#[tokio::test]
async fn serves_real_http1_requests_over_tcp() {
    let state = AppState {
        prefix: "srv".to_owned(),
        multiplier: 2,
    };
    let router = Router::<AppState>::new()
        .add_route(health::route())
        .use_middleware(Middleware::identity());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let handle = tokio::spawn(async move {
        let _ = router.serve(state, listener).await;
    });

    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();

    let mut raw = String::new();
    stream.read_to_string(&mut raw).await.unwrap();
    assert!(raw.starts_with("HTTP/1.1 200 OK"), "{raw}");
    assert!(raw.ends_with("\r\n\r\nok"), "{raw}");

    handle.abort();
}
