//! The SQL of data pipelines (pipelines.md D943, D934) and of analysis
//! queries (D827): a queue in PostgreSQL, DataFusion over the org's tables.
//! The server runs the pipeline and waits on each step here. This process
//! holds no secret but its catalogue and S3 access, and sees no business
//! table.

mod analysis;
pub mod arroyo;
pub mod engine;
mod notebook;
mod read;
pub mod step;
pub mod stream;
pub mod tz;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use datafusion::error::DataFusionError;
use datafusion::parquet::arrow::async_writer::AsyncFileWriter;
use datafusion::parquet::errors::{ParquetError, Result as ParquetResult};
use datafusion::prelude::{DataFrame, ParquetReadOptions, SessionContext};
use futures::future::BoxFuture;
use futures::FutureExt;
use object_store::aws::{AmazonS3, AmazonS3Builder};
use object_store::buffered::BufWriter;
use object_store::ObjectStoreExt;
use pnex_core::err_codes;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{PgPool, Row};
use tokio::io::AsyncWriteExt;

use self::engine::Limits;

#[derive(Clone, Debug)]
pub struct Config {
    /// Connects as `pnex_pipeline_worker` in production (D573).
    pub database_url: String,
    /// `SET ROLE` on every connection, for a login that holds the role.
    pub database_role: Option<String>,
    pub s3_endpoint: String,
    pub s3_bucket: String,
    pub s3_region: String,
    pub s3_access_key: String,
    pub s3_secret_key: String,
    pub s3_path_style: bool,
    pub limits: Limits,
    /// Kinds of steps this deployment takes, `question` for the queries of people
    /// and flows (large-volume.md D1306); all of them when empty.
    pub kinds: Vec<String>,
    /// Longest `sql` or `call` step.
    pub transform_timeout: Duration,
    /// Master key of `pseudonym()` (governance.md D805); without it the function
    /// does not exist and a transform calling it fails.
    pub pseudonym_key: Option<Vec<u8>>,
}

fn env_or<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name)
        .ok()
        // Compose passes an unset variable as an empty one.
        .filter(|v| !v.is_empty())
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let need = |name: &str| std::env::var(name).map_err(|_| format!("{name} is required"));
        Ok(Self {
            database_url: need("PNEX_PIPELINE_DATABASE_URL")?,
            database_role: std::env::var("PNEX_PIPELINE_DATABASE_ROLE").ok(),
            s3_endpoint: need("PNEX_S3_ENDPOINT")?,
            s3_bucket: need("PNEX_S3_BUCKET")?,
            s3_region: env_or("PNEX_S3_REGION", "us-east-1".to_string()),
            s3_access_key: need("PNEX_S3_ACCESS_KEY")?,
            s3_secret_key: need("PNEX_S3_SECRET_KEY")?,
            s3_path_style: env_or("PNEX_S3_PATH_STYLE", true),
            limits: Limits {
                // pipelines.md §3.8: a pod of 4 GB, the pool at 75 %.
                memory_bytes: env_or("PNEX_PIPELINE_MEMORY_MB", 3072usize) * 1024 * 1024,
                partitions: env_or("PNEX_PIPELINE_PARTITIONS", 4usize),
                spill_dir: env_or(
                    "PNEX_PIPELINE_SPILL_DIR",
                    std::env::temp_dir().join("pnex-pipeline-spill"),
                ),
                spill_max_bytes: env_or("PNEX_PIPELINE_SPILL_MAX_GB", 50u64) * 1024 * 1024 * 1024,
            },
            kinds: env_or("PNEX_PIPELINE_WORKER_KINDS", String::new())
                .split(',')
                .map(|k| k.trim().to_string())
                .filter(|k| !k.is_empty())
                .collect(),
            transform_timeout: Duration::from_secs(env_or(
                "PNEX_PIPELINE_TRANSFORM_TIMEOUT_SECS",
                3600u64,
            )),
            // At least 32 bytes: a short key would make the stand-ins guessable.
            pseudonym_key: std::env::var("PNEX_PSEUDONYM_KEY")
                .ok()
                .filter(|k| k.len() >= 32)
                .map(String::into_bytes),
        })
    }
}

/// Why a run stopped: a machine code and its arguments.
#[derive(Debug)]
pub struct Failure {
    pub code: &'static str,
    pub args: Value,
    /// The hash table of a join outgrew the pool: a sort-merge join may pass.
    pub hash_join: bool,
}

impl Failure {
    fn new(code: &'static str, args: Value) -> Self {
        Self {
            code,
            args,
            hash_join: false,
        }
    }

    /// Infrastructure failed, not the pipeline. The detail stays in the logs: it
    /// can name hosts and buckets.
    fn storage(e: impl std::fmt::Display) -> Self {
        tracing::warn!("pipeline storage: {e}");
        Self::new(err_codes::DATASET_STORAGE_UNAVAILABLE, Value::Null)
    }
}

/// The engine message goes to the user as a verbatim diagnostic, bounded.
fn cut(s: &str) -> String {
    s.chars().take(1000).collect()
}

fn db_failure(e: sqlx::Error) -> Failure {
    Failure::storage(e)
}

/// Streams a Parquet file to S3 while hashing it.
struct Sink {
    writer: BufWriter,
    hash: Sha256,
    bytes: u64,
}

impl AsyncFileWriter for Sink {
    fn write(&mut self, bs: Bytes) -> BoxFuture<'_, ParquetResult<()>> {
        self.hash.update(&bs);
        self.bytes += bs.len() as u64;
        async move {
            self.writer
                .write_all(&bs)
                .await
                .map_err(|e| ParquetError::External(Box::new(e)))
        }
        .boxed()
    }

    fn complete(&mut self) -> BoxFuture<'_, ParquetResult<()>> {
        async move {
            self.writer
                .shutdown()
                .await
                .map_err(|e| ParquetError::External(Box::new(e)))
        }
        .boxed()
    }
}

/// The bucket, as the Iceberg tables read it. The server alone writes them.
#[derive(Debug)]
struct Bucket(Arc<AmazonS3>);

#[async_trait::async_trait]
impl pnex_iceberg::Objects for Bucket {
    async fn get(&self, key: &str) -> Result<Bytes, String> {
        let read = self.0.get(&key.into()).await.map_err(|e| e.to_string())?;
        read.bytes().await.map_err(|e| e.to_string())
    }
    async fn put(&self, _: &str, _: Bytes) -> Result<(), String> {
        Err("the worker commits no version".into())
    }
}

/// One input as the transform reads it.
struct Input {
    alias: String,
    files: Vec<String>,
}

pub struct Worker {
    pool: PgPool,
    store: Arc<AmazonS3>,
    config: Config,
    /// The last job was a flow's question: a waiting pipeline step goes next.
    asked: AtomicBool,
}

impl Worker {
    pub async fn connect(config: Config) -> Result<Self, String> {
        let options: PgConnectOptions = config
            .database_url
            .parse()
            .map_err(|e: sqlx::Error| e.to_string())?;
        let options = match &config.database_role {
            Some(role) => options.options([("role", role.as_str())]),
            None => options,
        };
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .connect_with(options)
            .await
            .map_err(|e| e.to_string())?;
        let store = AmazonS3Builder::new()
            .with_bucket_name(&config.s3_bucket)
            .with_region(&config.s3_region)
            .with_endpoint(&config.s3_endpoint)
            .with_access_key_id(&config.s3_access_key)
            .with_secret_access_key(&config.s3_secret_key)
            .with_allow_http(config.s3_endpoint.starts_with("http://"))
            .with_virtual_hosted_style_request(!config.s3_path_style)
            .build()
            .map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&config.limits.spill_dir).map_err(|e| e.to_string())?;
        let worker = Self {
            pool,
            store: Arc::new(store),
            config,
            asked: AtomicBool::new(false),
        };
        Ok(worker)
    }

    /// Runs the next queued run. `false` when there is none.
    pub async fn run_next(&self) -> Result<bool, sqlx::Error> {
        let kinds = &self.config.kinds;
        if !kinds.is_empty() && !kinds.iter().any(|k| k == "question") {
            return self.run_shared(false).await;
        }
        // A person waits on a query: it goes before any run (analysis.md D827).
        if let Some(q) = self.claim_query(false).await? {
            self.run_query(q).await?;
            return Ok(true);
        }
        // The questions of flows and the pipeline steps take turns: flows that never
        // stop asking would hold every pipeline.
        let question = !self.asked.load(Relaxed);
        Ok(self.run_shared(question).await? || self.run_shared(!question).await?)
    }

    /// The next question of a flow, or the next pipeline step.
    async fn run_shared(&self, question: bool) -> Result<bool, sqlx::Error> {
        if question {
            let Some(q) = self.claim_query(true).await? else {
                return Ok(false);
            };
            self.asked.store(true, Relaxed);
            self.run_query(q).await?;
        } else {
            let Some(s) = self.claim_step().await? else {
                return Ok(false);
            };
            self.asked.store(false, Relaxed);
            self.run_step(s).await?;
        }
        Ok(true)
    }

    /// A killed run leaves its spill files (pipelines.md §3.8). One run at a time per
    /// process, so whatever is here is dead.
    fn empty_spill_dir(&self) {
        let dir: &PathBuf = &self.config.limits.spill_dir;
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let removed = if path.is_dir() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
            if let Err(e) = removed {
                tracing::warn!("spill file not removed: {e}");
            }
        }
    }

    /// The view of a dataset of the org: an input outside the org does not exist.
    async fn input(&self, org_id: i64, alias: &str, name: &str) -> Result<Input, Failure> {
        self.input_at(org_id, alias, name, None).await
    }

    /// [`Self::input`] at a version, the current one without it.
    async fn input_at(
        &self,
        org_id: i64,
        alias: &str,
        name: &str,
        version: Option<i64>,
    ) -> Result<Input, Failure> {
        let missing = || {
            Failure::new(
                err_codes::PIPELINE_INPUT_MISSING,
                json!({ "dataset": name }),
            )
        };
        let metadata: Option<String> =
            sqlx::query("SELECT metadata FROM datasets WHERE org_id = $1 AND name = $2")
                .bind(org_id)
                .bind(name)
                .fetch_optional(&self.pool)
                .await
                .map_err(db_failure)?
                .ok_or_else(missing)?
                .try_get("metadata")
                .map_err(db_failure)?;
        let empty = || Failure::new(err_codes::PIPELINE_INPUT_EMPTY, json!({ "dataset": name }));
        let catalog = pnex_iceberg::Catalog::new(
            Arc::new(Bucket(self.store.clone())),
            &self.config.s3_bucket,
        );
        let table = catalog
            .load(&metadata.ok_or_else(empty)?)
            .await
            .map_err(Failure::storage)?;
        let files: Vec<String> = match version.or(table.snapshot()) {
            Some(v) => catalog.files(&table, v).await.map_err(Failure::storage)?,
            None => None,
        }
        .ok_or_else(|| match version {
            Some(_) => Failure::new(
                err_codes::DATASET_VERSION_PURGED,
                json!({ "dataset": name }),
            ),
            None => empty(),
        })?
        .into_iter()
        .map(|f| f.key)
        .collect();
        if files.is_empty() {
            return Err(empty());
        }
        Ok(Input {
            alias: alias.to_string(),
            files,
        })
    }

    /// A session holding the inputs of one query.
    async fn session(
        &self,
        org_id: i64,
        inputs: &[Input],
        joins: engine::Joins,
    ) -> Result<SessionContext, DataFusionError> {
        let ctx = engine::session(&self.config.limits, joins)?;
        match &self.config.pseudonym_key {
            Some(master) => engine::register_pseudonym(&ctx, engine::org_key(master, org_id)),
            None => engine::refuse_pseudonym(&ctx),
        }
        let url = format!("s3://{}", self.config.s3_bucket)
            .parse::<url::Url>()
            .map_err(|e| DataFusionError::External(Box::new(e)))?;
        ctx.register_object_store(&url, self.store.clone());
        for input in inputs {
            self.register_input(&ctx, input).await?;
        }
        Ok(ctx)
    }

    async fn register_input(
        &self,
        ctx: &SessionContext,
        input: &Input,
    ) -> Result<(), DataFusionError> {
        let frame = self.read(ctx, input).await?;
        ctx.register_table(input.alias.as_str(), frame.into_view())?;
        Ok(())
    }

    async fn read(
        &self,
        ctx: &SessionContext,
        input: &Input,
    ) -> Result<DataFrame, DataFusionError> {
        let bucket = &self.config.s3_bucket;
        let paths: Vec<String> = input
            .files
            .iter()
            .map(|k| format!("s3://{bucket}/{k}"))
            .collect();
        ctx.read_parquet(paths, ParquetReadOptions::default()).await
    }
}
