use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use argon2::{
    password_hash::{Error as PasswordHashError, PasswordHash, PasswordVerifier},
    Argon2,
};
use axum::{
    body::Body,
    extract::State,
    http::{
        header::{AUTHORIZATION, COOKIE, SET_COOKIE},
        HeaderMap, HeaderValue, Request, StatusCode,
    },
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};

use crate::main_lib::AppState;

/// Controls when the `Secure` attribute is set on session cookies.
///
/// - `Auto`: set `Secure` only when `X-Forwarded-Proto: https` is present (default).
/// - `Always`: always set `Secure` (use when TLS is guaranteed but the header is absent).
/// - `Never`: never set `Secure` (plain HTTP without a reverse proxy).
#[derive(Clone, Debug)]
pub enum CookieSecurePolicy {
    Auto,
    Always,
    Never,
}

impl std::fmt::Display for CookieSecurePolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Auto => write!(f, "auto (Secure only when X-Forwarded-Proto: https)"),
            Self::Always => write!(f, "always (Secure flag always set)"),
            Self::Never => write!(f, "never (Secure flag never set)"),
        }
    }
}

#[derive(Clone)]
pub struct AuthConfig {
    pub password_hash: Option<String>,
    pub jwt_secret: Vec<u8>,
    pub access_token_ttl: Duration,
    pub cookie_secure: CookieSecurePolicy,
}

#[derive(Clone)]
pub struct OrusAuthConfig {
    pub supabase_url: String,
    pub supabase_anon_key: String,
}

pub struct AuthManager {
    password_hash: Option<String>,
    encoding_key: EncodingKey,
    decoding_key: DecodingKey,
    validation: Validation,
    token_ttl: Duration,
    cookie_secure: CookieSecurePolicy,
}

pub struct OrusAuthManager {
    client: reqwest::Client,
    user_info_url: String,
    user_roles_url: String,
    supabase_anon_key: String,
}

/// Orus user behind the request session; empty for password/local sessions
/// and for sessions issued before identities were carried.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionUser {
    pub user_id: Option<String>,
    pub role: Option<String>,
}

impl SessionUser {
    pub fn has_role(&self, roles: &[&str]) -> bool {
        self.role.as_deref().is_some_and(|r| roles.contains(&r))
    }
}

#[derive(Debug)]
pub enum AuthError {
    Unauthorized,
    InvalidCredentials,
    NotConfigured,
    Disabled(String),
    Internal(String),
}

#[derive(Serialize)]
struct AuthErrorBody {
    code: u16,
    message: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Claims {
    sub: String,
    exp: usize,
    iat: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role: Option<String>,
}

impl Claims {
    fn session_user(&self) -> SessionUser {
        SessionUser {
            user_id: self.uid.clone(),
            role: self.role.clone(),
        }
    }
}

#[derive(Deserialize)]
pub struct LoginRequest {
    pub password: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginResponse {
    pub authenticated: bool,
    pub expires_in: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthStatusResponse {
    pub requires_password: bool,
}

impl AuthManager {
    pub fn new(config: &AuthConfig) -> anyhow::Result<Self> {
        if let Some(password_hash) = &config.password_hash {
            PasswordHash::new(password_hash)?;
        }
        let encoding_key = EncodingKey::from_secret(&config.jwt_secret);
        let decoding_key = DecodingKey::from_secret(&config.jwt_secret);
        let mut validation = Validation::new(Algorithm::HS256);
        validation.validate_exp = true;
        Ok(Self {
            password_hash: config.password_hash.clone(),
            encoding_key,
            decoding_key,
            validation,
            token_ttl: config.access_token_ttl,
            cookie_secure: config.cookie_secure.clone(),
        })
    }

    pub fn password_enabled(&self) -> bool {
        self.password_hash.is_some()
    }

    pub fn verify_password(&self, candidate: &str) -> Result<(), AuthError> {
        let password_hash = self.password_hash.as_ref().ok_or_else(|| {
            AuthError::Disabled("Password login is disabled for this server".into())
        })?;
        let parsed = PasswordHash::new(password_hash).map_err(|e| {
            AuthError::Internal(format!("Invalid password hash configuration: {e}"))
        })?;
        Argon2::default()
            .verify_password(candidate.as_bytes(), &parsed)
            .map_err(|err| match err {
                PasswordHashError::Password => AuthError::InvalidCredentials,
                other => AuthError::Internal(format!("Password verification failed: {other}")),
            })
    }

    pub fn issue_token(&self, user: &SessionUser) -> Result<String, AuthError> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| AuthError::Internal("System clock is before UNIX_EPOCH".into()))?;
        let exp = now + self.token_ttl;
        let claims = Claims {
            sub: "wealthfolio-web".to_string(),
            iat: now.as_secs() as usize,
            exp: exp.as_secs() as usize,
            uid: user.user_id.clone(),
            role: user.role.clone(),
        };
        encode(&Header::default(), &claims, &self.encoding_key)
            .map_err(|e| AuthError::Internal(format!("Failed to sign token: {e}")))
    }

    pub(crate) fn validate_token(&self, token: &str) -> Result<Claims, AuthError> {
        decode::<Claims>(token, &self.decoding_key, &self.validation)
            .map(|data| data.claims)
            .map_err(|err| match err.kind() {
                jsonwebtoken::errors::ErrorKind::ExpiredSignature
                | jsonwebtoken::errors::ErrorKind::InvalidToken
                | jsonwebtoken::errors::ErrorKind::InvalidSignature
                | jsonwebtoken::errors::ErrorKind::MissingRequiredClaim(_) => {
                    AuthError::Unauthorized
                }
                other => AuthError::Internal(format!("Failed to validate token: {other:?}")),
            })
    }

    /// Returns `true` if the token is past 50% of its TTL and should be refreshed.
    pub(crate) fn should_refresh(&self, claims: &Claims) -> bool {
        let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return false;
        };
        let elapsed = now.as_secs().saturating_sub(claims.iat as u64);
        elapsed > self.token_ttl.as_secs() / 2
    }

    pub fn expires_in(&self) -> Duration {
        self.token_ttl
    }

    /// Resolve whether the `Secure` cookie attribute should be set for this request.
    pub fn should_secure_cookie(&self, headers: &HeaderMap) -> bool {
        match &self.cookie_secure {
            CookieSecurePolicy::Always => true,
            CookieSecurePolicy::Never => false,
            CookieSecurePolicy::Auto => headers
                .get("x-forwarded-proto")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| {
                    v.split(',')
                        .next()
                        .is_some_and(|p| p.trim().eq_ignore_ascii_case("https"))
                }),
        }
    }
}

impl OrusAuthManager {
    pub fn new(config: &OrusAuthConfig) -> anyhow::Result<Self> {
        let supabase_url = config.supabase_url.trim().trim_end_matches('/');
        let supabase_anon_key = config.supabase_anon_key.trim();

        if supabase_url.is_empty() {
            anyhow::bail!("Orus Supabase URL must not be empty");
        }
        if supabase_anon_key.is_empty() {
            anyhow::bail!("Orus Supabase anon key must not be empty");
        }

        Ok(Self {
            client: reqwest::Client::new(),
            user_info_url: format!("{supabase_url}/auth/v1/user"),
            user_roles_url: format!("{supabase_url}/rest/v1/user_roles"),
            supabase_anon_key: supabase_anon_key.to_string(),
        })
    }

    /// Validates a Supabase access token and resolves the user and their app role.
    pub async fn validate_token(&self, token: &str) -> Result<SessionUser, AuthError> {
        let response = self
            .client
            .get(&self.user_info_url)
            .header("apikey", &self.supabase_anon_key)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|err| AuthError::Internal(format!("Failed to validate Orus token: {err}")))?;

        match response.status() {
            StatusCode::OK => {}
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                return Err(AuthError::Unauthorized)
            }
            status => {
                return Err(AuthError::Internal(format!(
                    "Unexpected Orus auth response status: {status}"
                )))
            }
        }

        #[derive(Deserialize)]
        struct UserInfo {
            id: String,
        }
        let user: UserInfo = response
            .json()
            .await
            .map_err(|err| AuthError::Internal(format!("Invalid Orus user payload: {err}")))?;
        let role = self.fetch_role(token, &user.id).await?;
        Ok(SessionUser {
            user_id: Some(user.id),
            role,
        })
    }

    /// Reads the user's role with their own token (RLS lets a user read their role).
    async fn fetch_role(&self, token: &str, user_id: &str) -> Result<Option<String>, AuthError> {
        #[derive(Deserialize)]
        struct RoleRow {
            role: String,
        }
        let response = self
            .client
            .get(&self.user_roles_url)
            .query(&[("select", "role"), ("user_id", &format!("eq.{user_id}"))])
            .header("apikey", &self.supabase_anon_key)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|err| AuthError::Internal(format!("Failed to read the Orus role: {err}")))?;
        if !response.status().is_success() {
            return Err(AuthError::Internal(format!(
                "Unexpected Orus role response status: {}",
                response.status()
            )));
        }
        let rows: Vec<RoleRow> = response
            .json()
            .await
            .map_err(|err| AuthError::Internal(format!("Invalid Orus role payload: {err}")))?;
        Ok(rows.into_iter().next().map(|r| r.role))
    }
}

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            AuthError::Unauthorized => (StatusCode::UNAUTHORIZED, "Unauthorized".to_string()),
            AuthError::InvalidCredentials => {
                (StatusCode::UNAUTHORIZED, "Invalid password".to_string())
            }
            AuthError::NotConfigured => (
                StatusCode::NOT_FOUND,
                "Authentication is not configured for this server".to_string(),
            ),
            AuthError::Disabled(message) => (StatusCode::FORBIDDEN, message),
            AuthError::Internal(msg) => (StatusCode::INTERNAL_SERVER_ERROR, msg),
        };
        let body = Json(AuthErrorBody {
            code: status.as_u16(),
            message,
        });
        (status, body).into_response()
    }
}

/// Derives separate JWT signing and secrets-encryption keys from a master key using HKDF-SHA256.
pub fn derive_keys(master: &[u8]) -> ([u8; 32], [u8; 32]) {
    use hkdf::Hkdf;
    use sha2::Sha256;

    let hk = Hkdf::<Sha256>::new(None, master);
    let mut jwt_key = [0u8; 32];
    hk.expand(b"wealthfolio-jwt", &mut jwt_key)
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    let mut secrets_key = [0u8; 32];
    hk.expand(b"wealthfolio-secrets", &mut secrets_key)
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    (jwt_key, secrets_key)
}

pub fn decode_secret_key(raw: &str) -> anyhow::Result<Vec<u8>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        anyhow::bail!("JWT secret cannot be empty");
    }
    let decoded = match BASE64.decode(trimmed) {
        Ok(bytes) => bytes,
        Err(_) if trimmed.len() == 32 => trimmed.as_bytes().to_vec(),
        Err(_) => {
            anyhow::bail!("JWT secret must be base64 encoded or a 32-byte ASCII string")
        }
    };

    if decoded.len() != 32 {
        anyhow::bail!("JWT secret must decode to exactly 32 bytes");
    }

    Ok(decoded)
}

const SESSION_COOKIE_NAME: &str = "wf_session";

fn build_session_cookie(token: &str, max_age_secs: u64, secure: bool) -> String {
    let secure_attr = if secure { "; Secure" } else { "" };
    format!(
        "{SESSION_COOKIE_NAME}={token}; HttpOnly; SameSite=Lax; Path=/api; Max-Age={max_age_secs}{secure_attr}"
    )
}

pub async fn login(
    axum::extract::State(state): axum::extract::State<Arc<AppState>>,
    headers: HeaderMap,
    Json(payload): Json<LoginRequest>,
) -> Result<Response, AuthError> {
    if state.orus_auth.is_some() {
        return Err(AuthError::Disabled(
            "Password login is disabled. Authenticate with Orus instead.".into(),
        ));
    }

    let auth = state.auth.as_ref().ok_or(AuthError::NotConfigured)?.clone();
    auth.verify_password(&payload.password)?;
    let token = auth.issue_token(&SessionUser::default())?;
    let ttl_secs = auth.expires_in().as_secs();
    let cookie_value = build_session_cookie(&token, ttl_secs, auth.should_secure_cookie(&headers));

    let body = LoginResponse {
        authenticated: true,
        expires_in: ttl_secs,
    };

    let mut response = Json(body).into_response();
    response.headers_mut().insert(
        SET_COOKIE,
        HeaderValue::from_str(&cookie_value)
            .map_err(|e| AuthError::Internal(format!("Failed to set cookie: {e}")))?,
    );
    Ok(response)
}

pub async fn logout(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let secure = state
        .auth
        .as_ref()
        .is_some_and(|a| a.should_secure_cookie(&headers));
    let cookie_value = build_session_cookie("", 0, secure);
    let mut response = StatusCode::NO_CONTENT.into_response();
    if let Ok(val) = HeaderValue::from_str(&cookie_value) {
        response.headers_mut().insert(SET_COOKIE, val);
    }
    response
}

pub async fn auth_me(
    State(state): State<Arc<AppState>>,
    request: Request<Body>,
) -> Result<Json<serde_json::Value>, AuthError> {
    let Some(auth) = state.auth.clone() else {
        return Ok(Json(serde_json::json!({"authenticated": true})));
    };
    let token = extract_token(&request)?;
    let user = auth.validate_token(&token)?.session_user();
    Ok(Json(serde_json::json!({
        "authenticated": true,
        "userId": user.user_id,
        "role": user.role,
    })))
}

pub async fn auth_status(
    axum::extract::State(state): axum::extract::State<Arc<AppState>>,
) -> Json<AuthStatusResponse> {
    Json(AuthStatusResponse {
        requires_password: state
            .auth
            .as_ref()
            .is_some_and(|auth| auth.password_enabled())
            && state.orus_auth.is_none(),
    })
}

pub async fn establish_orus_session(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    request: Request<Body>,
) -> Result<Response, AuthError> {
    let auth = state.auth.as_ref().ok_or(AuthError::NotConfigured)?.clone();
    let orus_auth = state
        .orus_auth
        .as_ref()
        .ok_or(AuthError::NotConfigured)?
        .clone();
    let token = extract_token(&request)?;

    let user = orus_auth.validate_token(&token).await?;

    let session_token = auth.issue_token(&user)?;
    let ttl_secs = auth.expires_in().as_secs();
    let cookie_value = build_session_cookie(
        &session_token,
        ttl_secs,
        auth.should_secure_cookie(&headers),
    );

    let mut response = StatusCode::NO_CONTENT.into_response();
    response.headers_mut().insert(
        SET_COOKIE,
        HeaderValue::from_str(&cookie_value)
            .map_err(|e| AuthError::Internal(format!("Failed to set cookie: {e}")))?,
    );

    Ok(response)
}

pub async fn require_jwt(
    State(state): State<Arc<AppState>>,
    mut request: Request<Body>,
    next: Next,
) -> Result<Response, AuthError> {
    request.extensions_mut().insert(state.clone());

    let Some(auth) = state.auth.clone() else {
        request.extensions_mut().insert(SessionUser::default());
        return Ok(next.run(request).await);
    };

    let token = extract_token(&request)?;
    let claims = auth.validate_token(&token)?;
    let user = claims.session_user();
    request.extensions_mut().insert(user.clone());

    // Sliding session: refresh the cookie when past 50% of TTL
    let needs_refresh = auth.should_refresh(&claims);
    let secure = needs_refresh.then(|| auth.should_secure_cookie(request.headers()));

    let mut response = next.run(request).await;

    if needs_refresh {
        if let Ok(new_token) = auth.issue_token(&user) {
            let ttl_secs = auth.expires_in().as_secs();
            let cookie = build_session_cookie(&new_token, ttl_secs, secure.unwrap_or(false));
            if let Ok(val) = HeaderValue::from_str(&cookie) {
                response.headers_mut().insert(SET_COOKIE, val);
            }
        }
    }

    Ok(response)
}

fn extract_token(request: &Request<Body>) -> Result<String, AuthError> {
    // 1. Authorization header (Bearer token)
    if let Some(header_value) = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    {
        let mut parts = header_value.splitn(2, ' ');
        let (Some(scheme), Some(token)) = (parts.next(), parts.next()) else {
            return Err(AuthError::Unauthorized);
        };

        if !scheme.eq_ignore_ascii_case("Bearer") {
            return Err(AuthError::Unauthorized);
        }

        let token = token.trim();
        if token.is_empty() {
            return Err(AuthError::Unauthorized);
        }

        return Ok(token.to_string());
    }

    // 2. HttpOnly cookie (for SSE and page-refresh scenarios)
    if let Some(cookie_header) = request.headers().get(COOKIE).and_then(|v| v.to_str().ok()) {
        for pair in cookie_header.split(';') {
            if let Some((name, value)) = pair.trim().split_once('=') {
                if name.trim() == SESSION_COOKIE_NAME {
                    let value = value.trim();
                    if !value.is_empty() {
                        return Ok(value.to_string());
                    }
                }
            }
        }
    }

    Err(AuthError::Unauthorized)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_manager(policy: CookieSecurePolicy) -> AuthManager {
        let config = AuthConfig {
            password_hash: Some(
                "$argon2i$v=19$m=16,t=2,p=1$MTIzMjMyMzIz$/5nvsvwbwLNOxDtDae5XMQ".into(),
            ),
            jwt_secret: vec![0u8; 32],
            access_token_ttl: Duration::from_secs(3600),
            cookie_secure: policy,
        };
        AuthManager::new(&config).unwrap()
    }

    fn headers_with_proto(value: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-proto", HeaderValue::from_str(value).unwrap());
        h
    }

    #[test]
    fn auto_no_header_is_not_secure() {
        let mgr = make_manager(CookieSecurePolicy::Auto);
        assert!(!mgr.should_secure_cookie(&HeaderMap::new()));
    }

    #[test]
    fn auto_http_is_not_secure() {
        let mgr = make_manager(CookieSecurePolicy::Auto);
        assert!(!mgr.should_secure_cookie(&headers_with_proto("http")));
    }

    #[test]
    fn auto_https_is_secure() {
        let mgr = make_manager(CookieSecurePolicy::Auto);
        assert!(mgr.should_secure_cookie(&headers_with_proto("https")));
    }

    #[test]
    fn auto_https_case_insensitive() {
        let mgr = make_manager(CookieSecurePolicy::Auto);
        assert!(mgr.should_secure_cookie(&headers_with_proto("HTTPS")));
    }

    #[test]
    fn auto_multi_value_https_first() {
        let mgr = make_manager(CookieSecurePolicy::Auto);
        assert!(mgr.should_secure_cookie(&headers_with_proto("https, http")));
    }

    #[test]
    fn auto_multi_value_http_first() {
        let mgr = make_manager(CookieSecurePolicy::Auto);
        assert!(!mgr.should_secure_cookie(&headers_with_proto("http, https")));
    }

    #[test]
    fn always_without_header() {
        let mgr = make_manager(CookieSecurePolicy::Always);
        assert!(mgr.should_secure_cookie(&HeaderMap::new()));
    }

    #[test]
    fn always_with_http_header() {
        let mgr = make_manager(CookieSecurePolicy::Always);
        assert!(mgr.should_secure_cookie(&headers_with_proto("http")));
    }

    #[test]
    fn never_without_header() {
        let mgr = make_manager(CookieSecurePolicy::Never);
        assert!(!mgr.should_secure_cookie(&HeaderMap::new()));
    }

    #[test]
    fn never_with_https_header() {
        let mgr = make_manager(CookieSecurePolicy::Never);
        assert!(!mgr.should_secure_cookie(&headers_with_proto("https")));
    }

    #[test]
    fn token_carries_the_session_user() {
        let mgr = make_manager(CookieSecurePolicy::Never);
        let user = SessionUser {
            user_id: Some("u-1".into()),
            role: Some("admin".into()),
        };
        let token = mgr.issue_token(&user).unwrap();
        assert_eq!(mgr.validate_token(&token).unwrap().session_user(), user);
    }

    #[test]
    fn legacy_token_without_identity_is_anonymous() {
        let mgr = make_manager(CookieSecurePolicy::Never);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as usize;
        let legacy = serde_json::json!({ "sub": "wealthfolio-web", "iat": now, "exp": now + 60 });
        let token = encode(&Header::default(), &legacy, &mgr.encoding_key).unwrap();
        let user = mgr.validate_token(&token).unwrap().session_user();
        assert_eq!(user, SessionUser::default());
        assert!(!user.has_role(&["admin"]));
    }
}
