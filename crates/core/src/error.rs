#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The caller sent something that can never work.
    #[error("{0}")]
    Invalid(String),
    /// Nothing was written; every rejected document is listed.
    #[error("{} invalid document(s), nothing was indexed", .0.len())]
    InvalidDocuments(Vec<String>),
    #[error("index `{0}` does not exist")]
    IndexNotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{service} failed: {message}")]
    Backend {
        service: &'static str,
        message: String,
    },
}

impl Error {
    pub fn backend(service: &'static str, message: impl std::fmt::Display) -> Self {
        Self::Backend {
            service,
            message: message.to_string(),
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;
