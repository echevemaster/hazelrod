//! HTTP API.

use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use hazelrod_core::Error;
use hazelrod_core::engine::Engine;
use hazelrod_core::model::{Definition, IndexMetadata, SearchRequest, SearchResponse};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Room for a few thousand typical products in one request.
const MAX_BODY_BYTES: usize = 32 * 1024 * 1024;

/// Digest of the key that clients must send. Comparing digests keeps the
/// timing of a wrong guess unrelated to the real key.
#[derive(Clone)]
pub struct ApiKey([u8; 32]);

impl std::fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ApiKey(..)")
    }
}

impl ApiKey {
    pub fn new(key: &str) -> Self {
        Self(Sha256::digest(key.as_bytes()).into())
    }
}

struct ApiError(StatusCode, Value);

impl From<Error> for ApiError {
    fn from(error: Error) -> Self {
        let message = error.to_string();
        match error {
            Error::Invalid(_) => Self(StatusCode::BAD_REQUEST, json!({"error": message})),
            Error::InvalidDocuments(problems) => Self(
                StatusCode::BAD_REQUEST,
                json!({"error": message, "details": problems}),
            ),
            Error::IndexNotFound(_) => Self(StatusCode::NOT_FOUND, json!({"error": message})),
            Error::Conflict(_) => Self(StatusCode::CONFLICT, json!({"error": message})),
            // The cause may describe internal services: log it, don't send it.
            Error::Backend { service, message } => {
                tracing::error!(service, message, "backend failed");
                Self(
                    StatusCode::BAD_GATEWAY,
                    json!({"error": format!("{service} failed, see the server log")}),
                )
            }
        }
    }
}

impl From<JsonRejection> for ApiError {
    fn from(rejection: JsonRejection) -> Self {
        Self(rejection.status(), json!({"error": rejection.body_text()}))
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(self.1)).into_response()
    }
}

type ApiResult<T> = Result<T, ApiError>;
type Body<T> = Result<Json<T>, JsonRejection>;

pub fn router(engine: Arc<Engine>, key: Option<ApiKey>) -> Router {
    Router::new()
        .route("/indexes", get(list_indexes))
        .route("/indexes/{name}", put(create_index).delete(delete_index))
        .route("/indexes/{name}/documents", post(index_documents))
        .route("/indexes/{name}/search", post(search))
        .layer(from_fn_with_state(key, authorize))
        .route("/health", get(async || Json(json!({"status": "ok"}))))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(engine)
}

async fn authorize(State(key): State<Option<ApiKey>>, request: Request, next: Next) -> Response {
    let sent = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(ApiKey::new);
    let allowed = key.is_none_or(|key| sent.is_some_and(|sent| sent.0 == key.0));
    if allowed {
        return next.run(request).await;
    }
    ApiError(
        StatusCode::UNAUTHORIZED,
        json!({"error": "send the API key as `Authorization: Bearer <key>`"}),
    )
    .into_response()
}

async fn list_indexes(State(engine): State<Arc<Engine>>) -> ApiResult<Json<Vec<IndexMetadata>>> {
    Ok(Json(engine.list_indexes().await?))
}

async fn create_index(
    State(engine): State<Arc<Engine>>,
    Path(name): Path<String>,
    body: Body<Definition>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let created = engine.create_index(&name, body?.0).await?;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(json!({"index": name, "created": created}))))
}

async fn delete_index(
    State(engine): State<Arc<Engine>>,
    Path(name): Path<String>,
) -> ApiResult<StatusCode> {
    engine.delete_index(&name).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Accepts one document or a list of them, in whatever shape they have.
async fn index_documents(
    State(engine): State<Arc<Engine>>,
    Path(name): Path<String>,
    body: Body<Value>,
) -> ApiResult<Json<Value>> {
    let documents = match body?.0 {
        Value::Array(documents) => documents,
        document => vec![document],
    };
    let indexed = engine.index_documents(&name, documents).await?;
    Ok(Json(json!({"indexed": indexed})))
}

async fn search(
    State(engine): State<Arc<Engine>>,
    Path(name): Path<String>,
    body: Body<SearchRequest>,
) -> ApiResult<Json<SearchResponse>> {
    Ok(Json(engine.search(&name, &body?.0).await?))
}
