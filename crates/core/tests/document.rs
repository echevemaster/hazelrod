#![expect(clippy::unwrap_used, reason = "a panic is how a test helper fails")]
use hazelrod_core::document::prepare;
use hazelrod_core::model::Definition;
use serde_json::{Value, json};

fn definition() -> Definition {
    serde_json::from_value(json!({
        "id_path": "ref.sku",
        "language": "spanish",
        "fields": [
            {"name": "title", "path": "info.name", "type": "text", "embed": true},
            {"name": "tags", "type": "keyword", "embed": true},
            {"name": "price", "path": "variants.price", "type": "number"},
            {"name": "active", "type": "boolean"}
        ]
    }))
    .unwrap()
}

#[test]
fn nested_values_and_lists_are_found_and_the_source_is_untouched() {
    let source = json!({
        "ref": {"sku": 42},
        "info": {"name": "Estufa"},
        "tags": ["hogar", " ", "invierno"],
        "variants": [{"price": 10.5}, {"price": 20}, {"color": "red"}],
        "active": null,
        "anything": {"else": [1, 2]}
    });
    let document = prepare(&definition(), source.clone()).unwrap();
    assert_eq!(document.id, "42");
    assert_eq!(document.source, source);
    assert_eq!(document.embed_text, "Estufa\nhogar\ninvierno");
    assert_eq!(
        json!(document.values),
        json!({"title": ["Estufa"], "tags": ["hogar", "invierno"], "price": [10.5, 20]})
    );
}

#[test]
fn bad_documents_are_rejected_with_the_reason() {
    let cases: [(Value, &str); 6] = [
        (json!("text"), "JSON object"),
        (json!({"info": {"name": "x"}}), "`ref.sku` must be"),
        (
            json!({"ref": {"sku": 1.5}, "info": {"name": "x"}}),
            "`ref.sku` must be",
        ),
        (
            json!({"ref": {"sku": "a"}, "info": {"name": 7}}),
            "id `a`: `info.name` must be a string, found 7",
        ),
        (
            json!({"ref": {"sku": "a"}, "info": {"name": "x"}, "variants": {"price": "9"}}),
            "must be a number",
        ),
        (
            json!({"ref": {"sku": "a"}, "info": {"name": " "}}),
            "no text",
        ),
    ];
    for (source, expected) in cases {
        let problem = prepare(&definition(), source).unwrap_err();
        assert!(problem.contains(expected), "{problem}");
    }
}

#[test]
fn bad_definitions_are_rejected() {
    let field = |extra: Value| {
        let mut field = json!({"name": "title", "type": "text", "embed": true});
        field
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        field
    };
    for fields in [
        json!([]),
        json!([field(json!({"embed": false}))]),
        json!([field(json!({"type": "keyword"}))]),
        json!([field(json!({"name": "Bad Name"}))]),
        json!([field(json!({"path": "a..b"}))]),
        json!([field(json!({"boost": 0}))]),
        json!([field(json!({})), field(json!({}))]),
        json!([field(json!({})), {"name": "price", "type": "number", "facet": true}]),
    ] {
        let definition: Definition = serde_json::from_value(json!({"fields": fields})).unwrap();
        assert!(definition.validate().is_err(), "{fields}");
    }
    definition().validate().unwrap();
}
