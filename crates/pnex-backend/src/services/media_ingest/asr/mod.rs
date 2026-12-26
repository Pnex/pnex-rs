//! Speech-to-text on the server side (media.md D166–D167): audio
//! models of the registry are extracted once to a local cache, then served
//! by warm `pnex-asr` processes ([`process`]).
//!
//! Settings (environment, platform level):
//! - `PNEX_ASR_BIN` (`pnex-asr`): the runtime build chosen for the host
//!   (sherpa CPU, whisper.cpp Vulkan…);
//! - `PNEX_ASR_MODELS_DIR` (temp dir): extracted models, rebuilt on demand;
//! - `PNEX_ASR_CACHE_MAX_MB` (20480, 0 = none): size of that directory; the models unused for
//!   longest leave it first, an organisation cannot fill the disk (SEC-24);
//! - `PNEX_ASR_THREADS` (4), `PNEX_ASR_PROVIDER` (`cpu` | `cuda`);
//! - `PNEX_ASR_MAX_MEMORY_MB` (8192, 0 = none): address-space cap of a
//!   runtime process. Measured: Parakeet TDT 0.6B int8 hangs silently at
//!   1 GiB and loads from 2 GiB;
//! - `PNEX_ASR_SANDBOX` (`kernel` | `none`): GPU providers open device
//!   files read-write, which the kernel confinement refuses.

pub mod archive;
pub mod process;

use std::path::PathBuf;
use std::sync::OnceLock;

use loco_rs::app::AppContext;
use pnex_asr::protocol::{self, Family, Inspection};
use pnex_asr::wer::WerAccumulator;
use tokio::sync::Mutex;

use self::process::{AsrProcess, Launch};
use crate::models::_entities::ml_models;
use crate::services::media::MediaSettings;
use crate::services::media_ingest::capture::decoder;
use crate::services::media_ingest::capture::sandbox::SandboxMode;

/// `ml_models.task` of speech-to-text models.
pub const ASR_TASK: &str = protocol::TASK_ASR;

#[derive(Debug, Clone)]
pub struct AsrSettings {
    pub bin: String,
    pub models_dir: PathBuf,
    pub threads: u32,
    pub provider: String,
    pub sandbox: SandboxMode,
    /// Bytes, 0 = none.
    pub max_memory: u64,
    /// Bytes of extracted models kept, 0 = none.
    pub max_cache: u64,
}

impl AsrSettings {
    pub fn from_env() -> Self {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        Self {
            bin: var("PNEX_ASR_BIN").unwrap_or_else(|| "pnex-asr".into()),
            models_dir: var("PNEX_ASR_MODELS_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::temp_dir().join("pnex-asr-models")),
            threads: var("PNEX_ASR_THREADS")
                .and_then(|v| v.parse().ok())
                .unwrap_or(4)
                .clamp(1, 64),
            provider: var("PNEX_ASR_PROVIDER").unwrap_or_else(|| "cpu".into()),
            max_memory: var("PNEX_ASR_MAX_MEMORY_MB")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(8192)
                * 1024
                * 1024,
            max_cache: var("PNEX_ASR_CACHE_MAX_MB")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(20480)
                * 1024
                * 1024,
            sandbox: match var("PNEX_ASR_SANDBOX").as_deref() {
                Some("none") => SandboxMode::None,
                _ => SandboxMode::Kernel,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AsrError {
    #[error("model file missing")]
    MissingBytes,
    #[error("model archive refused: {0}")]
    Archive(String),
    #[error("not a supported audio model: {0}")]
    Unsupported(String),
    #[error(transparent)]
    Process(#[from] process::AsrProcessError),
    #[error("internal: {0}")]
    Internal(String),
}

/// A model ready to serve: its directory and what it holds.
#[derive(Debug, Clone)]
pub struct LocalModel {
    pub dir: PathBuf,
    pub inspection: Inspection,
}

fn extraction_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Extracts the model's file (pinned version, else current) to the cache,
/// once per content hash, and inspects it.
pub async fn local_model(
    ctx: &AppContext,
    settings: &AsrSettings,
    asset_id: uuid::Uuid,
    asset_version: Option<i64>,
) -> Result<LocalModel, AsrError> {
    let version = crate::services::vision::asset_version_row(&ctx.db, asset_id, asset_version)
        .await
        .map_err(|e| AsrError::Internal(e.to_string()))?
        .ok_or(AsrError::MissingBytes)?;
    let tag = version
        .sha256
        .as_deref()
        .map(|s| s.chars().take(32).collect::<String>())
        .unwrap_or_else(|| version.id.simple().to_string());
    let dir = settings.models_dir.join(tag);
    let ready = dir.join(".ready");
    let _guard = extraction_lock().lock().await;
    if !ready.exists() {
        let store = MediaSettings::from_config(&ctx.config)
            .store()
            .map_err(AsrError::Internal)?;
        let bytes = store
            .get(&version.storage_key)
            .await
            .map_err(|_| AsrError::MissingBytes)?;
        let target = dir.clone();
        tokio::task::spawn_blocking(move || -> Result<(), AsrError> {
            let tmp = target.with_extension("partial");
            let _ = std::fs::remove_dir_all(&tmp);
            std::fs::create_dir_all(&tmp).map_err(|e| AsrError::Internal(e.to_string()))?;
            if let Err(e) = archive::extract(&bytes, &tmp) {
                let _ = std::fs::remove_dir_all(&tmp);
                return Err(AsrError::Archive(e.to_string()));
            }
            let _ = std::fs::remove_dir_all(&target);
            std::fs::rename(&tmp, &target).map_err(|e| AsrError::Internal(e.to_string()))?;
            std::fs::write(target.join(".ready"), b"")
                .map_err(|e| AsrError::Internal(e.to_string()))
        })
        .await
        .map_err(|e| AsrError::Internal(e.to_string()))??;
        let (root, kept, max) = (settings.models_dir.clone(), dir.clone(), settings.max_cache);
        let _ = tokio::task::spawn_blocking(move || {
            evict(&root, max, |d| d == kept || process::serves(d));
        })
        .await;
    } else if let Ok(f) = std::fs::File::options().write(true).open(&ready) {
        // Its date is the model's last use, read by `evict`.
        let _ = f.set_modified(std::time::SystemTime::now());
    }
    let inspection = protocol::inspect(&dir).map_err(AsrError::Unsupported)?;
    Ok(LocalModel { dir, inspection })
}

/// Removes the models unused for longest until the cache holds `max` bytes (0: no limit).
/// `keep` spares the models in use; one removed is extracted again at its next use.
fn evict(root: &std::path::Path, max: u64, keep: impl Fn(&std::path::Path) -> bool) {
    if max == 0 {
        return;
    }
    let mut models: Vec<_> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|d| {
            let used = d.path().join(".ready").metadata().ok()?.modified().ok()?;
            // `archive::extract` writes flat files.
            let bytes = std::fs::read_dir(d.path())
                .ok()?
                .flatten()
                .filter_map(|f| f.metadata().ok())
                .map(|m| m.len())
                .sum::<u64>();
            Some((used, d.path(), bytes))
        })
        .collect();
    models.sort();
    let mut total: u64 = models.iter().map(|(_, _, b)| b).sum();
    for (_, dir, bytes) in models {
        if total <= max {
            break;
        }
        if keep(&dir) {
            continue;
        }
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => total -= bytes,
            Err(e) => tracing::warn!(error = %e, dir = %dir.display(), "audio model not evicted"),
        }
    }
}

/// Runtimes compiled into this host's `pnex-asr` build, asked once per
/// process (a failed probe is retried). `None` when unknown (binary
/// missing, too old or silent): the model check then decides (O56).
pub async fn compiled_runtimes(settings: &AsrSettings) -> Option<&'static protocol::Runtimes> {
    static RUNTIMES: tokio::sync::OnceCell<protocol::Runtimes> = tokio::sync::OnceCell::const_new();
    RUNTIMES
        .get_or_try_init(|| async { probe_runtimes(settings).await.ok_or(()) })
        .await
        .ok()
}

async fn probe_runtimes(settings: &AsrSettings) -> Option<protocol::Runtimes> {
    let bin = decoder::resolve(&settings.bin)?;
    // No model data is read: this probe needs no sandbox.
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        tokio::process::Command::new(bin)
            .arg("runtimes")
            .env_clear()
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(stdout.lines().next()?).ok()
}

/// How to launch `model` for a language.
pub fn launch(
    settings: &AsrSettings,
    model: &LocalModel,
    family: Family,
    language: &str,
) -> Result<Launch, AsrError> {
    let bin = decoder::resolve(&settings.bin).ok_or(process::AsrProcessError::Missing)?;
    Ok(Launch {
        bin,
        dir: model.dir.clone(),
        family: family.wire().to_string(),
        language: if language == "auto" {
            "fr".into()
        } else {
            language.to_string()
        },
        threads: settings.threads,
        provider: settings.provider.clone(),
        max_memory: settings.max_memory,
        vad_dir: None,
        seg_dir: None,
        emb_dir: None,
        fallback: None,
        cluster_threshold: None,
    })
}

/// Result of the model check (D167): measured on this carrier.
#[derive(Debug, Clone, serde::Serialize)]
pub struct CheckReport {
    pub family: String,
    pub runtime: String,
    pub engine: String,
    pub load_ms: u64,
    pub infer_ms: u64,
    /// Inference time / audio time.
    pub rtf: f64,
    /// Word error rate on the reference sample (speech-to-text only).
    pub wer: Option<f64>,
    pub transcript: Option<String>,
    /// Speech the VAD found on the sample (VAD only).
    pub speech_ms: Option<u32>,
}

/// The newest valid speaker embedding model of the org: a segmentation
/// model only runs with one (sherpa-onnx diarization needs both).
async fn embedding_partner(
    ctx: &AppContext,
    settings: &AsrSettings,
    org_id: i64,
) -> Result<LocalModel, AsrError> {
    use pnex_core::vision::ModelCheckStatus;
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};
    let partner = ml_models::Entity::find()
        .filter(ml_models::Column::OrgId.eq(org_id))
        .filter(ml_models::Column::Task.eq(protocol::TASK_EMBEDDING))
        .filter(ml_models::Column::CheckStatus.eq(ModelCheckStatus::Valid.wire()))
        .order_by_desc(ml_models::Column::CheckedAt)
        .one(&ctx.db)
        .await
        .map_err(|e| AsrError::Internal(e.to_string()))?
        .ok_or_else(|| {
            AsrError::Process(process::AsrProcessError::Load(
                "a segmentation model is checked with a valid speaker embedding model: import one first".into(),
            ))
        })?;
    local_model(ctx, settings, partner.asset_id, partner.asset_version).await
}

/// Loads the model in a fresh process (load time measured) and runs it on
/// the reference sample: transcription (+ WER) for speech-to-text, speech
/// detected for a VAD, turns for a segmentation model, a vector for an
/// embedding model.
pub async fn check(ctx: &AppContext, model: &ml_models::Model) -> Result<CheckReport, AsrError> {
    let settings = AsrSettings::from_env();
    let local = local_model(ctx, &settings, model.asset_id, model.asset_version).await?;
    let family = local.inspection.family;
    let mut launch = launch(&settings, &local, family, "fr")?;
    if family == Family::PyannoteSegmentation {
        launch.emb_dir = Some(embedding_partner(ctx, &settings, model.org_id).await?.dir);
    }
    let mut proc = AsrProcess::start(&launch, &settings.sandbox).await?;
    let resp = proc.transcribe(protocol::CHECK_WAV_FR).await?;
    let fail = |m: &str| AsrError::Process(process::AsrProcessError::Inference(m.into()));
    let (mut wer, mut transcript) = (None, None);
    match family.task() {
        protocol::TASK_VAD if resp.speech_ms.unwrap_or(0) == 0 => {
            return Err(fail("no speech detected on the reference sample"))
        }
        protocol::TASK_SEGMENTATION if resp.turns.is_empty() => {
            return Err(fail("no speaker turn on the reference sample"))
        }
        protocol::TASK_EMBEDDING if resp.voices.first().is_none_or(|v| v.v.is_empty()) => {
            return Err(fail("no embedding computed on the reference sample"))
        }
        protocol::TASK_ASR => {
            let text = resp.text.clone().unwrap_or_default();
            let mut acc = WerAccumulator::default();
            acc.add(protocol::CHECK_TEXT_FR, &text);
            wer = Some(acc.wer());
            transcript = Some(text);
        }
        _ => {}
    }
    let audio_ms = ((protocol::CHECK_WAV_FR.len().saturating_sub(44)) / 32) as f64;
    Ok(CheckReport {
        family: family.wire().to_string(),
        runtime: family.runtime().to_string(),
        engine: proc.name.clone(),
        load_ms: proc.load_ms,
        infer_ms: resp.ms,
        rtf: resp.ms as f64 / audio_ms.max(1.0),
        wer,
        transcript,
        speech_ms: resp.speech_ms,
    })
}

/// Transcribes an uploaded clip (already a 16 kHz mono WAV) with the warm
/// process of `model` (D167 "test by dropping an audio").
pub async fn test_clip(
    ctx: &AppContext,
    model: &ml_models::Model,
    wav: &[u8],
    language: &str,
    truncated: bool,
) -> Result<pnex_core::media_ingest::AsrTestResult, AsrError> {
    if model.task != ASR_TASK {
        return Err(AsrError::Unsupported("not a speech-to-text model".into()));
    }
    let settings = AsrSettings::from_env();
    let local = local_model(ctx, &settings, model.asset_id, model.asset_version).await?;
    let family = Family::from_wire(&model.family).unwrap_or(local.inspection.family);
    let launch = launch(&settings, &local, family, language)?;
    let resp = process::transcribe(&launch, &settings.sandbox, wav).await?;
    Ok(pnex_core::media_ingest::AsrTestResult {
        text: resp.text.unwrap_or_default(),
        words: resp
            .words
            .into_iter()
            .map(|w| pnex_core::media_ingest::AsrTestWord {
                word: w.w,
                start_ms: w.s,
                end_ms: w.e,
            })
            .collect(),
        audio_ms: (wav.len().saturating_sub(44) / 32) as u64,
        infer_ms: resp.ms,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_models_unused_for_longest_leave_the_cache_first() {
        let root = std::env::temp_dir().join(format!("pnex-asr-evict-{}", uuid::Uuid::new_v4()));
        for (name, age) in [("old", 30), ("served", 20), ("recent", 10)] {
            let dir = root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("model.onnx"), vec![0u8; 100]).unwrap();
            let ready = std::fs::File::create(dir.join(".ready")).unwrap();
            let used = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
            ready.set_modified(used).unwrap();
        }
        let left = |max| {
            super::evict(&root, max, |d| d.ends_with("served"));
            let mut names: Vec<_> = std::fs::read_dir(&root)
                .unwrap()
                .map(|d| d.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        assert_eq!(left(0).len(), 3, "no limit");
        assert_eq!(left(200), ["recent", "served"]);
        assert_eq!(left(50), ["served"], "a model in use stays");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
