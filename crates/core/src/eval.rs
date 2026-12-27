use std::collections::HashMap;

/// Relevance grade per document id. Missing means not relevant.
pub type Judgments = HashMap<String, f64>;

/// Normalized Discounted Cumulative Gain with exponential gain.
pub fn ndcg(ranked: &[String], judgments: &Judgments, k: usize) -> f64 {
    // Every gain is divided by 2^highest, which does not change the result and
    // keeps large grades from overflowing.
    let highest = judgments.values().copied().fold(0.0, f64::max);
    let gain = |grade: f64| 2f64.powf(grade.max(0.0) - highest) - 2f64.powf(-highest);
    let dcg = |grades: &mut dyn Iterator<Item = f64>| -> f64 {
        (1_u32..)
            .zip(grades.take(k))
            .map(|(rank, grade)| gain(grade) / (f64::from(rank) + 1.0).log2())
            .sum()
    };
    let mut ideal: Vec<f64> = judgments.values().copied().collect();
    ideal.sort_by(|a, b| b.total_cmp(a));
    let best = dcg(&mut ideal.into_iter());
    if best == 0.0 {
        return 0.0;
    }
    let found = ranked
        .iter()
        .map(|id| judgments.get(id).copied().unwrap_or(0.0));
    dcg(&mut found.into_iter()) / best
}

/// Share of the relevant documents found in the first `k` results.
pub fn recall(ranked: &[String], judgments: &Judgments, k: usize) -> f64 {
    let is_relevant = |id: &String| judgments.get(id).is_some_and(|grade| *grade > 0.0);
    let relevant: f64 = judgments
        .keys()
        .filter(|id| is_relevant(id))
        .map(|_| 1.0)
        .sum();
    if relevant == 0.0 {
        return 0.0;
    }
    let found: f64 = ranked
        .iter()
        .take(k)
        .filter(|id| is_relevant(id))
        .map(|_| 1.0)
        .sum();
    found / relevant
}
