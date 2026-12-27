use async_trait::async_trait;

use crate::Result;
use crate::document::PreparedDocument;
use crate::model::{EmbeddingSpec, Filters, Hit, IndexMetadata};

#[async_trait]
pub trait Embedder: Send + Sync {
    /// Describes the model running right now; it must not be cached.
    async fn spec(&self) -> Result<EmbeddingSpec>;
    async fn embed_query(&self, text: &str) -> Result<Vec<f32>>;
    /// Returns one vector per text, in the same order.
    async fn embed_passages(&self, texts: &[String]) -> Result<Vec<Vec<f32>>>;
}

#[async_trait]
pub trait Reranker: Send + Sync {
    /// Returns one score per text, in the same order. Higher is better.
    async fn rerank(&self, query: &str, texts: &[String]) -> Result<Vec<f64>>;
}

/// Storage and retrieval. Writes must be visible to searches once they return.
#[async_trait]
pub trait SearchIndex: Send + Sync {
    /// Every index known to this engine.
    async fn list(&self) -> Result<Vec<IndexMetadata>>;
    /// Keeps the documents of an index that already exists.
    async fn create(&self, index: &IndexMetadata) -> Result<()>;
    /// Deletes the index and its documents.
    async fn delete(&self, index: &IndexMetadata) -> Result<()>;
    /// Inserts or replaces documents by id.
    async fn upsert(
        &self,
        index: &IndexMetadata,
        documents: &[(PreparedDocument, Vec<f32>)],
    ) -> Result<()>;
    async fn keyword_search(
        &self,
        index: &IndexMetadata,
        query: &str,
        filters: &Filters,
        limit: usize,
    ) -> Result<Vec<Hit>>;
    async fn vector_search(
        &self,
        index: &IndexMetadata,
        vector: &[f32],
        filters: &Filters,
        limit: usize,
    ) -> Result<Vec<Hit>>;
}
