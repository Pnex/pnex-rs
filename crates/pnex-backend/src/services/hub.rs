//! The hub of kits (hub.md §3.7, §3.8, D1517–D1520): a Git repository whose `kits/`
//! a platform admin points to, or none. It is read only when someone asks for the
//! catalogue, within a short time and size, and kept a few minutes: a hub that is
//! off or does not answer changes nothing else in PNeX. An org adds its own taps, read the
//! same way, and turns the hub of the platform off for itself (§3.6, D1588). Each kit's
//! signature is checked with the key of its tap, never with a server outside (§3.11, D1587).

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use pnex_core::kits::KitSignature;
use pnex_manifests::kit::{self, Kit};
use pnex_manifests::{documents, Doc};
use sea_orm::{ConnectionTrait, DatabaseBackend, DbErr, Statement};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::connectors::RestTarget;
use super::pipeline_engine::git;
use super::secrets::{self, Keyring};

/// The public hub, when the deployment says nothing.
pub const PUBLIC: &str = "https://github.com/Pnex/hub";
/// Deployment default: a URL, or empty for no hub (a sovereign install).
pub const ENV: &str = "PNEX_HUB_URL";
const KEY: &str = "hub";
/// The name of its token in the platform's vault.
pub const TOKEN: &str = "hub-token";
/// The whole read, retries included: past it the page says the hub does not answer.
const TIME: Duration = Duration::from_secs(10);
const BUNDLE_MAX: u64 = 64 * 1024 * 1024;
const FILES_MAX: u64 = 16 * 1024 * 1024;
const FRESH: Duration = Duration::from_secs(300);
const FAILED_FRESH: Duration = Duration::from_secs(60);
const FOLDER: &str = "kits/";
/// The tap that is the hub of the platform, in every org.
pub const HUB_TAP: &str = "hub";
/// The tap of a kit installed from a folder: no org may name a tap so (D1599).
pub const FOLDER_TAP: &str = "folder";
/// Most taps of one org.
pub const TAPS_MAX: usize = 10;

#[derive(Debug, Default, Serialize, Deserialize)]
struct Stored {
    url: Option<String>,
    token: Option<Uuid>,
    #[serde(default)]
    public_key: Option<String>,
}

/// Where the hub is read, and from which setting.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    /// `None`: the hub is off.
    pub url: Option<String>,
    /// Set on the System page, rather than the deployment default.
    pub set: bool,
    pub token: Option<Uuid>,
    pub public_key: Option<String>,
}

fn stmt(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DatabaseBackend::Postgres, sql, values)
}

/// The deployment default: `PNEX_HUB_URL`, empty for none, unset for the public hub.
fn default_url(env: Option<String>) -> Option<String> {
    match env {
        None => Some(PUBLIC.to_string()),
        Some(v) if v.trim().is_empty() => None,
        Some(v) => Some(v.trim().to_string()),
    }
}

pub async fn source<C: ConnectionTrait>(db: &C) -> Result<Source, DbErr> {
    let row = db
        .query_one_raw(stmt(
            "SELECT value FROM system_settings WHERE key = $1",
            vec![KEY.into()],
        ))
        .await?;
    let stored = row
        .and_then(|r| r.try_get::<String>("", "value").ok())
        .and_then(|v| serde_json::from_str::<Stored>(&v).ok());
    Ok(match stored {
        Some(s) => Source {
            url: s.url,
            set: true,
            token: s.token,
            public_key: s.public_key,
        },
        None => Source {
            url: default_url(std::env::var(ENV).ok()),
            set: false,
            token: None,
            public_key: None,
        },
    })
}

/// A URL a platform admin may give: HTTPS, with the path of a repository.
pub fn valid_url(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host_str().is_some()
            && !u.path().trim_matches('/').is_empty()
            && u.username().is_empty()
            && u.password().is_none()
    })
}

/// What becomes of the token.
pub enum TokenChange {
    Keep,
    Remove,
    Set(String),
}

#[derive(Debug)]
pub enum SetError {
    Url,
    Key,
    Vault(secrets::store::StoreError),
}

impl From<DbErr> for SetError {
    fn from(e: DbErr) -> Self {
        Self::Vault(e.into())
    }
}

/// Saves the source (`url: None` turns the hub off) and forgets what was read.
pub async fn set<C: ConnectionTrait>(
    db: &C,
    ring: &Keyring,
    user_id: i64,
    url: Option<&str>,
    token: TokenChange,
    public_key: Option<&str>,
) -> Result<(), SetError> {
    let url = url.map(str::trim).filter(|u| !u.is_empty());
    if url.is_some_and(|u| !valid_url(u)) {
        return Err(SetError::Url);
    }
    let was = source(db).await?;
    let public_key = match public_key.map(str::trim) {
        None => was.public_key,
        Some("") => None,
        Some(k) if valid_key(k) => Some(k.to_string()),
        Some(_) => return Err(SetError::Key),
    };
    let held = was.token;
    let writer = secrets::store::Writer {
        org_id: None,
        user_id: Some(user_id),
    };
    let store = secrets::store::create;
    let token = match (token, held) {
        (TokenChange::Keep, held) => held,
        (TokenChange::Remove, None) => None,
        (TokenChange::Remove, Some(id)) => {
            secrets::store::delete(db, None, id)
                .await
                .map_err(SetError::Vault)?;
            None
        }
        (TokenChange::Set(v), Some(id)) => Some(
            secrets::store::update(db, ring, writer, id, TOKEN, None, Some(&v))
                .await
                .map_err(SetError::Vault)?
                .id,
        ),
        (TokenChange::Set(v), None) => Some(
            store(db, ring, writer, TOKEN, None, &v)
                .await
                .map_err(SetError::Vault)?
                .id,
        ),
    };
    let value = serde_json::to_string(&Stored {
        url: url.map(str::to_string),
        token,
        public_key,
    })
    .expect("plain fields");
    db.execute_raw(stmt(
        "INSERT INTO system_settings (key, value, updated_by) VALUES ($1, $2, $3) \
         ON CONFLICT (key) DO UPDATE SET value = $2, updated_by = $3, updated_at = now()",
        vec![KEY.into(), value.into(), user_id.into()],
    ))
    .await?;
    CACHE.lock().expect("cache lock").clear();
    Ok(())
}

/// A kit of the hub, checked as `pnex kit check` does.
#[derive(Debug, Clone)]
pub struct HubKit {
    pub kit: Kit,
    pub readme: String,
    /// Each manifest with the file it comes from.
    pub docs: Vec<(String, Doc)>,
    /// What its tap signs (D1587).
    pub digest: String,
    /// The content of its `kit.sig`, if any.
    pub sig: Option<String>,
}

/// A PEM public key a tap may hold: ECDSA P-256, as `cosign generate-key-pair` writes it.
pub fn valid_key(pem: &str) -> bool {
    spki(pem).is_some_and(|der| {
        aws_lc_rs::signature::ParsedPublicKey::new(
            &aws_lc_rs::signature::ECDSA_P256_SHA256_ASN1,
            der,
        )
        .is_ok()
    })
}

fn spki(pem: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let body = pem
        .trim()
        .strip_prefix("-----BEGIN PUBLIC KEY-----")?
        .strip_suffix("-----END PUBLIC KEY-----")?;
    let b64: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD.decode(b64).ok()
}

/// The signature of a kit for the key of its tap: `cosign sign-blob` writes the base64 of an
/// ASN.1 ECDSA signature over the digest.
pub fn signature(k: &HubKit, public_key: Option<&str>) -> KitSignature {
    use base64::Engine;
    let (Some(pem), Some(sig)) = (public_key, &k.sig) else {
        return KitSignature::Unsigned;
    };
    let sig = base64::engine::general_purpose::STANDARD.decode(sig.trim());
    let key = spki(pem).and_then(|der| {
        aws_lc_rs::signature::ParsedPublicKey::new(
            &aws_lc_rs::signature::ECDSA_P256_SHA256_ASN1,
            der,
        )
        .ok()
    });
    match (key, sig) {
        (Some(key), Ok(sig)) if key.verify_sig(k.digest.as_bytes(), &sig).is_ok() => {
            KitSignature::Verified
        }
        _ => KitSignature::Invalid,
    }
}

/// What one read of the hub gave.
#[derive(Debug, Clone)]
pub struct Catalogue {
    pub url: String,
    /// The commit read: what an install records instead of a checksum (D1517).
    pub commit: String,
    pub kits: Vec<HubKit>,
    /// A folder of `kits/` that is no kit, and why: shown, never installed.
    pub refused: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ReadError {
    /// No hub is set.
    Off,
    /// The hub did not answer, or answered something unreadable: the reason is in the log.
    Unreachable,
    /// The org has no tap of that name.
    NoTap,
}

/// A tap of an org: the hub of the platform (`hub`), or one the org added (D1588).
#[derive(Debug, Clone, PartialEq)]
pub struct Tap {
    pub name: String,
    /// `None` for `hub` when the platform turned it off.
    pub url: Option<String>,
    pub token: Option<Uuid>,
    pub public_key: Option<String>,
    pub enabled: bool,
}

impl Tap {
    pub fn builtin(&self) -> bool {
        self.name == HUB_TAP
    }
}

/// A tap name: what a folder of a hub may be called, `hub` aside.
pub fn valid_tap_name(name: &str) -> bool {
    (1..=40).contains(&name.len())
        && name != HUB_TAP
        && name != FOLDER_TAP
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
}

/// The taps of the org, `hub` first.
pub async fn taps<C: ConnectionTrait>(db: &C, org_id: i64) -> Result<Vec<Tap>, DbErr> {
    let src = source(db).await?;
    let rows = db
        .query_all_raw(stmt(
            "SELECT name, url, token_id, public_key, enabled FROM kit_taps \
             WHERE org_id = $1 ORDER BY name",
            vec![org_id.into()],
        ))
        .await?;
    let mut hub = Tap {
        name: HUB_TAP.into(),
        url: src.url,
        token: src.token,
        public_key: src.public_key,
        enabled: true,
    };
    let mut out = Vec::new();
    for r in rows {
        let name: String = r.try_get("", "name")?;
        let enabled: bool = r.try_get("", "enabled")?;
        if name == HUB_TAP {
            hub.enabled = enabled;
            continue;
        }
        out.push(Tap {
            name,
            url: r.try_get("", "url")?,
            token: r.try_get("", "token_id")?,
            public_key: r.try_get("", "public_key")?,
            enabled,
        });
    }
    out.insert(0, hub);
    Ok(out)
}

#[derive(Debug)]
pub enum TapError {
    Name,
    Url,
    Key,
    /// The org has a tap of that name already.
    Taken,
    /// The org has no tap of that name.
    None,
    /// The org holds `TAPS_MAX` taps.
    Full,
    Vault(secrets::store::StoreError),
}

impl From<DbErr> for TapError {
    fn from(e: DbErr) -> Self {
        Self::Vault(e.into())
    }
}

/// A change of a tap; `None` keeps. `public_key: Some("")` removes the key.
#[derive(Default)]
pub struct TapChange<'a> {
    pub url: Option<&'a str>,
    pub token: Option<TokenChange>,
    pub public_key: Option<&'a str>,
    pub enabled: Option<bool>,
}

fn tap_key(k: Option<&str>) -> Result<Option<String>, TapError> {
    match k.map(str::trim) {
        None | Some("") => Ok(None),
        Some(k) if valid_key(k) => Ok(Some(k.to_string())),
        Some(_) => Err(TapError::Key),
    }
}

/// The name of a tap's token in the org's vault.
fn token_name(tap: &str) -> String {
    format!("kit-tap-{tap}")
}

/// Adds a tap to the org (D1588).
pub async fn add_tap<C: ConnectionTrait>(
    db: &C,
    ring: &Keyring,
    org_id: i64,
    user_id: i64,
    name: &str,
    url: &str,
    token: Option<&str>,
    public_key: Option<&str>,
) -> Result<(), TapError> {
    if !valid_tap_name(name) {
        return Err(TapError::Name);
    }
    let url = url.trim();
    if !valid_url(url) {
        return Err(TapError::Url);
    }
    let public_key = tap_key(public_key)?;
    let held = taps(db, org_id).await?;
    if held.iter().any(|t| t.name == name) {
        return Err(TapError::Taken);
    }
    if held.len() > TAPS_MAX {
        return Err(TapError::Full);
    }
    let writer = secrets::store::Writer {
        org_id: Some(org_id),
        user_id: Some(user_id),
    };
    let token = match token.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => Some(
            secrets::store::create(db, ring, writer, &token_name(name), None, t)
                .await
                .map_err(TapError::Vault)?
                .id,
        ),
        None => None,
    };
    db.execute_raw(stmt(
        "INSERT INTO kit_taps (org_id, name, url, token_id, public_key, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6)",
        vec![
            org_id.into(),
            name.into(),
            url.into(),
            token.into(),
            public_key.into(),
            user_id.into(),
        ],
    ))
    .await?;
    Ok(())
}

/// Changes a tap. Of `hub`, only `enabled` changes: its source is the platform's.
pub async fn change_tap<C: ConnectionTrait>(
    db: &C,
    ring: &Keyring,
    org_id: i64,
    user_id: i64,
    name: &str,
    change: TapChange<'_>,
) -> Result<(), TapError> {
    if name == HUB_TAP {
        if let Some(on) = change.enabled {
            db.execute_raw(stmt(
                "INSERT INTO kit_taps (org_id, name, enabled, created_by) VALUES ($1, $2, $3, $4) \
                 ON CONFLICT (org_id, name) DO UPDATE SET enabled = $3",
                vec![org_id.into(), HUB_TAP.into(), on.into(), user_id.into()],
            ))
            .await?;
        }
        return Ok(());
    }
    let tap = taps(db, org_id)
        .await?
        .into_iter()
        .find(|t| t.name == name)
        .ok_or(TapError::None)?;
    let url = match change.url.map(str::trim) {
        None => tap.url.unwrap_or_default(),
        Some(u) if valid_url(u) => u.to_string(),
        Some(_) => return Err(TapError::Url),
    };
    let public_key = match change.public_key {
        None => tap.public_key,
        k => tap_key(k)?,
    };
    let writer = secrets::store::Writer {
        org_id: Some(org_id),
        user_id: Some(user_id),
    };
    let token = match (change.token.unwrap_or(TokenChange::Keep), tap.token) {
        (TokenChange::Keep, held) => held,
        (TokenChange::Remove, None) => None,
        (TokenChange::Remove, Some(id)) => {
            secrets::store::delete(db, Some(org_id), id)
                .await
                .map_err(TapError::Vault)?;
            None
        }
        (TokenChange::Set(v), Some(id)) => Some(
            secrets::store::update(db, ring, writer, id, &token_name(name), None, Some(&v))
                .await
                .map_err(TapError::Vault)?
                .id,
        ),
        (TokenChange::Set(v), None) => Some(
            secrets::store::create(db, ring, writer, &token_name(name), None, &v)
                .await
                .map_err(TapError::Vault)?
                .id,
        ),
    };
    db.execute_raw(stmt(
        "UPDATE kit_taps SET url = $3, token_id = $4, public_key = $5, enabled = $6 \
         WHERE org_id = $1 AND name = $2",
        vec![
            org_id.into(),
            name.into(),
            url.into(),
            token.into(),
            public_key.into(),
            change.enabled.unwrap_or(tap.enabled).into(),
        ],
    ))
    .await?;
    Ok(())
}

/// Removes a tap and its token. `hub` is turned off, never removed.
pub async fn remove_tap<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    name: &str,
) -> Result<(), TapError> {
    if name == HUB_TAP {
        return Err(TapError::Name);
    }
    let tap = taps(db, org_id)
        .await?
        .into_iter()
        .find(|t| t.name == name)
        .ok_or(TapError::None)?;
    if let Some(id) = tap.token {
        secrets::store::delete(db, Some(org_id), id)
            .await
            .map_err(TapError::Vault)?;
    }
    db.execute_raw(stmt(
        "DELETE FROM kit_taps WHERE org_id = $1 AND name = $2",
        vec![org_id.into(), name.into()],
    ))
    .await?;
    Ok(())
}

/// Keyed by address and token: two orgs that read one address with their own tokens never
/// share what they read.
type Cached = (Instant, Result<Arc<Catalogue>, ReadError>);
static CACHE: LazyLock<Mutex<HashMap<(String, Option<Uuid>), Cached>>> =
    LazyLock::new(Default::default);

/// The kits of a tap of the org, read again past a few minutes, with the tap.
pub async fn catalogue<C: ConnectionTrait>(
    db: &C,
    ring: &Keyring,
    org_id: i64,
    tap: &str,
) -> Result<(Arc<Catalogue>, Tap), ReadError> {
    let all = taps(db, org_id).await.map_err(|e| {
        tracing::error!("hub taps: {e}");
        ReadError::Unreachable
    })?;
    let tap = all
        .into_iter()
        .find(|t| t.name == tap)
        .ok_or(ReadError::NoTap)?;
    if !tap.enabled {
        return Err(ReadError::Off);
    }
    let url = tap.url.clone().ok_or(ReadError::Off)?;
    let key = (url.clone(), tap.token);
    if let Some((at, held)) = CACHE.lock().expect("cache lock").get(&key) {
        let fresh = if held.is_ok() { FRESH } else { FAILED_FRESH };
        if at.elapsed() < fresh {
            return held.clone().map(|c| (c, tap));
        }
    }
    // The token of `hub` is in the vault of the platform, that of a tap in the org's.
    let vault = (!tap.builtin()).then_some(org_id);
    let token = match tap.token {
        Some(id) => match secrets::store::reveal(db, ring, vault, id).await {
            Ok(t) => Some(t),
            Err(e) => {
                tracing::error!("hub token: {e:?}");
                return Err(ReadError::Unreachable);
            }
        },
        None => None,
    };
    let read = match tokio::time::timeout(TIME, fetch(&url, token)).await {
        Ok(Ok(c)) => Ok(Arc::new(c)),
        Ok(Err(why)) => {
            tracing::warn!(url, "hub not read: {why}");
            Err(ReadError::Unreachable)
        }
        Err(_) => {
            tracing::warn!(url, "hub not read within {}s", TIME.as_secs());
            Err(ReadError::Unreachable)
        }
    };
    CACHE
        .lock()
        .expect("cache lock")
        .insert(key, (Instant::now(), read.clone()));
    read.map(|c| (c, tap))
}

async fn fetch(url: &str, token: Option<String>) -> Result<Catalogue, String> {
    let (mut target, path) = RestTarget::git_url(url, token).map_err(|c| c.to_string())?;
    let bundle = git::last_commit(&mut target, &path, BUNDLE_MAX)
        .await
        .map_err(|f| format!("{} {}", f.code, f.args))?;
    let (commit, files) = tokio::task::spawn_blocking(move || {
        pnex_pipeline_read::files_under(bundle, FOLDER, FILES_MAX)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|f| format!("{} {}", f.code, f.args))?;
    Ok(parse(url, commit, files))
}

/// Groups the files of `kits/` by kit and checks each one.
fn parse(url: &str, commit: String, files: Vec<(String, Vec<u8>)>) -> Catalogue {
    let mut by: BTreeMap<String, Vec<(String, Vec<u8>)>> = BTreeMap::new();
    for (path, bytes) in files {
        let Some((name, rest)) = path.strip_prefix(FOLDER).and_then(|p| p.split_once('/')) else {
            continue;
        };
        by.entry(name.to_string())
            .or_default()
            .push((rest.to_string(), bytes));
    }
    let (mut kits, mut refused) = (Vec::new(), Vec::new());
    for (name, files) in by {
        match one(&name, files) {
            Ok(k) => kits.push(k),
            Err(e) => refused.push((name, format!("{e:#}"))),
        }
    }
    Catalogue {
        url: url.to_string(),
        commit,
        kits,
        refused,
    }
}

fn one(name: &str, files: Vec<(String, Vec<u8>)>) -> anyhow::Result<HubKit> {
    let contract = super::manifests::contract();
    let text = |b: Vec<u8>| String::from_utf8(b).map_err(|_| anyhow::anyhow!("not UTF-8"));
    let digest = kit::digest(&files);
    let (mut head, mut readme, mut docs, mut sig) = (None, String::new(), Vec::new(), None);
    for (file, bytes) in files {
        if file == kit::SIGNATURE {
            sig = String::from_utf8(bytes).ok();
            continue;
        }
        let yaml = file.ends_with(".yaml") || file.ends_with(".yml");
        if file == kit::FILE {
            head = Some(kit::read(&text(bytes)?)?);
        } else if file == kit::README {
            readme = text(bytes)?;
        } else if file.starts_with(&format!("{}/", kit::OBJECTS)) && yaml {
            let found =
                documents(contract, &text(bytes)?).map_err(|e| anyhow::anyhow!("{file}: {e:#}"))?;
            docs.extend(found.into_iter().map(|d| (file.clone(), d)));
        }
    }
    let kit = head.ok_or_else(|| anyhow::anyhow!("no {}", kit::FILE))?;
    anyhow::ensure!(
        kit.metadata.name == name,
        "the folder is {name}, metadata.name is {}",
        kit.metadata.name
    );
    kit::check(contract, &kit, &docs)?;
    docs.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(HubKit {
        kit,
        readme,
        docs,
        digest,
        sig,
    })
}

/// A kit sent as its files by `pnex kit install`, checked as a kit of a tap (D1599).
pub fn folder(files: Vec<(String, Vec<u8>)>) -> anyhow::Result<HubKit> {
    let total: u64 = files.iter().map(|(_, b)| b.len() as u64).sum();
    anyhow::ensure!(
        total <= FILES_MAX,
        "the kit holds more than {} MiB",
        FILES_MAX >> 20
    );
    let (_, head) = files
        .iter()
        .find(|(p, _)| p == kit::FILE)
        .ok_or_else(|| anyhow::anyhow!("no {}", kit::FILE))?;
    let name = kit::read(std::str::from_utf8(head)?)?.metadata.name;
    one(&name, files)
}

/// For the tests of the routes: puts what a read of `url` would give in the cache,
/// from files of `kits/` as a commit holds them.
#[doc(hidden)]
pub fn hold(url: &str, commit: &str, files: Vec<(String, Vec<u8>)>) {
    let c = parse(url, commit.to_string(), files);
    CACHE
        .lock()
        .expect("cache lock")
        .insert((url.to_string(), None), (Instant::now(), Ok(Arc::new(c))));
}

/// Records an install and what it wrote (D1518).
/// What an install chose and wrote (D1537), so that an update reuses the choices and
/// tells what the org changed since.
pub struct Chosen {
    pub version: String,
    pub binds: BTreeMap<String, String>,
    pub sets: BTreeMap<String, serde_json::Value>,
    /// The manifests as rendered and applied, objects named by name.
    pub written: Vec<Doc>,
}

pub async fn record<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    user_id: i64,
    c: &Catalogue,
    tap: &str,
    k: &HubKit,
    chose: (
        &BTreeMap<String, String>,
        &BTreeMap<String, serde_json::Value>,
    ),
    written: &[(String, Doc)],
) -> Result<i64, DbErr> {
    let objects: Vec<serde_json::Value> = k
        .docs
        .iter()
        .map(|(_, d)| serde_json::json!({ "kind": d.kind, "name": d.metadata.name }))
        .collect();
    let written: Vec<serde_json::Value> = written
        .iter()
        .map(|(_, d)| {
            serde_json::json!({
                "apiVersion": d.api_version,
                "kind": d.kind,
                "metadata": { "name": d.metadata.name },
                "spec": d.spec,
            })
        })
        .collect();
    let row = db
        .query_one_raw(stmt(
            "INSERT INTO kit_installs \
               (org_id, kit, version, source, commit_id, installed_by, objects, binds, sets, written, tap) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) RETURNING id",
            vec![
                org_id.into(),
                k.kit.metadata.name.clone().into(),
                k.kit.spec.version.to_string().into(),
                c.url.clone().into(),
                c.commit.clone().into(),
                user_id.into(),
                serde_json::Value::Array(objects).into(),
                serde_json::to_value(chose.0).unwrap_or_default().into(),
                serde_json::to_value(chose.1).unwrap_or_default().into(),
                serde_json::Value::Array(written).into(),
                tap.into(),
            ],
        ))
        .await?
        .ok_or_else(|| DbErr::RecordNotInserted)?;
    row.try_get("", "id")
}

/// The last install of `kit` in the org, if any.
pub async fn last_install<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    tap: &str,
    kit: &str,
) -> Result<Option<Chosen>, DbErr> {
    let row = db
        .query_one_raw(stmt(
            "SELECT version, binds, sets, written FROM kit_installs \
             WHERE org_id = $1 AND tap = $2 AND kit = $3 \
             ORDER BY installed_at DESC, id DESC LIMIT 1",
            vec![org_id.into(), tap.into(), kit.into()],
        ))
        .await?;
    let Some(r) = row else { return Ok(None) };
    let get = |c: &str| -> Result<serde_json::Value, DbErr> { r.try_get("", c) };
    Ok(Some(Chosen {
        version: r.try_get("", "version")?,
        binds: serde_json::from_value(get("binds")?).unwrap_or_default(),
        sets: serde_json::from_value(get("sets")?).unwrap_or_default(),
        written: serde_json::from_value(get("written")?).unwrap_or_default(),
    }))
}

/// The installs of the org, newest first.
pub async fn installs<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
) -> Result<Vec<pnex_core::kits::KitInstall>, DbErr> {
    let rows = db
        .query_all_raw(stmt(
            "SELECT i.id, i.kit, i.version, i.source, i.tap, i.commit_id, i.installed_by, \
                    u.full_name AS by_name, i.installed_at, i.objects \
             FROM kit_installs i LEFT JOIN users u ON u.id = i.installed_by \
             WHERE i.org_id = $1 ORDER BY i.installed_at DESC, i.id DESC",
            vec![org_id.into()],
        ))
        .await?;
    let mut out = Vec::new();
    for r in rows {
        let at: chrono::DateTime<chrono::FixedOffset> = r.try_get("", "installed_at")?;
        let objects: serde_json::Value = r.try_get("", "objects")?;
        out.push(pnex_core::kits::KitInstall {
            id: r.try_get("", "id")?,
            kit: r.try_get("", "kit")?,
            version: r.try_get("", "version")?,
            source: r.try_get("", "source")?,
            tap: r.try_get("", "tap")?,
            commit: r.try_get("", "commit_id")?,
            installed_by: r.try_get("", "installed_by")?,
            installed_by_name: r.try_get("", "by_name")?,
            installed_at: at.to_rfc3339(),
            objects: serde_json::from_value(objects).unwrap_or_default(),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_deployment_may_turn_the_hub_off() {
        assert_eq!(default_url(None).as_deref(), Some(PUBLIC));
        assert_eq!(default_url(Some(" ".into())), None);
        assert_eq!(
            default_url(Some("https://git.example.com/ops/hub".into())).as_deref(),
            Some("https://git.example.com/ops/hub")
        );
        assert!(valid_url("https://git.example.com/ops/hub.git"));
        for wrong in [
            "http://git.example.com/ops/hub",
            "https://git.example.com/",
            "https://me:pw@git.example.com/ops/hub",
            "hub",
        ] {
            assert!(!valid_url(wrong), "{wrong}");
        }
    }

    #[test]
    fn each_folder_of_kits_is_one_kit_or_says_why_not() {
        let kit = |name: &str| {
            format!(
                "apiVersion: pnex.io/v1\nkind: Kit\nmetadata: {{ name: {name} }}\nspec: {{ version: 1.0.0, pnex: '*' }}\n"
            )
        };
        let rule = "apiVersion: pnex.io/v1\nkind: Rule\nmetadata: { name: Cold room too warm }\nspec: { enabled: true }\n";
        let files = vec![
            (
                "kits/cold-room/kit.yaml".into(),
                kit("cold-room").into_bytes(),
            ),
            ("kits/cold-room/README.md".into(), b"Cold room".to_vec()),
            (
                "kits/cold-room/objects/rule.yaml".into(),
                rule.as_bytes().to_vec(),
            ),
            (
                "kits/cold-room/objects/notes.txt".into(),
                b"skipped".to_vec(),
            ),
            ("kits/wrong/kit.yaml".into(), kit("other").into_bytes()),
            ("kits/empty/README.md".into(), b"no kit".to_vec()),
        ];
        let c = parse(PUBLIC, "abc".into(), files);
        assert_eq!(c.kits.len(), 1);
        assert_eq!(c.kits[0].kit.metadata.name, "cold-room");
        assert_eq!(c.kits[0].readme, "Cold room");
        assert_eq!(c.kits[0].docs.len(), 1);
        let why: Vec<_> = c.refused.iter().map(|(n, w)| format!("{n}: {w}")).collect();
        assert_eq!(why.len(), 2, "{why:?}");
        assert!(why[0].starts_with("empty: no kit.yaml"), "{why:?}");
        assert!(why[1].contains("metadata.name is other"), "{why:?}");
    }

    /// Reads the public hub over the network: `cargo test -p pnex-backend --lib hub:: -- --ignored`.
    #[tokio::test]
    #[ignore = "reads github.com"]
    async fn the_public_hub_is_read_from_its_last_commit() {
        let c = fetch(PUBLIC, None).await.unwrap();
        assert_eq!(c.commit.len(), 40, "{c:?}");
        assert!(c.refused.is_empty(), "{:?}", c.refused);
    }
}
