//! Needs Manticore: follow "Development" in the README, then
//! `cargo test -p hazelrod-manticore -- --ignored`.
#![expect(clippy::unwrap_used, reason = "a panic is how a test helper fails")]

use hazelrod_core::document::prepare;
use hazelrod_core::model::{Definition, EmbeddingSpec, Filters, Hit, IndexMetadata, Query};
use hazelrod_core::ports::SearchIndex;
use hazelrod_manticore::ManticoreIndex;
use serde_json::{Value, json};

fn connect() -> ManticoreIndex {
    let url = std::env::var("HAZELROD_INDEX_URL");
    ManticoreIndex::new(url.as_deref().unwrap_or("http://127.0.0.1:9308")).unwrap()
}

fn metadata(name: &str) -> IndexMetadata {
    let definition: Definition = serde_json::from_value(json!({
        "id_path": "sku",
        "language": "spanish",
        "fields": [
            {"name": "title", "path": "info.name", "type": "text", "boost": 3, "embed": true},
            {"name": "order", "type": "text"},
            {"name": "brand", "type": "keyword"},
            {"name": "price", "path": "variants.price", "type": "number"},
            {"name": "active", "type": "boolean"}
        ]
    }))
    .unwrap();
    definition.validate().unwrap();
    IndexMetadata {
        name: name.into(),
        definition,
        embedding: EmbeddingSpec {
            model: "it's \"quoted\"".into(),
            revision: None,
            dimension: 3,
            pooling: None,
            query_prefix: String::new(),
            passage_prefix: String::new(),
        },
        created_at: 1,
        corrects: true,
    }
}

async fn filled(name: &str) -> (ManticoreIndex, IndexMetadata) {
    let (engine, index) = (connect(), metadata(name));
    engine.delete(&index).await.ok();
    engine.create(&index).await.unwrap();
    let rows: [(Value, [f32; 3]); 3] = [
        (
            json!({"sku": "a/1", "info": {"name": "Estufa eléctrica"}, "brand": ["Acme", "O'Neil"],
                   "variants": [{"price": 10.5}, {"price": 99}], "active": true}),
            [1.0, 0.0, 0.0],
        ),
        (
            json!({"sku": 2, "info": {"name": "Auriculares Sony WH-1000XM5"}, "brand": "Sony",
                   "variants": [{"price": 20}], "active": false}),
            [0.0, 1.0, 0.0],
        ),
        (
            json!({"sku": 3, "info": {"name": "Auriculares genéricos para el hogar"}, "order": "estufa"}),
            [0.9, 0.1, 0.0],
        ),
    ];
    let batch: Vec<_> = rows
        .into_iter()
        .map(|(source, vector)| (prepare(&index.definition, source).unwrap(), vector.to_vec()))
        .collect();
    engine.upsert(&index, &batch).await.unwrap();
    (engine, index)
}

fn ids(hits: &[Hit]) -> Vec<&str> {
    hits.iter().map(|hit| hit.id.as_str()).collect()
}

fn filters(value: Value) -> Filters {
    serde_json::from_value(value).unwrap()
}

#[tokio::test]
#[ignore = "needs a running Manticore"]
async fn indexes_are_registered_and_removed_with_their_metadata() {
    let (engine, index) = filled("test_registry").await;
    assert!(
        engine.list().await.unwrap().contains(&index),
        "the metadata survives intact"
    );
    engine.delete(&index).await.unwrap();
    assert!(
        !engine.list().await.unwrap().contains(&index),
        "the index is gone"
    );
}

async fn send(path: &str, body: String) -> String {
    let url = std::env::var("HAZELROD_INDEX_URL");
    let url = url.as_deref().unwrap_or("http://127.0.0.1:9308");
    let request = reqwest::Client::new()
        .post(format!("{url}{path}"))
        .header("Content-Type", "application/x-ndjson")
        .body(body);
    request.send().await.unwrap().text().await.unwrap()
}

#[tokio::test]
#[ignore = "needs a running Manticore"]
async fn an_index_whose_deletion_was_interrupted_can_be_used_again() {
    let (engine, index) = filled("test_undeleted").await;
    // What is left when the process stops before removing the registry entry.
    let answer = send("/sql?mode=raw", "DROP TABLE hz_test_undeleted".into()).await;
    assert!(answer.contains(r#""error":"""#), "{answer}");
    assert!(
        engine.list().await.unwrap().contains(&index),
        "the index is still listed"
    );

    engine.create(&index).await.unwrap();
    let source = json!({"sku": 9, "info": {"name": "Estufa"}});
    let document = prepare(&index.definition, source).unwrap();
    let batch = [(document, vec![1.0, 0.0, 0.0])];
    engine.upsert(&index, &batch).await.unwrap();
    let hits = engine
        .keyword_search(&index, &Query::new("estufa"), &Filters::new(), 10)
        .await;
    assert_eq!(ids(&hits.unwrap()), ["9"]);
    engine.delete(&index).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a running Manticore"]
async fn more_indexes_than_one_answer_holds_are_listed() {
    let (engine, index) = filled("test_many").await;
    let other = serde_json::to_string(&metadata("test_many_more")).unwrap();
    let mut rows = String::new();
    for id in 1..=1500 {
        let doc = json!({"metadata": other});
        let row = json!({"replace": {"table": "hazelrod_indexes", "id": id, "doc": doc}});
        rows.push_str(&row.to_string());
        rows.push('\n');
    }
    send("/bulk", rows).await;
    let listed = engine.list().await;
    let clean = "DELETE FROM hazelrod_indexes WHERE id <= 1500";
    send("/sql?mode=raw", clean.into()).await;
    let listed = listed.unwrap();
    let added = listed.iter().filter(|index| index.name == "test_many_more");
    assert_eq!(added.count(), 1500);
    assert!(listed.contains(&index), "the others are listed too");
    engine.delete(&index).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a running Manticore"]
async fn an_interrupted_creation_can_be_retried() {
    let (engine, index) = (connect(), metadata("test_interrupted"));
    engine.delete(&index).await.ok();
    // What is left when the process stops before registering the index.
    let url = std::env::var("HAZELROD_INDEX_URL");
    let url = url.as_deref().unwrap_or("http://127.0.0.1:9308");
    let leftover = reqwest::Client::new()
        .post(format!("{url}/sql?mode=raw"))
        .body("CREATE TABLE hz_test_interrupted (old text)")
        .send();
    let answer = leftover.await.unwrap().text().await.unwrap();
    assert!(answer.contains(r#""error":"""#), "{answer}");

    engine.create(&index).await.unwrap();
    assert!(engine.list().await.unwrap().contains(&index));
    let (engine, index) = filled("test_interrupted").await;
    engine.delete(&index).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a running Manticore"]
async fn creating_a_registered_index_keeps_its_documents() {
    let (engine, index) = filled("test_registered").await;
    engine.create(&index).await.unwrap();
    let hits = engine
        .keyword_search(&index, &Query::new("estufa"), &Filters::new(), 10)
        .await
        .unwrap();
    assert!(!hits.is_empty(), "the documents are still there");
    engine.delete(&index).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a running Manticore"]
async fn keyword_search_stems_ranks_and_returns_the_original_document() {
    let (engine, index) = filled("test_keyword").await;
    let search = async |query: &str| {
        engine
            .keyword_search(&index, &Query::new(query), &Filters::new(), 10)
            .await
            .unwrap()
    };
    let hits = search("ESTUFAS electricas").await;
    assert_eq!(ids(&hits), ["a/1", "3"], "the boosted title goes first");
    let found: serde_json::Value = serde_json::from_str(hits[0].document.get()).unwrap();
    assert_eq!(found["variants"][1]["price"], 99);
    assert_eq!(ids(&search("auriculares wh-1000xm5").await), ["2", "3"]);
    // Query syntax must be treated as plain text.
    assert_eq!(ids(&search("sony | ( \" @title ~ ' \\ /").await), ["2"]);
    assert!(search("inexistente").await.is_empty(), "nothing matches");
    // The third document has "para el" only through stop words.
    assert!(
        search("para el con").await.is_empty(),
        "stop words match nothing"
    );
    engine.delete(&index).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a running Manticore"]
async fn both_searches_apply_every_kind_of_filter() {
    let (engine, index) = filled("test_filters").await;
    for (filter, expected) in [
        (json!({}), vec!["2", "3", "a/1"]),
        (json!({"brand": ["O'Neil"]}), vec!["a/1"]),
        (json!({"brand": ["Sony", "Acme"]}), vec!["2", "a/1"]),
        (json!({"title": ["Estufa eléctrica"]}), vec!["a/1"]),
        (json!({"price": [10.5, 20]}), vec!["2", "a/1"]),
        (json!({"price": {"gte": 50}}), vec!["a/1"]),
        (json!({"price": {"gte": 15, "lte": 30}}), vec!["2"]),
        (json!({"active": [false]}), vec!["2"]),
        (json!({"active": [true], "brand": ["Sony"]}), vec![]),
    ] {
        let filter_set = filters(filter.clone());
        let keyword = engine
            .keyword_search(&index, &Query::new("estufa auriculares"), &filter_set, 10)
            .await
            .unwrap();
        let vector = engine
            .vector_search(&index, &[1.0, 0.0, 0.0], &filter_set, 10)
            .await
            .unwrap();
        for (kind, hits) in [("keyword", keyword), ("vector", vector)] {
            let mut found = ids(&hits);
            found.sort_unstable();
            assert_eq!(found, expected, "{kind} search with {filter}");
        }
    }
    engine.delete(&index).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a running Manticore"]
async fn vector_search_orders_by_similarity_and_upserts_replace() {
    let (engine, index) = filled("test_vector").await;
    let nearest = async || {
        engine
            .vector_search(&index, &[1.0, 0.0, 0.0], &Filters::new(), 2)
            .await
            .unwrap()
    };
    let hits = nearest().await;
    assert_eq!(ids(&hits), ["a/1", "3"]);
    assert!(
        (hits[0].score - 1.0).abs() < 1e-6,
        "identical vectors score 1"
    );

    let moved = json!({"sku": "a/1", "info": {"name": "Ventilador"}});
    let moved = prepare(&index.definition, moved).unwrap();
    engine
        .upsert(&index, &[(moved, vec![0.0, 0.0, 1.0])])
        .await
        .unwrap();
    assert_eq!(
        ids(&nearest().await)[0],
        "3",
        "the replaced vector moved away"
    );
    let old = engine
        .keyword_search(&index, &Query::new("electrica"), &Filters::new(), 10)
        .await
        .unwrap();
    assert!(old.is_empty(), "the old text is no longer searchable");
    engine.delete(&index).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a running Manticore"]
async fn words_that_no_document_has_are_corrected() {
    let (engine, index) = filled("test_correct").await;
    let wanted = [
        // One mistake of each kind; the rest of the text stays as it was.
        ("ESTFUA para Sony", "estufa para Sony", "ESTFUA>estufa"),
        (
            "¿Eléctrca?, estufa",
            "¿electrica?, estufa",
            "Eléctrca>electrica",
        ),
        (
            "auricualres genricos sony",
            "auriculares genericos sony",
            "auricualres>auriculares genricos>genericos",
        ),
        // The last word may be unfinished, also when it is a code.
        ("sony auric", "sony auric", "auric>auric*"),
        ("wh-1000x", "wh-1000x", "1000x>1000x*"),
        // Known words, other endings, stop words and codes are never replaced.
        (
            "estufas electricas para el hogar",
            "estufas electricas para el hogar",
            "",
        ),
        ("wh-1000xm4 sony", "wh-1000xm4 sony", ""),
        ("xyzzy sny sony", "xyzzy sny sony", ""),
        // Letters that Manticore skips do not shift the others.
        ("椅子 estfua sony", "椅子 estufa sony", "estfua>estufa"),
        ("椅子", "椅子", ""),
        ("estfua², sony", "estufa², sony", "estfua>estufa"),
        // Followed by a word, even a skipped one, it is not the last.
        ("auric 椅子", "auric 椅子", ""),
        // Nothing in the text can change the statement.
        (
            "'); DROP TABLE hz_test_correct; -- \\",
            "'); DROP TABLE hz_test_correct; -- \\",
            "",
        ),
        ("?* ' \\", "?* ' \\", ""),
    ];
    for (query, text, changes) in wanted {
        let (corrected, corrections) = engine.correct(&index, query).await.unwrap();
        let found: Vec<String> = corrections
            .iter()
            .map(|correction| format!("{}>{}", correction.from, correction.to))
            .collect();
        assert_eq!(corrected.text, text, "text of {query}");
        assert_eq!(found.join(" "), changes, "changes in {query}");
        assert_eq!(corrected.unfinished, changes.ends_with('*'), "{query}");
    }
    let (corrected, _) = engine.correct(&index, "SONY MAYBE auric").await.unwrap();
    let hits = engine
        .keyword_search(&index, &corrected, &Filters::new(), 10)
        .await;
    let hits = hits.unwrap();
    assert_eq!(
        ids(&hits),
        ["2", "3"],
        "the beginning matches both headphones"
    );
    let only = filters(json!({"brand": ["Sony"]}));
    let hits = engine.keyword_search(&index, &corrected, &only, 10).await;
    assert_eq!(ids(&hits.unwrap()), ["2"], "filters still apply");

    // Words that Manticore skips must not leave a gap in the statement.
    for skipped in [
        "椅子", "椅 子", "ª", "²", "½", "ⅷ", "أحمر", "para", "a_b", "٣", "wh椅子",
    ] {
        for query in [
            format!("{skipped} auric"),
            format!("sony {skipped} auric"),
            format!("{skipped}{skipped} {skipped} auric"),
        ] {
            let (corrected, _) = engine.correct(&index, &query).await.unwrap();
            assert!(corrected.unfinished, "{query}");
            let hits = engine
                .keyword_search(&index, &corrected, &Filters::new(), 10)
                .await;
            let hits = hits.unwrap_or_else(|error| panic!("{query}: {error}"));
            let mut found = ids(&hits);
            found.sort_unstable();
            assert_eq!(found, ["2", "3"], "{query}");
        }
    }

    let (_, corrections) = engine
        .correct(&index, &"estfua ".repeat(140))
        .await
        .unwrap();
    assert_eq!(corrections.len(), 8, "a long query has a limited cost");
    engine.delete(&index).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a running Manticore"]
async fn symbols_in_a_query_are_never_wildcards() {
    for corrects in [true, false] {
        let name = if corrects {
            "test_symbols"
        } else {
            "test_symbols_old"
        };
        let engine = connect();
        let index = IndexMetadata {
            corrects,
            ..metadata(name)
        };
        engine.delete(&index).await.ok();
        engine.create(&index).await.unwrap();
        let source = json!({"sku": 1, "info": {"name": "Estufa eléctrica"}});
        let document = prepare(&index.definition, source).unwrap();
        let batch = [(document, vec![1.0, 0.0, 0.0])];
        engine.upsert(&index, &batch).await.unwrap();
        for (query, found) in [
            ("estufa?", true),
            ("*estufa*", true),
            ("=estufa", true),
            ("*tufa", false),
            ("est?fa", false),
            ("est%", false),
            ("*", false),
        ] {
            let hits = engine
                .keyword_search(&index, &Query::new(query), &Filters::new(), 10)
                .await;
            let hits = hits.unwrap();
            assert_eq!(!hits.is_empty(), found, "{query}, corrects: {corrects}");
        }
        engine.delete(&index).await.unwrap();
    }
}

#[tokio::test]
#[ignore = "needs a running Manticore"]
async fn scores_do_not_depend_on_how_manticore_splits_the_data() {
    let engine = connect();
    // Short texts first and long ones later, as in two different uploads.
    let long = "con muchas otras palabras que describen cada detalle del producto ".repeat(8);
    let names: Vec<String> = (0..40)
        .map(|n| match n {
            0..20 => format!("Estufa modelo{n}"),
            _ => format!("Estufa halógena modelo{n} {long}"),
        })
        .collect();
    let mut results = Vec::new();
    for (name, split) in [("test_joined", false), ("test_split", true)] {
        let index = metadata(name);
        engine.delete(&index).await.ok();
        engine.create(&index).await.unwrap();
        for (upload, names) in names.chunks(20).enumerate() {
            let batch: Vec<_> = names
                .iter()
                .enumerate()
                .map(|(n, name)| {
                    let source = json!({"sku": upload * 20 + n, "info": {"name": name}});
                    let document = prepare(&index.definition, source).unwrap();
                    (document, vec![1.0, 0.0, 0.0])
                })
                .collect();
            engine.upsert(&index, &batch).await.unwrap();
            if split {
                let flush = format!("FLUSH RAMCHUNK hz_{name}");
                let answer = send("/sql?mode=raw", flush).await;
                assert!(answer.contains(r#""error":"""#), "{answer}");
            }
        }
        let query = Query::new("estufa halogena modelo7");
        let hits = engine
            .keyword_search(&index, &query, &Filters::new(), 40)
            .await
            .unwrap();
        assert_eq!(hits.len(), 40);
        let scores: std::collections::BTreeMap<String, f64> =
            hits.into_iter().map(|hit| (hit.id, hit.score)).collect();
        results.push(scores);
        engine.delete(&index).await.unwrap();
    }
    for (id, joined) in &results[0] {
        let split = results[1][id];
        assert!(
            (joined - split).abs() / joined < 0.001,
            "document {id} scores {joined} together and {split} split"
        );
    }
}

#[tokio::test]
#[ignore = "needs a running Manticore"]
async fn boosts_decide_between_fields_and_only_their_proportion_matters() {
    let engine = connect();
    let mut scores = Vec::new();
    for (title, order, first) in [(3, 1, "1"), (1, 3, "2"), (100, 1, "1"), (90, 30, "1")] {
        let mut index = metadata("test_boosts");
        index.definition.fields[0].boost = title;
        index.definition.fields[1].boost = order;
        engine.delete(&index).await.ok();
        engine.create(&index).await.unwrap();
        let sources = [
            json!({"sku": 1, "info": {"name": "Estufa"}, "order": "mesa"}),
            json!({"sku": 2, "info": {"name": "Mesa"}, "order": "estufa"}),
            // Most documents have the word, which must not invert the boosts.
            json!({"sku": 3, "info": {"name": "Silla"}}),
        ];
        let batch = sources.map(|source| {
            let document = prepare(&index.definition, source).unwrap();
            (document, vec![1.0, 0.0, 0.0])
        });
        engine.upsert(&index, &batch).await.unwrap();
        let hits = engine
            .keyword_search(&index, &Query::new("estufa"), &Filters::new(), 10)
            .await
            .unwrap();
        assert_eq!(ids(&hits)[0], first, "boosts {title} and {order}");
        assert!(hits[0].score > hits[1].score, "it is not a tie");
        scores.push(hits[0].score);
        engine.delete(&index).await.unwrap();
    }
    assert!((scores[0] - scores[3]).abs() < 2.0, "{scores:?}");
}
