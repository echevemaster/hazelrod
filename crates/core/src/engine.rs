use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use tokio::sync::RwLock;

use crate::document::{
    FieldValues, MAX_VALUES_BYTES, PreparedDocument, embed_text, extract, memory, prepare,
};
use crate::fusion::rrf;
use crate::model::{
    Definition, FacetValue, FieldKind, Filter, Hit, IndexMetadata, Mode, Query, SearchRequest,
    SearchResponse, validate_name,
};
use crate::ports::{Embedder, Reranker, SearchIndex};
use crate::{Error, Result};

/// Models ignore what goes beyond a few hundred words.
const MAX_QUERY_CHARS: usize = 1000;
/// Different values counted for each facet; later ones are left out.
const MAX_FACET_VALUES: usize = 10_000;

#[derive(Debug, Clone)]
pub struct Options {
    /// Results requested from each search before merging.
    pub candidates: usize,
    pub rrf_k: f64,
    /// How many of the merged results are reranked.
    pub rerank_top: usize,
    pub rerank_by_default: bool,
    /// How long a search waits for each model before going on without it.
    pub model_wait: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            candidates: 100,
            rrf_k: 60.0,
            rerank_top: 30,
            rerank_by_default: false,
            model_wait: Duration::from_secs(5),
        }
    }
}

fn now() -> u64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH);
    elapsed.map_or(0, |time| u64::try_from(time.as_micros()).unwrap_or(0))
}

/// Use cases of Hazelrod. Index definitions are cached, so only one process
/// may create or delete indexes.
pub struct Engine {
    index: Arc<dyn SearchIndex>,
    embedder: Arc<dyn Embedder>,
    reranker: Option<Arc<dyn Reranker>>,
    options: Options,
    /// Never locked while waiting for a backend, so that one slow lookup
    /// cannot stop requests to other indexes.
    known: RwLock<HashMap<String, Arc<IndexMetadata>>>,
    /// One lock for each index name in use, so that a slow request only delays
    /// others to the same index. See [`Engine::lock`].
    locks: Mutex<HashMap<String, Weak<RwLock<()>>>>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

impl Engine {
    pub fn new(
        index: Arc<dyn SearchIndex>,
        embedder: Arc<dyn Embedder>,
        reranker: Option<Arc<dyn Reranker>>,
        options: Options,
    ) -> Self {
        Self {
            index,
            embedder,
            reranker,
            options,
            known: RwLock::default(),
            locks: Mutex::default(),
        }
    }

    /// Lock to write while the index is created or deleted, and to read while it
    /// is looked up for `known` or documents are stored in it.
    fn lock(&self, name: &str) -> Arc<RwLock<()>> {
        let mut locks = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(lock) = locks.get(name).and_then(Weak::upgrade) {
            return lock;
        }
        // Forgets the names that nobody is using.
        locks.retain(|_, lock| lock.strong_count() > 0);
        let lock = Arc::default();
        locks.insert(name.into(), Arc::downgrade(&lock));
        lock
    }

    /// Whether searches may ask for reranking.
    pub fn can_rerank(&self) -> bool {
        self.reranker.is_some()
    }

    pub async fn list_indexes(&self) -> Result<Vec<IndexMetadata>> {
        self.index.list().await
    }

    /// Creating an index again with the same definition changes nothing.
    /// Returns whether the index is new.
    pub async fn create_index(&self, name: &str, definition: Definition) -> Result<bool> {
        validate_name("index", name)?;
        definition.validate()?;
        let embedding = self.embedder.spec().await?;
        let lock = self.lock(name);
        let _changing = lock.write().await;
        let mut wanted = IndexMetadata {
            name: name.into(),
            definition,
            embedding,
            created_at: now(),
            corrects: true,
        };
        let existing = self.find(name).await?;
        let created = existing.is_none();
        if let Some(existing) = existing {
            wanted.created_at = existing.created_at;
            wanted.corrects = existing.corrects;
            if existing != wanted {
                return Err(Error::Conflict(format!(
                    "index `{name}` already exists with a different definition or embedding \
                     model: delete it and index the documents again"
                )));
            }
        }
        // Also for an existing index: a deletion that was interrupted leaves it
        // without a place to store documents.
        self.index.create(&wanted).await?;
        self.known
            .write()
            .await
            .insert(name.into(), Arc::new(wanted));
        Ok(created)
    }

    pub async fn delete_index(&self, name: &str) -> Result<()> {
        let lock = self.lock(name);
        let _changing = lock.write().await;
        let existing = self
            .find(name)
            .await?
            .ok_or_else(|| Error::IndexNotFound(name.into()))?;
        self.known.write().await.remove(name);
        self.index.delete(&existing).await
    }

    /// Inserts or replaces documents by id. Either every document is valid or
    /// nothing is written.
    pub async fn index_documents(&self, name: &str, documents: Vec<Value>) -> Result<usize> {
        let index = self.metadata(name).await?;
        let mut prepared: Vec<PreparedDocument> = Vec::with_capacity(documents.len());
        let mut problems = Vec::new();
        let mut ids = HashSet::new();
        let mut size = 0;
        for (position, source) in documents.into_iter().enumerate() {
            match prepare(&index.definition, source) {
                Ok(document) if !ids.insert(document.id.clone()) => problems.push(format!(
                    "document {position}: id `{}` is repeated",
                    document.id
                )),
                Ok(document) => {
                    size += memory(document.values.values().flatten());
                    // Beyond the limit, the rest is only checked for problems.
                    if size <= MAX_VALUES_BYTES {
                        prepared.push(document);
                    }
                }
                Err(problem) => problems.push(format!("document {position}: {problem}")),
            }
        }
        if !problems.is_empty() {
            return Err(Error::InvalidDocuments(problems));
        }
        if size > MAX_VALUES_BYTES {
            return Err(Error::Invalid(format!(
                "the declared fields of these documents take more than {} MB: send smaller batches",
                MAX_VALUES_BYTES / 1024 / 1024
            )));
        }
        if prepared.is_empty() {
            return Ok(0);
        }

        self.ensure_same_model(&index).await?;
        // Moved instead of copied: only the embedder needs these texts.
        let texts: Vec<String> = prepared
            .iter_mut()
            .map(|document| std::mem::take(&mut document.embed_text))
            .collect();
        let vectors = self.embedder.embed_passages(&texts).await?;
        if vectors.len() != prepared.len() {
            return Err(Error::backend(
                "embedder",
                format!("{} vectors for {} texts", vectors.len(), prepared.len()),
            ));
        }
        self.ensure_same_model(&index).await?;
        let lock = self.lock(name);
        let _storing = lock.read().await;
        self.ensure_not_replaced(&index).await?;
        let batch: Vec<_> = prepared.into_iter().zip(vectors).collect();
        self.index.upsert(&index, &batch).await?;
        Ok(batch.len())
    }

    pub async fn search(&self, name: &str, request: &SearchRequest) -> Result<SearchResponse> {
        let index = self.metadata(name).await?;
        self.validate(&index.definition, request)?;
        let text = request.query.trim();
        let (words, corrections) = if request.correct && index.corrects {
            self.index.correct(&index, text).await?
        } else {
            (Query::new(text), Vec::new())
        };
        let query = words.text.as_str();
        let limit = self.options.candidates;
        let keyword = self
            .index
            .keyword_search(&index, &words, &request.filters, limit);
        let vector = async {
            self.ensure_same_model(&index).await?;
            let vector = self.embedder.embed_query(query).await?;
            self.ensure_same_model(&index).await?;
            Ok(vector)
        };
        let semantic = async |vector: Vec<f32>| {
            self.index
                .vector_search(&index, &vector, &request.filters, limit)
                .await
        };
        let mut partial = false;
        let mut hits = match request.mode {
            Mode::Keyword => keyword.await?,
            Mode::Semantic => semantic(self.in_time("embedder", vector).await?).await?,
            Mode::Hybrid => {
                let semantic = async {
                    match self.unless_down("embedder", vector).await? {
                        Some(vector) => semantic(vector).await.map(Some),
                        None => Ok(None),
                    }
                };
                let (keyword, semantic) = tokio::try_join!(keyword, semantic)?;
                partial = semantic.is_none();
                let rankings = std::iter::once(keyword).chain(semantic).collect();
                rrf(rankings, self.options.rrf_k)
            }
        };

        let mut reranked = false;
        if let Some(reranker) = self.reranker_for(request)? {
            let rerank = self.rerank(reranker, &index.definition, query, &mut hits);
            reranked = self.unless_down("reranker", rerank).await?.is_some();
            partial |= !reranked;
        }
        Ok(SearchResponse {
            candidates: hits.len(),
            reranked,
            partial,
            corrections,
            facets: facets(&index.definition, &hits),
            hits: hits
                .into_iter()
                .skip(request.from)
                .take(request.size)
                .collect(),
        })
    }

    /// Limits how long a search waits for a model server.
    async fn in_time<T>(
        &self,
        server: &'static str,
        step: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        let wait = self.options.model_wait;
        tokio::time::timeout(wait, step)
            .await
            .unwrap_or_else(|_| Err(Error::backend(server, format!("no answer in {wait:?}"))))
    }

    /// Runs a step that a search can do without. `None` means that the model
    /// server failed or was too slow. Other errors, such as a different model,
    /// would not go away by themselves and are returned.
    async fn unless_down<T>(
        &self,
        server: &'static str,
        step: impl Future<Output = Result<T>>,
    ) -> Result<Option<T>> {
        match self.in_time(server, step).await {
            Err(Error::Backend { service, message }) => {
                tracing::warn!(service, message, "searching without the {server}");
                Ok(None)
            }
            result => result.map(Some),
        }
    }

    async fn find(&self, name: &str) -> Result<Option<IndexMetadata>> {
        let indexes = self.index.list().await?;
        Ok(indexes.into_iter().find(|index| index.name == name))
    }

    async fn metadata(&self, name: &str) -> Result<Arc<IndexMetadata>> {
        if let Some(index) = self.known.read().await.get(name) {
            return Ok(Arc::clone(index));
        }
        let lock = self.lock(name);
        let _looking = lock.read().await;
        // It may have been created while this request waited.
        if let Some(index) = self.known.read().await.get(name) {
            return Ok(Arc::clone(index));
        }
        let index = self
            .find(name)
            .await?
            .ok_or_else(|| Error::IndexNotFound(name.into()))?;
        let index = Arc::new(index);
        self.known
            .write()
            .await
            .insert(name.into(), Arc::clone(&index));
        Ok(index)
    }

    /// Reads the stored definition again, because another process, such as an
    /// import or the server, may have replaced the index.
    async fn ensure_not_replaced(&self, index: &IndexMetadata) -> Result<()> {
        let name = &index.name;
        let current = self.find(name).await?;
        if current.as_ref() == Some(index) {
            return Ok(());
        }
        self.known.write().await.remove(name);
        if current.is_none() {
            return Err(Error::IndexNotFound(name.clone()));
        }
        Err(Error::Conflict(format!(
            "index `{name}` was recreated while these documents were processed: send them again"
        )))
    }

    /// The embedder can be restarted with another model at any time and does not
    /// say which one made each vector, so this runs before and after embedding.
    async fn ensure_same_model(&self, index: &IndexMetadata) -> Result<()> {
        let current = self.embedder.spec().await?;
        if index.embedding == current {
            return Ok(());
        }
        Err(Error::Conflict(format!(
            "index `{}` was built with `{}` and the embedder now runs `{}`: delete the index and \
             index the documents again",
            index.name, index.embedding.model, current.model
        )))
    }

    fn reranker_for(&self, request: &SearchRequest) -> Result<Option<&dyn Reranker>> {
        if !request.rerank.unwrap_or(self.options.rerank_by_default) {
            return Ok(None);
        }
        match &self.reranker {
            Some(reranker) => Ok(Some(reranker.as_ref())),
            None => Err(Error::Invalid("no reranker is configured".into())),
        }
    }

    /// Reorders the first candidates; the rest keep their order below them.
    async fn rerank(
        &self,
        reranker: &dyn Reranker,
        definition: &Definition,
        query: &str,
        hits: &mut [Hit],
    ) -> Result<()> {
        let top = self.options.rerank_top.min(hits.len());
        if top == 0 {
            return Ok(());
        }
        let (head, tail) = hits.split_at_mut(top);
        let texts: Vec<String> = head
            .iter()
            .map(|hit| {
                let values = found_values(definition, hit);
                embed_text(definition, &values)
            })
            .collect();
        let scores = reranker.rerank(query, &texts).await?;
        if scores.len() != head.len() {
            return Err(Error::backend(
                "reranker",
                format!("{} scores for {} texts", scores.len(), head.len()),
            ));
        }
        for (hit, score) in head.iter_mut().zip(scores) {
            hit.score = score;
        }
        head.sort_by(|a, b| b.score.total_cmp(&a.score));
        // Tail scores come from another scale: shift them below the head so
        // the response stays ordered by score.
        if let (Some(last), Some(first)) = (head.last(), tail.first()) {
            let shift = last.score - first.score;
            if shift < 0.0 {
                for hit in tail {
                    hit.score += shift;
                }
            }
        }
        Ok(())
    }

    fn validate(&self, definition: &Definition, request: &SearchRequest) -> Result<()> {
        let invalid = |message: String| Err(Error::Invalid(message));
        if request.query.trim().is_empty() {
            return invalid("query is empty".into());
        }
        if request.query.chars().count() > MAX_QUERY_CHARS {
            return invalid(format!("query is longer than {MAX_QUERY_CHARS} characters"));
        }
        if request.size == 0 {
            return invalid("size must be at least 1".into());
        }
        if request.from.saturating_add(request.size) > self.options.candidates {
            return invalid(format!(
                "from + size cannot exceed {} candidates",
                self.options.candidates
            ));
        }
        for (name, filter) in &request.filters {
            let Some(field) = definition.field(name) else {
                return invalid(format!("unknown filter field `{name}`"));
            };
            match filter {
                Filter::Range(_) if field.kind != FieldKind::Number => {
                    return invalid(format!("`{name}` is not a number: use a list of values"));
                }
                Filter::Range(range) if range.gte.is_none() && range.lte.is_none() => {
                    return invalid(format!("range on `{name}` needs `gte` or `lte`"));
                }
                Filter::Range(_) => {}
                Filter::AnyOf(values) => {
                    let matches_kind = |value: &Value| match field.kind {
                        FieldKind::Text | FieldKind::Keyword => value.is_string(),
                        FieldKind::Number => value.is_number(),
                        FieldKind::Boolean => value.is_boolean(),
                    };
                    if values.is_empty() || !values.iter().all(matches_kind) {
                        return invalid(format!(
                            "filter on `{name}` needs a non-empty list of values of its type"
                        ));
                    }
                }
            }
        }
        self.reranker_for(request).map(|_| ())
    }
}

/// Values of one result. Its document is parsed only for as long as this takes.
fn found_values(definition: &Definition, hit: &Hit) -> FieldValues {
    serde_json::from_str(hit.document.get())
        .ok()
        .and_then(|document| extract(definition, &document).ok())
        .unwrap_or_default()
}

fn facets(definition: &Definition, hits: &[Hit]) -> BTreeMap<String, Vec<FacetValue>> {
    let mut counts: BTreeMap<String, BTreeMap<String, FacetValue>> = definition
        .fields
        .iter()
        .filter(|field| field.facet)
        .map(|field| (field.name.clone(), BTreeMap::new()))
        .collect();
    for hit in hits {
        let values = found_values(definition, hit);
        for (name, facet) in &mut counts {
            // A value repeated inside one document counts once.
            let mut seen = HashSet::new();
            for value in values.get(name).into_iter().flatten() {
                let key = value.to_string();
                if facet.len() >= MAX_FACET_VALUES && !facet.contains_key(&key) {
                    continue;
                }
                if seen.insert(key.clone()) {
                    let value = value.clone();
                    let entry = facet.entry(key).or_insert(FacetValue { value, count: 0 });
                    entry.count += 1;
                }
            }
        }
    }
    counts
        .into_iter()
        .map(|(name, facet)| {
            let mut values: Vec<FacetValue> = facet.into_values().collect();
            // Stable sort: equal counts stay in alphabetical order.
            values.sort_by_key(|value| std::cmp::Reverse(value.count));
            (name, values)
        })
        .collect()
}
