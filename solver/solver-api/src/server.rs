//! axum router: `/healthz`, `/instances`, `/instances/{ref}`, `/plan`,
//! `/rebalance`, each also mounted under `/api`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use axum::body::{Body, Bytes};
use axum::extract::rejection::BytesRejection;
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use solver_core::{Instance, PlanRequest, RebalanceRequest, SolveError};
use tokio::sync::Semaphore;

use crate::error::ApiError;
use crate::store::InstanceStore;

/// Inline full-city instances are ~40 MB.
pub const BODY_LIMIT_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<InstanceStore>,
    /// Bounds concurrent CPU-bound solves on the blocking pool.
    pub solve_slots: Arc<Semaphore>,
}

impl AppState {
    pub fn new(instances_dir: impl Into<PathBuf>) -> Self {
        let slots = std::thread::available_parallelism().map_or(2, |n| n.get());
        Self {
            store: Arc::new(InstanceStore::new(instances_dir)),
            solve_slots: Arc::new(Semaphore::new(slots)),
        }
    }
}

fn routes() -> Router<AppState> {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/instances", get(list_instances))
        .route("/instances/{iref}", get(get_instance))
        .route("/plan", post(plan))
        .route("/rebalance", post(rebalance))
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .merge(routes())
        .nest("/api", routes())
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
        .layer(DefaultBodyLimit::max(BODY_LIMIT_BYTES))
        .layer(middleware::from_fn(cors_and_log))
        .with_state(state)
}

pub async fn serve(addr: SocketAddr, state: AppState) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(
        addr = %listener.local_addr()?,
        instances_dir = %state.store.dir().display(),
        "solver-api listening"
    );
    if !state.store.dir().is_dir() {
        tracing::warn!(
            dir = %state.store.dir().display(),
            "instances dir does not exist: instance_ref lookups will 404, only inline instances work"
        );
    }
    axum::serve(listener, router(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
}

/// Permissive CORS (any origin; GET/POST/OPTIONS; content-type) plus one log
/// line per request with elapsed ms.
async fn cors_and_log(req: Request, next: Next) -> Response {
    let start = Instant::now();
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let mut res = if method == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(req).await
    };
    let h = res.headers_mut();
    h.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("content-type"),
    );
    h.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("86400"),
    );
    let status = res.status().as_u16();
    let elapsed_ms = start.elapsed().as_secs_f64() * 1e3;
    if status >= 500 && status != 501 {
        tracing::error!(%method, %path, status, elapsed_ms, "request");
    } else {
        tracing::info!(%method, %path, status, elapsed_ms, "request");
    }
    res
}

async fn healthz() -> Json<serde_json::Value> {
    Json(json!({"status": "ok"}))
}

async fn not_found(req: Request) -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "not_found",
        format!("no route for {} {}", req.method(), req.uri().path()),
    )
}

async fn method_not_allowed() -> ApiError {
    ApiError::new(
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        "method not allowed for this route",
    )
}

fn join_error(e: tokio::task::JoinError) -> ApiError {
    let detail = if e.is_panic() {
        let p = e.into_panic();
        p.downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| p.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown panic".to_owned())
    } else {
        e.to_string()
    };
    tracing::error!(%detail, "blocking task failed");
    ApiError::internal(format!("solver task failed: {detail}"))
}

async fn list_instances(State(st): State<AppState>) -> Result<Json<Vec<String>>, ApiError> {
    let store = st.store.clone();
    let names = tokio::task::spawn_blocking(move || store.list())
        .await
        .map_err(join_error)??;
    Ok(Json(names))
}

async fn get_instance(
    State(st): State<AppState>,
    Path(iref): Path<String>,
) -> Result<Response, ApiError> {
    let store = st.store.clone();
    let bytes = tokio::task::spawn_blocking(move || store.read_raw(&iref))
        .await
        .map_err(join_error)??;
    Ok((
        [(header::CONTENT_TYPE, "application/json")],
        Body::from(bytes),
    )
        .into_response())
}

/// Shared `/plan` + `/rebalance` path. Body parsing, instance resolution
/// (inline `instance` wins over `instance_ref`) and the solve all run on the
/// blocking pool under a semaphore permit.
async fn run_solve<Req, Resp>(
    st: AppState,
    body: Result<Bytes, BytesRejection>,
    what: &'static str,
    take_instance: fn(&mut Req) -> (Option<Instance>, Option<String>),
    solve: fn(&Instance, &Req) -> Result<Resp, SolveError>,
) -> Result<Json<Resp>, ApiError>
where
    Req: DeserializeOwned + Send + 'static,
    Resp: Serialize + Send + 'static,
{
    let body = body.map_err(|e| {
        let status = e.status();
        let code = if status == StatusCode::PAYLOAD_TOO_LARGE {
            "payload_too_large"
        } else {
            "invalid_body"
        };
        ApiError::new(status, code, e.body_text())
    })?;
    let permit = st
        .solve_slots
        .clone()
        .acquire_owned()
        .await
        .map_err(|e| ApiError::internal(format!("solve semaphore closed: {e}")))?;
    let store = st.store.clone();
    let resp = tokio::task::spawn_blocking(move || -> Result<Resp, ApiError> {
        let _permit = permit;
        let mut req: Req = serde_json::from_slice(&body)
            .map_err(|e| ApiError::from_json(&e, what, "invalid_request"))?;
        let instance = match take_instance(&mut req) {
            (Some(inline), _) => Arc::new(inline),
            (None, Some(iref)) => store.get(&iref)?,
            (None, None) => {
                return Err(ApiError::invalid_request(
                    "one of `instance` or `instance_ref` is required",
                ));
            }
        };
        let started = Instant::now();
        let out = solve(&instance, &req);
        let solve_ms = started.elapsed().as_secs_f64() * 1e3;
        match &out {
            Ok(_) => tracing::info!(what, solve_ms, "solved"),
            Err(e) => tracing::warn!(what, solve_ms, code = e.code(), error = %e, "solve failed"),
        }
        Ok(out?)
    })
    .await
    .map_err(join_error)??;
    Ok(Json(resp))
}

async fn plan(
    State(st): State<AppState>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<solver_core::PlanResponse>, ApiError> {
    run_solve::<PlanRequest, _>(
        st,
        body,
        "plan request",
        |r| (r.instance.take(), r.instance_ref.clone()),
        solver_core::plan,
    )
    .await
}

async fn rebalance(
    State(st): State<AppState>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<solver_core::RebalanceResponse>, ApiError> {
    run_solve::<RebalanceRequest, _>(
        st,
        body,
        "rebalance request",
        |r| (r.instance.take(), r.instance_ref.clone()),
        solver_core::rebalance,
    )
    .await
}
