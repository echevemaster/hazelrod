//! Needs the model servers: follow "Development" in the README, then
//! `cargo test -p hazelrod-tei -- --ignored`.

use hazelrod_core::ports::{Embedder, Reranker};
use hazelrod_tei::{Prefixes, TeiEmbedder, TeiReranker};

fn url(variable: &str, default: &str) -> String {
    std::env::var(variable).unwrap_or_else(|_| default.to_owned())
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

#[tokio::test]
#[ignore = "needs a running embedder"]
async fn embeddings_keep_their_order_across_batches() {
    let prefixes = Prefixes {
        query: "query: ".into(),
        passage: "passage: ".into(),
    };
    let url = url("HAZELROD_EMBEDDER_URL", "http://127.0.0.1:8081");
    let embedder = TeiEmbedder::new(&url, prefixes).unwrap();
    let spec = embedder.spec().await.unwrap();
    assert!(
        spec.revision.is_some(),
        "the revision identifies the model: {spec:?}"
    );

    let mut texts = vec!["Zapatillas para correr".to_owned(); 40];
    texts[37] = "Estufa eléctrica".into();
    let vectors = embedder.embed_passages(&texts).await.unwrap();
    assert_eq!(vectors.len(), 40);
    let query = embedder
        .embed_query("calefactor para el hogar")
        .await
        .unwrap();
    assert_eq!(query.len(), spec.dimension);
    assert!(
        (dot(&query, &query) - 1.0).abs() < 1e-3,
        "vectors are normalized"
    );
    assert!(
        dot(&query, &vectors[37]) > dot(&query, &vectors[0]),
        "the heater is closer"
    );
}

#[tokio::test]
#[ignore = "needs a running reranker"]
async fn scores_follow_the_input_order_across_batches() {
    let url = url("HAZELROD_RERANKER_URL", "http://127.0.0.1:8082");
    let reranker = TeiReranker::new(&url).unwrap();
    let mut texts = vec!["Zapatillas para correr".to_owned(); 40];
    texts[37] = "Estufa eléctrica para calentar ambientes".into();
    let scores = reranker.rerank("calentar la casa", &texts).await.unwrap();
    assert_eq!(scores.len(), 40);
    let best = (0..40).max_by(|a, b| scores[*a].total_cmp(&scores[*b]));
    assert_eq!(best, Some(37));
}
