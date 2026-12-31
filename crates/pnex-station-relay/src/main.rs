//! `pnex-station-relay` (stations.md D1616): the only program of a station pod that talks to
//! PNeX. It keeps one outbound websocket to `/ws/stations/link` and, while the owner looks,
//! carries the VNC bytes between that link and the Unix socket of `x11vnc`. The pod opens no
//! port. Every frame of the link is an [`Envelope`] of `pnex_core::stations`.
//!
//! Environment:
//! - `PNEX_STATION_URL`: `wss://…/ws/stations/link`, as the server gave it.
//! - `PNEX_STATION_TOKEN`: the relay token.
//! - `PNEX_VNC_SOCKET`: the socket of `x11vnc`, `/tmp/vnc.sock` by default.
//! - `PNEX_STATION_CA_FILE`: optional PEM of the server authority; public roots otherwise.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use pnex_core::stations::{Envelope, Kind, CHUNK_MAX, PING_SECS};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

const BACKOFF_MIN: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);

struct Config {
    url: String,
    token: String,
    socket: String,
    tls: Arc<rustls::ClientConfig>,
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn tls(ca_pem: Option<&str>) -> Result<Arc<rustls::ClientConfig>, String> {
    use rustls_pki_types::pem::PemObject;
    use rustls_pki_types::CertificateDer;
    let mut roots = rustls::RootCertStore::empty();
    match ca_pem {
        Some(pem) => {
            for cert in CertificateDer::pem_slice_iter(pem.as_bytes()) {
                let cert = cert.map_err(|e| format!("invalid CA PEM: {e}"))?;
                roots.add(cert).map_err(|e| format!("CA rejected: {e}"))?;
            }
            if roots.is_empty() {
                return Err("the CA file holds no certificate".into());
            }
        }
        None => roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned()),
    }
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS setup: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(cfg))
}

fn config() -> Result<Config, String> {
    let url = env("PNEX_STATION_URL").ok_or("PNEX_STATION_URL is not set")?;
    let token = env("PNEX_STATION_TOKEN").ok_or("PNEX_STATION_TOKEN is not set")?;
    let socket = env("PNEX_VNC_SOCKET").unwrap_or_else(|| "/tmp/vnc.sock".to_string());
    let ca = match env("PNEX_STATION_CA_FILE") {
        Some(path) => Some(std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?),
        None => None,
    };
    Ok(Config {
        url,
        token: token.trim().to_string(),
        socket,
        tls: tls(ca.as_deref())?,
    })
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let cfg = match config() {
        Ok(c) => c,
        Err(e) => {
            tracing::error!("{e}");
            std::process::exit(2);
        }
    };
    let mut backoff = BACKOFF_MIN;
    loop {
        tokio::select! {
            linked = link(&cfg) => match linked {
                // A link that lasted resets the wait before the next one.
                Ok(()) => backoff = BACKOFF_MIN,
                Err(e) => tracing::warn!("link: {e}"),
            },
            _ = tokio::signal::ctrl_c() => return,
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(BACKOFF_MAX);
    }
}

/// The view in progress: its session, and the half of the socket PNeX writes to.
struct View {
    session: Uuid,
    vnc: tokio::net::unix::OwnedWriteHalf,
    reader: tokio::task::JoinHandle<()>,
}

impl Drop for View {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

/// One link, until it breaks. `Ok` when it was up.
async fn link(cfg: &Config) -> Result<(), String> {
    let mut request = cfg
        .url
        .as_str()
        .into_client_request()
        .map_err(|e| format!("invalid PNEX_STATION_URL: {e}"))?;
    let bearer = format!("Bearer {}", cfg.token)
        .parse()
        .map_err(|_| "the token is not a valid header".to_string())?;
    request.headers_mut().insert("Authorization", bearer);
    let connector = tokio_tungstenite::Connector::Rustls(cfg.tls.clone());
    let (ws, _) = tokio::time::timeout(
        Duration::from_secs(20),
        tokio_tungstenite::connect_async_tls_with_config(request, None, false, Some(connector)),
    )
    .await
    .map_err(|_| "connect timed out".to_string())?
    .map_err(|e| format!("connect: {e}"))?;
    tracing::info!("linked to PNeX");
    let (mut out, mut inbound) = ws.split();
    // Bytes of x11vnc for PNeX, from the reader of the current view.
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(64);
    let mut view: Option<View> = None;
    let mut ping = tokio::time::interval(Duration::from_secs(PING_SECS));
    loop {
        tokio::select! {
            frame = inbound.next() => {
                let frame = match frame {
                    Some(Ok(f)) => f,
                    // It was up: the next link starts without the long wait.
                    Some(Err(e)) => {
                        tracing::warn!("link: {e}");
                        return Ok(());
                    }
                    None => return Ok(()),
                };
                match frame {
                    Message::Binary(bytes) => {
                        let Some(e) = Envelope::decode(&bytes) else { continue };
                        match e.kind {
                            Kind::Open => {
                                view = None;
                                match open(&cfg.socket, e.session, tx.clone()).await {
                                    Ok(v) => view = Some(v),
                                    Err(err) => {
                                        tracing::warn!("vnc socket: {err}");
                                        let end = Envelope::new(e.session, Kind::Close, b"");
                                        if out.send(Message::Binary(end.encode().into())).await.is_err() {
                                            return Ok(());
                                        }
                                    }
                                }
                            }
                            Kind::Data => {
                                let Some(v) = view.as_mut().filter(|v| v.session == e.session) else {
                                    continue;
                                };
                                if v.vnc.write_all(&e.data).await.is_err() {
                                    view = None;
                                }
                            }
                            Kind::Close => {
                                if view.as_ref().is_some_and(|v| v.session == e.session) {
                                    view = None;
                                    tracing::info!("view closed");
                                }
                            }
                        }
                    }
                    Message::Close(_) => return Ok(()),
                    _ => {}
                }
            }
            Some(frame) = rx.recv() => {
                if out.send(Message::Binary(frame.into())).await.is_err() {
                    return Ok(());
                }
            }
            _ = ping.tick() => {
                if out.send(Message::Ping(Vec::new().into())).await.is_err() {
                    return Ok(());
                }
            }
        }
    }
}

/// Opens the socket of x11vnc for a new view; its reader sends envelopes to `tx`, and a
/// close envelope when x11vnc ends.
async fn open(socket: &str, session: Uuid, tx: mpsc::Sender<Vec<u8>>) -> Result<View, String> {
    let stream = UnixStream::connect(socket)
        .await
        .map_err(|e| format!("{socket}: {e}"))?;
    let (mut read, write) = stream.into_split();
    tracing::info!("view opened");
    let reader = tokio::spawn(async move {
        let mut buf = vec![0u8; CHUNK_MAX];
        loop {
            match read.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let frame = Envelope::new(session, Kind::Data, &buf[..n]).encode();
                    if tx.send(frame).await.is_err() {
                        return;
                    }
                }
            }
        }
        let _ = tx
            .send(Envelope::new(session, Kind::Close, b"").encode())
            .await;
    });
    Ok(View {
        session,
        vnc: write,
        reader,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake x11vnc on a Unix socket: the reader turns its bytes into envelopes of the
    /// session, then a close when it hangs up.
    #[tokio::test]
    async fn the_bytes_of_x11vnc_go_out_as_envelopes_of_the_view() {
        let dir = std::env::temp_dir().join(format!("pnex-relay-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("vnc.sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            s.write_all(b"RFB 003.008\n").await.unwrap();
            let mut got = [0u8; 12];
            s.read_exact(&mut got).await.unwrap();
            got
        });
        let session = Uuid::new_v4();
        let (tx, mut rx) = mpsc::channel(8);
        let mut view = open(path.to_str().unwrap(), session, tx).await.unwrap();
        let first = Envelope::decode(&rx.recv().await.unwrap()).unwrap();
        assert_eq!(first, Envelope::new(session, Kind::Data, b"RFB 003.008\n"));
        view.vnc.write_all(b"RFB 003.008\n").await.unwrap();
        assert_eq!(&server.await.unwrap(), b"RFB 003.008\n");
        let last = Envelope::decode(&rx.recv().await.unwrap()).unwrap();
        assert_eq!(last.kind, Kind::Close);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_ca_file_without_a_certificate_is_refused() {
        assert!(tls(Some("not a pem")).is_err());
        assert!(tls(None).is_ok());
    }
}
