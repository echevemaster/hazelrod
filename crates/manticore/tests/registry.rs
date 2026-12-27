//! Listing more indexes than one answer holds, against a stand-in for Manticore.
#![expect(clippy::unwrap_used, reason = "a panic is how a test helper fails")]

use axum::routing::post;
use axum::{Json, Router};
use hazelrod_core::ports::SearchIndex as _;
use hazelrod_manticore::{MAX_RESULTS, ManticoreIndex};
use serde_json::{Value, json};

const INDEXES: usize = 2 * MAX_RESULTS + 1;

/// Ids go from 1 to `INDEXES`. Like Manticore, never answers with more rows
/// than the limit.
async fn search(Json(body): Json<Value>) -> Json<Value> {
    let after = body.pointer("/query/range/id/gt").and_then(Value::as_u64);
    let first = usize::try_from(after.unwrap_or(0)).unwrap() + 1;
    let limit = usize::try_from(body["limit"].as_u64().unwrap()).unwrap();
    let rows: Vec<Value> = (first..=INDEXES)
        .take(limit)
        .map(|id| {
            let metadata = json!({
                "name": format!("index_{id}"),
                "definition": {"fields": []},
                "embedding": {
                    "model": "m", "revision": null, "dimension": 1, "pooling": null,
                    "query_prefix": "", "passage_prefix": ""
                }
            });
            json!({"_id": id, "_source": {"metadata": metadata.to_string()}})
        })
        .collect();
    Json(json!({"hits": {"hits": rows}}))
}

#[tokio::test]
async fn every_index_is_listed() {
    let tables = async || Json(json!([{"data": [{"Table": "hazelrod_indexes"}]}]));
    let app = Router::new()
        .route("/sql", post(tables))
        .route("/search", post(search));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });

    let indexes = ManticoreIndex::new(&url).unwrap().list().await.unwrap();
    assert_eq!(indexes.len(), INDEXES);
}
