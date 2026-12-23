//! `s3.probe`: what one file really is, and for a media its codec, size and duration. Never its
//! content nor its tags.
//!
//! `ffprobe` runs confined and gets no key and no address of the store. This module serves it
//! that one object, on a loopback port that lives as long as the read.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures_util::StreamExt;
use object_store::aws::AmazonS3;
use object_store::path::Path;
use object_store::{Error, GetOptions, ObjectStore, ObjectStoreExt};
use serde_json::{json, Map, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::policy::{Action, Bucket, Request, Tool, ToolOutput};
use crate::sql::Rows;

/// The index of a long video is a few megabytes: past this, the whole file is being read.
const READ_MAX: u64 = 64 << 20;
/// Enough to know a file by its first bytes, whatever its name says.
const START_MAX: u64 = 4 << 10;
/// Where a PDF or an office file says that it is encrypted.
const END_MAX: u64 = 64 << 10;
/// Connections served at once: `ffprobe` holds two, when it jumps in the file.
const ANSWERS_MAX: usize = 8;
const HEAD_MAX: usize = 8 << 10;
/// Containers of one file. A playlist would name other addresses to open.
const FORMATS: &str = "mov,matroska,webm,avi,mpegts,mpeg,flv,asf,ogg,wav,mp3,aac,flac,\
                       jpeg_pipe,png_pipe,webp_pipe,gif";
const FIELDS: &str =
    "error=code:format=format_name,duration:stream=codec_type,codec_name,width,height";
/// The types that [`FORMATS`] opens: only these are told broken.
const OPENED: &[&str] = &[
    "video/mp4",
    "video/x-m4v",
    "video/quicktime",
    "video/webm",
    "video/x-matroska",
    "video/x-msvideo",
    "video/mpeg",
    "video/x-flv",
    "video/x-ms-wmv",
    "video/x-ms-asf",
    "audio/mpeg",
    "audio/m4a",
    "audio/ogg",
    "audio/x-wav",
    "audio/aac",
    "audio/x-flac",
    "image/jpeg",
    "image/png",
    "image/webp",
    "image/gif",
    "image/heif",
];
/// `AVERROR_INVALIDDATA`: the bytes are not a media file `ffprobe` knows.
const INVALID_DATA: i64 = -1_094_995_529;

/// The one object, as the program sees it.
struct Relay {
    store: AmazonS3,
    key: Path,
    size: u64,
    /// Of the object described: another one put in its place is not read.
    version: Option<String>,
    port: u16,
    /// The only path served. It shows in the command of the program, so it is no secret:
    /// [`Relay::is_ours`] keeps the other accounts of the host out.
    path: String,
    sent: AtomicU64,
    /// Why the program did not get the bytes it asked for.
    fault: OnceLock<&'static str>,
    stopped: tokio::sync::Notify,
}

/// The account of the connection from `peer` to `port`, in the table of the kernel.
fn account_of(table: &str, peer: u16, port: u16) -> Option<u32> {
    let (from, to) = (format!(":{peer:04X}"), format!(":{port:04X}"));
    table.lines().skip(1).find_map(|line| {
        let mut columns = line.split_whitespace().skip(1);
        let ends = columns.next()?.ends_with(&from) && columns.next()?.ends_with(&to);
        // Then the state, the queues, the timer and the retries.
        ends.then(|| columns.nth(4)?.parse().ok()).flatten()
    })
}

/// A part of the object, if it is still the one described.
fn part(range: std::ops::Range<u64>, version: &Option<String>) -> GetOptions {
    GetOptions::new()
        .with_range(Some(range))
        .with_if_match(version.clone())
}

/// The first byte asked by a request for `path`.
fn start_of(head: &str, path: &str) -> Option<u64> {
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    if first.next() != Some("GET") || first.next() != Some(path) {
        return None;
    }
    let range = lines.find_map(|l| {
        let (name, value) = l.split_once(':')?;
        name.eq_ignore_ascii_case("range").then(|| value.trim())
    });
    match range {
        None => Some(0),
        Some(r) => r.strip_prefix("bytes=")?.split('-').next()?.parse().ok(),
    }
}

impl Relay {
    /// The content must not reach another account of the host.
    fn is_ours(&self, to: &TcpStream) -> bool {
        let table = std::fs::read_to_string("/proc/net/tcp").unwrap_or_default();
        let peer = to.peer_addr().map_or(0, |a| a.port());
        account_of(&table, peer, self.port) == Some(rustix::process::getuid().as_raw())
    }

    /// Ends the read: the program gets nothing more.
    fn stop(&self, code: &'static str) {
        let _ = self.fault.set(code);
        self.stopped.notify_one();
    }

    async fn answer(&self, mut to: TcpStream) -> std::io::Result<()> {
        if !self.is_ours(&to) {
            return Ok(());
        }
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            if head.len() >= HEAD_MAX || to.read_buf(&mut head).await? == 0 {
                return Ok(());
            }
        }
        let start = start_of(&String::from_utf8_lossy(&head), &self.path);
        let Some(start) = start.filter(|s| *s < self.size) else {
            let no = "HTTP/1.1 416 Range Not Satisfiable\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
            return to.write_all(no.as_bytes()).await;
        };
        let options = part(start..self.size, &self.version);
        let mut body = match self.store.get_opts(&self.key, options).await {
            Ok(found) => found.into_stream(),
            Err(e) => {
                self.stop(crate::s3::code_of(e));
                return Ok(());
            }
        };
        let (size, last, length) = (self.size, self.size - 1, self.size - start);
        let head = format!(
            "HTTP/1.1 206 Partial Content\r\naccept-ranges: bytes\r\ncontent-length: {length}\r\n\
             content-range: bytes {start}-{last}/{size}\r\nconnection: close\r\n\r\n"
        );
        to.write_all(head.as_bytes()).await?;
        while let Some(part) = body.next().await {
            let part = match part {
                Ok(part) => part,
                Err(e) => {
                    self.stop(crate::s3::code_of(e));
                    return Ok(());
                }
            };
            let sent = self.sent.fetch_add(part.len() as u64, Ordering::Relaxed);
            if sent + part.len() as u64 > READ_MAX {
                self.stop("file_too_long");
                return Ok(());
            }
            // The program closes as soon as it jumps elsewhere in the file.
            to.write_all(&part).await?;
        }
        Ok(())
    }

    /// Until dropped, with the answers under way.
    async fn serve(self: Arc<Self>, on: TcpListener) {
        let mut answers = tokio::task::JoinSet::new();
        loop {
            match on.accept().await {
                Ok((to, _)) => {
                    let relay = self.clone();
                    answers.spawn(async move { relay.answer(to).await });
                }
                // No descriptor left: one of the answers gives it back.
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
            while answers.try_join_next().is_some() {}
            if answers.len() >= ANSWERS_MAX {
                answers.join_next().await;
            }
        }
    }
}

/// The type told by the first bytes of a file.
fn type_of(start: &[u8]) -> Option<&'static str> {
    if let Some(found) = infer::get(start) {
        return Some(found.mime_type());
    }
    let text = match std::str::from_utf8(start) {
        Ok(_) => true,
        // Cut in the middle of a letter.
        Err(e) => e.error_len().is_none(),
    };
    (text && !start.is_empty() && !start.contains(&0)).then_some("text/plain")
}

/// Whether the file says that it is encrypted, by the marks of the usual formats.
fn declares_encryption(start: &[u8], end: &[u8]) -> bool {
    const FIRST: &[&[u8]] = &[
        b"Salted__",
        b"age-encryption.org/",
        b"-----BEGIN PGP MESSAGE-----",
        b"RCLONE\0\0",
        b"LUKS\xba\xbe",
        b"$ANSIBLE_VAULT",
    ];
    let holds = |mark: &[u8]| {
        [start, end]
            .iter()
            .any(|b| b.windows(mark.len()).any(|w| w == mark))
    };
    let office: Vec<u8> = "EncryptedPackage"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    FIRST.iter().any(|m| start.starts_with(m))
        || (start.starts_with(b"%PDF-") && holds(b"/Encrypt"))
        // The first flag of an entry, at its place in the archive or in the list at its end.
        || (start.starts_with(b"PK\x03\x04")
            && (start.get(6).is_some_and(|f| f & 1 == 1)
                || end.windows(9).any(|w| w.starts_with(b"PK\x01\x02") && w[8] & 1 == 1)))
        // A protected track of an MP4. Missed when its mark is in neither part.
        || (start.get(4..8) == Some(b"ftyp") && [b"encv", b"enca", b"pssh"].iter().any(|m| holds(*m)))
        || (start.starts_with(b"\xd0\xcf\x11\xe0") && holds(&office))
}

/// Bytes without any order: encrypted, or packed in a way nobody here knows.
fn looks_random(bytes: &[u8]) -> bool {
    let n = bytes.len() as f64;
    if n < 512.0 {
        return false;
    }
    let mut counts = [0_u32; 256];
    bytes.iter().for_each(|b| counts[usize::from(*b)] += 1);
    let entropy: f64 = counts
        .iter()
        .filter(|c| **c > 0)
        .map(|c| f64::from(*c) / n)
        .map(|p| -p * p.log2())
        .sum();
    // A short sample of random bytes stays a little under 8 bits.
    entropy > 8.0 - 255.0 / (2.0 * n * std::f64::consts::LN_2) - 0.1
}

/// A word of `ffprobe`, or nothing: a hostile file must not make it say more.
fn word(v: &Value) -> Value {
    let fits = |s: &&str| {
        let known = |c: char| c.is_ascii_alphanumeric() || " .,:/_-()+".contains(c);
        s.len() <= 48 && s.chars().all(known)
    };
    json!(v.as_str().filter(fits))
}

/// A row for each stream, or one for the file. `random`: what its first bytes look like.
fn sheet(object: &Value, random: bool, output: &str) -> Result<Vec<Value>, &'static str> {
    let found: Value = serde_json::from_str(output).map_err(|_| "output_invalid")?;
    let row = |more: Value| {
        let mut row: Map<String, Value> = object.as_object().cloned().unwrap_or_default();
        row.extend(more.as_object().cloned().unwrap_or_default());
        Value::Object(row)
    };
    if let Some(code) = found["error"]["code"].as_i64() {
        return match code {
            INVALID_DATA => {
                let kind = object["type"].as_str();
                // Null: a type the program does not open says nothing of the file.
                let readable = kind.is_some_and(|k| OPENED.contains(&k)).then_some(false);
                let encryption = (kind.is_none() && random).then_some("suspected");
                Ok(vec![row(
                    json!({ "readable": readable, "encryption": encryption }),
                )])
            }
            _ => Err("tool_failed"),
        };
    }
    let mut streams = found["streams"].as_array().ok_or("output_invalid")?.clone();
    if streams.is_empty() {
        // No row would say that the object is absent.
        streams.push(json!({}));
    }
    let format = &found["format"];
    let seconds = format["duration"]
        .as_str()
        .and_then(|d| d.parse::<f64>().ok());
    Ok(streams
        .iter()
        .map(|s| {
            // 0: the container does not say, as for a picture.
            let size = |side: &str| s[side].as_u64().filter(|n| *n > 0);
            row(json!({
                "readable": true, "format": word(&format["format_name"]), "duration_secs": seconds,
                "kind": word(&s["codec_type"]), "codec": word(&s["codec_name"]),
                "width": size("width"), "height": size("height"),
            }))
        })
        .collect())
}

/// No row says that the object is absent, as for `s3.stat`.
pub async fn read(
    target: &Bucket,
    tool: &Tool,
    action: &Action,
    key: &str,
) -> Result<Rows, &'static str> {
    let limit = Duration::from_secs(action.timeout_secs);
    tokio::time::timeout(limit, probe(target, tool, action, key))
        .await
        .map_err(|_| "timeout")?
}

async fn probe(
    target: &Bucket,
    tool: &Tool,
    action: &Action,
    key: &str,
) -> Result<Rows, &'static str> {
    let store = crate::s3::open(target, action)?;
    let key = Path::parse(key).map_err(|_| "param_invalid")?;
    let object = match store.head(&key).await {
        Err(Error::NotFound { .. }) => return Ok(Rows::default()),
        found => found.map_err(crate::s3::code_of)?,
    };
    let mut about = crate::s3::row(&object);
    let size = object.size;
    let bytes = |range: std::ops::Range<u64>| async {
        if range.is_empty() {
            return Ok(Default::default());
        }
        let found = store.get_opts(&key, part(range, &object.e_tag)).await;
        let found = found.map_err(crate::s3::code_of)?;
        found.bytes().await.map_err(crate::s3::code_of)
    };
    let start = bytes(0..size.min(START_MAX)).await?;
    let kind = type_of(&start);
    about["type"] = json!(kind);
    let end = bytes(size.saturating_sub(END_MAX)..size).await?;
    let declared = declares_encryption(&start, &end);
    about["encryption"] = json!(declared.then_some("declared"));
    let media = |k: &str| {
        ["image/", "video/", "audio/"]
            .iter()
            .any(|m| k.starts_with(m))
    };
    // An unknown type goes to the program too: it knows more containers.
    if start.is_empty() || declared || kind.is_some_and(|k| !media(k)) {
        let mut out = Rows::default();
        out.push(about, action.max_rows);
        return Ok(out);
    }

    let on = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|_| "tool_not_started")?;
    let at = on.local_addr().map_err(|_| "tool_not_started")?;
    let relay = Arc::new(Relay {
        store,
        key,
        size,
        version: object.e_tag.clone(),
        port: at.port(),
        path: format!("/{}", uuid::Uuid::new_v4()),
        sent: AtomicU64::new(0),
        fault: OnceLock::new(),
        stopped: tokio::sync::Notify::new(),
    });
    let url = format!("http://{at}{}", relay.path);
    let argv = [
        "-v",
        "quiet",
        "-protocol_whitelist",
        "http,tcp",
        "-format_whitelist",
        FORMATS,
        "-show_error",
        "-show_entries",
        FIELDS,
        "-of",
        "json",
        &url,
    ];
    let request = Request::ToolRun {
        argv: argv.map(String::from).to_vec(),
        // With its exit code: an unreadable file is an answer.
        output: ToolOutput::Text,
    };
    // Whatever the policy says, it connects to the relay alone.
    let tool = Tool {
        ports: vec![at.port()],
        ..tool.clone()
    };
    let done = tokio::select! {
        done = crate::tool::play(&tool, action, &request, true) => done,
        () = relay.stopped.notified() => Err("tool_failed"),
        () = relay.clone().serve(on) => return Err("tool_failed"),
    };
    if let Some(code) = relay.fault.get() {
        return Err(code);
    }
    let done = done?;
    let output = done.rows.first().and_then(|r| r["output"].as_str());
    let mut out = Rows::default();
    for row in sheet(&about, looks_random(&start), output.unwrap_or_default())? {
        if !out.push(row, action.max_rows) {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::{Policy, Tls};

    const EXAMPLE: &str = include_str!("../../../deploy/outpost/policy.example.yaml");
    const PROGRAM: &str = include_str!("../tests/probe.c");

    #[test]
    fn only_the_path_of_the_read_is_served() {
        let ask = |head: &str| start_of(head, "/a");
        assert_eq!(ask("GET /a HTTP/1.1\r\nHost: x\r\n\r\n"), Some(0));
        assert_eq!(ask("GET /a HTTP/1.1\r\nrange: bytes=7-\r\n\r\n"), Some(7));
        for head in [
            "GET /b HTTP/1.1\r\n\r\n",
            "PUT /a HTTP/1.1\r\n\r\n",
            "GET /a HTTP/1.1\r\nRange: bytes=-7\r\n\r\n",
            "",
        ] {
            assert_eq!(ask(head), None, "{head:?}");
        }
    }

    #[test]
    fn another_account_of_the_host_is_known() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid\n\
             0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 1\n\
             1: 0100007F:C350 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1001        0 2\n";
        assert_eq!(account_of(table, 0xC350, 0x1F90), Some(1001));
        assert_eq!(account_of(table, 0xC351, 0x1F90), None);
        assert_eq!(account_of("", 1, 2), None);
    }

    #[test]
    fn only_a_type_the_program_opens_is_told_broken() {
        let invalid = r#"{"error":{"code":-1094995529}}"#;
        for (kind, random, readable, encryption) in [
            (json!("video/mp4"), true, json!(false), json!(null)),
            (json!("image/bmp"), false, json!(null), json!(null)),
            (json!(null), false, json!(null), json!(null)),
            (json!(null), true, json!(null), json!("suspected")),
        ] {
            let rows = sheet(&json!({ "type": kind }), random, invalid).unwrap();
            assert_eq!(
                (&rows[0]["readable"], &rows[0]["encryption"]),
                (&readable, &encryption),
                "{kind}"
            );
        }
        let empty = sheet(
            &json!({}),
            false,
            r#"{"streams":[],"format":{"format_name":"mov"}}"#,
        );
        assert_eq!(
            empty.unwrap()[0]["readable"],
            true,
            "a file without a track is not absent"
        );
        let other = r#"{"error":{"code":-5}}"#;
        assert_eq!(sheet(&json!({}), false, other), Err("tool_failed"));
    }

    #[test]
    fn an_encrypted_file_is_told_from_a_broken_one() {
        let office: Vec<u8> = "EncryptedPackage"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        for (start, end, declared) in [
            (&b"Salted__12345678"[..], &b""[..], true),
            (b"%PDF-1.7 ...", b"trailer << /Encrypt 5 0 R >>", true),
            (b"%PDF-1.7 ...", b"trailer << /Root 1 0 R >>", false),
            (b"PK\x03\x04\x14\0\x01\0", b"", true),
            (b"PK\x03\x04\x14\0\0\0", b"", false),
            (b"\xd0\xcf\x11\xe0", &office, true),
            (b"a note about /Encrypt", b"", false),
            // A folder comes first and is never encrypted: the list at the end tells.
            (
                b"PK\x03\x04\x14\0\0\0",
                b"..PK\x01\x02\x1e\x03\x14\0\x09\0",
                true,
            ),
            (
                b"PK\x03\x04\x14\0\0\0",
                b"..PK\x01\x02\x1e\x03\x14\0\x08\0",
                false,
            ),
            (b"\0\0\0\x20ftypisom....encv....", b"", true),
            (b"\0\0\0\x20ftypisom....avc1....", b"", false),
        ] {
            assert_eq!(declares_encryption(start, end), declared, "{start:?}");
        }
        // SHA-256 of a counter: as good as random, and the same at each run.
        let random = |n: u32| -> Vec<u8> {
            (0..n / 32)
                .flat_map(|i| hex::decode(crate::sha256(&i.to_le_bytes())).unwrap())
                .collect()
        };
        assert!(looks_random(&random(4096)) && looks_random(&random(1024)));
        assert!(!looks_random(&random(64)), "too short to tell");
        assert!(!looks_random(
            &b"plain words, again and again. ".repeat(200)
        ));
        assert!(!looks_random(&[0; 4096]));
    }

    /// A store with one bucket: a media, a broken one, two documents, and an object it refuses.
    async fn store() -> u16 {
        let on = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = on.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut c, _)) = on.accept().await {
                let mut head = vec![0; 8192];
                let n = c.read(&mut head).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&head[..n]).into_owned();
                let object: &[u8] = match head.split(' ').nth(1) {
                    Some("/media/film") => b"hevc\0------mp4",
                    Some("/media/noise") => b"badb\0-----ytes",
                    Some("/media/paper.mp4") => b"%PDF-1.7 made-up",
                    Some("/media/notes") => "caf\u{e9}".as_bytes(),
                    Some("/media/empty") => b"",
                    Some("/media/closed") if head.starts_with("HEAD") => b"hevc",
                    Some("/media/closed") => {
                        let no = "HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
                        let _ = c.write_all(no.as_bytes()).await;
                        continue;
                    }
                    _ => {
                        let no = "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
                        let _ = c.write_all(no.as_bytes()).await;
                        continue;
                    }
                };
                let size = object.len();
                let asked = head.lines().find_map(|l| {
                    let l = l.to_lowercase();
                    let from = l.strip_prefix("range: bytes=")?.split('-').next()?;
                    from.parse::<usize>().ok()
                });
                let from = asked.unwrap_or(0);
                let status = match asked {
                    Some(_) => format!(
                        "206 Partial Content\r\ncontent-range: bytes {from}-{}/{size}",
                        size - 1
                    ),
                    None => "200 OK".into(),
                };
                let head_only = head.starts_with("HEAD");
                let answer = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\netag: \"1\"\r\n\
                     last-modified: Wed, 16 Dec 2026 02:00:00 GMT\r\nconnection: close\r\n\r\n",
                    size - from
                );
                let _ = c.write_all(answer.as_bytes()).await;
                if !head_only {
                    let _ = c.write_all(&object[from..]).await;
                }
            }
        });
        port
    }

    #[tokio::test]
    async fn the_program_reads_one_object_and_says_only_what_it_is() {
        let dir = std::env::temp_dir().join(format!("pnex-probe-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("probe.c"), PROGRAM).unwrap();
        std::fs::write(dir.join("key"), "made-up").unwrap();
        let path = dir.join("ffprobe");
        let built = std::process::Command::new("cc")
            .args(["-static", "-o"])
            .args([&path, &dir.join("probe.c")])
            .status()
            .expect("a C compiler");
        assert!(built.success());
        let port = store().await;
        let target = Bucket {
            endpoint: format!("http://127.0.0.1:{port}"),
            bucket: "media".into(),
            region: "us-east-1".into(),
            access_key_file: dir.join("key"),
            secret_key_file: dir.join("key"),
            tls: Tls::Disable,
            ca_file: None,
        };
        let tool = Tool {
            sha256: [(
                std::env::consts::ARCH.to_string(),
                crate::sha256(&std::fs::read(&path).unwrap()),
            )]
            .into(),
            path,
            env: [("STORE".to_string(), port.to_string())].into(),
            env_files: Default::default(),
            ca_file: None,
            read: vec![],
            // What the policy opens does not count: the relay replaces it.
            ports: vec![port],
            memory_mb: 64,
        };
        let policy = Policy::parse(EXAMPLE).unwrap();
        let action = policy.actions.iter().find(|a| a.name == "media-sheet");
        let action = action.unwrap();

        let film = read(&target, &tool, action, "film").await.unwrap();
        assert_eq!(
            film.rows,
            [json!({
                "key": "film", "size": 14, "last_modified": "2026-12-16T02:00:00+00:00",
                "type": null, "encryption": null, "readable": true, "format": "mov,mp4", "duration_secs": 12.5, "kind": "store closed",
                "codec": "hevc-mp4", "width": 1920, "height": null,
            })]
        );
        let noise = read(&target, &tool, action, "noise").await.unwrap();
        assert_eq!(
            (noise.rows.len(), &noise.rows[0]["readable"]),
            (1, &json!(null))
        );
        // The program is for media only, and the name of a file proves nothing.
        for (key, kind) in [
            ("paper.mp4", json!("application/pdf")),
            ("notes", json!("text/plain")),
            ("empty", json!(null)),
        ] {
            let found = read(&target, &tool, action, key).await.unwrap();
            assert_eq!(
                (found.rows.len(), &found.rows[0]["type"]),
                (1, &kind),
                "{key}"
            );
            assert!(found.rows[0].get("readable").is_none(), "{key}");
        }
        let absent = read(&target, &tool, action, "absent").await.unwrap();
        assert!(absent.rows.is_empty(), "absent is an answer");
        // Not a broken file: the store said no.
        let closed = read(&target, &tool, action, "closed").await.unwrap_err();
        assert_eq!(closed, "denied_by_source");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
