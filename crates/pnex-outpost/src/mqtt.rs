//! Follows the topics of a MQTT broker of the client (live-monitoring.md D1592). A broker
//! keeps no history and waits for few answers at once, so a cut leaves a hole: the steps it
//! touched are missing and told lost, never short.
//!
//! The six messages of MQTT 3.1.1 a reader needs are written here: the TLS of the clients
//! that exist brings a `rustls-webpki` with open advisories.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::runtime::Handle;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

use crate::feed::{self, Feed, CLOSE_EVERY};
use crate::policy::{Mqtt, Subscription, Tls};
use crate::subscribe::{now, Outside, READ_AT_ONCE};

const ASK_TIMEOUT: Duration = Duration::from_secs(10);
const PING_EVERY: Duration = Duration::from_secs(2);
/// Without a word for this long, each side takes the line as cut.
const KEEP_ALIVE_SECS: u16 = 30;
const PACKET_MAX: usize = 16 * 1024 * 1024;
/// Events and bytes read ahead while PneX is away. Past them the line is cut on purpose: a
/// broker drops in silence what a slow reader does not take.
const AHEAD_MAX: usize = 200_000;
const AHEAD_BYTES: usize = 64 * 1024 * 1024;

const CONNACK: u8 = 2;
const PUBLISH: u8 = 3;
const SUBACK: u8 = 9;
const PINGRESP: u8 = 13;

fn failed(e: impl std::fmt::Display) -> String {
    format!("mqtt: {e}")
}

fn text(out: &mut Vec<u8>, s: &str) -> Result<(), String> {
    let len = u16::try_from(s.len()).map_err(|_| "mqtt: a text is too long")?;
    out.extend(len.to_be_bytes());
    out.extend(s.as_bytes());
    Ok(())
}

fn packet(head: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![head];
    let mut left = body.len();
    loop {
        let more = if left >= 128 { 128 } else { 0 };
        out.push(u8::try_from(left % 128).unwrap_or(0) | more);
        left /= 128;
        if more == 0 {
            break;
        }
    }
    out.extend(body);
    out
}

/// The first packet of `buf`: its first byte, where its body starts and where it ends.
/// None when it is not whole yet.
fn first(buf: &[u8]) -> Result<Option<(u8, usize, usize)>, String> {
    let mut len = 0;
    for i in 0..4 {
        let Some(byte) = buf.get(1 + i) else {
            return Ok(None);
        };
        len |= usize::from(byte & 127) << (7 * i);
        if byte & 128 == 0 {
            let start = 2 + i;
            if len > PACKET_MAX {
                return Err("mqtt: a message over 16 MiB".into());
            }
            return Ok((buf.len() >= start + len).then_some((buf[0], start, start + len)));
        }
    }
    Err("mqtt: not MQTT".into())
}

/// The payload of a PUBLISH, and the number to answer.
fn published(head: u8, body: &[u8]) -> Option<(&[u8], Option<[u8; 2]>)> {
    let topic = usize::from(u16::from_be_bytes([*body.first()?, *body.get(1)?]));
    let rest = body.get(2 + topic..)?;
    if head & 0b110 == 0 {
        return Some((rest, None));
    }
    Some((rest.get(2..)?, Some([rest[0], rest[1]])))
}

trait Line: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Line for T {}

struct Wire {
    line: Box<dyn Line>,
    buf: Vec<u8>,
}

impl Wire {
    async fn send(&mut self, bytes: &[u8]) -> Result<(), String> {
        let sent = async {
            self.line.write_all(bytes).await?;
            self.line.flush().await
        };
        match tokio::time::timeout(ASK_TIMEOUT, sent).await {
            Ok(done) => done.map_err(failed),
            Err(_) => Err("mqtt: no answer".into()),
        }
    }

    /// More bytes at the end of the buffer. Losing the wait loses no byte.
    async fn fill(&mut self) -> Result<(), String> {
        match self.line.read_buf(&mut self.buf).await.map_err(failed)? {
            0 => Err("mqtt: the broker closed the line".into()),
            _ => Ok(()),
        }
    }

    /// The body of the next packet, which must be a `kind`. Nothing else may come before.
    async fn expect(&mut self, kind: u8) -> Result<Vec<u8>, String> {
        let asked = async {
            loop {
                if let Some((head, start, end)) = first(&self.buf)? {
                    if head >> 4 != kind {
                        return Err("mqtt: another answer expected".to_string());
                    }
                    let body = self.buf[start..end].to_vec();
                    self.buf.drain(..end);
                    return Ok(body);
                }
                self.fill().await?;
            }
        };
        match tokio::time::timeout(ASK_TIMEOUT, asked).await {
            Ok(done) => done,
            Err(_) => Err("mqtt: no answer".into()),
        }
    }
}

async fn dial(to: &Mqtt, server: &str) -> Result<Box<dyn Line>, String> {
    let (host, port) = crate::address(server).ok_or("mqtt: host:port expected")?;
    let tcp = TcpStream::connect((host, port)).await.map_err(failed)?;
    if to.tls == Tls::Disable {
        return Ok(Box::new(tcp));
    }
    crate::tls_provider();
    let config = rustls::ClientConfig::builder()
        .with_root_certificates(crate::net::roots(&to.ca_file)?)
        .with_no_client_auth();
    let name = rustls::pki_types::ServerName::try_from(host.to_string()).map_err(failed)?;
    let tls = tokio_rustls::TlsConnector::from(Arc::new(config));
    Ok(Box::new(tls.connect(name, tcp).await.map_err(failed)?))
}

/// A session of its own, which the broker forgets with the line, on `topic`.
async fn open(to: &Mqtt, id: &str, topic: &str) -> Result<Wire, String> {
    let mut last = Err("mqtt: no server".to_string());
    for server in &to.servers {
        last = match tokio::time::timeout(ASK_TIMEOUT, dial(to, server)).await {
            Ok(done) => done,
            Err(_) => Err("mqtt: no answer".into()),
        };
        if last.is_ok() {
            break;
        }
    }
    let mut wire = Wire {
        line: last?,
        buf: Vec::new(),
    };
    let account = to.username.as_ref().zip(to.password_file.as_ref());
    let mut body = Vec::new();
    text(&mut body, "MQTT")?;
    // Version 3.1.1, then a new session, with a name and a password or without.
    body.extend([4, if account.is_some() { 0b1100_0010 } else { 0b10 }]);
    body.extend(KEEP_ALIVE_SECS.to_be_bytes());
    text(&mut body, id)?;
    if let Some((user, file)) = account {
        text(&mut body, user)?;
        text(&mut body, &crate::secret(file)?)?;
    }
    wire.send(&packet(0x10, &body)).await?;
    match wire.expect(CONNACK).await?.get(1) {
        Some(0) => {}
        Some(4 | 5) => return Err("mqtt: the broker refuses this account".into()),
        code => return Err(format!("mqtt: the broker refuses the line, code {code:?}")),
    }
    // Each event at least once while the line holds.
    let mut body = vec![0, 1];
    text(&mut body, topic)?;
    body.push(1);
    wire.send(&packet(0x82, &body)).await?;
    // Events may come before this answer: they are of the step under way, not counted.
    loop {
        if let Some((head, start, end)) = first(&wire.buf)? {
            let granted = wire.buf[start..end].last().copied();
            if head >> 4 == SUBACK {
                wire.buf.drain(..end);
                return match granted {
                    Some(0 | 1) => Ok(wire),
                    _ => Err("mqtt: the broker refuses this topic".into()),
                };
            }
            let number = (head >> 4 == PUBLISH)
                .then(|| published(head, &wire.buf[start..end]).and_then(|p| p.1))
                .flatten();
            wire.buf.drain(..end);
            if let Some(number) = number {
                wire.send(&packet(0x40, &number)).await?;
            }
            continue;
        }
        match tokio::time::timeout(ASK_TIMEOUT, wire.fill()).await {
            Ok(done) => done?,
            Err(_) => return Err("mqtt: no answer".into()),
        }
    }
}

type Events = mpsc::Sender<Result<Vec<u8>, String>>;

/// Reads the line apart from the sums: they wait for PneX, and the broker waits for nobody.
/// Says in `heard` when the last ping that came back had left.
async fn read(
    mut wire: Wire,
    events: Events,
    room: Arc<tokio::sync::Semaphore>,
    heard: watch::Sender<Instant>,
) {
    let mut ping = tokio::time::interval(PING_EVERY);
    let mut asked: Option<Instant> = None;
    let done: Result<(), String> = async {
        loop {
            let (mut read, mut answers) = (0, Vec::new());
            while let Some((head, start, end)) = first(&wire.buf[read..])? {
                let body = &wire.buf[read + start..read + end];
                match head >> 4 {
                    PUBLISH => {
                        let (payload, number) = published(head, body).ok_or("mqtt: not MQTT")?;
                        if let Some(number) = number {
                            answers.extend(packet(0x40, &number));
                        }
                        // A retained value is an old event the broker shows again.
                        if head & 1 == 0 {
                            let size = u32::try_from(payload.len()).unwrap_or(u32::MAX);
                            let late = "mqtt: PneX was away for too long";
                            room.try_acquire_many(size).map_err(|_| late)?.forget();
                            events.try_send(Ok(payload.to_vec())).map_err(|_| late)?;
                        }
                    }
                    PINGRESP => {
                        if let Some(asked) = asked.take() {
                            heard.send_replace(asked);
                        }
                    }
                    _ => {}
                }
                read += end;
            }
            wire.buf.drain(..read);
            if !answers.is_empty() {
                wire.send(&answers).await?;
            }
            tokio::select! {
                filled = wire.fill() => filled?,
                _ = ping.tick() => match asked {
                    Some(at) if at.elapsed() > Duration::from_secs(KEEP_ALIVE_SECS.into()) => {
                        return Err("mqtt: no answer".into());
                    }
                    Some(_) => {}
                    None => {
                        asked = Some(Instant::now());
                        wire.send(&packet(0xC0, &[])).await?;
                    }
                },
            }
        }
    }
    .await;
    if let Err(e) = done {
        // After the events already read; nobody listens when the subscription ended.
        let _ = events.send(Err(e)).await;
    }
}

struct Reader {
    events: mpsc::Receiver<Result<Vec<u8>, String>>,
    room: Arc<tokio::sync::Semaphore>,
    heard: watch::Receiver<Instant>,
    asked: Option<Instant>,
    /// Ends the task that reads with the subscription.
    _task: JoinSet<()>,
}

impl Feed for Reader {
    type Event = Vec<u8>;

    fn body(event: &Vec<u8>) -> &[u8] {
        event
    }

    async fn read(&mut self) -> Result<Vec<Vec<u8>>, String> {
        let mut read = Vec::new();
        let wait = self.events.recv_many(&mut read, READ_AT_ONCE);
        if tokio::time::timeout(CLOSE_EVERY, wait).await == Ok(0) {
            return Err("mqtt: the line is cut".into());
        }
        let read: Vec<Vec<u8>> = read.into_iter().collect::<Result<_, _>>()?;
        self.room.add_permits(read.iter().map(Vec::len).sum());
        if !read.is_empty() {
            self.asked = None;
        }
        Ok(read)
    }

    /// The broker cannot say what is left: a ping that left after the question and came back
    /// shows a line that holds, with nothing before it.
    async fn all_read(&mut self) -> Result<bool, String> {
        let asked = *self.asked.get_or_insert_with(Instant::now);
        let all = *self.heard.borrow() >= asked && self.events.is_empty();
        if all {
            self.asked = None;
        }
        Ok(all)
    }
}

/// Follows the topics until `stop`. `id`: the name the broker knows this subscription by.
pub fn follow(
    sub: &Subscription,
    to: &Mqtt,
    id: &str,
    out: &impl Outside,
    stop: &AtomicBool,
    runtime: &Handle,
) -> Result<(), String> {
    let wire = runtime.block_on(open(to, id, &sub.topic))?;
    // The step under way was not followed from its start: its counts would be short.
    let step = i64::from(sub.spec.step_secs);
    let whole = (now().div_euclid(step) + 1) * step;
    let kept = out.started(Some(whole))?.unwrap_or(whole);
    if kept < whole {
        out.lost(None);
    }
    let (events, given) = mpsc::channel(AHEAD_MAX);
    let (heard, hears) = watch::channel(Instant::now());
    let room = Arc::new(tokio::sync::Semaphore::new(AHEAD_BYTES));
    let mut task = JoinSet::new();
    task.spawn_on(read(wire, events, room.clone(), heard), runtime);
    let mut reader = Reader {
        events: given,
        room,
        heard: hears,
        asked: None,
        _task: task,
    };
    feed::follow(sub, Some(kept.max(whole)), &mut reader, out, stop, runtime)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packet_is_read_once_it_is_whole() {
        for len in [0, 127, 128, 20_000] {
            let whole = packet(0x30, &vec![7; len]);
            for cut in [1, whole.len() - 1] {
                assert_eq!(first(&whole[..cut]).unwrap(), None);
            }
            let (head, start, end) = first(&whole).unwrap().unwrap();
            assert_eq!((head, end - start, end), (0x30, len, whole.len()));
        }
        assert!(first(&[0x30, 255, 255, 255, 255, 1]).is_err());
        assert!(first(&[0x30, 255, 255, 255, 127]).is_err(), "too large");
    }

    #[test]
    fn a_short_event_is_refused_and_never_read_past_its_end() {
        assert_eq!(published(0x30, b"\0\x01t{}"), Some((&b"{}"[..], None)));
        let numbered = published(0x32, b"\0\x01t\0\x09{}");
        assert_eq!(numbered, Some((&b"{}"[..], Some([0, 9]))));
        for short in [&b""[..], b"\0", b"\0\x05t", b"\0\x01t\0"] {
            assert_eq!(published(0x32, short), None);
        }
    }
}
