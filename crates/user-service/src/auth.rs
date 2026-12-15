use crate::db::models::tenant::TenantId;
use crate::db::models::user_session::UserSession;
use crate::db::primitives::session_token::SessionToken;
use crate::state::AppState;
use chrono::Utc;
use http::header;
use httpkit::Authenticator;
use httpkit::http::BoxFuture;
use httpkit::http::Request;
use sha2::Digest;
use sha2::Sha256;

/// The cookie that carries the raw session token; a bearer token is the fallback.
pub const SESSION_COOKIE: &str = "session";

#[derive(Debug, Clone, httpkit::SessionAuth)]
pub struct CurrentSession(pub UserSession);

impl httpkit::Session for CurrentSession {
    type TenantId = TenantId;

    fn has_permission(&self, permission: &httpkit::Permission<TenantId>) -> bool {
        self.0.has_permission(permission)
    }
}

/// Authenticates incoming requests via session cookie or bearer token against PostgreSQL.
#[derive(Debug, Clone, Copy, Default)]
pub struct SessionAuthenticator;

impl Authenticator<AppState> for SessionAuthenticator {
    type Session = CurrentSession;

    fn authenticate<'a>(
        &'a self,
        state: &'a AppState,
        req: &'a Request,
    ) -> BoxFuture<'a, Result<Self::Session, httpkit::ApiError>> {
        Box::pin(async move {
            let token = session_token(req).ok_or(httpkit::ApiError::Unauthorized)?;
            let hash = hex::encode(Sha256::digest(token.as_bytes()));

            let session = UserSession::query()
                .filters([UserSession::columns().token_hash.eq(SessionToken(hash))])
                .limit(1)
                .build()?
                .fetch_optional(&state.db)
                .await
                .map_err(httpkit::ApiError::from)?;

            match session {
                Some(session)
                    if session.revoked_at.is_none() && session.expires_at > Utc::now() =>
                {
                    Ok(CurrentSession(session))
                }
                _ => Err(httpkit::ApiError::Unauthorized),
            }
        })
    }
}

fn session_token(req: &Request) -> Option<&str> {
    if let Some(cookie) = req.header(&header::COOKIE) {
        for part in cookie.split(';') {
            let mut pair = part.trim().splitn(2, '=');
            let Some(name) = pair.next() else {
                continue;
            };
            let Some(value) = pair.next() else {
                continue;
            };

            if name == SESSION_COOKIE && !value.is_empty() {
                return Some(value);
            }
        }
    }

    let value = req.header(&header::AUTHORIZATION)?;

    value
        .strip_prefix("Bearer ")
        .map(str::trim)
        .filter(|value| !value.is_empty())
}
