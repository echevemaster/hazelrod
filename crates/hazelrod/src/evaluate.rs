use std::path::Path;
use std::time::Instant;

use anyhow::{Result, ensure};
use hazelrod_core::engine::Engine;
use hazelrod_core::eval::{Judgments, ndcg, recall};
use hazelrod_core::model::{Mode, SearchRequest};
use serde::Deserialize;

use crate::import::json_lines;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct JudgedQuery {
    query: String,
    relevant: Judgments,
}

#[expect(
    clippy::print_stdout,
    reason = "the table is the output of the command"
)]
pub(crate) async fn run(engine: &Engine, index: &str, path: &Path, k: usize) -> Result<()> {
    let queries: Vec<JudgedQuery> = json_lines(path)?
        .map(|line| line.map(|(_, query)| query))
        .collect::<Result<_>>()?;
    ensure!(!queries.is_empty(), "{} has no queries", path.display());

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
            times.push(start.elapsed());
            ensure!(
                !response.partial,
                "a model server failed or was too slow, so the results would be misleading"
            );
            let ids: Vec<String> = response.hits.into_iter().map(|hit| hit.id).collect();
            gain += ndcg(&ids, &judged.relevant, k);
            found += recall(&ids, &judged.relevant, k);
            count += 1.0;
        }
        times.sort_unstable();
        let median = times[times.len() / 2].as_secs_f64() * 1000.0;
        println!(
            "{name:<16} {:>7.3} {:>7.3} {median:>10.1}",
            gain / count,
            found / count
        );
    }
    Ok(())
}
