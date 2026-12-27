//! Commands and settings. Every setting can also be an environment variable.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use clap::{Args, Parser, Subcommand};
use hazelrod_core::engine::{Engine, Options};
use hazelrod_core::ports::Reranker;
use hazelrod_manticore::{MAX_RESULTS, ManticoreIndex};
use hazelrod_tei::{Prefixes, TeiEmbedder, TeiReranker};
use tokio::net::TcpListener;

use crate::api::{ApiKey, Keys, router};
use crate::{evaluate, import};

#[derive(Debug, Parser)]
#[command(version, about)]
pub struct Cli {
    #[command(flatten)]
    settings: Settings,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Args)]
struct Settings {
    /// Manticore Search HTTP address
    #[arg(
        long,
        env = "HAZELROD_INDEX_URL",
        default_value = "http://127.0.0.1:9308"
    )]
    index_url: String,
    /// Text Embeddings Inference address
    #[arg(
        long,
        env = "HAZELROD_EMBEDDER_URL",
        default_value = "http://127.0.0.1:8081"
    )]
    embedder_url: String,
    /// Reranker address; reranking is unavailable without it
    #[arg(long, env = "HAZELROD_RERANKER_URL")]
    reranker_url: Option<String>,
    /// Text the embedding model expects before each query
    #[arg(long, env = "HAZELROD_QUERY_PREFIX", default_value = "query: ")]
    query_prefix: String,
    /// Text the embedding model expects before each document
    #[arg(long, env = "HAZELROD_PASSAGE_PREFIX", default_value = "passage: ")]
    passage_prefix: String,
    /// Results taken from each search before merging them (1000 at most)
    #[arg(long, env = "HAZELROD_CANDIDATES", default_value_t = 100)]
    candidates: usize,
    /// How many merged results are reranked
    #[arg(long, env = "HAZELROD_RERANK_TOP", default_value_t = 30)]
    rerank_top: usize,
    /// Rerank unless a search says otherwise
    #[arg(long, env = "HAZELROD_RERANK_BY_DEFAULT")]
    rerank_by_default: bool,
    /// Seconds a search waits for each model before going on without it
    #[arg(long, env = "HAZELROD_MODEL_WAIT", default_value_t = 5,
          value_parser = clap::value_parser!(u64).range(1..))]
    model_wait: u64,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the HTTP API
    Serve {
        #[arg(long, env = "HAZELROD_LISTEN", default_value = "127.0.0.1:7700")]
        listen: SocketAddr,
        /// Key clients send as `Authorization: Bearer <key>`; required unless
        /// listening on localhost
        #[arg(long, env = "HAZELROD_API_KEY", hide_env_values = true)]
        api_key: Option<Secret>,
        /// Key that can only search, for applications that must not write
        #[arg(long, env = "HAZELROD_SEARCH_KEY", hide_env_values = true)]
        search_key: Option<Secret>,
    },
    /// Index a file with one JSON document per line
    Import {
        index: String,
        file: PathBuf,
        /// Documents sent to the embedding model at a time
        #[arg(long, default_value_t = 64)]
        batch: usize,
    },
    /// Measure search quality with judged queries
    ///
    /// Each line of the file looks like
    /// {"query": "heater", "relevant": {"<document id>": 3}}
    Eval {
        index: String,
        file: PathBuf,
        /// Results considered for each query
        #[arg(short, default_value_t = 10)]
        k: usize,
        /// Also write the result of each query to this file, one JSON per
        /// line, to compare two runs
        #[arg(long)]
        details: Option<PathBuf>,
    },
}

/// A key that is never printed. Spaces around it are dropped, as in requests.
#[derive(Clone)]
struct Secret(String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

impl From<&str> for Secret {
    fn from(text: &str) -> Self {
        Self(text.trim().to_owned())
    }
}

/// Shorter keys could be guessed.
const MIN_KEY_LENGTH: usize = 16;

/// Compose files pass unset variables as empty text.
fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.trim().is_empty())
}

fn keys(admin: Option<Secret>, search: Option<Secret>) -> Result<Option<Keys>> {
    let text = |key: Option<Secret>| non_empty(key.map(|key| key.0));
    let (admin, search) = (text(admin), text(search));
    for (name, key) in [
        ("HAZELROD_API_KEY", &admin),
        ("HAZELROD_SEARCH_KEY", &search),
    ] {
        ensure!(
            key.as_ref()
                .is_none_or(|key| key.chars().count() >= MIN_KEY_LENGTH),
            "{name} must have at least {MIN_KEY_LENGTH} characters, for example the output of \
             `openssl rand -hex 32`"
        );
        // Others are not valid in a request, so the key would never work.
        ensure!(
            key.as_ref()
                .is_none_or(|key| key.chars().all(|c| matches!(c, ' '..='~'))),
            "{name} can only have unaccented letters, digits, spaces and common symbols"
        );
    }
    ensure!(
        admin.is_some() || search.is_none(),
        "HAZELROD_SEARCH_KEY needs HAZELROD_API_KEY too: without it, anyone could write"
    );
    ensure!(
        search.is_none() || admin != search,
        "HAZELROD_SEARCH_KEY and HAZELROD_API_KEY must be different"
    );
    Ok(admin.map(|admin| Keys {
        admin: ApiKey::new(&admin),
        search: search.map(|search| ApiKey::new(&search)),
    }))
}

impl Settings {
    fn engine(self) -> Result<Engine> {
        ensure!(
            (1..=MAX_RESULTS).contains(&self.candidates),
            "candidates must be 1 to {MAX_RESULTS}, not {}",
            self.candidates
        );
        let prefixes = Prefixes {
            query: self.query_prefix,
            passage: self.passage_prefix,
        };
        let reranker = match non_empty(self.reranker_url) {
            Some(url) => {
                let reranker: Arc<dyn Reranker> = Arc::new(TeiReranker::new(&url)?);
                Some(reranker)
            }
            None => None,
        };
        ensure!(
            reranker.is_some() || !self.rerank_by_default,
            "reranking by default needs a reranker address"
        );
        Ok(Engine::new(
            Arc::new(ManticoreIndex::new(&self.index_url)?),
            Arc::new(TeiEmbedder::new(&self.embedder_url, prefixes)?),
            reranker,
            Options {
                candidates: self.candidates,
                rerank_top: self.rerank_top,
                rerank_by_default: self.rerank_by_default,
                model_wait: Duration::from_secs(self.model_wait),
                ..Options::default()
            },
        ))
    }
}

impl Cli {
    pub async fn run(self) -> Result<()> {
        let engine = self.settings.engine()?;
        match self.command {
            Command::Serve {
                listen,
                api_key,
                search_key,
            } => {
                let keys = keys(api_key, search_key)?;
                ensure!(
                    keys.is_some() || listen.ip().is_loopback(),
                    "set HAZELROD_API_KEY to listen on {listen}: anyone could write to the indexes"
                );
                let listener = TcpListener::bind(listen)
                    .await
                    .with_context(|| format!("listening on {listen}"))?;
                tracing::info!(%listen, "ready");
                let app = router(Arc::new(engine), keys);
                let app = app.into_make_service_with_connect_info::<SocketAddr>();
                axum::serve(listener, app)
                    .with_graceful_shutdown(shutdown())
                    .await?;
                Ok(())
            }
            Command::Import { index, file, batch } => {
                import::run(&engine, &index, &file, batch).await
            }
            Command::Eval {
                index,
                file,
                k,
                details,
            } => evaluate::run(&engine, &index, &file, k, details.as_deref()).await,
        }
    }
}

/// Resolves when the process is asked to stop, by a terminal or by Docker.
async fn shutdown() {
    let interrupt = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = interrupt => {}
        () = terminate => {}
    }
}
