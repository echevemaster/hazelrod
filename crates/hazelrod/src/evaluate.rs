use std::fs::File;
use std::io::{BufWriter, Write as _};
use std::path::Path;
use std::time::Instant;

use anyhow::{Context as _, Result, ensure};
use hazelrod_core::engine::Engine;
use hazelrod_core::eval::{Judgments, ndcg, recall};
use hazelrod_core::model::{Mode, SearchRequest};
use serde::{Deserialize, Serialize};

use crate::import::json_lines;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct JudgedQuery {
    query: String,
    relevant: Judgments,
}

/// One line of the details file.
#[derive(Debug, Serialize)]
struct Detail<'a> {
    query: &'a str,
    search: &'a str,
    ndcg: f64,
    recall: f64,
    ms: f64,
    ids: &'a [String],
}

#[expect(
    clippy::print_stdout,
    reason = "the table is the output of the command"
)]
pub(crate) async fn run(
    engine: &Engine,
    index: &str,
    path: &Path,
    k: usize,
    details: Option<&Path>,
) -> Result<()> {
    let queries: Vec<JudgedQuery> = json_lines(path)?
        .map(|line| line.map(|(_, query)| query))
        .collect::<Result<_>>()?;
    ensure!(!queries.is_empty(), "{} has no queries", path.display());

    // Opened first, so that a wrong path fails before the searches.
    let mut details = details
        .map(|path| File::create(path).with_context(|| format!("creating {}", path.display())))
        .transpose()?
        .map(BufWriter::new);

    let mut variants = vec![
        ("keyword", Mode::Keyword, false),
        ("semantic", Mode::Semantic, false),
        ("hybrid", Mode::Hybrid, false),
    ];
    if engine.can_rerank() {
        variants.push(("hybrid + rerank", Mode::Hybrid, true));
    }
    println!("{} queries, k = {k}", queries.len());
    println!(
        "{:<16} {:>7} {:>7} {:>10}",
        "search", "nDCG", "recall", "median ms"
    );
    for (name, mode, rerank) in variants {
        let (mut gain, mut found, mut count) = (0.0, 0.0, 0.0);
        let mut times = Vec::with_capacity(queries.len());
        for judged in &queries {
            let request = SearchRequest {
                mode,
                rerank: Some(rerank),
                size: k,
                ..SearchRequest::new(judged.query.as_str())
            };
            let start = Instant::now();
            let response = engine.search(index, &request).await?;
            let elapsed = start.elapsed();
            times.push(elapsed);
            ensure!(
                !response.partial,
                "a model server failed or was too slow, so the results would be misleading"
            );
            let ids: Vec<String> = response.hits.into_iter().map(|hit| hit.id).collect();
            let detail = Detail {
                query: &judged.query,
                search: name,
                ndcg: ndcg(&ids, &judged.relevant, k),
                recall: recall(&ids, &judged.relevant, k),
                ms: elapsed.as_secs_f64() * 1000.0,
                ids: &ids,
            };
            gain += detail.ndcg;
            found += detail.recall;
            count += 1.0;
            if let Some(file) = &mut details {
                serde_json::to_writer(&mut *file, &detail)?;
                writeln!(file)?;
            }
        }
        times.sort_unstable();
        let median = times[times.len() / 2].as_secs_f64() * 1000.0;
        println!(
            "{name:<16} {:>7.3} {:>7.3} {median:>10.1}",
            gain / count,
            found / count
        );
    }
    if let Some(mut file) = details {
        file.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use async_trait::async_trait;
    use hazelrod_core::document::PreparedDocument;
    use hazelrod_core::engine::Options;
    use hazelrod_core::model::{Correction, EmbeddingSpec, Filters, Hit, IndexMetadata, Query};
    use hazelrod_core::ports::{Embedder, Reranker, SearchIndex};
    use serde_json::value::to_raw_value;
    use serde_json::{Value, json};

    use super::*;

    fn spec() -> EmbeddingSpec {
        EmbeddingSpec {
            model: "fake".into(),
            revision: None,
            dimension: 1,
            pooling: None,
            query_prefix: String::new(),
            passage_prefix: String::new(),
        }
    }

    struct FakeModels;

    #[async_trait]
    impl Embedder for FakeModels {
        async fn spec(&self) -> hazelrod_core::Result<EmbeddingSpec> {
            Ok(spec())
        }
        async fn embed_query(&self, _: &str) -> hazelrod_core::Result<Vec<f32>> {
            Ok(vec![1.0])
        }
        async fn embed_passages(&self, texts: &[String]) -> hazelrod_core::Result<Vec<Vec<f32>>> {
            Ok(vec![vec![1.0]; texts.len()])
        }
    }

    /// Prefers the last text, so that reranking reverses the results.
    #[async_trait]
    impl Reranker for FakeModels {
        async fn rerank(&self, _: &str, texts: &[String]) -> hazelrod_core::Result<Vec<f64>> {
            Ok((0_u32..).take(texts.len()).map(f64::from).collect())
        }
    }

    /// Always finds `a` and then `b`.
    struct FakeIndex;

    fn hits() -> Vec<Hit> {
        ["a", "b"]
            .map(|id| Hit {
                id: id.into(),
                score: 1.0,
                document: to_raw_value(&json!({"id": id, "title": id})).unwrap(),
            })
            .into()
    }

    #[async_trait]
    impl SearchIndex for FakeIndex {
        async fn list(&self) -> hazelrod_core::Result<Vec<IndexMetadata>> {
            let definition = json!({
                "fields": [{"name": "title", "type": "text", "embed": true}]
            });
            Ok(vec![IndexMetadata {
                name: "shop".into(),
                definition: serde_json::from_value(definition).unwrap(),
                embedding: spec(),
                created_at: 1,
                corrects: true,
            }])
        }
        async fn create(&self, _: &IndexMetadata) -> hazelrod_core::Result<()> {
            Ok(())
        }
        async fn delete(&self, _: &IndexMetadata) -> hazelrod_core::Result<()> {
            Ok(())
        }
        async fn upsert(
            &self,
            _: &IndexMetadata,
            _: &[(PreparedDocument, Vec<f32>)],
        ) -> hazelrod_core::Result<()> {
            Ok(())
        }
        async fn correct(
            &self,
            _: &IndexMetadata,
            query: &str,
        ) -> hazelrod_core::Result<(Query, Vec<Correction>)> {
            Ok((Query::new(query), Vec::new()))
        }
        async fn keyword_search(
            &self,
            _: &IndexMetadata,
            _: &Query,
            _: &Filters,
            _: usize,
        ) -> hazelrod_core::Result<Vec<Hit>> {
            Ok(hits())
        }
        async fn vector_search(
            &self,
            _: &IndexMetadata,
            _: &[f32],
            _: &Filters,
            _: usize,
        ) -> hazelrod_core::Result<Vec<Hit>> {
            Ok(hits())
        }
    }

    #[tokio::test]
    async fn details_have_a_line_for_each_query_and_search() {
        let folder = std::env::temp_dir().join(format!("hazelrod-eval-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (queries, details) = (folder.join("queries.jsonl"), folder.join("details.jsonl"));
        std::fs::write(
            &queries,
            "{\"query\": \"one\", \"relevant\": {\"a\": 3}}\n\
             {\"query\": \"two\", \"relevant\": {\"b\": 3, \"c\": 0}}\n",
        )
        .unwrap();
        let engine = Engine::new(
            Arc::new(FakeIndex),
            Arc::new(FakeModels),
            Some(Arc::new(FakeModels)),
            Options::default(),
        );

        let result = run(&engine, "shop", &queries, 10, Some(&details)).await;
        let written = std::fs::read_to_string(&details);
        std::fs::remove_dir_all(&folder).unwrap();

        result.unwrap();
        let lines: Vec<Value> = written
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 8, "2 queries and 4 searches");
        let find = |search: &str, query: &str| {
            let is_it = |line: &&Value| line["search"] == search && line["query"] == query;
            lines.iter().find(is_it).unwrap().clone()
        };
        let hybrid = find("hybrid", "one");
        assert_eq!(hybrid["ids"], json!(["a", "b"]));
        assert_eq!(
            (&hybrid["ndcg"], &hybrid["recall"]),
            (&json!(1.0), &json!(1.0))
        );
        assert!(hybrid["ms"].is_f64());
        let reranked = find("hybrid + rerank", "one");
        assert_eq!(reranked["ids"], json!(["b", "a"]));
        assert!(reranked["ndcg"].as_f64().unwrap() < 1.0);
        assert_eq!(find("hybrid + rerank", "two")["ndcg"], json!(1.0));
    }
}
