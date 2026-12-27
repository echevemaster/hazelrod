//! HTTP API.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use hazelrod_core::Error;
use hazelrod_core::engine::Engine;
use hazelrod_core::model::{Definition, IndexMetadata, SearchRequest, SearchResponse};
use serde_json::value::RawValue;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

/// Limit for searches and index definitions.
const MAX_BODY_BYTES: usize = 64 * 1024;
const MAX_DOCUMENTS_BYTES: usize = 16 * 1024 * 1024;
const MAX_DOCUMENTS: usize = 1000;
/// Limit for `parsed_size`. A thousand detailed products need about half.
const MAX_PARSED_BYTES: usize = 64 * 1024 * 1024;
/// Writes processed at once; the others wait before their body is read. Two
/// of the largest ones fit in the memory that `compose.yml` allows.
const MAX_WRITES: usize = 2;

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
    let writes = Arc::new(Semaphore::new(MAX_WRITES));
    let index_documents = post(index_documents)
        .layer(DefaultBodyLimit::max(MAX_DOCUMENTS_BYTES))
        .layer(from_fn_with_state(writes, take_turns));
    Router::new()
        .route("/indexes", get(list_indexes))
        .route("/indexes/{name}", put(create_index).delete(delete_index))
        .route("/indexes/{name}/documents", index_documents)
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
    // Behind a proxy or Docker this is their address, not the client's.
    let peer = request.extensions().get::<ConnectInfo<SocketAddr>>();
    tracing::warn!(
        method = %request.method(),
        path = request.uri().path(),
        peer = peer.map(|peer| peer.0.to_string()),
        "missing or wrong API key"
    );
    ApiError(
        StatusCode::UNAUTHORIZED,
        json!({"error": "send the API key as `Authorization: Bearer <key>`"}),
    )
    .into_response()
}

async fn take_turns(
    State(writes): State<Arc<Semaphore>>,
    request: Request,
    next: Next,
) -> Response {
    // Only fails when the semaphore is closed, which never happens.
    let _turn = writes.acquire().await.ok();
    next.run(request).await
}

/// Estimates the memory that JSON takes once parsed, which can be 80 times its
/// length: every object reserves room for several entries.
fn parsed_size(json: &str) -> usize {
    const OBJECT: usize = 700;
    const ENTRY: usize = 150;
    const VALUE: usize = 64;
    let mut size = json.len();
    let (mut in_text, mut escaped) = (false, false);
    for byte in json.bytes() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'"' => in_text = !in_text,
            _ if in_text => {}
            b'{' => size += OBJECT,
            b':' => size += ENTRY,
            b',' | b'[' => size += VALUE,
            _ => {}
        }
    }
    size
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
    if created {
        tracing::info!(index = name, "index created");
    }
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
    tracing::info!(index = name, "index deleted");
    Ok(StatusCode::NO_CONTENT)
}

/// Accepts one document or a list of them, in whatever shape they have.
async fn index_documents(
    State(engine): State<Arc<Engine>>,
    Path(name): Path<String>,
    body: Body<Box<RawValue>>,
) -> ApiResult<Json<Value>> {
    let too_large = |message: String| {
        let error = json!({"error": format!("{message}: send smaller batches")});
        Err(ApiError(StatusCode::PAYLOAD_TOO_LARGE, error))
    };
    let body = body?.0;
    if parsed_size(body.get()) > MAX_PARSED_BYTES {
        return too_large("the documents have too many values".into());
    }
    let documents: Value =
        serde_json::from_str(body.get()).map_err(|error| Error::Invalid(error.to_string()))?;
    drop(body);
    let documents = match documents {
        Value::Array(documents) => documents,
        document => vec![document],
    };
    if documents.len() > MAX_DOCUMENTS {
        return too_large(format!("more than {MAX_DOCUMENTS} documents"));
    }
    let indexed = engine.index_documents(&name, documents).await?;
    tracing::info!(index = name, count = indexed, "documents indexed");
    Ok(Json(json!({"indexed": indexed})))
}

async fn search(
    State(engine): State<Arc<Engine>>,
    Path(name): Path<String>,
    body: Body<SearchRequest>,
) -> ApiResult<Json<SearchResponse>> {
    Ok(Json(engine.search(&name, &body?.0).await?))
}
