use std::sync::Arc;

use axum::{
    body::Body,
    extract::State,
    http::Request,
    middleware::Next,
    response::Response,
};

use crate::{auth::SessionUser, error::{ApiError, ApiResult}, main_lib::AppState};
use super::write_permission_rules::{requirement, Requirement};

pub async fn authorize_writes(
    State(state): State<Arc<AppState>>,
    request: Request<Body>,
    next: Next,
) -> ApiResult<Response> {
    if state.orus_auth.is_none() {
        return Ok(next.run(request).await);
    }

    let requirement = requirement(request.method().as_str(), request.uri().path());
    if requirement == Requirement::Handler {
        return Ok(next.run(request).await);
    }
    let user_id = request.extensions().get::<SessionUser>()
        .and_then(|user| user.user_id.clone())
        .ok_or_else(|| ApiError::Forbidden("An Orus identity is required".into()))?;
    let (resource, action) = match requirement {
        Requirement::Permission(resource, action) => (resource, action),
        Requirement::Superadmin => ("", ""),
        Requirement::Handler => unreachable!(),
    };
    let repo = state.dca_repository.clone().ok_or_else(|| {
        ApiError::NotImplemented("Permissions require PostgreSQL storage".into())
    })?;
    let allowed = tokio::task::spawn_blocking(move || {
        repo.user_has_permission(&user_id, resource, action)
    })
    .await
    .map_err(|error| ApiError::Internal(error.to_string()))?
    .map_err(ApiError::from)?;
    if !allowed {
        return Err(ApiError::Forbidden("Your role cannot perform this action".into()));
    }
    Ok(next.run(request).await)
}
