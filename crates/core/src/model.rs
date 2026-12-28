use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;

use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldKind {
    /// Analyzed for keyword search; also filterable by its exact value.
    Text,
    /// Exact values only.
    Keyword,
    Number,
    Boolean,
}

/// Language used for stemming.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    None,
    Spanish,
    English,
    Portuguese,
    French,
    German,
    Italian,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    /// Name used in filters and facets.
    pub name: String,
    /// Where the value lives in the document, e.g. `info.brand.name`. Lists
    /// are walked automatically. Defaults to the field name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(rename = "type")]
    pub kind: FieldKind,
    /// Weight in keyword search. Only meaningful for text fields.
    #[serde(default = "default_boost")]
    pub boost: u32,
    /// Include this field in the text given to the models.
    #[serde(default)]
    pub embed: bool,
    #[serde(default)]
    pub facet: bool,
}

fn default_boost() -> u32 {
    1
}

impl Field {
    pub fn path(&self) -> &str {
        self.path.as_deref().unwrap_or(&self.name)
    }
}

/// Declares where the searchable data lives inside arbitrary JSON documents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    #[serde(default = "default_id_path")]
    pub id_path: String,
    #[serde(default)]
    pub language: Language,
    pub fields: Vec<Field>,
}

fn default_id_path() -> String {
    "id".into()
}

/// Names end up as identifiers in search engines, so they are kept simple.
pub fn validate_name(what: &str, name: &str) -> Result<()> {
    let valid = name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if valid {
        return Ok(());
    }
    Err(Error::Invalid(format!(
        "{what} `{name}` must start with a letter and use only a-z, 0-9 and _ (64 at most)"
    )))
}

impl Definition {
    pub fn validate(&self) -> Result<()> {
        let invalid = |message: String| Err(Error::Invalid(message));
        let bad_path = |path: &str| path.split('.').any(str::is_empty);
        if bad_path(&self.id_path) {
            return invalid(format!("`{}` is not a valid path", self.id_path));
        }
        let mut seen = HashSet::new();
        for field in &self.fields {
            validate_name("field", &field.name)?;
            if !seen.insert(&field.name) {
                return invalid(format!("field `{}` is declared twice", field.name));
            }
            if bad_path(field.path()) {
                return invalid(format!("`{}` is not a valid path", field.path()));
            }
            if field.facet && field.kind == FieldKind::Number {
                return invalid(format!("number field `{}` cannot be a facet", field.name));
            }
            if !(1..=100).contains(&field.boost) {
                return invalid(format!("boost of `{}` must be 1 to 100", field.name));
            }
        }
        if !self.fields.iter().any(|f| f.kind == FieldKind::Text) {
            return invalid("at least one text field is required".into());
        }
        if !self.fields.iter().any(|f| f.embed) {
            return invalid("at least one field needs `embed: true`".into());
        }
        Ok(())
    }

    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.name == name)
    }
}

/// Identity of the vectors in an index. Vectors are only comparable when all
/// of this is equal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddingSpec {
    pub model: String,
    pub revision: Option<String>,
    pub dimension: usize,
    pub pooling: Option<String>,
    pub query_prefix: String,
    pub passage_prefix: String,
}

/// Everything an existing index was built with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexMetadata {
    pub name: String,
    pub definition: Definition,
    pub embedding: EmbeddingSpec,
    /// Microseconds since 1970. Tells an index from a later one with the same
    /// name and definition. Zero in indexes older than this field.
    #[serde(default)]
    pub created_at: u64,
    /// The index stores what [`SearchIndex::correct`] needs. False in indexes
    /// older than this field.
    ///
    /// [`SearchIndex::correct`]: crate::ports::SearchIndex::correct
    #[serde(default)]
    pub corrects: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Filter {
    /// The field has any of these values.
    AnyOf(Vec<Value>),
    Range(Range),
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Range {
    pub gte: Option<f64>,
    pub lte: Option<f64>,
}

pub type Filters = BTreeMap<String, Filter>;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Hybrid,
    Keyword,
    Semantic,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchRequest {
    pub query: String,
    #[serde(default)]
    pub filters: Filters,
    #[serde(default)]
    pub mode: Mode,
    /// Overrides the configured default.
    #[serde(default)]
    pub rerank: Option<bool>,
    /// Replace the words that no document has with similar ones.
    #[serde(default = "default_correct")]
    pub correct: bool,
    #[serde(default = "default_size")]
    pub size: usize,
    #[serde(default)]
    pub from: usize,
}

fn default_size() -> usize {
    10
}

fn default_correct() -> bool {
    true
}

impl SearchRequest {
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            filters: Filters::new(),
            mode: Mode::default(),
            rerank: None,
            correct: default_correct(),
            size: default_size(),
            from: 0,
        }
    }
}

/// The words to search for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    /// The last word is only the beginning of a longer one.
    pub unfinished: bool,
}

impl Query {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            unfinished: false,
        }
    }
}

/// A word that no document has, and what was searched instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Correction {
    pub from: String,
    /// Ends in `*` when it stands for every word with that beginning.
    pub to: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    pub id: String,
    /// Only comparable within one response.
    pub score: f64,
    /// The document exactly as it was sent. Kept as text, because parsed JSON
    /// can take 80 times more memory.
    pub document: Box<RawValue>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FacetValue {
    pub value: Value,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResponse {
    /// Candidates found, not every match in the index.
    pub candidates: usize,
    pub reranked: bool,
    /// A model server failed or was too slow, so its step was skipped.
    pub partial: bool,
    pub corrections: Vec<Correction>,
    pub hits: Vec<Hit>,
    /// Counted over the candidates.
    pub facets: BTreeMap<String, Vec<FacetValue>>,
}
