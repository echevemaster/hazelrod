use std::fs::File;
use std::io::{BufRead as _, BufReader};
use std::path::Path;

use anyhow::{Context as _, Result, bail, ensure};
use hazelrod_core::Error;
use hazelrod_core::engine::Engine;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Reads a file with one JSON value per line, with the number of each line.
pub(crate) fn json_lines<T: DeserializeOwned>(
    path: &Path,
) -> Result<impl Iterator<Item = Result<(usize, T)>>> {
    let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let lines = (1..).zip(BufReader::new(file).lines());
    Ok(lines.filter_map(|(number, line)| match line {
        Ok(line) if line.trim().is_empty() => None,
        Ok(line) => Some(
            serde_json::from_str(&line)
                .map(|value| (number, value))
                .with_context(|| format!("line {number}")),
        ),
        Err(error) => Some(Err(error).with_context(|| format!("line {number}"))),
    }))
}

/// What a failed batch left behind. Only a service that fails can stop halfway.
const fn state_after(error: &Error) -> &'static str {
    match error {
        Error::Backend { .. } => {
            "failed and may be partly stored. Importing the file again is safe: documents with \
             the same id are replaced"
        }
        Error::Invalid(_) => "was not stored. Use a smaller --batch",
        _ => "was not stored",
    }
}

pub(crate) async fn run(engine: &Engine, index: &str, path: &Path, batch: usize) -> Result<()> {
    ensure!(batch > 0, "batch must be at least 1");
    let mut lines = json_lines::<Value>(path)?;
    let mut total = 0;
    loop {
        let documents: Vec<(usize, Value)> = lines.by_ref().take(batch).collect::<Result<_>>()?;
        let Some((first, _)) = documents.first() else {
            break;
        };
        let first = *first;
        let documents = documents.into_iter().map(|(_, value)| value).collect();
        total += match engine.index_documents(index, documents).await {
            Ok(indexed) => indexed,
            Err(Error::InvalidDocuments(problems)) => bail!(
                "{total} documents indexed; the batch starting at line {first} was rejected \
                 (document 0 is that line):\n{}",
                problems.join("\n")
            ),
            Err(error) => {
                let state = state_after(&error);
                return Err(error).with_context(|| {
                    format!("{total} documents indexed; the batch starting at line {first} {state}")
                });
            }
        };
        tracing::info!(total, "indexed");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_failed_service_can_leave_part_of_a_batch() {
        let failed = state_after(&Error::backend("manticore", "timeout"));
        assert!(failed.contains("partly stored"), "{failed}");
        let refused = state_after(&Error::Invalid("send smaller batches".into()));
        assert!(refused.contains("not stored"), "{refused}");
        assert!(refused.contains("--batch"), "{refused}");
        let replaced = state_after(&Error::Conflict("the index was recreated".into()));
        assert_eq!(replaced, "was not stored");
    }
}
