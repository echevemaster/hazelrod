use std::collections::HashMap;

use crate::model::Hit;

/// Reciprocal Rank Fusion: each list adds `1 / (k + rank)` to a document, so
/// lists with unrelated score scales can be merged.
pub fn rrf(lists: Vec<Vec<Hit>>, k: f64) -> Vec<Hit> {
    let mut merged: HashMap<String, Hit> = HashMap::new();
    for list in lists {
        for (rank, hit) in (1_u32..).zip(list) {
            let score = 1.0 / (k + f64::from(rank));
            merged
                .entry(hit.id.clone())
                .and_modify(|existing| existing.score += score)
                .or_insert(Hit { score, ..hit });
        }
    }
    let mut hits: Vec<Hit> = merged.into_values().collect();
    hits.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.id.cmp(&b.id)));
    hits
}
