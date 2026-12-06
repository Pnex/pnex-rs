//! OpenBao (or Vault) Transit as the master key provider (security.md
//! §9.8, D1104): the master key never leaves OpenBao, the server only asks
//! it to wrap and unwrap data keys.
//!
//! Settings (`settings.secrets.openbao`, env `PNEX_OPENBAO_*`): `addr`,
//! `transit_mount` (`transit`), `key` (`pnex`), `auth` (`kubernetes` or
//! `token`), `role` and `k8s_mount` for the Kubernetes auth, `token` for
//! the token auth (dev only), `cacert` (optional PEM file).
//!
//! Policy needed: `update` on `<mount>/encrypt/<key>` and
//! `<mount>/decrypt/<key>`, `read` on `<mount>/keys/<key>`.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use super::crypto::{KeyringError, SecretCryptoError};

/// Projected service account token of the pod (re-read at each login: it rotates).
const K8S_JWT: &str = "/var/run/secrets/kubernetes.io/serviceaccount/token";
const TIMEOUT: Duration = Duration::from_secs(5);
/// Longest key name: `openbao:<key>:v<N>` must fit `secret_data_keys.kek_id`.
const KEY_MAX: usize = 32;

#[derive(Clone, PartialEq, Eq)]
enum Auth {
    Token(String),
    Kubernetes { role: String, mount: String },
}

pub struct OpenBao {
    addr: String,
    mount: String,
    key: String,
    auth: Auth,
    cacert: Option<String>,
}

impl std::fmt::Debug for OpenBao {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the token.
        f.debug_struct("OpenBao")
            .field("addr", &self.addr)
            .field("mount", &self.mount)
            .field("key", &self.key)
            .finish()
    }
}

/// Login token shared by every keyring of the process, with its expiry.
static TOKEN: Mutex<Option<(String, Instant)>> = Mutex::const_new(None);
static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

fn setting(cfg: &Value, name: &str, default: &str) -> String {
    cfg.get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(default)
        .to_string()
}

impl OpenBao {
    /// Provider of `settings.secrets.openbao`.
    pub fn from_settings(cfg: &Value) -> Result<Self, KeyringError> {
        let addr = setting(cfg, "addr", "");
        if addr.is_empty() {
            return Err(KeyringError::OpenBao("addr is missing".into()));
        }
        let key = setting(cfg, "key", "pnex");
        if key.len() > KEY_MAX
            || !key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(KeyringError::OpenBao(format!(
                "key name `{key}` is invalid"
            )));
        }
        let auth = match setting(cfg, "auth", "kubernetes").as_str() {
            "kubernetes" => Auth::Kubernetes {
                role: setting(cfg, "role", "pnex-backend"),
                mount: setting(cfg, "k8s_mount", "kubernetes"),
            },
            "token" => {
                let token = setting(cfg, "token", "");
                if token.is_empty() {
                    return Err(KeyringError::OpenBao("token auth without a token".into()));
                }
                Auth::Token(token)
            }
            other => return Err(KeyringError::OpenBao(format!("unknown auth `{other}`"))),
        };
        Ok(Self {
            addr: addr.trim_end_matches('/').to_string(),
            mount: setting(cfg, "transit_mount", "transit"),
            key,
            auth,
            cacert: Some(setting(cfg, "cacert", "")).filter(|c| !c.is_empty()),
        })
    }

    /// `openbao:<key>`: prefix of every kek_id this provider stamps.
    pub fn id(&self) -> String {
        format!("openbao:{}", self.key)
    }

    /// kek_id of a wrap made with version `v` of the key.
    fn kek_id(&self, v: u64) -> String {
        format!("{}:v{v}", self.id())
    }

    /// True for a kek_id this provider can unwrap.
    pub fn owns(&self, kek_id: &str) -> bool {
        kek_id
            .strip_prefix(&self.id())
            .and_then(|rest| rest.strip_prefix(":v"))
            .is_some_and(|v| v.parse::<u64>().is_ok())
    }

    fn client(&self) -> Result<&'static reqwest::Client, SecretCryptoError> {
        if let Some(c) = CLIENT.get() {
            return Ok(c);
        }
        let mut builder = reqwest::Client::builder().timeout(TIMEOUT);
        if let Some(path) = &self.cacert {
            let pem = std::fs::read(path).map_err(|e| provider(format!("cacert: {e}")))?;
            let cert = reqwest::Certificate::from_pem(&pem)
                .map_err(|e| provider(format!("cacert: {e}")))?;
            builder = builder.add_root_certificate(cert);
        }
        let client = builder.build().map_err(|e| provider(e.to_string()))?;
        Ok(CLIENT.get_or_init(|| client))
    }

    async fn token(&self, fresh: bool) -> Result<String, SecretCryptoError> {
        let (role, mount) = match &self.auth {
            Auth::Token(t) => return Ok(t.clone()),
            Auth::Kubernetes { role, mount } => (role, mount),
        };
        let mut cached = TOKEN.lock().await;
        if let Some((token, until)) = cached.as_ref() {
            if !fresh && Instant::now() < *until {
                return Ok(token.clone());
            }
        }
        let jwt = std::fs::read_to_string(K8S_JWT)
            .map_err(|e| provider(format!("service account token: {e}")))?;
        let res = self
            .client()?
            .post(format!("{}/v1/auth/{mount}/login", self.addr))
            .json(&json!({ "role": role, "jwt": jwt.trim() }))
            .send()
            .await
            .map_err(|e| provider(format!("login: {e}")))?;
        if !res.status().is_success() {
            return Err(provider(format!("login: HTTP {}", res.status())));
        }
        let body: Value = res
            .json()
            .await
            .map_err(|e| provider(format!("login: {e}")))?;
        let token = body["auth"]["client_token"]
            .as_str()
            .ok_or_else(|| provider("login: no client_token".into()))?
            .to_string();
        // Log in again at two thirds of the lease, before it expires.
        let lease = body["auth"]["lease_duration"].as_u64().unwrap_or(300);
        *cached = Some((
            token.clone(),
            Instant::now() + Duration::from_secs(lease * 2 / 3),
        ));
        Ok(token)
    }

    /// One Transit call; a refused token logs in once more and retries.
    async fn call(&self, op: &str, body: Option<Value>) -> Result<Value, SecretCryptoError> {
        let url = format!("{}/v1/{}/{op}/{}", self.addr, self.mount, self.key);
        for fresh in [false, true] {
            let token = self.token(fresh).await?;
            let req = match &body {
                Some(b) => self.client()?.post(&url).json(b),
                None => self.client()?.get(&url),
            };
            let res = req
                .header("X-Vault-Token", token)
                .send()
                .await
                .map_err(|e| provider(format!("{op}: {e}")))?;
            let status = res.status();
            if status == reqwest::StatusCode::FORBIDDEN && !fresh {
                continue;
            }
            if status == reqwest::StatusCode::BAD_REQUEST && op == "decrypt" {
                // Wrong AAD or tampered ciphertext.
                return Err(SecretCryptoError::Auth);
            }
            if !status.is_success() {
                return Err(provider(format!("{op}: HTTP {status}")));
            }
            return res.json().await.map_err(|e| provider(format!("{op}: {e}")));
        }
        unreachable!("the second attempt always returns")
    }

    /// Latest version of the key: kek_id of new wraps.
    pub async fn wrap_id(&self) -> Result<String, SecretCryptoError> {
        let body = self.call("keys", None).await?;
        let v = body["data"]["latest_version"]
            .as_u64()
            .ok_or_else(|| provider("keys: no latest_version".into()))?;
        Ok(self.kek_id(v))
    }

    /// Wraps `plain` bound to `aad`: `(ciphertext, kek_id)`.
    pub async fn encrypt(
        &self,
        plain: &[u8],
        aad: &[u8],
    ) -> Result<(Vec<u8>, String), SecretCryptoError> {
        let body = self
            .call(
                "encrypt",
                Some(json!({ "plaintext": B64.encode(plain), "associated_data": B64.encode(aad) })),
            )
            .await?;
        let ct = body["data"]["ciphertext"]
            .as_str()
            .ok_or_else(|| provider("encrypt: no ciphertext".into()))?;
        let v = version_of(ct).ok_or_else(|| provider("encrypt: unexpected ciphertext".into()))?;
        Ok((ct.as_bytes().to_vec(), self.kek_id(v)))
    }

    pub async fn decrypt(&self, wrapped: &[u8], aad: &[u8]) -> Result<Vec<u8>, SecretCryptoError> {
        let ct = std::str::from_utf8(wrapped).map_err(|_| SecretCryptoError::Auth)?;
        let body = self
            .call(
                "decrypt",
                Some(json!({ "ciphertext": ct, "associated_data": B64.encode(aad) })),
            )
            .await?;
        let plain = body["data"]["plaintext"]
            .as_str()
            .ok_or_else(|| provider("decrypt: no plaintext".into()))?;
        B64.decode(plain).map_err(|_| SecretCryptoError::Auth)
    }
}

/// `N` of a Transit ciphertext `vault:vN:<b64>`.
fn version_of(ct: &str) -> Option<u64> {
    ct.strip_prefix("vault:v")?.split_once(':')?.0.parse().ok()
}

fn provider(msg: String) -> SecretCryptoError {
    SecretCryptoError::Provider(msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bao(addr: &str) -> OpenBao {
        OpenBao::from_settings(&json!({ "addr": addr, "auth": "token", "token": "t" })).unwrap()
    }

    #[test]
    fn settings_ids_and_ciphertext_versions() {
        let b = bao("http://bao:8200/");
        assert_eq!(b.addr, "http://bao:8200");
        assert_eq!(b.id(), "openbao:pnex");
        assert!(b.owns("openbao:pnex:v3"));
        assert!(!b.owns("openbao:pnexx:v3") && !b.owns("openbao:pnex:vx") && !b.owns("dev"));
        assert_eq!(version_of("vault:v12:abc="), Some(12));
        assert_eq!(version_of("vault:x:abc"), None);
        assert!(!format!("{b:?}").contains("\"t\""), "no token in Debug");
        assert!(OpenBao::from_settings(&json!({})).is_err());
        assert!(OpenBao::from_settings(&json!({ "addr": "x", "auth": "token" })).is_err());
        assert!(OpenBao::from_settings(&json!({ "addr": "x", "key": "a/b" })).is_err());
    }

    /// A Transit stand-in: the "ciphertext" carries the plaintext and the
    /// AAD, so decrypt can check the AAD binding.
    async fn fake_transit() -> String {
        use axum::{routing::get, routing::post, Json, Router};
        async fn encrypt(Json(b): Json<Value>) -> Json<Value> {
            let ct = format!(
                "vault:v2:{}.{}",
                b["plaintext"].as_str().unwrap(),
                b["associated_data"].as_str().unwrap()
            );
            Json(json!({ "data": { "ciphertext": ct } }))
        }
        async fn decrypt(Json(b): Json<Value>) -> Result<Json<Value>, axum::http::StatusCode> {
            let ct = b["ciphertext"].as_str().unwrap();
            let (plain, aad) = ct.trim_start_matches("vault:v2:").split_once('.').unwrap();
            if aad != b["associated_data"].as_str().unwrap() {
                return Err(axum::http::StatusCode::BAD_REQUEST);
            }
            Ok(Json(json!({ "data": { "plaintext": plain } })))
        }
        let app = Router::new()
            .route("/v1/transit/encrypt/pnex", post(encrypt))
            .route("/v1/transit/decrypt/pnex", post(decrypt))
            .route(
                "/v1/transit/keys/pnex",
                get(|| async { Json(json!({ "data": { "latest_version": 2 } })) }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn wraps_through_transit_bound_to_the_aad() {
        let b = bao(&fake_transit().await);
        assert_eq!(b.wrap_id().await.unwrap(), "openbao:pnex:v2");
        let (wrapped, kek_id) = b.encrypt(b"data key", b"aad-1").await.unwrap();
        assert_eq!(kek_id, "openbao:pnex:v2");
        assert_eq!(b.decrypt(&wrapped, b"aad-1").await.unwrap(), b"data key");
        assert_eq!(
            b.decrypt(&wrapped, b"aad-2").await,
            Err(SecretCryptoError::Auth),
            "a wrap moved to another owner fails"
        );
    }

    /// Against a real OpenBao with transit and key `pnex` (aes256-gcm96):
    /// `PNEX_TEST_OPENBAO_ADDR=… PNEX_TEST_OPENBAO_TOKEN=… cargo test -p
    /// pnex-backend --lib openbao -- --ignored`. The token must also rotate.
    #[tokio::test]
    #[ignore = "needs a running OpenBao"]
    async fn real_openbao_wraps_and_follows_rotation() {
        let addr = std::env::var("PNEX_TEST_OPENBAO_ADDR").unwrap();
        let token = std::env::var("PNEX_TEST_OPENBAO_TOKEN").unwrap();
        let b = OpenBao::from_settings(&json!({ "addr": addr, "auth": "token", "token": token }))
            .unwrap();
        let before = b.wrap_id().await.unwrap();
        let (wrapped, kek_id) = b.encrypt(b"data key", b"aad-1").await.unwrap();
        assert_eq!(kek_id, before);
        assert_eq!(b.decrypt(&wrapped, b"aad-1").await.unwrap(), b"data key");
        assert_eq!(
            b.decrypt(&wrapped, b"aad-2").await,
            Err(SecretCryptoError::Auth)
        );
        let res = b
            .client()
            .unwrap()
            .post(format!("{addr}/v1/transit/keys/pnex/rotate"))
            .header("X-Vault-Token", &token)
            .send()
            .await
            .unwrap();
        assert!(res.status().is_success());
        let after = b.wrap_id().await.unwrap();
        assert_ne!(after, before, "a rotation is a new kek_id");
        assert!(b.owns(&before) && b.owns(&after));
        assert_eq!(
            b.decrypt(&wrapped, b"aad-1").await.unwrap(),
            b"data key",
            "old versions still unwrap until the rekey"
        );
    }
}
