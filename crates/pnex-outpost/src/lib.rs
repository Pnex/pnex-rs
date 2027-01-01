//! The outpost (it-operations.md D1018–D1030, D1325): runs next to a private source, only
//! goes out to the PneX server, and plays the named reads its local policy holds. The
//! server cannot add a request, change its text or reach another target.

pub mod amqp;
pub mod api;
pub mod audit;
pub mod aws;
pub mod engine;
mod feed;
pub mod files;
pub mod http;
pub mod identity;
pub mod k8s;
pub mod mqtt;
pub mod nats;
pub mod net;
pub mod policy;
pub mod probe;
pub mod pubsub;
pub mod pulsar;
pub mod rabbitmq;
pub mod redis;
pub mod s3;
pub mod sql;
pub mod subscribe;
pub mod tool;

use sha2::{Digest, Sha256};

/// Read at each action: a renewed secret needs no restart.
pub(crate) fn secret(path: &std::path::Path) -> Result<String, &'static str> {
    std::fs::read_to_string(path)
        .map(|s| s.trim_end_matches(['\r', '\n']).to_string())
        .map_err(|_| "credentials_unreadable")
}

/// The provider of the project (D1106), for the libraries that take the one of the process.
pub(crate) fn tls_provider() {
    // Fails when another part of the process already chose one, which serves as well.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

/// A TLS client configuration on the provider of the project (D1106).
pub(crate) fn tls_client() -> rustls::ConfigBuilder<rustls::ClientConfig, rustls::WantsVerifier> {
    let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("aws-lc-rs supports the default TLS versions")
}

/// `host:port`, or `[address]:port`.
pub(crate) fn address(server: &str) -> Option<(&str, u16)> {
    let (host, port) = server.rsplit_once(':')?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    (!host.is_empty()).then_some((host, port.parse().ok()?))
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
