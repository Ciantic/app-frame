use crate::router::AppState;
use appframe::http::ApiError;
use appframe::http::Authenticator;
use appframe::http::BoxFuture;
use appframe::http::HeaderName;
use appframe::http::Request;
use uuid::Uuid;

static X_USER_ID: HeaderName = HeaderName::from_static("x-user-id");

#[derive(Debug, Clone, Copy)]
pub struct UserSession {
    pub user_id: Uuid,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct HeaderAuthenticator;

impl Authenticator<AppState> for HeaderAuthenticator {
    type Session = UserSession;

    fn authenticate<'a>(
        &'a self,
        _state: &'a AppState,
        req: &'a Request,
    ) -> BoxFuture<'a, Result<Self::Session, ApiError>> {
        Box::pin(async move {
            let raw = req.header(&X_USER_ID).ok_or(ApiError::Unauthorized)?;
            let user_id = Uuid::parse_str(raw).map_err(|_| ApiError::Unauthorized)?;
            Ok(UserSession { user_id })
        })
    }
}
