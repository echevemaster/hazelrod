#![expect(clippy::unwrap_used, reason = "a panic is how a test helper fails")]

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use hazelrod::api::{ApiKey, router};
use hazelrod_core::document::PreparedDocument;
use hazelrod_core::engine::{Engine, Options};
use hazelrod_core::model::{EmbeddingSpec, Filters, Hit, IndexMetadata};
use hazelrod_core::ports::{Embedder, SearchIndex};
use hazelrod_core::{Error, Result};
use serde_json::{Value, json};
use tower::ServiceExt as _;

struct StubEmbedder;

#[async_trait]
impl Embedder for StubEmbedder {
    async fn spec(&self) -> Result<EmbeddingSpec> {
        Ok(EmbeddingSpec {
            model: "stub".into(),
            revision: None,
            dimension: 1,
            pooling: None,
            query_prefix: String::new(),
            passage_prefix: String::new(),
        })
    }
    async fn embed_query(&self, _: &str) -> Result<Vec<f32>> {
        Err(Error::backend("embedder", "secret internal address"))
    }
    async fn embed_passages(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        Ok(vec![vec![1.0]; texts.len()])
    }
}

#[derive(Default)]
struct StubIndex {
    indexes: Mutex<Vec<IndexMetadata>>,
    documents: Mutex<Vec<PreparedDocument>>,
}

#[async_trait]
impl SearchIndex for StubIndex {
    async fn list(&self) -> Result<Vec<IndexMetadata>> {
        Ok(self.indexes.lock().unwrap().clone())
    }
    async fn create(&self, index: &IndexMetadata) -> Result<()> {
        self.indexes.lock().unwrap().push(index.clone());
        Ok(())
    }
    async fn delete(&self, _: &IndexMetadata) -> Result<()> {
        self.indexes.lock().unwrap().clear();
        Ok(())
    }
    async fn upsert(
        &self,
        _: &IndexMetadata,
        batch: &[(PreparedDocument, Vec<f32>)],
    ) -> Result<()> {
        let documents = batch.iter().map(|(document, _)| document.clone());
        self.documents.lock().unwrap().extend(documents);
        Ok(())
    }
    async fn keyword_search(
        &self,
        _: &IndexMetadata,
        _: &str,
        _: &Filters,
        _: usize,
    ) -> Result<Vec<Hit>> {
        let hit = |document: &PreparedDocument| Hit {
            id: document.id.clone(),
            score: 1.0,
            document: document.source.clone(),
        };
        Ok(self.documents.lock().unwrap().iter().map(hit).collect())
    }
    async fn vector_search(
        &self,
        _: &IndexMetadata,
        _: &[f32],
        _: &Filters,
        _: usize,
    ) -> Result<Vec<Hit>> {
        Ok(Vec::new())
    }
}

fn app(key: Option<&str>) -> Router {
    let engine = Engine::new(
        Arc::new(StubIndex::default()),
        Arc::new(StubEmbedder),
        None,
        Options::default(),
    );
    router(Arc::new(engine), key.map(ApiKey::new))
}

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    key: Option<&str>,
    body: &str,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("Content-Type", "application/json");
    if let Some(key) = key {
        request = request.header("Authorization", format!("Bearer {key}"));
    }
    let request = request.body(Body::from(body.to_owned())).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn definition() -> String {
    json!({"id_path": "sku", "fields": [
        {"name": "title", "path": "info.name", "type": "text", "embed": true}
    ]})
    .to_string()
}

#[tokio::test]
async fn an_index_is_declared_filled_searched_and_deleted() {
    let app = app(None);
    let call =
        async |method: &str, path: &str, body: &str| send(&app, method, path, None, body).await;
    let index = "/indexes/shop";
    assert_eq!(
        call("PUT", index, &definition()).await.0,
        StatusCode::CREATED
    );
    assert_eq!(call("PUT", index, &definition()).await.0, StatusCode::OK);
    let changed = definition().replace("info.name", "name");
    assert_eq!(call("PUT", index, &changed).await.0, StatusCode::CONFLICT);

    let one = json!({"sku": 1, "info": {"name": "Estufa"}, "extra": [1, {"a": null}]});
    let two = json!([{"sku": 2, "info": {"name": "Silla"}}, {"sku": 3, "info": {"name": "Mesa"}}]);
    let documents = "/indexes/shop/documents";
    assert_eq!(
        call("POST", documents, &one.to_string()).await.1,
        json!({"indexed": 1})
    );
    assert_eq!(
        call("POST", documents, &two.to_string()).await.1,
        json!({"indexed": 2})
    );

    let query = json!({"query": "estufa", "mode": "keyword", "size": 1}).to_string();
    let (status, found) = call("POST", "/indexes/shop/search", &query).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        found["hits"][0]["document"], one,
        "the document comes back untouched"
    );
    assert_eq!(call("GET", "/indexes", "").await.1[0]["name"], "shop");

    assert_eq!(call("DELETE", index, "").await.0, StatusCode::NO_CONTENT);
    assert_eq!(
        call("POST", "/indexes/shop/search", &query).await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn errors_are_json_and_do_not_leak_internals() {
    let app = app(None);
    let call =
        async |method: &str, path: &str, body: &str| send(&app, method, path, None, body).await;
    call("PUT", "/indexes/shop", &definition()).await;
    for (method, path, body, expected) in [
        (
            "PUT",
            "/indexes/Bad-Name",
            definition(),
            StatusCode::BAD_REQUEST,
        ),
        ("PUT", "/indexes/x", "{".into(), StatusCode::BAD_REQUEST),
        (
            "PUT",
            "/indexes/x",
            json!({"fields": [], "typo": 1}).to_string(),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            "POST",
            "/indexes/shop/search",
            json!({"query": "x", "sise": 3}).to_string(),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            "POST",
            "/indexes/shop/search",
            json!({"query": " "}).to_string(),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let (status, answer) = call(method, path, &body).await;
        assert_eq!(status, expected, "{method} {path} {body}");
        assert!(answer["error"].is_string(), "{answer}");
    }

    let bad = json!([{"sku": 1, "info": {"name": "ok"}}, {"sku": 2}]).to_string();
    let (status, answer) = call("POST", "/indexes/shop/documents", &bad).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        answer["details"][0]
            .as_str()
            .unwrap()
            .starts_with("document 1: id `2`"),
        "{answer}"
    );

    let query = json!({"query": "x"}).to_string();
    let (status, answer) = call("POST", "/indexes/shop/search", &query).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "hybrid search does without the embedder"
    );
    assert_eq!(answer["partial"], true);

    let query = json!({"query": "x", "mode": "semantic"}).to_string();
    let (status, answer) = call("POST", "/indexes/shop/search", &query).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(
        answer,
        json!({"error": "embedder failed, see the server log"})
    );
}

#[tokio::test]
async fn a_configured_key_protects_everything_but_health() {
    let app = app(Some("right"));
    let status = async |method, path, key| send(&app, method, path, key, "{}").await.0;
    for (method, path) in [
        ("GET", "/indexes"),
        ("PUT", "/indexes/shop"),
        ("DELETE", "/indexes/shop"),
        ("POST", "/indexes/shop/documents"),
        ("POST", "/indexes/shop/search"),
    ] {
        assert_eq!(
            status(method, path, None).await,
            StatusCode::UNAUTHORIZED,
            "{method} {path}"
        );
        assert_eq!(
            status(method, path, Some("wrong")).await,
            StatusCode::UNAUTHORIZED,
            "{method} {path}"
        );
        assert_ne!(
            status(method, path, Some("right")).await,
            StatusCode::UNAUTHORIZED,
            "{method} {path}"
        );
    }
    assert_eq!(status("GET", "/health", None).await, StatusCode::OK);
}
