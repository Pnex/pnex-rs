//! The outpost (it-operations.md D1018–D1030, D1325): runs next to a private source, only
//! goes out to the PneX server, and plays the named reads its local policy holds. The
//! server cannot add a request, change its text or reach another target.

pub mod api;
pub mod audit;
pub mod engine;
pub mod identity;
pub mod policy;
pub mod redis;
pub mod s3;
pub mod sql;

use sha2::{Digest, Sha256};

/// Read at each action: a renewed secret needs no restart.
pub(crate) fn secret(path: &std::path::Path) -> Result<String, &'static str> {
    std::fs::read_to_string(path)
        .map(|s| s.trim_end_matches(['\r', '\n']).to_string())
        .map_err(|_| "credentials_unreadable")
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
