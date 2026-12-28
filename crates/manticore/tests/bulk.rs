//! Large writes, against a stand-in for Manticore.
#![expect(clippy::unwrap_used, reason = "a panic is how a test helper fails")]

use std::sync::{Arc, Mutex};

use axum::extract::{DefaultBodyLimit, State};
use axum::routing::post;
use axum::{Json, Router};
use hazelrod_core::document::prepare;
use hazelrod_core::model::{Definition, EmbeddingSpec, IndexMetadata};
use hazelrod_core::ports::SearchIndex as _;
use hazelrod_manticore::ManticoreIndex;
use serde_json::{Value, json};

type Bodies = Arc<Mutex<Vec<String>>>;

async fn record(State(bodies): State<Bodies>, body: String) -> Json<Value> {
    bodies.lock().unwrap().push(body);
    Json(json!({"errors": false}))
}

#[tokio::test]
async fn large_writes_are_split_without_losing_or_reordering_documents() {
    let bodies = Bodies::default();
    let app = Router::new()
        .route("/bulk", post(record))
        .layer(DefaultBodyLimit::disable())
        .with_state(Arc::clone(&bodies));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });

    let definition: Definition = serde_json::from_value(json!({
        "fields": [{"name": "title", "type": "text", "embed": true}]
    }))
    .unwrap();
    let index = IndexMetadata {
        name: "shop".into(),
        definition,
        embedding: EmbeddingSpec {
            model: "m".into(),
            revision: None,
            dimension: 1,
            pooling: None,
            query_prefix: String::new(),
            passage_prefix: String::new(),
        },
        created_at: 1,
        corrects: true,
    };
    let filler = "x".repeat(200_000);
    let documents: Vec<_> = (0..100)
        .map(|id| {
            let source = json!({"id": id, "title": "t", "extra": filler});
            (prepare(&index.definition, source).unwrap(), vec![1.0])
        })
        .collect();
    let engine = ManticoreIndex::new(&url).unwrap();
    engine.upsert(&index, &documents).await.unwrap();

    let bodies = bodies.lock().unwrap();
    assert!(
        bodies.iter().all(|body| body.len() < 10_000_000),
        "each request stays small"
    );
    let written: Vec<String> = bodies
        .iter()
        .flat_map(|body| body.lines())
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .map(|action| action["replace"]["doc"]["hz_id"].as_str().unwrap().into())
        .collect();
    let expected: Vec<String> = (0..100).map(|id| id.to_string()).collect();
    assert_eq!(written, expected);
}
