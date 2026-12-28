#![expect(clippy::unwrap_used, reason = "a panic is how a test helper fails")]
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use hazelrod_core::document::PreparedDocument;
use hazelrod_core::engine::{Engine, Options};
use hazelrod_core::model::*;
use hazelrod_core::ports::*;
use hazelrod_core::{Error, Result};
use serde_json::value::to_raw_value;
use serde_json::{Value, json};

fn length(text: &str) -> f32 {
    f32::from(u16::try_from(text.len()).unwrap())
}

struct FakeEmbedder(&'static str);

#[async_trait]
impl Embedder for FakeEmbedder {
    async fn spec(&self) -> Result<EmbeddingSpec> {
        Ok(EmbeddingSpec {
            model: self.0.into(),
            revision: None,
            dimension: 1,
            pooling: None,
            query_prefix: String::new(),
            passage_prefix: String::new(),
        })
    }
    async fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        Ok(vec![length(text)])
    }
    async fn embed_passages(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        Ok(texts.iter().map(|t| vec![length(t)]).collect())
    }
}

/// Scores by title length, so the longest title wins.
struct FakeReranker;

#[async_trait]
impl Reranker for FakeReranker {
    async fn rerank(&self, _: &str, texts: &[String]) -> Result<Vec<f64>> {
        Ok(texts.iter().map(|t| f64::from(length(t))).collect())
    }
}

#[derive(Default)]
struct FakeIndex {
    creations: Mutex<usize>,
    indexes: Mutex<Vec<IndexMetadata>>,
    documents: Mutex<Vec<(PreparedDocument, Vec<f32>)>>,
    searches: Mutex<Vec<&'static str>>,
    filters: Mutex<Vec<Filters>>,
    /// Texts that each search received.
    texts: Mutex<Vec<String>>,
}

impl FakeIndex {
    fn hits(&self, limit: usize) -> Vec<Hit> {
        let documents = self.documents.lock().unwrap();
        let hit = |(d, _): &(PreparedDocument, Vec<f32>)| Hit {
            id: d.id.clone(),
            score: 1.0,
            document: to_raw_value(&d.source).unwrap(),
        };
        documents.iter().take(limit).map(hit).collect()
    }
}

#[async_trait]
impl SearchIndex for FakeIndex {
    async fn list(&self) -> Result<Vec<IndexMetadata>> {
        Ok(self.indexes.lock().unwrap().clone())
    }
    async fn create(&self, index: &IndexMetadata) -> Result<()> {
        *self.creations.lock().unwrap() += 1;
        let mut indexes = self.indexes.lock().unwrap();
        indexes.retain(|i| i.name != index.name);
        indexes.push(index.clone());
        Ok(())
    }
    async fn delete(&self, index: &IndexMetadata) -> Result<()> {
        self.indexes.lock().unwrap().retain(|i| i != index);
        self.documents.lock().unwrap().clear();
        Ok(())
    }
    async fn upsert(
        &self,
        _: &IndexMetadata,
        batch: &[(PreparedDocument, Vec<f32>)],
    ) -> Result<()> {
        self.documents.lock().unwrap().extend_from_slice(batch);
        Ok(())
    }
    /// Knows a single mistake, and that "elec" is the beginning of a word.
    async fn correct(&self, _: &IndexMetadata, query: &str) -> Result<(Query, Vec<Correction>)> {
        let correction = |from: &str, to: &str| Correction {
            from: from.into(),
            to: to.into(),
        };
        let mut corrections = Vec::new();
        if query.contains("haeter") {
            corrections.push(correction("haeter", "heater"));
        }
        let unfinished = query.ends_with("elec");
        if unfinished {
            corrections.push(correction("elec", "elec*"));
        }
        let text = query.replace("haeter", "heater");
        Ok((Query { text, unfinished }, corrections))
    }
    async fn keyword_search(
        &self,
        _: &IndexMetadata,
        query: &Query,
        filters: &Filters,
        limit: usize,
    ) -> Result<Vec<Hit>> {
        self.filters.lock().unwrap().push(filters.clone());
        self.searches.lock().unwrap().push("keyword");
        let mark = if query.unfinished { "*" } else { "" };
        let text = format!("keyword: {}{mark}", query.text);
        self.texts.lock().unwrap().push(text);
        Ok(self.hits(limit))
    }
    async fn vector_search(
        &self,
        _: &IndexMetadata,
        _: &[f32],
        filters: &Filters,
        limit: usize,
    ) -> Result<Vec<Hit>> {
        self.filters.lock().unwrap().push(filters.clone());
        self.searches.lock().unwrap().push("vector");
        Ok(self.hits(limit))
    }
}

fn definition() -> Definition {
    serde_json::from_value(json!({
        "fields": [
            {"name": "title", "path": "info.title", "type": "text", "embed": true},
            {"name": "brand", "type": "keyword", "facet": true},
            {"name": "price", "type": "number"}
        ]
    }))
    .unwrap()
}

fn product(id: u32, title: &str, brand: &Value) -> Value {
    json!({"id": id, "info": {"title": title}, "brand": brand, "price": 10})
}

fn engine_with(index: &Arc<FakeIndex>, model: &'static str, options: Options) -> Engine {
    let reranker: Arc<dyn Reranker> = Arc::new(FakeReranker);
    Engine::new(
        Arc::<FakeIndex>::clone(index),
        Arc::new(FakeEmbedder(model)),
        Some(reranker),
        options,
    )
}

async fn filled() -> (Arc<FakeIndex>, Engine) {
    let index = Arc::new(FakeIndex::default());
    let engine = engine_with(
        &index,
        "m1",
        Options {
            rerank_top: 2,
            ..Options::default()
        },
    );
    assert!(
        engine.create_index("shop", definition()).await.unwrap(),
        "the index is new"
    );
    let products = vec![
        product(1, "heater", &json!("acme")),
        product(2, "electric heater", &json!(["acme", "acme", "other"])),
        product(3, "a much longer title for a fan", &json!("zeta")),
    ];
    let written = engine.index_documents("shop", products).await.unwrap();
    assert_eq!(written, 3, "every product is written");
    (index, engine)
}

#[tokio::test]
async fn creating_twice_is_harmless_but_a_changed_definition_conflicts() {
    let (index, engine) = filled().await;
    assert!(!engine.create_index("shop", definition()).await.unwrap());
    let mut changed = definition();
    changed.fields[0].boost = 5;
    let result = engine.create_index("shop", changed.clone()).await;
    assert!(matches!(result, Err(Error::Conflict(_))));
    assert_eq!(index.documents.lock().unwrap().len(), 3);

    engine.delete_index("shop").await.unwrap();
    assert!(
        engine.create_index("shop", changed).await.unwrap(),
        "the index is new"
    );
}

#[tokio::test]
async fn unknown_or_deleted_indexes_are_reported() {
    let (_, engine) = filled().await;
    let request = SearchRequest::new("heater");
    let missing = engine.search("nope", &request).await;
    assert!(matches!(missing, Err(Error::IndexNotFound(name)) if name == "nope"));
    engine.delete_index("shop").await.unwrap();
    assert!(matches!(
        engine.search("shop", &request).await,
        Err(Error::IndexNotFound(_))
    ));
    assert!(matches!(
        engine.delete_index("shop").await,
        Err(Error::IndexNotFound(_))
    ));
}

#[tokio::test]
async fn an_index_built_with_another_model_is_refused() {
    let (index, _) = filled().await;
    let other = engine_with(&index, "m2", Options::default());
    let search = other.search("shop", &SearchRequest::new("heater")).await;
    assert!(matches!(search, Err(Error::Conflict(m)) if m.contains("`m1`") && m.contains("`m2`")));
    let write = other
        .index_documents("shop", vec![product(9, "x", &json!("y"))])
        .await;
    assert!(matches!(write, Err(Error::Conflict(_))));
}

/// Runs whichever model it was last told to, like a restarted model server.
struct SwitchingEmbedder(Mutex<&'static str>);

#[async_trait]
impl Embedder for SwitchingEmbedder {
    async fn spec(&self) -> Result<EmbeddingSpec> {
        let model = *self.0.lock().unwrap();
        FakeEmbedder(model).spec().await
    }
    async fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        FakeEmbedder("any").embed_query(text).await
    }
    async fn embed_passages(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        FakeEmbedder("any").embed_passages(texts).await
    }
}

#[tokio::test]
async fn a_model_changed_while_running_is_detected() {
    let index = Arc::new(FakeIndex::default());
    let embedder = Arc::new(SwitchingEmbedder(Mutex::new("m1")));
    let engine = Engine::new(
        Arc::<FakeIndex>::clone(&index),
        Arc::<SwitchingEmbedder>::clone(&embedder),
        None,
        Options::default(),
    );
    engine.create_index("shop", definition()).await.unwrap();
    let write = async |id| {
        let documents = vec![product(id, "heater", &json!("acme"))];
        engine.index_documents("shop", documents).await
    };
    assert_eq!(write(1).await.unwrap(), 1);

    *embedder.0.lock().unwrap() = "m2";
    let refused = write(2).await;
    assert!(matches!(refused, Err(Error::Conflict(_))), "{refused:?}");
    assert_eq!(index.documents.lock().unwrap().len(), 1);
    for (mode, allowed) in [
        (Mode::Hybrid, false),
        (Mode::Semantic, false),
        (Mode::Keyword, true),
    ] {
        let request = SearchRequest {
            mode,
            ..SearchRequest::new("heater")
        };
        let result = engine.search("shop", &request).await;
        assert_eq!(result.is_ok(), allowed, "{mode:?} search");
    }

    *embedder.0.lock().unwrap() = "m1";
    assert_eq!(write(2).await.unwrap(), 1);
}

/// Embeds with `m2`, and has been restarted with `m1` by the time it answers.
struct RestartedEmbedder(Mutex<&'static str>);

#[async_trait]
impl Embedder for RestartedEmbedder {
    async fn spec(&self) -> Result<EmbeddingSpec> {
        let model = *self.0.lock().unwrap();
        FakeEmbedder(model).spec().await
    }
    async fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        *self.0.lock().unwrap() = "m1";
        FakeEmbedder("any").embed_query(text).await
    }
    async fn embed_passages(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        *self.0.lock().unwrap() = "m1";
        FakeEmbedder("any").embed_passages(texts).await
    }
}

#[tokio::test]
async fn vectors_from_a_model_replaced_while_embedding_are_refused() {
    let (index, _) = filled().await;
    let engine = Engine::new(
        Arc::<FakeIndex>::clone(&index),
        Arc::new(RestartedEmbedder(Mutex::new("m2"))),
        None,
        Options::default(),
    );
    let documents = vec![product(4, "heater", &json!("acme"))];
    let written = engine.index_documents("shop", documents).await;
    assert!(matches!(written, Err(Error::Conflict(_))), "{written:?}");

    let engine = Engine::new(
        Arc::<FakeIndex>::clone(&index),
        Arc::new(RestartedEmbedder(Mutex::new("m2"))),
        None,
        Options::default(),
    );
    let found = engine.search("shop", &SearchRequest::new("heater")).await;
    assert!(matches!(found, Err(Error::Conflict(_))), "{found:?}");
}

#[tokio::test]
async fn one_bad_document_rejects_the_batch_and_all_problems_are_listed() {
    let (index, engine) = filled().await;
    let batch = vec![
        product(4, "fine", &json!("acme")),
        json!({"id": 5}),
        product(4, "again", &json!("acme")),
    ];
    let Err(Error::InvalidDocuments(problems)) = engine.index_documents("shop", batch).await else {
        panic!("expected invalid documents");
    };
    assert_eq!(problems.len(), 2);
    assert!(problems[0].starts_with("document 1:"));
    assert!(problems[1].contains("id `4` is repeated"));
    assert_eq!(index.documents.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn each_mode_runs_only_the_searches_it_needs() {
    for (mode, expected) in [
        (Mode::Hybrid, vec!["keyword", "vector"]),
        (Mode::Keyword, vec!["keyword"]),
        (Mode::Semantic, vec!["vector"]),
    ] {
        let (index, engine) = filled().await;
        let request = SearchRequest {
            mode,
            ..SearchRequest::new("heater")
        };
        engine.search("shop", &request).await.unwrap();
        let mut searches = index.searches.lock().unwrap().clone();
        searches.sort_unstable();
        assert_eq!(searches, expected);
    }
}

#[tokio::test]
async fn facets_count_all_candidates_while_hits_are_paged() {
    let (_, engine) = filled().await;
    let request = SearchRequest {
        size: 1,
        from: 1,
        ..SearchRequest::new("heater")
    };
    let response = engine.search("shop", &request).await.unwrap();
    assert_eq!(response.candidates, 3);
    assert_eq!(response.hits.len(), 1);
    let document: Value = serde_json::from_str(response.hits[0].document.get()).unwrap();
    assert_eq!(document["info"]["title"], "electric heater");
    assert_eq!(
        json!(response.facets),
        json!({"brand": [
            {"value": "acme", "count": 2},
            {"value": "other", "count": 1},
            {"value": "zeta", "count": 1}
        ]})
    );
}

#[tokio::test]
async fn reranking_reorders_only_the_top_candidates() {
    let (_, engine) = filled().await;
    let request = SearchRequest {
        rerank: Some(true),
        ..SearchRequest::new("heater")
    };
    let response = engine.search("shop", &request).await.unwrap();
    let order: Vec<&str> = response.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(order, ["2", "1", "3"]);
    assert!(response.reranked);
    assert!(response.hits.windows(2).all(|w| w[0].score >= w[1].score));
}

#[tokio::test]
async fn invalid_requests_are_rejected_before_searching() {
    let (index, engine) = filled().await;
    let with_filter = |name: &str, filter: Value| SearchRequest {
        filters: serde_json::from_value(json!({name: filter})).unwrap(),
        ..SearchRequest::new("heater")
    };
    for request in [
        SearchRequest::new("  "),
        SearchRequest {
            size: 0,
            ..SearchRequest::new("heater")
        },
        SearchRequest {
            size: 50,
            from: 60,
            ..SearchRequest::new("heater")
        },
        with_filter("unknown", json!(["x"])),
        with_filter("brand", json!({"gte": 1})),
        with_filter("price", json!({})),
        with_filter("brand", json!([])),
        with_filter("price", json!(["cheap"])),
    ] {
        let result = engine.search("shop", &request).await;
        assert!(matches!(result, Err(Error::Invalid(_))), "{request:?}");
    }
    assert!(index.searches.lock().unwrap().is_empty());

    let engine = Engine::new(
        Arc::<FakeIndex>::clone(&index),
        Arc::new(FakeEmbedder("m1")),
        None,
        Options::default(),
    );
    let request = SearchRequest {
        rerank: Some(true),
        ..SearchRequest::new("heater")
    };
    assert!(matches!(
        engine.search("shop", &request).await,
        Err(Error::Invalid(_))
    ));
}

#[tokio::test]
async fn filters_reach_both_searches() {
    let (index, engine) = filled().await;
    let filters: Filters = serde_json::from_value(json!({"brand": ["acme"]})).unwrap();
    let request = SearchRequest {
        filters: filters.clone(),
        ..SearchRequest::new("heater")
    };
    engine.search("shop", &request).await.unwrap();
    assert_eq!(*index.filters.lock().unwrap(), [filters.clone(), filters]);
}

/// Model servers that misbehave in the way each field says.
struct OddModels {
    missing: usize,
}

#[async_trait]
impl Embedder for OddModels {
    async fn spec(&self) -> Result<EmbeddingSpec> {
        FakeEmbedder("m1").spec().await
    }
    async fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        FakeEmbedder("m1").embed_query(text).await
    }
    async fn embed_passages(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let kept = &texts[self.missing..];
        FakeEmbedder("m1").embed_passages(kept).await
    }
}

#[async_trait]
impl Reranker for OddModels {
    async fn rerank(&self, _: &str, texts: &[String]) -> Result<Vec<f64>> {
        let scores = texts.iter().map(|text| -f64::from(length(text)));
        Ok(scores.skip(self.missing).collect())
    }
}

fn odd_engine(index: &Arc<FakeIndex>, missing: usize) -> Engine {
    let options = Options {
        rerank_top: 2,
        ..Options::default()
    };
    let index = Arc::<FakeIndex>::clone(index);
    let reranker: Arc<dyn Reranker> = Arc::new(OddModels { missing });
    Engine::new(
        index,
        Arc::new(OddModels { missing }),
        Some(reranker),
        options,
    )
}

#[tokio::test]
async fn incomplete_model_answers_are_errors() {
    let (index, _) = filled().await;
    let engine = odd_engine(&index, 1);
    let documents = vec![product(7, "heater", &json!("acme"))];
    let write = engine.index_documents("shop", documents).await;
    assert!(matches!(write, Err(Error::Backend { .. })), "{write:?}");
    assert_eq!(index.documents.lock().unwrap().len(), 3);
    let request = SearchRequest {
        rerank: Some(true),
        ..SearchRequest::new("heater")
    };
    let response = engine.search("shop", &request).await.unwrap();
    assert!(response.partial && !response.reranked, "{response:?}");
    assert_eq!(response.hits.len(), 3);
}

#[tokio::test]
async fn negative_reranker_scores_stay_above_the_rest() {
    let (index, _) = filled().await;
    let request = SearchRequest {
        rerank: Some(true),
        ..SearchRequest::new("heater")
    };
    let response = odd_engine(&index, 0)
        .search("shop", &request)
        .await
        .unwrap();
    let scores: Vec<f64> = response.hits.iter().map(|hit| hit.score).collect();
    assert_eq!(scores.len(), 3);
    assert!(scores.is_sorted_by(|a, b| a >= b), "{scores:?}");
}

/// Waits inside `embed_passages` until released.
#[derive(Default)]
struct SlowEmbedder {
    started: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

#[async_trait]
impl Embedder for SlowEmbedder {
    async fn spec(&self) -> Result<EmbeddingSpec> {
        FakeEmbedder("m1").spec().await
    }
    async fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        FakeEmbedder("m1").embed_query(text).await
    }
    async fn embed_passages(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        self.started.notify_one();
        self.release.notified().await;
        FakeEmbedder("m1").embed_passages(texts).await
    }
}

#[tokio::test]
async fn documents_are_not_written_to_an_index_recreated_meanwhile() {
    let mut changed = definition();
    changed.fields[0].boost = 5;
    for recreated in [changed, definition()] {
        let index = Arc::new(FakeIndex::default());
        let embedder = Arc::new(SlowEmbedder::default());
        let engine = Engine::new(
            Arc::<FakeIndex>::clone(&index),
            Arc::<SlowEmbedder>::clone(&embedder),
            None,
            Options::default(),
        );
        engine.create_index("shop", definition()).await.unwrap();
        let write = engine.index_documents("shop", vec![product(1, "heater", &json!("acme"))]);
        let recreate = async {
            embedder.started.notified().await;
            engine.delete_index("shop").await.unwrap();
            engine.create_index("shop", recreated).await.unwrap();
            embedder.release.notify_one();
        };
        let (written, ()) = tokio::join!(write, recreate);
        assert!(matches!(written, Err(Error::Conflict(_))), "{written:?}");
        assert!(
            index.documents.lock().unwrap().is_empty(),
            "nothing is written"
        );
    }
}

#[tokio::test]
async fn an_index_recreated_by_another_process_is_noticed() {
    let (index, importer) = filled().await;
    let server = engine_with(&index, "m1", Options::default());
    let mut changed = definition();
    changed.fields[0].path = Some("name".into());
    server.delete_index("shop").await.unwrap();
    server.create_index("shop", changed).await.unwrap();

    let mut document = product(4, "old place", &json!("acme"));
    document["name"] = json!("new place");
    let stale = importer
        .index_documents("shop", vec![document.clone()])
        .await;
    assert!(matches!(stale, Err(Error::Conflict(_))), "{stale:?}");
    assert!(
        index.documents.lock().unwrap().is_empty(),
        "nothing is written with the old definition"
    );

    let again = importer.index_documents("shop", vec![document]).await;
    assert_eq!(again.unwrap(), 1);
    let documents = index.documents.lock().unwrap().clone();
    assert_eq!(documents[0].0.values["title"], [json!("new place")]);
}

/// Waits inside `upsert` until released.
#[derive(Default)]
struct SlowIndex {
    inner: FakeIndex,
    started: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

#[async_trait]
impl SearchIndex for SlowIndex {
    async fn list(&self) -> Result<Vec<IndexMetadata>> {
        self.inner.list().await
    }
    async fn create(&self, index: &IndexMetadata) -> Result<()> {
        self.inner.create(index).await
    }
    async fn delete(&self, index: &IndexMetadata) -> Result<()> {
        self.inner.delete(index).await
    }
    async fn upsert(
        &self,
        index: &IndexMetadata,
        batch: &[(PreparedDocument, Vec<f32>)],
    ) -> Result<()> {
        self.started.notify_one();
        self.release.notified().await;
        self.inner.upsert(index, batch).await
    }
    async fn correct(
        &self,
        index: &IndexMetadata,
        query: &str,
    ) -> Result<(Query, Vec<Correction>)> {
        self.inner.correct(index, query).await
    }
    async fn keyword_search(
        &self,
        index: &IndexMetadata,
        query: &Query,
        filters: &Filters,
        limit: usize,
    ) -> Result<Vec<Hit>> {
        self.inner
            .keyword_search(index, query, filters, limit)
            .await
    }
    async fn vector_search(
        &self,
        index: &IndexMetadata,
        vector: &[f32],
        filters: &Filters,
        limit: usize,
    ) -> Result<Vec<Hit>> {
        self.inner
            .vector_search(index, vector, filters, limit)
            .await
    }
}

#[tokio::test]
async fn an_index_is_not_replaced_in_the_middle_of_a_write() {
    let index = Arc::new(SlowIndex::default());
    let engine = Engine::new(
        Arc::<SlowIndex>::clone(&index),
        Arc::new(FakeEmbedder("m1")),
        None,
        Options::default(),
    );
    engine.create_index("shop", definition()).await.unwrap();
    let write = engine.index_documents("shop", vec![product(1, "heater", &json!("acme"))]);
    let replace = async {
        index.started.notified().await;
        let release = async {
            tokio::task::yield_now().await;
            index.release.notify_one();
        };
        let recreate = async {
            engine.delete_index("shop").await.unwrap();
            engine.create_index("shop", definition()).await.unwrap();
        };
        tokio::join!(recreate, release);
    };
    let (written, ()) = tokio::join!(write, replace);
    assert_eq!(written.unwrap(), 1);
    assert!(
        index.inner.documents.lock().unwrap().is_empty(),
        "the new index starts empty"
    );
}

#[tokio::test]
async fn a_slow_write_does_not_stop_changes_to_other_indexes() {
    let index = Arc::new(SlowIndex::default());
    let engine = Engine::new(
        Arc::<SlowIndex>::clone(&index),
        Arc::new(FakeEmbedder("m1")),
        None,
        Options::default(),
    );
    engine.create_index("shop", definition()).await.unwrap();
    let write = engine.index_documents("shop", vec![product(1, "heater", &json!("acme"))]);
    let others = async {
        index.started.notified().await;
        let create = async {
            tokio::task::yield_now().await;
            let wait = std::time::Duration::from_millis(500);
            let created = tokio::time::timeout(wait, engine.create_index("other", definition()));
            let created = created.await;
            index.release.notify_one();
            created
        };
        // Waits for the write, and must not make the other index wait too.
        tokio::join!(engine.delete_index("shop"), create)
    };
    let (written, (deleted, created)) = tokio::join!(write, others);
    let created = created.expect("the other index does not wait for the write");
    assert!(created.unwrap(), "the other index is new");
    assert_eq!(written.unwrap(), 1);
    deleted.unwrap();
}

#[tokio::test]
async fn declaring_an_index_again_repairs_it_in_storage() {
    let (index, engine) = filled().await;
    let before = index.indexes.lock().unwrap().clone();
    assert!(
        !engine.create_index("shop", definition()).await.unwrap(),
        "the index is not new"
    );
    assert_eq!(*index.creations.lock().unwrap(), 2);
    assert_eq!(*index.indexes.lock().unwrap(), before);
}

/// Never answers `list` once told to hang.
#[derive(Default)]
struct HangingIndex {
    inner: FakeIndex,
    hang: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl SearchIndex for HangingIndex {
    async fn list(&self) -> Result<Vec<IndexMetadata>> {
        if self.hang.load(std::sync::atomic::Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        self.inner.list().await
    }
    async fn create(&self, index: &IndexMetadata) -> Result<()> {
        self.inner.create(index).await
    }
    async fn delete(&self, index: &IndexMetadata) -> Result<()> {
        self.inner.delete(index).await
    }
    async fn upsert(
        &self,
        index: &IndexMetadata,
        batch: &[(PreparedDocument, Vec<f32>)],
    ) -> Result<()> {
        self.inner.upsert(index, batch).await
    }
    async fn correct(
        &self,
        index: &IndexMetadata,
        query: &str,
    ) -> Result<(Query, Vec<Correction>)> {
        self.inner.correct(index, query).await
    }
    async fn keyword_search(
        &self,
        index: &IndexMetadata,
        query: &Query,
        filters: &Filters,
        limit: usize,
    ) -> Result<Vec<Hit>> {
        self.inner
            .keyword_search(index, query, filters, limit)
            .await
    }
    async fn vector_search(
        &self,
        index: &IndexMetadata,
        vector: &[f32],
        filters: &Filters,
        limit: usize,
    ) -> Result<Vec<Hit>> {
        self.inner
            .vector_search(index, vector, filters, limit)
            .await
    }
}

#[tokio::test]
async fn looking_up_an_unknown_index_does_not_block_the_known_ones() {
    let index = Arc::new(HangingIndex::default());
    let engine = Engine::new(
        Arc::<HangingIndex>::clone(&index),
        Arc::new(FakeEmbedder("m1")),
        None,
        Options::default(),
    );
    engine.create_index("shop", definition()).await.unwrap();
    index.hang.store(true, std::sync::atomic::Ordering::SeqCst);
    let request = SearchRequest::new("heater");
    let wait = std::time::Duration::from_millis(500);
    tokio::select! {
        biased;
        _ = engine.search("unknown", &request) => panic!("the lookup hangs"),
        known = tokio::time::timeout(wait, engine.search("shop", &request)) => {
            let answer = known.expect("a cached index answers during the lookup");
            assert!(answer.is_ok(), "{answer:?}");
        }
    }
}

/// A model server that is down, or that never answers.
struct BrokenModels {
    hangs: bool,
}

impl BrokenModels {
    async fn fail<T>(&self) -> Result<T> {
        if self.hangs {
            std::future::pending::<()>().await;
        }
        Err(Error::backend("models", "connection refused"))
    }
}

#[async_trait]
impl Embedder for BrokenModels {
    async fn spec(&self) -> Result<EmbeddingSpec> {
        self.fail().await
    }
    async fn embed_query(&self, _: &str) -> Result<Vec<f32>> {
        self.fail().await
    }
    async fn embed_passages(&self, _: &[String]) -> Result<Vec<Vec<f32>>> {
        self.fail().await
    }
}

#[async_trait]
impl Reranker for BrokenModels {
    async fn rerank(&self, _: &str, _: &[String]) -> Result<Vec<f64>> {
        self.fail().await
    }
}

fn impatient() -> Options {
    Options {
        model_wait: std::time::Duration::from_millis(50),
        ..Options::default()
    }
}

#[tokio::test]
async fn hybrid_search_goes_on_by_keywords_without_the_embedder() {
    for hangs in [false, true] {
        let (index, _) = filled().await;
        let engine = Engine::new(
            Arc::<FakeIndex>::clone(&index),
            Arc::new(BrokenModels { hangs }),
            None,
            impatient(),
        );
        index.searches.lock().unwrap().clear();
        let request = SearchRequest::new("heater");
        let search = engine.search("shop", &request);
        let limit = std::time::Duration::from_secs(5);
        let response = tokio::time::timeout(limit, search).await.unwrap().unwrap();
        assert!(response.partial, "the caller is told");
        assert_eq!(response.hits.len(), 3);
        assert_eq!(*index.searches.lock().unwrap(), ["keyword"]);
    }
}

#[tokio::test]
async fn semantic_search_without_the_embedder_is_an_error() {
    for hangs in [false, true] {
        let (index, _) = filled().await;
        let models = Arc::new(BrokenModels { hangs });
        let engine = Engine::new(index, models, None, impatient());
        let request = SearchRequest {
            mode: Mode::Semantic,
            ..SearchRequest::new("heater")
        };
        let limit = std::time::Duration::from_secs(5);
        let search = tokio::time::timeout(limit, engine.search("shop", &request));
        let search = search.await.expect("the wait is limited");
        assert!(matches!(search, Err(Error::Backend { .. })), "{search:?}");
    }
}

#[tokio::test]
async fn results_keep_their_merged_order_without_the_reranker() {
    for hangs in [false, true] {
        let (index, working) = filled().await;
        let plain = SearchRequest::new("heater");
        let merged = working.search("shop", &plain).await.unwrap();
        assert!(!merged.partial);
        let reranker: Arc<dyn Reranker> = Arc::new(BrokenModels { hangs });
        let embedder = Arc::new(FakeEmbedder("m1"));
        let engine = Engine::new(index, embedder, Some(reranker), impatient());
        let request = SearchRequest {
            rerank: Some(true),
            ..SearchRequest::new("heater")
        };
        let limit = std::time::Duration::from_secs(5);
        let search = tokio::time::timeout(limit, engine.search("shop", &request));
        let response = search.await.unwrap().unwrap();
        assert!(response.partial && !response.reranked, "{response:?}");
        assert_eq!(json!(response.hits), json!(merged.hits));
    }
}

#[tokio::test]
async fn documents_are_limited_by_their_length_not_by_their_shape() {
    let (index, engine) = filled().await;
    let with = |id: u32, extra: Value| {
        let mut document = product(id, "Mesa", &json!("Nordika"));
        document["extra"] = extra;
        document
    };
    let long = with(4, json!("x".repeat(200 * 1024)));
    // Like a product with hundreds of variants.
    let detailed = with(5, json!(vec![json!({"a": 1, "b": null}); 10_000]));
    let accepted = engine.index_documents("shop", vec![long, detailed]).await;
    assert_eq!(accepted.unwrap(), 2);

    let longer = with(6, json!("x".repeat(256 * 1024)));
    let documents = vec![product(7, "Silla", &json!("Brisal")), longer];
    let error = engine.index_documents("shop", documents).await.unwrap_err();
    let Error::InvalidDocuments(problems) = error else {
        panic!("{error}");
    };
    assert_eq!(
        problems,
        ["document 1: id `6`: takes 257 KB and the limit is 256 KB"]
    );
    assert_eq!(
        index.documents.lock().unwrap().len(),
        5,
        "nothing else was written"
    );
}

#[tokio::test]
async fn fields_that_repeat_the_same_text_are_limited_together() {
    let index = Arc::new(FakeIndex::default());
    let engine = engine_with(&index, "m1", Options::default());
    let fields: Vec<Value> = (0..16)
        .map(|n| json!({"name": format!("f{n}"), "path": "text", "type": "text", "embed": true}))
        .collect();
    let repeated = serde_json::from_value(json!({"fields": fields})).unwrap();
    engine.create_index("shop", repeated).await.unwrap();
    let documents = |length: usize| -> Vec<Value> {
        let text = "x".repeat(length);
        (0..12).map(|id| json!({"id": id, "text": text})).collect()
    };
    // 12 documents of 200 KB, 16 times.
    let refused = engine.index_documents("shop", documents(200 * 1024)).await;
    assert!(
        matches!(&refused, Err(Error::Invalid(m)) if m.contains("32 MB")),
        "{refused:?}"
    );
    assert!(
        index.documents.lock().unwrap().is_empty(),
        "nothing is written"
    );
    // Problems in the documents are still listed.
    let mut with_problem = documents(200 * 1024);
    with_problem.push(json!({"id": 99}));
    let listed = engine.index_documents("shop", with_problem).await;
    assert!(
        matches!(&listed, Err(Error::InvalidDocuments(p)) if p[0].starts_with("document 12:")),
        "{listed:?}"
    );
    let accepted = engine.index_documents("shop", documents(1024)).await;
    assert_eq!(accepted.unwrap(), 12);
}

#[tokio::test]
async fn facets_stop_adding_values_but_keep_counting_known_ones() {
    let (_, engine) = filled().await;
    let crowded = |id: u32| {
        let own = (0..6000).map(|n| format!("brand-{id}-{n}"));
        let brands: Vec<String> = std::iter::once("acme".to_owned()).chain(own).collect();
        product(id, "Mesa", &json!(brands))
    };
    let documents = vec![crowded(4), crowded(5), crowded(6)];
    engine.index_documents("shop", documents).await.unwrap();
    let request = SearchRequest::new("mesa");
    let response = engine.search("shop", &request).await.unwrap();
    let brands = &response.facets["brand"];
    assert_eq!(brands.len(), 10_000);
    assert_eq!(json!(brands[0]), json!({"value": "acme", "count": 5}));
}

/// Records the text that reaches the models.
struct Listener(Arc<FakeIndex>);

#[async_trait]
impl Embedder for Listener {
    async fn spec(&self) -> Result<EmbeddingSpec> {
        FakeEmbedder("m1").spec().await
    }
    async fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        self.0
            .texts
            .lock()
            .unwrap()
            .push(format!("meaning: {text}"));
        FakeEmbedder("m1").embed_query(text).await
    }
    async fn embed_passages(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        FakeEmbedder("m1").embed_passages(texts).await
    }
}

#[async_trait]
impl Reranker for Listener {
    async fn rerank(&self, query: &str, texts: &[String]) -> Result<Vec<f64>> {
        self.0
            .texts
            .lock()
            .unwrap()
            .push(format!("rerank: {query}"));
        FakeReranker.rerank(query, texts).await
    }
}

async fn search_texts(index: &Arc<FakeIndex>, request: Value) -> (Value, Vec<String>) {
    let reranker: Arc<dyn Reranker> = Arc::new(Listener(Arc::clone(index)));
    let engine = Engine::new(
        Arc::<FakeIndex>::clone(index),
        Arc::new(Listener(Arc::clone(index))),
        Some(reranker),
        Options::default(),
    );
    let request = serde_json::from_value(request).unwrap();
    let response = engine.search("shop", &request).await.unwrap();
    let mut texts = std::mem::take(&mut *index.texts.lock().unwrap());
    texts.sort_unstable();
    (json!(response.corrections), texts)
}

#[tokio::test]
async fn corrected_words_reach_every_step_and_are_reported() {
    let (index, _) = filled().await;
    let request = json!({"query": " haeter elec ", "rerank": true});
    let (corrections, texts) = search_texts(&index, request).await;
    let expected = json!([
        {"from": "haeter", "to": "heater"},
        {"from": "elec", "to": "elec*"}
    ]);
    assert_eq!(corrections, expected);
    let expected = [
        "keyword: heater elec*",
        "meaning: heater elec",
        "rerank: heater elec",
    ];
    assert_eq!(texts, expected);
}

#[tokio::test]
async fn a_search_can_ask_for_its_exact_words() {
    let (index, _) = filled().await;
    let request = json!({"query": "haeter", "correct": false});
    let (corrections, texts) = search_texts(&index, request).await;
    assert_eq!(corrections, json!([]));
    assert_eq!(texts, ["keyword: haeter", "meaning: haeter"]);
}

#[tokio::test]
async fn indexes_older_than_corrections_keep_working_without_them() {
    let (index, _) = filled().await;
    assert!(index.indexes.lock().unwrap()[0].corrects, "new indexes do");
    // As it was stored by an older version.
    let mut stored = json!(index.indexes.lock().unwrap()[0]);
    stored.as_object_mut().unwrap().remove("corrects");
    index.indexes.lock().unwrap()[0] = serde_json::from_value(stored).unwrap();

    let (corrections, texts) = search_texts(&index, json!({"query": "haeter"})).await;
    assert_eq!(corrections, json!([]));
    assert_eq!(texts, ["keyword: haeter", "meaning: haeter"]);

    let engine = engine_with(&index, "m1", Options::default());
    let created = engine.create_index("shop", definition()).await;
    assert!(!created.unwrap(), "declaring it again changes nothing");
    assert!(!index.indexes.lock().unwrap()[0].corrects);
}
