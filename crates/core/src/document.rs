use std::collections::BTreeMap;

use serde_json::Value;

use crate::model::{Definition, Field, FieldKind};

/// Limit for the length of a document as JSON. A search holds every candidate in
/// memory, up to 200 documents by default.
const MAX_DOCUMENT_BYTES: usize = 256 * 1024;

/// Limit for the values of the declared fields, in one document and in all the
/// documents of a request. Several fields can take the same text, so the size
/// of the request does not limit them.
pub(crate) const MAX_VALUES_BYTES: usize = 32 * 1024 * 1024;

/// Values found for each declared field. Fields without values are absent.
pub type FieldValues = BTreeMap<String, Vec<Value>>;

#[derive(Debug, Clone, PartialEq)]
pub struct PreparedDocument {
    pub id: String,
    pub source: Value,
    pub values: FieldValues,
    pub embed_text: String,
}

/// Approximate memory taken by some values.
pub(crate) fn memory<'a>(values: impl IntoIterator<Item = &'a Value>) -> usize {
    let text = |value: &Value| value.as_str().map_or(0, str::len);
    let sizes = values
        .into_iter()
        .map(|value| size_of::<Value>() + text(value));
    sizes.sum()
}

/// Collects the scalars at `path`, walking through any list on the way.
fn collect<'a>(value: &'a Value, path: &[&str], found: &mut Vec<&'a Value>) {
    match (value, path) {
        (Value::Array(items), _) => items.iter().for_each(|item| collect(item, path, found)),
        (Value::Null, _) => {}
        (Value::Object(map), [key, rest @ ..]) => {
            if let Some(next) = map.get(*key) {
                collect(next, rest, found);
            }
        }
        (_, []) => found.push(value),
        _ => {}
    }
}

fn lookup<'a>(document: &'a Value, path: &str) -> Vec<&'a Value> {
    let path: Vec<&str> = path.split('.').collect();
    let mut found = Vec::new();
    collect(document, &path, &mut found);
    found
}

fn field_values(field: &Field, document: &Value) -> Result<Vec<Value>, String> {
    let mut values = Vec::new();
    for value in lookup(document, field.path()) {
        let (expected, matches) = match field.kind {
            FieldKind::Text | FieldKind::Keyword => ("a string", value.is_string()),
            FieldKind::Number => ("a number", value.is_number()),
            FieldKind::Boolean => ("a boolean", value.is_boolean()),
        };
        if !matches {
            return Err(format!(
                "`{}` must be {expected}, found {value}",
                field.path()
            ));
        }
        if value.as_str().is_none_or(|text| !text.trim().is_empty()) {
            values.push(value.clone());
        }
    }
    Ok(values)
}

pub fn extract(definition: &Definition, document: &Value) -> Result<FieldValues, String> {
    let mut all = FieldValues::new();
    let mut size = 0;
    for field in &definition.fields {
        let values = field_values(field, document)?;
        size += memory(&values);
        if size > MAX_VALUES_BYTES {
            return Err(format!(
                "its declared fields take more than {} MB",
                MAX_VALUES_BYTES / 1024 / 1024
            ));
        }
        if !values.is_empty() {
            all.insert(field.name.clone(), values);
        }
    }
    Ok(all)
}

/// Text given to the models, in the order the fields were declared.
pub fn embed_text(definition: &Definition, values: &FieldValues) -> String {
    let parts: Vec<String> = definition
        .fields
        .iter()
        .filter(|field| field.embed)
        .flat_map(|field| values.get(&field.name).into_iter().flatten())
        .map(|value| match value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        })
        .collect();
    parts.join("\n")
}

pub fn prepare(definition: &Definition, source: Value) -> Result<PreparedDocument, String> {
    if !source.is_object() {
        return Err("a document must be a JSON object".into());
    }
    let id = match lookup(&source, &definition.id_path)[..] {
        [Value::String(id)] if !id.is_empty() => id.clone(),
        [Value::Number(id)] if !id.is_f64() => id.to_string(),
        _ => {
            return Err(format!(
                "`{}` must be a single string or integer",
                definition.id_path
            ));
        }
    };
    let in_document = |message: String| format!("id `{id}`: {message}");
    let size = source.to_string().len();
    if size > MAX_DOCUMENT_BYTES {
        return Err(in_document(format!(
            "takes {} KB and the limit is {} KB",
            size.div_ceil(1024),
            MAX_DOCUMENT_BYTES / 1024
        )));
    }
    let values = extract(definition, &source).map_err(in_document)?;
    let embed_text = embed_text(definition, &values);
    if embed_text.is_empty() {
        return Err(in_document("no text in the fields with `embed`".into()));
    }
    Ok(PreparedDocument {
        id,
        source,
        values,
        embed_text,
    })
}
