#![expect(clippy::unwrap_used, reason = "a panic is how a test helper fails")]

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use hazelrod::api::{ApiKey, Keys, router};
use hazelrod_core::document::PreparedDocument;
use hazelrod_core::engine::{Engine, Options};
use hazelrod_core::model::{Correction, EmbeddingSpec, Filters, Hit, IndexMetadata, Query};
use hazelrod_core::ports::{Embedder, SearchIndex};
use hazelrod_core::{Error, Result};
use serde_json::value::to_raw_value;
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
        if texts.iter().any(|text| text == "never ends") {
            std::future::pending::<()>().await;
        }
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
    async fn correct(&self, _: &IndexMetadata, query: &str) -> Result<(Query, Vec<Correction>)> {
        Ok((Query::new(query), Vec::new()))
    }
    async fn keyword_search(
        &self,
        _: &IndexMetadata,
        _: &Query,
        _: &Filters,
        _: usize,
    ) -> Result<Vec<Hit>> {
        let hit = |document: &PreparedDocument| Hit {
            id: document.id.clone(),
            score: 1.0,
            document: to_raw_value(&document.source).unwrap(),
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
    app_with(key.map(|key| Keys {
        admin: ApiKey::new(key),
        search: None,
    }))
}

fn app_with(keys: Option<Keys>) -> Router {
    let engine = Engine::new(
        Arc::new(StubIndex::default()),
        Arc::new(StubEmbedder),
        None,
        Options::default(),
    );
    router(Arc::new(engine), keys)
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

#[tokio::test]
async fn requests_that_would_exhaust_the_memory_are_rejected() {
    let app = app(None);
    let call = async |path: &str, body: &str| send(&app, "POST", path, None, body).await;
    send(&app, "PUT", "/indexes/shop", None, &definition()).await;
    let documents = "/indexes/shop/documents";
    let large = StatusCode::PAYLOAD_TOO_LARGE;

    let list = |item: &str, count: usize| format!("[{}]", vec![item; count].join(","));
    for (what, body) in [
        ("many numbers", list("0", 2_000_000)),
        ("many objects", list(r#"{"a":0}"#, 500_000)),
        (
            "one document",
            format!(r#"{{"sku":1,"x":{}}}"#, list("{}", 500_000)),
        ),
        ("many documents", list("{}", 1001)),
        (
            "many bytes",
            format!(r#"{{"x":"{}"}}"#, "x".repeat(17 << 20)),
        ),
    ] {
        let (status, answer) = call(documents, &body).await;
        assert_eq!(status, large, "{what}: {answer}");
        assert!(answer["error"].is_string(), "{what}");
    }

    // Punctuation inside texts takes no extra memory.
    let text = r#"a,b:{c}[d]\"e\\"#.repeat(5_000);
    let detailed = |sku: usize| {
        let attributes: Vec<Value> = (0..30).map(|n| json!({"name": n, "value": "x"})).collect();
        json!({"sku": sku, "info": {"name": "Mesa"}, "attributes": attributes})
    };
    let mut catalog: Vec<Value> = (1..=1000).map(detailed).collect();
    for product in &mut catalog[..4] {
        product["info"]["description"] = text.as_str().into();
    }
    let (status, answer) = call(documents, &json!(catalog).to_string()).await;
    assert_eq!((status, answer), (StatusCode::OK, json!({"indexed": 1000})));

    let search = "/indexes/shop/search";
    let query = json!({"query": "x".repeat(1001), "mode": "keyword"});
    let (status, _) = call(search, &query.to_string()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let query = json!({"query": "x", "filters": {"title": vec!["x"; 50_000]}});
    assert_eq!(call(search, &query.to_string()).await.0, large);
}

#[tokio::test]
async fn documents_must_be_sent_as_json() {
    // Browsers ask for permission before sending this type to another site.
    let app = app(None);
    let request = Request::post("/indexes/shop/documents")
        .header("Content-Type", "text/plain")
        .body(Body::from("{}"))
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn changes_and_rejected_keys_are_logged_without_the_key() {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    // Shared by every test in this file, so only lines about `audited` count.
    tracing::subscriber::set_global_default(subscriber).unwrap();
    let app = app(Some("the-right-key"));
    let key = Some("the-right-key");
    let one = json!({"sku": 1, "info": {"name": "Estufa"}}).to_string();
    send(&app, "PUT", "/indexes/audited", key, &definition()).await;
    send(&app, "POST", "/indexes/audited/documents", key, &one).await;
    let endless = format!("/indexes/audited/{}", "x".repeat(5000));
    for path in ["/indexes/audited", &endless, &endless] {
        send(&app, "DELETE", path, Some("a-wrong-key"), "").await;
    }
    send(&app, "DELETE", "/indexes/audited", key, "").await;

    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    let lines: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("audited"))
        .collect();
    let expected = [
        ("INFO", "index created", "audited"),
        ("INFO", "documents indexed", "audited"),
        ("WARN", "insufficient API key", "/indexes/audited"),
        ("INFO", "index deleted", "audited"),
    ];
    assert_eq!(lines.len(), expected.len(), "{log}");
    for (line, (level, event, target)) in lines.iter().zip(expected) {
        assert!(
            line.contains(level) && line.contains(event) && line.contains(target),
            "{line}"
        );
    }
    assert!(!log.contains("-key"), "keys stay out of the log: {log}");
}

fn upload(body: Body) -> Request<Body> {
    Request::post("/indexes/shop/documents")
        .header("Content-Type", "application/json")
        .body(body)
        .unwrap()
}

// Time is simulated in these tests: it jumps ahead when nothing can advance.

#[tokio::test(start_paused = true)]
async fn stalled_uploads_only_delay_other_writes() {
    let app = app(None);
    send(&app, "PUT", "/indexes/shop", None, &definition()).await;
    let stalled = || {
        let body = futures_util::stream::pending::<std::io::Result<Vec<u8>>>();
        app.clone().oneshot(upload(Body::from_stream(body)))
    };
    let write = async {
        tokio::task::yield_now().await;
        let start = tokio::time::Instant::now();
        let one = json!({"sku": 1, "info": {"name": "Estufa"}}).to_string();
        let (status, _) = send(&app, "POST", "/indexes/shop/documents", None, &one).await;
        (status, start.elapsed().as_secs())
    };
    let all = async { tokio::join!(stalled(), stalled(), write) };
    let limit = std::time::Duration::from_secs(600);
    let all = tokio::time::timeout(limit, all).await;
    let (first, second, (status, waited)) = all.expect("stalled uploads are cut off");
    assert_eq!(first.unwrap().status(), StatusCode::REQUEST_TIMEOUT);
    assert_eq!(second.unwrap().status(), StatusCode::REQUEST_TIMEOUT);
    assert_eq!(status, StatusCode::OK);
    assert!((1..60).contains(&waited), "waited {waited} s for its turn");
}

#[tokio::test(start_paused = true)]
async fn a_write_that_waits_too_long_is_told_to_come_back() {
    let app = app(None);
    send(&app, "PUT", "/indexes/shop", None, &definition()).await;
    let slow = json!({"sku": 1, "info": {"name": "never ends"}}).to_string();
    let slow = || app.clone().oneshot(upload(Body::from(slow.clone())));
    let third = async {
        tokio::task::yield_now().await;
        app.clone().oneshot(upload(Body::from("{}"))).await.unwrap()
    };
    tokio::select! {
        biased;
        _ = slow() => panic!("this write never ends"),
        _ = slow() => panic!("this write never ends"),
        response = third => {
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert!(response.headers().contains_key("Retry-After"));
        }
        () = tokio::time::sleep(std::time::Duration::from_secs(600)) => panic!("no answer"),
    }
}

#[tokio::test]
async fn the_search_key_can_only_search() {
    let app = app_with(Some(Keys {
        admin: ApiKey::new("admin"),
        search: Some(ApiKey::new("search")),
    }));
    let index = "/indexes/shop";
    let one = json!({"sku": 1, "info": {"name": "Estufa"}}).to_string();
    let query = json!({"query": "estufa", "mode": "keyword"}).to_string();
    let changed = definition().replace("info.name", "name");
    let requests = [
        ("PUT", index, definition()),
        ("POST", "/indexes/shop/documents", one),
        ("GET", "/indexes", String::new()),
        ("DELETE", index, String::new()),
        ("PUT", "/indexes/other", changed),
    ];
    // The administrator prepares the index, except for the last two requests.
    for (method, path, body) in &requests[..3] {
        let (status, answer) = send(&app, method, path, Some("admin"), body).await;
        assert!(status.is_success(), "{method} {path}: {answer}");
    }
    for (method, path, body) in &requests {
        let (status, answer) = send(&app, method, path, Some("search"), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}");
        assert!(answer["error"].is_string(), "{answer}");
    }
    let search = "/indexes/shop/search";
    // Configured keys are trimmed, so a space sent before one is ignored.
    for key in ["search", "admin", " admin"] {
        let (status, found) = send(&app, "POST", search, Some(key), &query).await;
        assert_eq!(status, StatusCode::OK, "{key}");
        assert_eq!(found["hits"][0]["id"], "1", "nothing was deleted");
    }
    for key in [None, Some("wrong")] {
        let (status, _) = send(&app, "POST", search, key, &query).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
}

/// Sends a request addressed to `host`, as a browser would.
async fn send_to(app: &Router, host: &str, key: Option<&str>, path: &str) -> (StatusCode, String) {
    let mut request = Request::builder().uri(path).header("Host", host);
    if let Some(key) = key {
        request = request.header("Authorization", format!("Bearer {key}"));
    }
    let request = request.body(Body::empty()).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, String::from_utf8(bytes.into()).unwrap())
}

#[tokio::test]
async fn without_a_key_only_local_names_are_served() {
    let app = app(None);
    for host in [
        "localhost",
        "LocalHost:7700",
        "127.0.0.1:7700",
        "127.8.8.8",
        "[::1]:7700",
    ] {
        let (status, _) = send_to(&app, host, None, "/indexes").await;
        assert_eq!(status, StatusCode::OK, "{host}");
    }
    // A web page can point its own name to 127.0.0.1 and call this server.
    for host in [
        "evil.example",
        "evil.example:7700",
        "localhost.evil.example",
        "127.0.0.1.evil.example",
        "192.168.1.5:7700",
        "localhost@evil.example",
        "",
    ] {
        let (status, answer) = send_to(&app, host, None, "/indexes").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{host}");
        assert!(answer.contains("HAZELROD_API_KEY"), "{answer}");
        let (status, _) = send_to(&app, host, None, "/indexes/shop/search").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "searching at {host}");
    }
    let (status, _) = send_to(&app, "evil.example", None, "/health").await;
    assert_eq!(status, StatusCode::OK, "health tells nothing");
}

#[tokio::test]
async fn with_a_key_any_name_is_served() {
    let app = app(Some("secret"));
    let (status, _) = send_to(&app, "shop.example", Some("secret"), "/indexes").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn every_name_in_a_request_must_be_local_without_a_key() {
    for (uri, hosts) in [
        ("http://evil.example/indexes", vec!["localhost"]),
        ("/indexes", vec!["localhost", "evil.example"]),
    ] {
        let mut request = Request::builder().uri(uri);
        for host in hosts {
            request = request.header("Host", host);
        }
        let request = request.body(Body::empty()).unwrap();
        let response = app(None).oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{uri}");
    }
}
