//! Embeddings and reranking served by Hugging Face Text Embeddings Inference.

use std::collections::HashMap;
use std::time::Duration;

use async_trait::async_trait;
use hazelrod_core::model::EmbeddingSpec;
use hazelrod_core::ports::{Embedder, Reranker};
use hazelrod_core::{Error, Result};
use reqwest::Client;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::Mutex;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Generous because a full batch can take several seconds on a small CPU.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

/// Connection to one TEI server. Nothing it reports is cached, because it can
/// be restarted with another model at any time; `/info` is cheap to read.
#[derive(Debug)]
struct Server {
    name: &'static str,
    http: Client,
    url: String,
}

#[derive(Debug, Clone, Deserialize)]
struct Info {
    model_id: String,
    model_sha: Option<String>,
    model_type: Value,
    max_client_batch_size: usize,
}

impl Server {
    fn new(name: &'static str, url: &str) -> Result<Self> {
        let http = Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|error| Error::caused_by(name, &error))?;
        Ok(Self {
            name,
            http,
            url: url.trim_end_matches('/').to_owned(),
        })
    }

    async fn info(&self) -> Result<Info> {
        let request = self.http.get(format!("{}/info", self.url));
        let info: Info = self.send(request).await?;
        if info.max_client_batch_size == 0 {
            return Err(Error::backend(self.name, "reports a batch size of zero"));
        }
        Ok(info)
    }

    async fn post<T: DeserializeOwned>(&self, path: &str, body: &Value) -> Result<T> {
        self.send(self.http.post(format!("{}{path}", self.url)).json(body))
            .await
    }

    async fn send<T: DeserializeOwned>(&self, request: reqwest::RequestBuilder) -> Result<T> {
        let failed = |error: reqwest::Error| Error::caused_by(self.name, &error);
        let response = request.send().await.map_err(failed)?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(Error::backend(self.name, format!("{status}: {body}")));
        }
        response.json().await.map_err(failed)
    }
}

/// Text put before queries and passages, as some models require.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Prefixes {
    pub query: String,
    pub passage: String,
}

#[derive(Debug)]
pub struct TeiEmbedder {
    server: Server,
    prefixes: Prefixes,
    /// Dimension measured for each model, since the server does not report it.
    dimensions: Mutex<HashMap<ModelKey, usize>>,
}

/// Model id and revision.
type ModelKey = (String, Option<String>);

impl TeiEmbedder {
    pub fn new(url: &str, prefixes: Prefixes) -> Result<Self> {
        Ok(Self {
            server: Server::new("embedder", url)?,
            prefixes,
            dimensions: Mutex::default(),
        })
    }

    async fn embed(&self, prefix: &str, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let batch_size = self.server.info().await?.max_client_batch_size;
        let mut vectors = Vec::with_capacity(texts.len());
        for batch in texts.chunks(batch_size) {
            let inputs: Vec<String> = batch.iter().map(|text| format!("{prefix}{text}")).collect();
            let body = json!({"inputs": inputs, "normalize": true, "truncate": true});
            let mut found: Vec<Vec<f32>> = self.server.post("/embed", &body).await?;
            vectors.append(&mut found);
        }
        Ok(vectors)
    }
}

#[async_trait]
impl Embedder for TeiEmbedder {
    async fn spec(&self) -> Result<EmbeddingSpec> {
        let info = self.server.info().await?;
        let Some(embedding) = info.model_type.get("embedding") else {
            let message = format!("`{}` is not an embedding model", info.model_id);
            return Err(Error::backend(self.server.name, message));
        };
        let pooling = embedding["pooling"].as_str().map(str::to_owned);
        let key = (info.model_id.clone(), info.model_sha.clone());
        let mut dimensions = self.dimensions.lock().await;
        let dimension = if let Some(dimension) = dimensions.get(&key) {
            *dimension
        } else {
            let dimension = self.embed_query("dimension").await?.len();
            let now = self.server.info().await?;
            if (&now.model_id, &now.model_sha) != (&key.0, &key.1) {
                return Err(Error::backend(self.server.name, "is changing its model"));
            }
            dimensions.insert(key, dimension);
            dimension
        };
        drop(dimensions);
        Ok(EmbeddingSpec {
            model: info.model_id,
            revision: info.model_sha,
            dimension,
            pooling,
            query_prefix: self.prefixes.query.clone(),
            passage_prefix: self.prefixes.passage.clone(),
        })
    }

    async fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        let mut vectors = self.embed(&self.prefixes.query, &[text.to_owned()]).await?;
        vectors
            .pop()
            .ok_or_else(|| Error::backend(self.server.name, "returned no vector"))
    }

    async fn embed_passages(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        self.embed(&self.prefixes.passage, texts).await
    }
}

#[derive(Debug)]
pub struct TeiReranker {
    server: Server,
}

#[derive(Debug, Deserialize)]
struct Rank {
    index: usize,
    score: f64,
}

impl TeiReranker {
    pub fn new(url: &str) -> Result<Self> {
        Ok(Self {
            server: Server::new("reranker", url)?,
        })
    }
}

#[async_trait]
impl Reranker for TeiReranker {
    async fn rerank(&self, query: &str, texts: &[String]) -> Result<Vec<f64>> {
        let batch_size = self.server.info().await?.max_client_batch_size;
        let mut scores = Vec::with_capacity(texts.len());
        for batch in texts.chunks(batch_size) {
            // Raw scores stay comparable across batches and do not saturate.
            let body =
                json!({"query": query, "texts": batch, "raw_scores": true, "truncate": true});
            let mut ranks: Vec<Rank> = self.server.post("/rerank", &body).await?;
            // The server answers by score; callers expect the input order.
            ranks.sort_unstable_by_key(|rank| rank.index);
            if !ranks.iter().map(|rank| rank.index).eq(0..batch.len()) {
                return Err(Error::backend(
                    self.server.name,
                    "did not score every text once",
                ));
            }
            scores.extend(ranks.iter().map(|rank| rank.score));
        }
        Ok(scores)
    }
}
