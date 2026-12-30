//! Worker process of data pipelines (pipelines.md D573): takes runs from
//! the queue, one at a time, until SIGTERM gives its run back to the queue.

use std::sync::Arc;
use std::time::Duration;

use pnex_pipeline_worker::arroyo::{self, Settings};
use pnex_pipeline_worker::{Config, Worker};
use tokio::signal::unix::{signal, SignalKind};

#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

// A flow's message waits on its question (D1240): half of this, on average.
const IDLE: Duration = Duration::from_millis(500);

type BoxError = Box<dyn std::error::Error + Send + Sync>;

fn main() -> Result<(), BoxError> {
    // A Starlark child serves before any thread exists.
    pnex_core::starlark_isolated::serve_if_child();
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(run())
}

async fn run() -> Result<(), BoxError> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let config = Config::from_env()?;
    // A format read from a local copy writes it in the one folder a pod may write to.
    let _ = tempfile::env::override_temp_dir(&config.limits.spill_dir);
    let worker = Arc::new(Worker::connect(config).await?);
    let (leave, left) = tokio::sync::watch::channel(false);
    let streams = Settings::from_env().map(|s| {
        let worker = worker.clone();
        tokio::spawn(async move { arroyo::supervise(&worker, s, left).await })
    });
    let mut stop = signal(SignalKind::terminate())?;
    tracing::info!("pipeline worker started");
    loop {
        tokio::select! {
            _ = stop.recv() => {
                let _ = leave.send(true);
                if let Some(streams) = streams {
                    let _ = streams.await;
                }
                tracing::info!("pipeline worker stopped");
                return Ok(());
            }
            ran = worker.run_next() => match ran {
                Ok(true) => {}
                Ok(false) => tokio::time::sleep(IDLE).await,
                Err(e) => {
                    tracing::warn!("pipeline queue unavailable: {e}");
                    tokio::time::sleep(IDLE).await;
                }
            },
        }
    }
}
