//! `net.check`: the name, the port and the certificate of a target, step by step. A step
//! that fails is the answer.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, DigitallySignedStruct, Error, RootCertStore, SignatureScheme};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use x509_parser::prelude::{FromDer, GeneralName, X509Certificate};

use crate::policy::{Action, Endpoint, Tls};
use crate::sql::Rows;

/// The usual check, which also keeps the certificate: an expired one must still be read.
#[derive(Debug)]
struct Witness {
    inner: Arc<WebPkiServerVerifier>,
    seen: Mutex<Option<CertificateDer<'static>>>,
}

impl ServerCertVerifier for Witness {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if let Ok(mut seen) = self.seen.lock() {
            *seen = Some(end_entity.clone().into_owned());
        }
        self.inner
            .verify_server_cert(end_entity, intermediates, server_name, ocsp, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

/// A line to a broker, in clear or in TLS.
pub(crate) trait Line: AsyncRead + AsyncWrite + Unpin + Send + std::fmt::Debug {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + std::fmt::Debug> Line for T {}

pub(crate) async fn dial(
    server: &str,
    tls: Tls,
    ca_file: &Option<std::path::PathBuf>,
) -> Result<Box<dyn Line>, String> {
    let (host, port) = crate::address(server).ok_or("host:port expected")?;
    let tcp = TcpStream::connect((host, port)).await;
    let tcp = tcp.map_err(|e| e.to_string())?;
    if tls == Tls::Disable {
        return Ok(Box::new(tcp));
    }
    let config = crate::tls_client()
        .with_root_certificates(roots(ca_file)?)
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_string()).map_err(|e| e.to_string())?;
    let tls = tokio_rustls::TlsConnector::from(Arc::new(config));
    let line = tls.connect(name, tcp).await;
    Ok(Box::new(line.map_err(|e| e.to_string())?))
}

pub(crate) fn roots(ca_file: &Option<std::path::PathBuf>) -> Result<RootCertStore, &'static str> {
    let mut roots = RootCertStore::empty();
    match ca_file {
        Some(file) => {
            let pem = std::fs::read(file).map_err(|_| "credentials_unreadable")?;
            for ca in CertificateDer::pem_slice_iter(&pem) {
                roots
                    .add(ca.map_err(|_| "credentials_unreadable")?)
                    .map_err(|_| "credentials_unreadable")?;
            }
        }
        None => {
            roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        }
    }
    Ok(roots)
}

fn why(e: &std::io::Error) -> &'static str {
    let tls = e.get_ref().and_then(|e| e.downcast_ref::<Error>());
    match tls {
        Some(Error::InvalidCertificate(c)) => match c {
            CertificateError::Expired | CertificateError::ExpiredContext { .. } => "expired",
            CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. } => {
                "not_valid_yet"
            }
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
                "other_name"
            }
            CertificateError::UnknownIssuer => "unknown_authority",
            _ => "certificate_invalid",
        },
        _ => "no_tls",
    }
}

fn describe(der: &CertificateDer<'_>) -> Value {
    let Ok((_, cert)) = X509Certificate::from_der(der) else {
        return Value::Null;
    };
    let day = |t: i64| chrono::DateTime::from_timestamp(t, 0).map(|d| d.to_rfc3339());
    let until = cert.validity().not_after.timestamp();
    let names: Vec<String> = cert
        .subject_alternative_name()
        .ok()
        .flatten()
        .into_iter()
        .flat_map(|s| &s.value.general_names)
        .filter_map(|n| match n {
            GeneralName::DNSName(name) => Some(name.to_string()),
            _ => None,
        })
        .take(20)
        .collect();
    json!({
        "not_before": day(cert.validity().not_before.timestamp()), "not_after": day(until),
        "days_left": (until - chrono::Utc::now().timestamp()).div_euclid(86_400),
        "issuer": cert.issuer().to_string(), "names": names,
    })
}

async fn steps(target: &Endpoint, row: &mut Value) -> Result<(), &'static str> {
    let started = Instant::now();
    let ms = |from: Instant| json!(from.elapsed().as_millis() as u64);
    let Ok(found) = tokio::net::lookup_host((target.host.as_str(), target.port)).await else {
        row["failed_at"] = json!("name");
        return Ok(());
    };
    let addresses: Vec<_> = found.collect();
    row["addresses"] = addresses.iter().map(|a| a.ip().to_string()).collect();
    row["name_ms"] = ms(started);
    row["failed_at"] = json!("port");
    let started = Instant::now();
    let stream = match TcpStream::connect(&addresses[..]).await {
        Ok(stream) => stream,
        Err(e) => {
            row["error"] = json!(match e.kind() {
                std::io::ErrorKind::ConnectionRefused => "refused",
                _ => "unreachable",
            });
            return Ok(());
        }
    };
    row["port_ms"] = ms(started);
    if !target.tls {
        row["failed_at"] = Value::Null;
        return Ok(());
    }
    row["failed_at"] = json!("tls");
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let roots = Arc::new(roots(&target.ca_file)?);
    let inner = WebPkiServerVerifier::builder_with_provider(roots, provider)
        .build()
        .map_err(|_| "credentials_unreadable")?;
    let witness = Arc::new(Witness {
        inner,
        seen: Mutex::new(None),
    });
    let config = crate::tls_client()
        .dangerous() // The name of the method: `Witness` keeps every check.
        .with_custom_certificate_verifier(witness.clone())
        .with_no_client_auth();
    let name = ServerName::try_from(target.host.clone()).map_err(|_| "query_invalid")?;
    let done = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(name, stream)
        .await;
    if let Some(der) = witness.seen.lock().ok().and_then(|mut s| s.take()) {
        row["certificate"] = describe(&der);
    }
    match done {
        Ok(_) => row["failed_at"] = Value::Null,
        Err(e) => row["error"] = json!(why(&e)),
    }
    Ok(())
}

pub async fn check(target: &Endpoint, action: &Action) -> Result<Rows, &'static str> {
    let mut row = json!({ "at": chrono::Utc::now().to_rfc3339(), "failed_at": "name" });
    let limit = Duration::from_secs(action.timeout_secs);
    match tokio::time::timeout(limit, steps(target, &mut row)).await {
        Ok(done) => done?,
        // The row already says which step was under way.
        Err(_) => row["error"] = json!("timeout"),
    }
    let mut out = Rows::default();
    out.push(row, action.max_rows);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serves one certificate, valid until `year`, on a local port.
    async fn serve(year: i32) -> (u16, std::path::PathBuf) {
        let mut params = rcgen::CertificateParams::new(vec!["localhost".to_string()]).unwrap();
        params.not_after = rcgen::date_time_ymd(year, 1, 1);
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = params.self_signed(&key).unwrap();
        let file = std::env::temp_dir().join(format!("pnex-outpost-net-{year}.pem"));
        std::fs::write(&file, cert.pem()).unwrap();
        let key = rustls::pki_types::PrivateKeyDer::try_from(key.serialize_der()).unwrap();
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.der().clone()], key)
        .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let port = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = port.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((stream, _)) = port.accept().await {
                let _ = acceptor.accept(stream).await;
            }
        });
        (at, file)
    }

    async fn row(port: u16, tls: bool, ca_file: Option<std::path::PathBuf>) -> Value {
        let target = Endpoint {
            host: "localhost".into(),
            port,
            tls,
            ca_file,
        };
        let mut row = json!({});
        steps(&target, &mut row).await.unwrap();
        row
    }

    #[tokio::test]
    async fn each_step_that_fails_is_named() {
        let (port, ca) = serve(2090).await;
        let good = row(port, true, Some(ca.clone())).await;
        assert_eq!(good["failed_at"], Value::Null, "{good}");
        assert!(good["certificate"]["days_left"].as_i64() > Some(1000));
        assert_eq!(good["certificate"]["names"], json!(["localhost"]));

        let (old, old_ca) = serve(2020).await;
        let expired = row(old, true, Some(old_ca)).await;
        assert_eq!(expired["failed_at"], "tls");
        assert_eq!(expired["error"], "expired", "{expired}");
        assert!(expired["certificate"]["days_left"].as_i64() < Some(0));

        let stranger = row(old, true, Some(ca)).await;
        assert_eq!(stranger["failed_at"], "tls");
        assert_ne!(stranger["error"], "no_tls", "{stranger}");

        let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = closed.local_addr().unwrap().port();
        drop(closed);
        let refused = row(at, false, None).await;
        assert_eq!(refused["failed_at"], "port");
        assert_eq!(refused["error"], "refused");
    }
}
