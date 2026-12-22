use crate::db::models::user_session::UserSession;
use crate::db::primitives::session_token::SessionToken;
use crate::db::schema::UserSchema;
use crate::permissions::TenantUserAuth;
use appframe::api::ApiError;
use appframe::api::Authenticator;
use appframe::api::BoxFuture;
use appframe::api::Request;
use appframe::db::QueryExecutor;
use appframe::state::HasDb;
use chrono::Utc;
use http::header;
use sha2::Digest;
use sha2::Sha256;

/// The cookie that carries the raw session token; a bearer token is the fallback.
pub const SESSION_COOKIE: &str = "session";

pub type CurrentSession = TenantUserAuth<UserSession>;

/// Authenticates incoming requests via session cookie or bearer token against the database.
#[derive(Debug, Clone, Copy, Default)]
pub struct SessionAuthenticator;

impl<S> Authenticator<S> for SessionAuthenticator
where
    S: HasDb<UserSchema> + Sync,
    S::Db: QueryExecutor,
{
    type Session = CurrentSession;

    const DATABASE_SLOT: Option<&'static str> = Some(S::SLOT);

    fn authenticate<'a>(
        &'a self,
        state: &'a S,
        req: &'a Request,
    ) -> BoxFuture<'a, Result<Self::Session, ApiError>> {
        Box::pin(async move {
            let token = session_token(req).ok_or(ApiError::Unauthorized)?;
            let hash = hex::encode(Sha256::digest(token.as_bytes()));

            let session = UserSession::query()
                .filters([UserSession::columns().token_hash.eq(SessionToken(hash))])
                .limit(1)
                .fetch_optional(state.db())
                .await
                .map_err(ApiError::from)?;

            match session {
                Some(session)
                    if session.revoked_at.is_none() && session.expires_at > Utc::now() =>
                {
                    Ok(TenantUserAuth(session))
                }
                _ => Err(ApiError::Unauthorized),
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
