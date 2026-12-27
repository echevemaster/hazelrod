//! A model server restarted with another model, against a stand-in for TEI.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use hazelrod_core::ports::Embedder as _;
use hazelrod_tei::{Prefixes, TeiEmbedder};
use serde_json::{Value, json};

type Restarted = Arc<AtomicBool>;

fn info(model: &str) -> Json<Value> {
    Json(json!({
        "model_id": model,
        "model_sha": null,
        "model_type": {"embedding": {"pooling": "mean"}},
        "max_client_batch_size": 8
    }))
}

#[tokio::test]
async fn the_dimension_of_one_model_is_not_given_to_another() {
    // Model `a` has 3 dimensions. The first embedding finds `b`, which has 2.
    let restarted = Restarted::default();
    let app = Router::new()
        .route(
            "/info",
            get(async |State(restarted): State<Restarted>| {
                let model = if restarted.load(Ordering::SeqCst) {
                    "b"
                } else {
                    "a"
                };
                info(model)
            }),
        )
        .route(
            "/embed",
            post(async |State(restarted): State<Restarted>| {
                restarted.store(true, Ordering::SeqCst);
                Json(json!([[0.5, 0.5]]))
            }),
        )
        .with_state(Arc::clone(&restarted));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });

    let embedder = TeiEmbedder::new(&url, Prefixes::default()).unwrap();
    let mixed = embedder.spec().await;
    assert!(mixed.is_err(), "{mixed:?}");
    let spec = embedder.spec().await.unwrap();
    assert_eq!((spec.model.as_str(), spec.dimension), ("b", 2));
}
