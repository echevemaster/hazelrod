use hazelrod_core::eval::{Judgments, ndcg, recall};
use hazelrod_core::fusion::rrf;
use hazelrod_core::model::Hit;

fn hits(ids: &[&str]) -> Vec<Hit> {
    ids.iter()
        .map(|id| Hit {
            id: id.to_string(),
            score: 99.0,
            document: serde_json::value::RawValue::NULL.to_owned(),
        })
        .collect()
}

fn ids(items: &[&str]) -> Vec<String> {
    items.iter().map(ToString::to_string).collect()
}

#[test]
fn rrf_rewards_documents_present_in_both_lists() {
    let merged = rrf(vec![hits(&["a", "b", "c"]), hits(&["b", "d"])], 60.0);
    let order: Vec<&str> = merged.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(order, ["b", "a", "d", "c"]);
    assert!((merged[0].score - (1.0 / 62.0 + 1.0 / 61.0)).abs() < 1e-12);
}

#[test]
fn rrf_breaks_ties_by_id() {
    let merged = rrf(vec![hits(&["z"]), hits(&["a"])], 60.0);
    assert_eq!(merged[0].id, "a");
}

#[test]
fn ndcg_matches_a_hand_computed_value() {
    let judged = Judgments::from([("a".into(), 3.0), ("b".into(), 1.0)]);
    assert_eq!(ndcg(&ids(&["a", "b"]), &judged, 10), 1.0);
    // DCG = 1/log2(2) + 7/log2(3); ideal = 7/log2(2) + 1/log2(3)
    let expected = (1.0 + 7.0 / 3f64.log2()) / (7.0 + 1.0 / 3f64.log2());
    assert!((ndcg(&ids(&["b", "a"]), &judged, 10) - expected).abs() < 1e-12);
    assert_eq!(ndcg(&ids(&["x", "a"]), &judged, 1), 0.0);
}

#[test]
fn ndcg_works_with_very_large_grades() {
    let judged = Judgments::from([("a".into(), 5000.0), ("b".into(), 4999.0)]);
    assert_eq!(ndcg(&ids(&["a", "b"]), &judged, 10), 1.0);
    let expected = (0.5 + 1.0 / 3f64.log2()) / (1.0 + 0.5 / 3f64.log2());
    assert!((ndcg(&ids(&["b", "a"]), &judged, 10) - expected).abs() < 1e-12);
}

#[test]
fn recall_ignores_documents_judged_irrelevant() {
    let judged = Judgments::from([("a".into(), 1.0), ("b".into(), 2.0), ("c".into(), 0.0)]);
    assert_eq!(recall(&ids(&["a", "c", "b"]), &judged, 2), 0.5);
    assert_eq!(recall(&ids(&["a", "c", "b"]), &judged, 3), 1.0);
}

#[test]
fn metrics_are_zero_without_relevant_documents() {
    assert_eq!(ndcg(&ids(&["a"]), &Judgments::new(), 10), 0.0);
    assert_eq!(recall(&ids(&["a"]), &Judgments::new(), 10), 0.0);
}
