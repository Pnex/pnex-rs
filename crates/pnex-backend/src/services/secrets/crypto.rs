//! At-rest encryption of org secrets (security.md D112, §9.8).
//!
//! Envelope encryption (D1103): a value is sealed with AES-256-GCM under
//! the data key (DEK) of its owner, an org or the platform. The DEK is
//! random, stored wrapped by the master key (KEK) in `secret_data_keys`
//! (see [`super::dek`]). The AAD binds a ciphertext to its owner and to its
//! row: a row copied onto another org or another secret fails to open.
//!
//! The local KEK is the keyring (`settings.secrets.keys`, env
//! `PNEX_SECRETS_KEYS` in production): `"k2:<b64>,k1:<b64>"` — the first key
//! wraps new DEKs, the others only unwrap (rotation, §9.7). With
//! `settings.secrets.kek = "openbao"`, OpenBao Transit wraps every new DEK
//! and the local keys, if any, only unwrap (migration by the rekey).

use aws_lc_rs::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use loco_rs::config::Config;
use sea_orm::ConnectionTrait;
use uuid::Uuid;

/// Nonce length of AES-256-GCM.
pub const NONCE_LEN: usize = 12;
/// AAD domains (bumped if an AAD layout ever changes).
const VALUE_DOMAIN: &[u8] = b"pnex-secret-v2";
const DEK_DOMAIN: &[u8] = b"pnex-dek-v1";
/// Longest accepted key id (stored in `secret_data_keys.kek_id`).
const KEY_ID_MAX: usize = 32;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum KeyringError {
    #[error(
        "secrets keyring is not configured (settings.secrets.keys / PNEX_SECRETS_KEYS): \
         refusing to start"
    )]
    Missing,
    #[error("secrets keyring entry #{0} is not `<id>:<base64 32-byte key>`")]
    Malformed(usize),
    #[error("secrets keyring key id `{0}` is invalid (1-32 chars of [A-Za-z0-9_-])")]
    BadId(String),
    #[error("secrets keyring key `{0}` is not 32 bytes of standard base64")]
    BadKey(String),
    #[error("secrets keyring key id `{0}` appears twice")]
    Duplicate(String),
    #[error("secrets master key provider `openbao`: {0}")]
    OpenBao(String),
    #[error("secrets master key provider `{0}` is unknown (local or openbao)")]
    UnknownProvider(String),
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SecretCryptoError {
    /// The row (or its data key) was sealed with a key that is no longer
    /// in the keyring.
    #[error("secret was encrypted with unknown key `{0}`")]
    UnknownKey(String),
    /// The row names a data key that does not exist for its owner.
    #[error("secret data key is missing")]
    UnknownDataKey,
    #[error("secret nonce has an invalid length")]
    BadNonce,
    /// Wrong key, tampered ciphertext, or AAD mismatch (row moved).
    #[error("secret failed authentication")]
    Auth,
    #[error("secret plaintext is not valid UTF-8")]
    NotUtf8,
    #[error("secret data key storage failed: {0}")]
    Db(String),
    /// The master key provider is unreachable or refused the call.
    #[error("secrets master key provider failed: {0}")]
    Provider(String),
}

impl From<sea_orm::DbErr> for SecretCryptoError {
    fn from(e: sea_orm::DbErr) -> Self {
        Self::Db(e.to_string())
    }
}

/// One encrypted value, as stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sealed {
    pub ciphertext: Vec<u8>,
    pub nonce: Vec<u8>,
    /// Data key of the owner (D1103).
    pub dek_id: Uuid,
}

pub struct Keyring {
    /// First entry = wrap key, unless `openbao` is set: then they only unwrap.
    keys: Vec<(String, [u8; 32])>,
    openbao: Option<super::openbao::OpenBao>,
}

impl std::fmt::Debug for Keyring {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print key material.
        let ids: Vec<&str> = self.keys.iter().map(|(id, _)| id.as_str()).collect();
        f.debug_struct("Keyring")
            .field("key_ids", &ids)
            .field("openbao", &self.openbao)
            .finish()
    }
}

impl Keyring {
    /// Parses `"k2:<b64>,k1:<b64>"` (whitespace around entries ignored).
    pub fn parse(spec: &str) -> Result<Self, KeyringError> {
        let mut keys: Vec<(String, [u8; 32])> = Vec::new();
        for (idx, entry) in spec
            .split(',')
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .enumerate()
        {
            let (id, b64) = entry
                .split_once(':')
                .ok_or(KeyringError::Malformed(idx + 1))?;
            let id = id.trim();
            if id.is_empty()
                || id.len() > KEY_ID_MAX
                || !id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                return Err(KeyringError::BadId(id.to_string()));
            }
            let raw = B64
                .decode(b64.trim())
                .map_err(|_| KeyringError::BadKey(id.to_string()))?;
            let key: [u8; 32] = raw
                .try_into()
                .map_err(|_| KeyringError::BadKey(id.to_string()))?;
            if keys.iter().any(|(k, _)| k == id) {
                return Err(KeyringError::Duplicate(id.to_string()));
            }
            keys.push((id.to_string(), key));
        }
        if keys.is_empty() {
            return Err(KeyringError::Missing);
        }
        Ok(Self {
            keys,
            openbao: None,
        })
    }

    /// Keyring of `settings.secrets`: `keys`, and the provider `kek`
    /// (`local` by default, or `openbao` with `settings.secrets.openbao`).
    pub fn from_config(config: &Config) -> Result<Self, KeyringError> {
        let secrets = config
            .settings
            .as_ref()
            .and_then(|s| s.get("secrets"))
            .cloned()
            .unwrap_or_default();
        let spec = secrets["keys"].as_str().unwrap_or_default();
        match secrets["kek"].as_str().map(str::trim).unwrap_or("") {
            "" | "local" => Self::parse(spec),
            "openbao" => {
                let openbao = super::openbao::OpenBao::from_settings(&secrets["openbao"])?;
                let keys = match Self::parse(spec) {
                    Ok(ring) => ring.keys,
                    Err(KeyringError::Missing) => Vec::new(),
                    Err(e) => return Err(e),
                };
                Ok(Self {
                    keys,
                    openbao: Some(openbao),
                })
            }
            other => Err(KeyringError::UnknownProvider(other.to_string())),
        }
    }

    /// Display id of the wrap key: a local key id, or `openbao:<key>`.
    pub fn primary_id(&self) -> String {
        match &self.openbao {
            Some(bao) => bao.id(),
            None => self.keys[0].0.clone(),
        }
    }

    /// Ids of the local keys, wrap key first.
    pub fn key_ids(&self) -> impl Iterator<Item = &str> {
        self.keys.iter().map(|(id, _)| id.as_str())
    }

    /// kek_id stamped on a data key wrapped now (asks OpenBao for its
    /// latest key version).
    pub async fn wrap_id(&self) -> Result<String, SecretCryptoError> {
        match &self.openbao {
            Some(bao) => bao.wrap_id().await,
            None => Ok(self.keys[0].0.clone()),
        }
    }

    /// True when this keyring can unwrap a data key under `kek_id`.
    pub fn knows(&self, kek_id: &str) -> bool {
        self.keys.iter().any(|(id, _)| id == kek_id)
            || self.openbao.as_ref().is_some_and(|b| b.owns(kek_id))
    }

    /// Boot check: the provider answers and round-trips a wrap.
    pub async fn probe(&self) -> Result<(), SecretCryptoError> {
        let Some(bao) = &self.openbao else {
            return Ok(());
        };
        let (wrapped, _) = bao.encrypt(b"probe", b"pnex-probe").await?;
        match bao.decrypt(&wrapped, b"pnex-probe").await? {
            p if p == b"probe" => Ok(()),
            _ => Err(SecretCryptoError::Auth),
        }
    }

    fn key(&self, id: &str) -> Result<&[u8; 32], SecretCryptoError> {
        self.keys
            .iter()
            .find(|(k, _)| k == id)
            .map(|(_, key)| key)
            .ok_or_else(|| SecretCryptoError::UnknownKey(id.to_string()))
    }

    /// Wraps a data key with the wrap key: `(nonce, wrapped, kek_id)`. An
    /// OpenBao wrap has an empty nonce: Transit carries its own.
    pub(super) async fn wrap_dek(
        &self,
        org_id: Option<i64>,
        dek_id: Uuid,
        dek: &[u8; 32],
    ) -> Result<(Vec<u8>, Vec<u8>, String), SecretCryptoError> {
        let aad = aad(DEK_DOMAIN, org_id, dek_id);
        if let Some(bao) = &self.openbao {
            let (wrapped, kek_id) = bao.encrypt(dek, &aad).await?;
            return Ok((Vec::new(), wrapped, kek_id));
        }
        let (kek_id, kek) = &self.keys[0];
        let (nonce, wrapped) = aes_seal(kek, &aad, dek);
        Ok((nonce, wrapped, kek_id.clone()))
    }

    pub(super) async fn unwrap_dek(
        &self,
        kek_id: &str,
        org_id: Option<i64>,
        dek_id: Uuid,
        nonce: &[u8],
        wrapped: &[u8],
    ) -> Result<[u8; 32], SecretCryptoError> {
        let aad = aad(DEK_DOMAIN, org_id, dek_id);
        let plain = match &self.openbao {
            Some(bao) if bao.owns(kek_id) => bao.decrypt(wrapped, &aad).await?,
            _ => aes_open(self.key(kek_id)?, nonce, &aad, wrapped)?,
        };
        plain.try_into().map_err(|_| SecretCryptoError::Auth)
    }

    /// Encrypts `plaintext` for the row `secret_id` of `org_id`
    /// (`None` = platform secret) under the owner's data key, created on
    /// first use. Runs on `db` so a data key created inside a transaction
    /// rolls back with it.
    pub async fn seal<C: ConnectionTrait>(
        &self,
        db: &C,
        org_id: Option<i64>,
        secret_id: Uuid,
        plaintext: &str,
    ) -> Result<Sealed, SecretCryptoError> {
        let dek = super::dek::owner_key(db, self, org_id).await?;
        let (nonce, ciphertext) = aes_seal(
            &dek.key,
            &aad(VALUE_DOMAIN, org_id, secret_id),
            plaintext.as_bytes(),
        );
        Ok(Sealed {
            ciphertext,
            nonce,
            dek_id: dek.id,
        })
    }

    pub async fn open<C: ConnectionTrait>(
        &self,
        db: &C,
        org_id: Option<i64>,
        secret_id: Uuid,
        sealed: &Sealed,
    ) -> Result<String, SecretCryptoError> {
        let dek = super::dek::key_by_id(db, self, org_id, sealed.dek_id).await?;
        let plain = aes_open(
            &dek.key,
            &sealed.nonce,
            &aad(VALUE_DOMAIN, org_id, secret_id),
            &sealed.ciphertext,
        )?;
        String::from_utf8(plain).map_err(|_| SecretCryptoError::NotUtf8)
    }
}

/// 32 random bytes from the system CSPRNG (a new data key).
pub(super) fn random_key() -> [u8; 32] {
    let mut key = [0u8; 32];
    SystemRandom::new()
        .fill(&mut key)
        .expect("system random source is available");
    key
}

/// AES-256-GCM with a random 96-bit nonce: `(nonce, ciphertext || tag)`.
fn aes_seal(key: &[u8; 32], aad: &[u8], msg: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).expect("32-byte AES key"));
    let mut nonce = [0u8; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce)
        .expect("system random source is available");
    let mut out = msg.to_vec();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(aad),
        &mut out,
    )
    .expect("AES-256-GCM sealing cannot fail on a secret-sized input");
    (nonce.to_vec(), out)
}

fn aes_open(
    key: &[u8; 32],
    nonce: &[u8],
    aad: &[u8],
    ciphertext: &[u8],
) -> Result<Vec<u8>, SecretCryptoError> {
    let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| SecretCryptoError::BadNonce)?;
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).expect("32-byte AES key"));
    let mut buf = ciphertext.to_vec();
    let plain = key
        .open_in_place(nonce, Aad::from(aad), &mut buf)
        .map_err(|_| SecretCryptoError::Auth)?;
    Ok(plain.to_vec())
}

fn aad(domain: &[u8], org_id: Option<i64>, row: Uuid) -> Vec<u8> {
    let mut out = Vec::with_capacity(domain.len() + 9 + 16);
    out.extend_from_slice(domain);
    match org_id {
        None => out.push(0),
        Some(id) => {
            out.push(1);
            out.extend_from_slice(&id.to_be_bytes());
        }
    }
    out.extend_from_slice(row.as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const K1: &str = "rJlgG51k+ePf2XrLPnEAXacoz7wUPHiYSxkGT2upQPQ=";
    const K2: &str = "wUlXV5Lc4M+3w93Fed/Sn4NdLc2pw4m2yyc1bCo4jK8=";

    fn ring(spec: &str) -> Keyring {
        Keyring::parse(spec).unwrap()
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn aes_known_answer_vector() {
        // NIST GCM test case 14: AES-256, zero key, zero IV, 16 zero bytes.
        let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &[0u8; 32]).unwrap());
        let mut out = vec![0u8; 16];
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key([0u8; 12]),
            Aad::empty(),
            &mut out,
        )
        .unwrap();
        assert_eq!(
            out,
            hex("cea7403d4d606b6e074ec5d3baf39d18d0d1c8a799996bf0265b98b5d48ab919")
        );
    }

    #[test]
    fn aes_round_trip_fresh_nonce_and_aad_binding() {
        let key = random_key();
        let row = Uuid::new_v4();
        let a = aes_seal(&key, &aad(VALUE_DOMAIN, Some(1), row), b"s3cr3t");
        let b = aes_seal(&key, &aad(VALUE_DOMAIN, Some(1), row), b"s3cr3t");
        assert_eq!(a.0.len(), NONCE_LEN);
        assert_ne!(a.0, b.0);
        assert!(!a.1.windows(6).any(|w| w == b"s3cr3t"));
        let ok = aes_open(&key, &a.0, &aad(VALUE_DOMAIN, Some(1), row), &a.1).unwrap();
        assert_eq!(ok, b"s3cr3t");
        for wrong in [
            aad(VALUE_DOMAIN, Some(2), row),
            aad(VALUE_DOMAIN, None, row),
            aad(VALUE_DOMAIN, Some(1), Uuid::new_v4()),
            aad(DEK_DOMAIN, Some(1), row),
        ] {
            assert_eq!(
                aes_open(&key, &a.0, &wrong, &a.1),
                Err(SecretCryptoError::Auth)
            );
        }
        assert_eq!(
            aes_open(&key, &a.0[..11], &aad(VALUE_DOMAIN, Some(1), row), &a.1),
            Err(SecretCryptoError::BadNonce)
        );
    }

    #[tokio::test]
    async fn dek_wrap_rotation_and_binding() {
        let old = ring(&format!("k1:{K1}"));
        let dek = random_key();
        let id = Uuid::new_v4();
        let (nonce, wrapped, kek_id) = old.wrap_dek(Some(7), id, &dek).await.unwrap();
        assert_eq!(kek_id, "k1");
        let rotated = ring(&format!("k2:{K2},k1:{K1}"));
        assert_eq!(
            rotated
                .unwrap_dek("k1", Some(7), id, &nonce, &wrapped)
                .await
                .unwrap(),
            dek
        );
        assert_eq!(rotated.wrap_dek(Some(7), id, &dek).await.unwrap().2, "k2");
        assert_eq!(
            rotated
                .unwrap_dek("k1", Some(8), id, &nonce, &wrapped)
                .await,
            Err(SecretCryptoError::Auth)
        );
        let dropped = ring(&format!("k2:{K2}"));
        assert_eq!(
            dropped
                .unwrap_dek("k1", Some(7), id, &nonce, &wrapped)
                .await,
            Err(SecretCryptoError::UnknownKey("k1".into()))
        );
    }

    #[test]
    fn parse_rejects_bad_specs() {
        assert_eq!(Keyring::parse("").unwrap_err(), KeyringError::Missing);
        assert_eq!(Keyring::parse(" , ").unwrap_err(), KeyringError::Missing);
        assert_eq!(
            Keyring::parse("nocolon").unwrap_err(),
            KeyringError::Malformed(1)
        );
        assert_eq!(
            Keyring::parse(&format!("bad id:{K1}")).unwrap_err(),
            KeyringError::BadId("bad id".into())
        );
        assert_eq!(
            Keyring::parse("k1:c2hvcnQ=").unwrap_err(),
            KeyringError::BadKey("k1".into())
        );
        assert_eq!(
            Keyring::parse(&format!("k1:{K1},k1:{K2}")).unwrap_err(),
            KeyringError::Duplicate("k1".into())
        );
        let kr = Keyring::parse(&format!(" k2:{K2} , k1:{K1} ")).unwrap();
        assert_eq!(kr.key_ids().collect::<Vec<_>>(), vec!["k2", "k1"]);
    }

    #[test]
    fn debug_never_prints_key_material() {
        let kr = ring(&format!("k1:{K1}"));
        let dbg = format!("{kr:?}");
        assert!(dbg.contains("k1"));
        assert!(!dbg.contains(K1));
    }
}
