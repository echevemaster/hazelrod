use clap::Parser as _;
use hazelrod::cli::Cli;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().init();
    Cli::parse().run().await
}
