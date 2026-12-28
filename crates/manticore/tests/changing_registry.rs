//! Reading the list of indexes while it changes, against a stand-in for
//! Manticore.
#![expect(clippy::unwrap_used, reason = "a panic is how a test helper fails")]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use hazelrod_core::ports::SearchIndex as _;
use hazelrod_manticore::ManticoreIndex;
use serde_json::{Value, json};

struct Registry {
    searches: AtomicUsize,
    /// How many answers have an entry without its metadata, which is what
    /// Manticore returns when the entry is replaced or removed meanwhile.
    empty: usize,
}

fn metadata(name: &str) -> String {
    let field = json!({"name": "title", "type": "text", "embed": true});
    let embedding = json!({
        "model": "m", "revision": null, "dimension": 1, "pooling": null,
        "query_prefix": "", "passage_prefix": ""
    });
    json!({"name": name, "definition": {"fields": [field]}, "embedding": embedding, "created_at": 1})
        .to_string()
}

async fn search(State(registry): State<Arc<Registry>>) -> Json<Value> {
    let search = registry.searches.fetch_add(1, Ordering::SeqCst);
    let changing = if search < registry.empty {
        String::new()
    } else {
        metadata("changing")
    };
    Json(json!({"hits": {"hits": [
        {"_id": 1, "_source": {"metadata": metadata("stable")}},
        {"_id": 2, "_source": {"metadata": changing}},
    ]}}))
}

async fn serve(empty: usize) -> (ManticoreIndex, Arc<Registry>) {
    let registry = Arc::new(Registry {
        searches: AtomicUsize::new(0),
        empty,
    });
    let tables = || async { Json(json!([{"data": [{"Table": "hazelrod_indexes"}], "error": ""}])) };
    let app = Router::new()
        .route("/sql", post(tables))
        .route("/search", post(search))
        .with_state(Arc::clone(&registry));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    (ManticoreIndex::new(&url).unwrap(), registry)
}

#[tokio::test]
async fn an_index_that_changes_during_the_reading_is_listed_once() {
    let (engine, _) = serve(2).await;
    let indexes = engine.list().await.unwrap();
    let names: Vec<_> = indexes.iter().map(|index| index.name.as_str()).collect();
    assert_eq!(names, ["changing", "stable"]);
}

#[tokio::test]
async fn an_entry_that_stays_empty_is_an_error() {
    let (engine, registry) = serve(usize::MAX).await;
    let error = engine.list().await.unwrap_err().to_string();
    assert!(error.contains("without metadata"), "{error}");
    assert_eq!(registry.searches.load(Ordering::SeqCst), 5);
}
