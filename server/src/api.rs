use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use tracing::error;

use crate::alert::{self, Alert};
use crate::models::{Monitor, MonitorPatch, MonitorView, NewMonitor, Status, Summary};
use crate::{now, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/api/summary", get(summary))
        .route("/api/monitors", get(list_monitors).post(create_monitor))
        .route("/api/monitors/{id}", get(get_monitor).patch(update_monitor).delete(delete_monitor))
        .route("/api/monitors/{id}/checks", get(list_checks))
        .route("/api/monitors/{id}/history", get(history))
        .route("/api/incidents", get(list_incidents))
        .route("/api/alerts/test", post(test_alert))
}

pub enum ApiError {
    BadRequest(String),
    Unauthorized,
    NotFound,
    Internal(anyhow::Error),
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        ApiError::Internal(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, msg) = match self {
            ApiError::BadRequest(m) => (StatusCode::BAD_REQUEST, m),
            ApiError::Unauthorized => (StatusCode::UNAUTHORIZED, "missing or wrong token".into()),
            ApiError::NotFound => (StatusCode::NOT_FOUND, "monitor not found".into()),
            ApiError::Internal(e) => {
                error!(error = %e, "request failed");
                (StatusCode::INTERNAL_SERVER_ERROR, "internal error".into())
            }
        };
        (status, Json(json!({ "error": msg }))).into_response()
    }
}

type ApiResult<T> = Result<T, ApiError>;

// only checked if PULSE_TOKEN is set
fn require_token(state: &AppState, headers: &HeaderMap) -> ApiResult<()> {
    let Some(expected) = state.config.token.as_deref() else { return Ok(()) };
    let given = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    match given {
        Some(t) if constant_time_eq(t.as_bytes(), expected.as_bytes()) => Ok(()),
        _ => Err(ApiError::Unauthorized),
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn view(state: &AppState, monitor: Monitor) -> ApiResult<MonitorView> {
    let now = now();
    let last = state.db.recent_checks(monitor.id, 1)?.into_iter().next();
    let incident_open = state.db.open_incident(monitor.id)?.is_some();
    let status = if monitor.paused {
        Status::Paused
    } else if incident_open {
        Status::Down
    } else if last.is_none() {
        Status::Pending
    } else {
        Status::Up
    };
    Ok(MonitorView {
        status,
        last_check_at: last.as_ref().map(|c| c.ts),
        last_latency_ms: last.as_ref().and_then(|c| c.latency_ms),
        last_error: last.and_then(|c| c.error),
        uptime_24h: state.db.uptime(monitor.id, now - 86_400)?,
        uptime_7d: state.db.uptime(monitor.id, now - 7 * 86_400)?,
        monitor,
    })
}

fn find(state: &AppState, id: i64) -> ApiResult<Monitor> {
    state.db.get_monitor(id)?.ok_or(ApiError::NotFound)
}

async fn summary(State(state): State<AppState>) -> ApiResult<Json<Summary>> {
    let mut s = Summary::default();
    for m in state.db.list_monitors()? {
        s.total += 1;
        match view(&state, m)?.status {
            Status::Up => s.up += 1,
            Status::Down => s.down += 1,
            Status::Pending => s.pending += 1,
            Status::Paused => s.paused += 1,
        }
    }
    Ok(Json(s))
}

async fn list_monitors(State(state): State<AppState>) -> ApiResult<Json<Vec<MonitorView>>> {
    let views = state
        .db
        .list_monitors()?
        .into_iter()
        .map(|m| view(&state, m))
        .collect::<ApiResult<Vec<_>>>()?;
    Ok(Json(views))
}

async fn get_monitor(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<MonitorView>> {
    let m = find(&state, id)?;
    Ok(Json(view(&state, m)?))
}

async fn create_monitor(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<NewMonitor>, axum::extract::rejection::JsonRejection>,
) -> ApiResult<(StatusCode, Json<MonitorView>)> {
    require_token(&state, &headers)?;
    let Json(new) = body.map_err(|e| ApiError::BadRequest(e.body_text()))?;
    new.validate().map_err(ApiError::BadRequest)?;
    let id = state.db.insert_monitor(&new, now())?;
    let m = find(&state, id)?;
    Ok((StatusCode::CREATED, Json(view(&state, m)?)))
}

async fn update_monitor(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    body: Result<Json<MonitorPatch>, axum::extract::rejection::JsonRejection>,
) -> ApiResult<Json<MonitorView>> {
    require_token(&state, &headers)?;
    let Json(patch) = body.map_err(|e| ApiError::BadRequest(e.body_text()))?;
    patch.validate().map_err(ApiError::BadRequest)?;
    if !state.db.update_monitor(id, &patch)? {
        return Err(ApiError::NotFound);
    }
    let m = find(&state, id)?;
    Ok(Json(view(&state, m)?))
}

async fn delete_monitor(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    require_token(&state, &headers)?;
    if state.db.delete_monitor(id)? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::NotFound)
    }
}

#[derive(Deserialize)]
struct LimitQuery {
    limit: Option<u32>,
}

async fn list_checks(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<LimitQuery>,
) -> ApiResult<impl IntoResponse> {
    find(&state, id)?;
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    Ok(Json(state.db.recent_checks(id, limit)?))
}

#[derive(Deserialize)]
struct HistoryQuery {
    hours: Option<u32>,
    buckets: Option<u32>,
}

async fn history(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<HistoryQuery>,
) -> ApiResult<impl IntoResponse> {
    find(&state, id)?;
    let hours = q.hours.unwrap_or(24).clamp(1, 24 * 30) as i64;
    let buckets = q.buckets.unwrap_or(48).clamp(1, 200) as i64;
    let span = hours * 3600;
    let bucket_secs = (span / buckets).max(1);
    let since = now() - bucket_secs * buckets;
    Ok(Json(state.db.history(id, since, bucket_secs, buckets as usize)?))
}

async fn test_alert(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Json<serde_json::Value>> {
    require_token(&state, &headers)?;
    let webhook = state.config.discord_webhook.as_deref();
    match alert::send(&state.http, webhook, Alert::Test).await {
        Ok(()) => Ok(Json(json!({ "ok": true }))),
        Err(msg) => Err(ApiError::BadRequest(msg)),
    }
}

async fn list_incidents(State(state): State<AppState>, Query(q): Query<LimitQuery>) -> ApiResult<impl IntoResponse> {
    let limit = q.limit.unwrap_or(20).clamp(1, 200);
    Ok(Json(state.db.list_incidents(limit)?))
}

#[cfg(test)]
mod tests {
    use super::constant_time_eq;

    #[test]
    fn token_comparison() {
        assert!(constant_time_eq(b"secret", b"secret"));
        assert!(!constant_time_eq(b"secret", b"secreT"));
        assert!(!constant_time_eq(b"secret", b"secret2"));
    }
}
