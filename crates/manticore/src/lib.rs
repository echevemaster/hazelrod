//! Stores and searches documents in Manticore Search through its HTTP API.
//!
//! Each index is a real-time table named `hz_<index>`. Declared fields become
//! `f_<field>` full-text columns, and a JSON column holds the values used by
//! filters. The table `hazelrod_indexes` records how each index was built.

use std::fmt::Write as _;
use std::time::Duration;

use async_trait::async_trait;
use hazelrod_core::document::PreparedDocument;
use hazelrod_core::model::{FieldKind, Filter, Filters, Hit, IndexMetadata, Language};
use hazelrod_core::ports::SearchIndex;
use hazelrod_core::{Error, Result};
use reqwest::Client;
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

const REGISTRY: &str = "hazelrod_indexes";
/// Manticore returns at most this many rows unless told otherwise.
pub const MAX_RESULTS: usize = 1000;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

/// Size at which a bulk write is sent. Vectors take several times more room as
/// JSON, so one body for a whole request could exhaust the memory.
const BULK_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug)]
pub struct ManticoreIndex {
    http: Client,
    url: String,
}

fn failed(error: impl std::fmt::Display) -> Error {
    Error::backend("manticore", error)
}

fn unreachable(error: &reqwest::Error) -> Error {
    Error::caused_by("manticore", error)
}

fn table(index: &IndexMetadata) -> String {
    format!("hz_{}", index.name)
}

/// Manticore ids are positive 64-bit integers, so other ids are hashed.
fn row_id(id: &str) -> i64 {
    let digest = Sha256::digest(id.as_bytes());
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&digest[..8]);
    (i64::from_be_bytes(bytes) & i64::MAX).max(1)
}

/// Stemmer and stop word list. Without the list, words such as "para" or "the"
/// would match almost every document.
const fn language_options(language: Language) -> &'static str {
    match language {
        Language::None => "",
        Language::Spanish => " morphology='libstemmer_es' stopwords='es'",
        Language::English => " morphology='libstemmer_en' stopwords='en'",
        Language::Portuguese => " morphology='libstemmer_pt' stopwords='pt'",
        Language::French => " morphology='libstemmer_fr' stopwords='fr'",
        Language::German => " morphology='libstemmer_de' stopwords='de'",
        Language::Italian => " morphology='libstemmer_it' stopwords='it'",
    }
}

fn text_fields(index: &IndexMetadata) -> impl Iterator<Item = (String, u32)> {
    let fields = index.definition.fields.iter();
    fields
        .filter(|field| field.kind == FieldKind::Text)
        .map(|field| (format!("f_{}", field.name), field.boost))
}

// Names are validated by the core to be plain identifiers, so they are safe
// to place in SQL.
fn create_table(index: &IndexMetadata) -> String {
    let mut sql = format!("CREATE TABLE IF NOT EXISTS {} (", table(index));
    for (column, _) in text_fields(index) {
        let _ = write!(sql, "{column} text indexed, ");
    }
    let _ = write!(
        sql,
        "hz_id string, hz_document text stored, hz_values json, hz_vector float_vector \
         knn_type='hnsw' knn_dims='{}' hnsw_similarity='cosine') index_field_lengths='1'",
        index.embedding.dimension
    );
    sql.push_str(language_options(index.definition.language));
    sql
}

fn conditions(filters: &Filters) -> Vec<Value> {
    let mut all = Vec::new();
    for (name, filter) in filters {
        let column = format!("any(hz_values.{name})");
        all.push(match filter {
            Filter::Range(range) => {
                let mut limits = Map::new();
                limits.extend(range.gte.map(|value| ("gte".to_owned(), json!(value))));
                limits.extend(range.lte.map(|value| ("lte".to_owned(), json!(value))));
                json!({"range": {column: limits}})
            }
            // `in` rejects decimals, so numbers become one range each.
            Filter::AnyOf(values) if values.iter().all(Value::is_number) => {
                let exact =
                    |value: &Value| json!({"range": {&column: {"gte": value, "lte": value}}});
                json!({"bool": {"should": values.iter().map(exact).collect::<Vec<_>>()}})
            }
            Filter::AnyOf(values) => json!({"in": {column: values}}),
        });
    }
    all
}

fn row(index: &IndexMetadata, document: &PreparedDocument, vector: &[f32]) -> Value {
    let mut row = Map::new();
    for field in &index.definition.fields {
        if field.kind == FieldKind::Text {
            let values = document.values.get(&field.name).into_iter().flatten();
            let texts: Vec<&str> = values.filter_map(Value::as_str).collect();
            row.insert(format!("f_{}", field.name), texts.join("\n").into());
        }
    }
    row.insert("hz_id".into(), document.id.as_str().into());
    row.insert("hz_document".into(), document.source.to_string().into());
    row.insert("hz_values".into(), json!(document.values));
    row.insert("hz_vector".into(), json!(vector));
    Value::Object(row)
}

/// Takes the documents out of the response instead of copying them.
fn parse_hits(mut response: Value, score: impl Fn(&Value) -> Option<f64>) -> Result<Vec<Hit>> {
    let hits = response.pointer_mut("/hits/hits").map(Value::take);
    let Some(Value::Array(hits)) = hits else {
        return Err(failed("answered without hits"));
    };
    let parse = |mut hit: Value| {
        let id = hit["_source"]["hz_id"].as_str()?.to_owned();
        let score = score(&hit)?;
        let Value::String(document) = hit["_source"]["hz_document"].take() else {
            return None;
        };
        let document = RawValue::from_string(document).ok()?;
        Some(Hit {
            id,
            score,
            document,
        })
    };
    hits.into_iter()
        .map(|hit| parse(hit).ok_or_else(|| failed("answered with an unreadable hit")))
        .collect()
}

impl ManticoreIndex {
    pub fn new(url: &str) -> Result<Self> {
        let http = Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|error| unreachable(&error))?;
        Ok(Self {
            http,
            url: url.trim_end_matches('/').to_owned(),
        })
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> Result<Value> {
        let response = request.send().await.map_err(|error| unreachable(&error))?;
        let status = response.status();
        let body = response.text().await.map_err(|error| unreachable(&error))?;
        // Errors may arrive with any status, as an object or inside a list.
        let value: Value =
            serde_json::from_str(&body).map_err(|_| failed(format!("{status}: {body}")))?;
        let error = value.get("error").or_else(|| value.get(0)?.get("error"));
        match error {
            Some(Value::String(message)) if message.is_empty() => {}
            None | Some(Value::Null) => {}
            Some(error) => return Err(failed(error)),
        }
        if !status.is_success() {
            return Err(failed(format!("{status}: {body}")));
        }
        Ok(value)
    }

    async fn sql(&self, query: &str) -> Result<Value> {
        let url = format!("{}/sql?mode=raw", self.url);
        self.send(self.http.post(url).form(&[("query", query)]))
            .await
    }

    async fn bulk(&self, body: String) -> Result<()> {
        if body.is_empty() {
            return Ok(());
        }
        let request = self
            .http
            .post(format!("{}/bulk", self.url))
            .header("Content-Type", "application/x-ndjson")
            .body(body);
        let response = self.send(request).await?;
        if response["errors"] == json!(true) {
            return Err(failed(&response["items"]));
        }
        Ok(())
    }

    async fn post(&self, path: &str, body: &Value) -> Result<Value> {
        self.send(self.http.post(format!("{}{path}", self.url)).json(body))
            .await
    }

    async fn search(&self, mut body: Value, index: &IndexMetadata, limit: usize) -> Result<Value> {
        body["table"] = table(index).into();
        body["limit"] = limit.into();
        body["max_matches"] = limit.max(1).into();
        // Vectors are large: never ask for them back.
        body["_source"] = json!(["hz_id", "hz_document"]);
        self.post("/search", &body).await
    }
}

#[async_trait]
impl SearchIndex for ManticoreIndex {
    async fn list(&self) -> Result<Vec<IndexMetadata>> {
        let tables = self.sql(&format!("SHOW TABLES LIKE '{REGISTRY}'")).await?;
        if tables[0]["data"].as_array().is_none_or(Vec::is_empty) {
            return Ok(Vec::new());
        }
        let mut indexes = Vec::new();
        let mut last = 0_i64;
        loop {
            let body = json!({
                "table": REGISTRY,
                "query": {"range": {"id": {"gt": last}}},
                "sort": [{"id": "asc"}],
                "limit": MAX_RESULTS
            });
            let response = self.post("/search", &body).await?;
            let rows = response["hits"]["hits"].as_array();
            let rows = rows.ok_or_else(|| failed(&response))?;
            for row in rows {
                let metadata = row["_source"]["metadata"].as_str().unwrap_or_default();
                indexes.push(serde_json::from_str::<IndexMetadata>(metadata).map_err(failed)?);
                last = row["_id"].as_i64().ok_or_else(|| failed(row))?;
            }
            if rows.len() < MAX_RESULTS {
                break;
            }
        }
        indexes.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(indexes)
    }

    async fn create(&self, index: &IndexMetadata) -> Result<()> {
        self.sql(&format!(
            "CREATE TABLE IF NOT EXISTS {REGISTRY} (metadata text stored)"
        ))
        .await?;
        // A table without a registry entry is left over from a creation that
        // was interrupted, and nothing else could remove it.
        let id = row_id(&index.name);
        let entry = json!({"table": REGISTRY, "query": {"equals": {"id": id}}, "limit": 1});
        let found = self.post("/search", &entry).await?;
        let hits = found["hits"]["hits"].as_array();
        if hits.ok_or_else(|| failed(&found))?.is_empty() {
            self.sql(&format!("DROP TABLE IF EXISTS {}", table(index)))
                .await?;
        }
        self.sql(&create_table(index)).await?;
        // Registered last: an index is only visible once it is complete.
        let metadata = serde_json::to_string(index).map_err(failed)?;
        let body = json!({
            "table": REGISTRY,
            "id": id,
            "doc": {"metadata": metadata}
        });
        self.post("/replace", &body).await.map(|_| ())
    }

    async fn delete(&self, index: &IndexMetadata) -> Result<()> {
        // The registry entry goes last, so a failed deletion can be retried.
        self.sql(&format!("DROP TABLE IF EXISTS {}", table(index)))
            .await?;
        let id = row_id(&index.name);
        self.sql(&format!("DELETE FROM {REGISTRY} WHERE id = {id}"))
            .await
            .map(|_| ())
    }

    async fn upsert(
        &self,
        index: &IndexMetadata,
        documents: &[(PreparedDocument, Vec<f32>)],
    ) -> Result<()> {
        let mut body = String::new();
        for (document, vector) in documents {
            let action = json!({"replace": {
                "table": table(index),
                "id": row_id(&document.id),
                "doc": row(index, document, vector)
            }});
            let _ = writeln!(body, "{action}");
            if body.len() >= BULK_BYTES {
                self.bulk(std::mem::take(&mut body)).await?;
            }
        }
        self.bulk(body).await
    }

    async fn keyword_search(
        &self,
        index: &IndexMetadata,
        query: &str,
        filters: &Filters,
        limit: usize,
    ) -> Result<Vec<Hit>> {
        let (columns, weights): (Vec<String>, Vec<String>) = text_fields(index)
            .map(|(column, boost)| (column.clone(), format!("{column}={boost}")))
            .unzip();
        let mut must = conditions(filters);
        must.push(json!({"match": {columns.join(","): {"query": query, "operator": "or"}}}));
        // Weights are integers in Manticore: scale to keep the decimals.
        let ranker = format!("expr('10000*bm25f(1.2,0.75,{{{}}})')", weights.join(","));
        let body = json!({"query": {"bool": {"must": must}}, "options": {"ranker": ranker}});
        let response = self.search(body, index, limit).await?;
        parse_hits(response, |hit| hit["_score"].as_f64())
    }

    async fn vector_search(
        &self,
        index: &IndexMetadata,
        vector: &[f32],
        filters: &Filters,
        limit: usize,
    ) -> Result<Vec<Hit>> {
        let mut knn = json!({"field": "hz_vector", "query": vector, "k": limit});
        let must = conditions(filters);
        if !must.is_empty() {
            knn["filter"] = json!({"bool": {"must": must}});
        }
        let response = self.search(json!({"knn": knn}), index, limit).await?;
        parse_hits(response, |hit| Some(1.0 - hit["_knn_dist"].as_f64()?))
    }
}
