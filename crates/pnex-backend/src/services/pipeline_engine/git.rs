//! The `git` read of a `connector` step (code-map.md D1368): the history of
//! some repositories over HTTP, protocol version 2, each as a git bundle the
//! worker decodes. Only the packet lines around a pack are read here, never
//! the pack. The text of the other server stays in the logs (R4).

use bytes::{Buf, Bytes, BytesMut};
use pnex_core::connectors::git::{latest, repo_name, GitQuery, FILE_MAX};
use pnex_core::err_codes;
use reqwest::Method;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::blob::Blob;
use super::connector::{Kept, Next};
use super::raw::{Collector, Zone};
use super::{fail, Failure};
use crate::services::connectors::{body_up_to, RestTarget};

const ADVERT_MAX: usize = 1024 * 1024;
/// Bytes of references read for one repository: a prefix may match many.
const REFS_MAX: usize = 4 * 1024 * 1024;

/// A branch and the commit it is at.
type Head = (String, String);

struct Repository<'a> {
    path: &'a str,
    heads: Vec<Head>,
    can: Can,
}

/// What the server can do beside a whole fetch.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Can {
    /// Leave file contents out.
    filter: bool,
    /// Give a commit without those before it.
    shallow: bool,
}

fn unreadable(path: &str, why: &str) -> Failure {
    tracing::info!(why, "git repository not read");
    fail(
        err_codes::CONNECTOR_GIT_REPOSITORY,
        json!({ "repository": repo_name(path) }),
    )
}

/// One line of the protocol: its length in four hexadecimal digits, then it.
fn line(text: &str) -> String {
    format!("{:04x}{text}\n", text.len() + 5)
}

#[derive(Debug, PartialEq)]
enum Packet {
    Line(Bytes),
    /// `0000`, the end of a message.
    Flush,
    /// `0001` and `0002`.
    Mark,
}

/// Takes the packet at the start of `buf`; `None` when more bytes are needed.
fn packet(buf: &mut BytesMut) -> Result<Option<Packet>, &'static str> {
    let Some(head) = buf.get(..4) else {
        return Ok(None);
    };
    let len = std::str::from_utf8(head)
        .ok()
        .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
        .and_then(|h| usize::from_str_radix(h, 16).ok())
        .ok_or("packet length")?;
    Ok(Some(match len {
        0 => {
            buf.advance(4);
            Packet::Flush
        }
        1 | 2 => {
            buf.advance(4);
            Packet::Mark
        }
        3 => return Err("packet length"),
        n if buf.len() < n => return Ok(None),
        n => {
            let mut p = buf.split_to(n).freeze();
            p.advance(4);
            Packet::Line(p)
        }
    }))
}

struct Packets<'a> {
    path: &'a str,
    res: reqwest::Response,
    buf: BytesMut,
}

impl Packets<'_> {
    /// An answer that ends before its last packet is a cut, not an end.
    async fn next(&mut self) -> Result<Packet, Failure> {
        loop {
            if let Some(p) = packet(&mut self.buf).map_err(|e| unreadable(self.path, e))? {
                return Ok(p);
            }
            match self.res.chunk().await {
                Ok(Some(c)) => self.buf.extend_from_slice(&c),
                Ok(None) => return Err(unreadable(self.path, "answer cut")),
                Err(e) => {
                    tracing::info!(error = %e, "git answer cut");
                    return Err(fail(err_codes::CONNECTOR_UNREACHABLE, Value::Null));
                }
            }
        }
    }
}

fn text(p: &Bytes) -> String {
    String::from_utf8_lossy(p).trim_end().to_string()
}

async fn ask<'a>(t: &mut RestTarget, path: &'a str, body: String) -> Result<Packets<'a>, Failure> {
    let url = t.url(&format!("/{path}/git-upload-pack"));
    let res = t
        .call(Method::POST, url, &[], Some(&Value::String(body)))
        .await
        .map_err(|code| refused(path, code))?;
    Ok(Packets {
        path,
        res,
        buf: BytesMut::new(),
    })
}

/// A status that is not about the credentials is about this repository.
fn refused(path: &str, code: &'static str) -> Failure {
    match code {
        err_codes::CONNECTOR_REST_STATUS | err_codes::CONNECTOR_REST_NOT_FOUND => {
            unreadable(path, "status")
        }
        code => fail(code, Value::Null),
    }
}

/// What the server can do, from its first answer.
fn abilities(advert: &[u8]) -> Result<Can, &'static str> {
    let mut buf = BytesMut::from(advert);
    let mut v2 = false;
    let mut can = Can {
        filter: false,
        shallow: false,
    };
    while let Some(p) = packet(&mut buf)? {
        let Packet::Line(l) = p else { continue };
        let l = text(&l);
        v2 |= l == "version 2";
        if let Some(list) = l.strip_prefix("fetch=") {
            can.filter = list.split(' ').any(|c| c == "filter");
            can.shallow = list.split(' ').any(|c| c == "shallow");
        }
        if l.strip_prefix("object-format=")
            .is_some_and(|f| f != "sha1")
        {
            return Err("object format");
        }
    }
    v2.then_some(can).ok_or("protocol version")
}

/// The branches asked, the last tag, or the default branch; none for an empty repository.
async fn look<'a>(
    t: &mut RestTarget,
    path: &'a str,
    q: &GitQuery,
) -> Result<Repository<'a>, Failure> {
    let refs = &q.refs;
    let url = t.url(&format!("/{path}/info/refs"));
    let res = t
        .get(url, &[("service".into(), "git-upload-pack".into())])
        .await
        .map_err(|code| refused(path, code))?;
    let advert = body_up_to(res, ADVERT_MAX)
        .await
        .map_err(|code| refused(path, code))?
        .ok_or_else(|| unreadable(path, "first answer too long"))?;
    let can = abilities(&advert).map_err(|e| unreadable(path, e))?;

    let mut body = line("command=ls-refs") + &line("object-format=sha1") + "0001";
    body += &line("symrefs");
    match (&q.latest_tag, &refs[..]) {
        (Some(glob), _) => {
            // The commit of a tag that holds a message.
            body += &line("peel");
            let start = glob.split(['*', '?']).next().unwrap_or_default();
            body += &line(&format!("ref-prefix refs/tags/{start}"));
        }
        (None, []) => body += &line("ref-prefix HEAD"),
        (None, refs) => {
            for r in refs {
                body += &line(&format!("ref-prefix refs/heads/{r}"));
            }
        }
    }
    body += "0000";
    let mut answer = ask(t, path, body).await?;
    let mut found: Vec<(String, String, Option<String>)> = Vec::new();
    let mut size = 0;
    while let Packet::Line(l) = answer.next().await? {
        size += l.len();
        if size > REFS_MAX {
            return Err(unreadable(path, "too many references"));
        }
        let l = text(&l);
        // A line break would add a line to the bundle.
        if l.contains(char::is_control) {
            return Err(unreadable(path, "reference"));
        }
        let mut words = l.split(' ');
        let (Some(id), Some(name)) = (words.next(), words.next()) else {
            return Err(unreadable(path, "reference"));
        };
        let (mut id, mut target) = (id, None);
        for w in words {
            if let Some(commit) = w.strip_prefix("peeled:") {
                id = commit;
            } else if let Some(t) = w.strip_prefix("symref-target:") {
                target = Some(t.to_string());
            }
        }
        if id.len() != 40 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(unreadable(path, "reference"));
        }
        found.push((id.to_string(), name.to_string(), target));
    }
    let heads = if let Some(glob) = &q.latest_tag {
        let tags = found
            .iter()
            .filter_map(|(_, name, _)| name.strip_prefix("refs/tags/"))
            .filter(|t| pnex_core::pipeline::glob_match(glob, t));
        let full = latest(tags).map(|t| format!("refs/tags/{t}"));
        found
            .iter()
            .find(|(_, name, _)| Some(name) == full.as_ref())
            .map(|(id, name, _)| vec![(name.clone(), id.clone())])
            .ok_or_else(|| {
                fail(
                    err_codes::CONNECTOR_GIT_TAG,
                    json!({ "repository": repo_name(path), "tag": glob }),
                )
            })?
    } else if refs.is_empty() {
        found
            .into_iter()
            .filter(|(_, name, _)| name == "HEAD")
            .map(|(id, name, target)| (target.unwrap_or(name), id))
            .collect()
    } else {
        refs.iter()
            .map(|r| {
                let full = format!("refs/heads/{r}");
                found
                    .iter()
                    .find(|(_, name, _)| *name == full)
                    .map(|(id, ..)| (full.clone(), id.clone()))
                    .ok_or_else(|| {
                        fail(
                            err_codes::CONNECTOR_GIT_BRANCH,
                            json!({ "repository": repo_name(path), "branch": r }),
                        )
                    })
            })
            .collect::<Result<_, _>>()?
    };
    Ok(Repository { path, heads, can })
}

/// The whole history of the branches, without file contents when the server
/// can leave them out, or with `contents` their files as they are now. shortcut: a change in one branch takes the history
/// again; ask only what is past the last commits when a bench shows the cost.
async fn history(
    t: &mut RestTarget,
    repo: &Repository<'_>,
    contents: bool,
    cap: u64,
    zone: Option<&Zone>,
) -> Result<Blob, Failure> {
    let mut out = Collector::new(zone, "connector", cap);
    let mut header = String::from("# v2 git bundle\n");
    for (name, id) in &repo.heads {
        header += &format!("{id} {name}\n");
    }
    header.push('\n');
    out.push(header.as_bytes()).await?;
    if repo.heads.is_empty() {
        return out.finish().await;
    }
    let mut body = line("command=fetch") + &line("object-format=sha1") + "0001";
    body += &line("no-progress");
    body += &line("ofs-delta");
    if contents && repo.can.shallow {
        body += &line("deepen 1");
    }
    if repo.can.filter {
        body += &match contents {
            true => line(&format!("filter blob:limit={FILE_MAX}")),
            false => line("filter blob:none"),
        };
    }
    for (_, id) in &repo.heads {
        body += &line(&format!("want {id}"));
    }
    body += &line("done");
    body += "0000";
    let path = repo.path;
    let mut answer = ask(t, path, body).await?;
    loop {
        match answer.next().await? {
            Packet::Line(l) if text(&l) == "packfile" => break,
            Packet::Line(_) | Packet::Mark => {}
            Packet::Flush => return Err(unreadable(path, "no pack")),
        }
    }
    loop {
        let Packet::Line(l) = answer.next().await? else {
            return out.finish().await;
        };
        match l.split_first() {
            Some((1, pack)) => out.push(pack).await?,
            Some((2, _)) => {}
            _ => return Err(unreadable(path, "stopped by the server")),
        }
    }
}

/// The last commit of the default branch of `path`, with its files, as a bundle in
/// memory (the hub of kits, hub.md D1517). `cap`: bytes of the bundle.
pub(crate) async fn last_commit(
    t: &mut RestTarget,
    path: &str,
    cap: u64,
) -> Result<Bytes, Failure> {
    let q = GitQuery {
        repositories: Vec::new(),
        refs: Vec::new(),
        latest_tag: None,
        contents: true,
    };
    let repo = look(t, path, &q).await?;
    history(t, &repo, true, cap, None).await?.bytes(cap)
}

fn print(text: &str) -> String {
    hex::encode(&Sha256::digest(text)[..16])
}

/// The repositories of `q`, each with its bundle. None when no branch moved
/// since `kept`, `seed` and the version of PneX being the same: the Tables already
/// hold the answer. One that moved takes them all, so that a Table replaced is whole,
/// or comes alone when the Tables keep the rows of the others (`by`, D1379).
pub(super) async fn read(
    q: &GitQuery,
    t: &mut RestTarget,
    seed: &str,
    kept: &Kept,
    by: bool,
    cap: u64,
    zone: &Zone,
) -> Result<(Vec<(String, Blob)>, Next), Failure> {
    let mut repos = Vec::new();
    // A newer reader may find more in the same commit.
    let mut prints = vec![print(&format!("{seed}{}", crate::app::app_version()))];
    for path in &q.repositories {
        let repo = look(t, path, q).await?;
        let heads: Vec<String> = repo
            .heads
            .iter()
            .map(|(n, id)| format!("{n} {id}"))
            .collect();
        prints.push(print(&heads.join("\n")));
        repos.push(repo);
    }
    // The document, then each repository in its order.
    let value = prints.join(" ");
    let mut out = Vec::new();
    if kept.value.as_deref() != Some(value.as_str()) {
        let old: Vec<&str> = kept
            .value
            .as_deref()
            .unwrap_or_default()
            .split(' ')
            .collect();
        let same = |i: usize| by && old[0] == prints[0] && old.get(i) == Some(&prints[i].as_str());
        for (i, repo) in repos.iter().enumerate() {
            if same(i + 1) {
                continue;
            }
            let file = history(t, repo, q.contents, cap, Some(zone)).await?;
            out.push((repo_name(repo.path).to_string(), file));
        }
    }
    let next = Next {
        value,
        full: true,
        capped: false,
    };
    Ok((out, next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_are_cut_by_their_length_and_wait_for_their_end() {
        let mut buf = BytesMut::from(&b"0009abcd\n00000001000aab"[..]);
        assert_eq!(line("abcd"), "0009abcd\n");
        assert_eq!(
            packet(&mut buf),
            Ok(Some(Packet::Line(Bytes::from_static(b"abcd\n"))))
        );
        assert_eq!(packet(&mut buf), Ok(Some(Packet::Flush)));
        assert_eq!(packet(&mut buf), Ok(Some(Packet::Mark)));
        assert_eq!(packet(&mut buf), Ok(None));
        for wrong in ["0003", "zzzz", "+001"] {
            assert!(packet(&mut BytesMut::from(wrong)).is_err(), "{wrong}");
        }
    }

    #[test]
    fn only_version_2_and_sha1_are_read() {
        let of = |lines: &[&str]| {
            let all: String = lines.iter().map(|l| line(l)).collect();
            abilities(format!("{all}0000").as_bytes())
        };
        let can = |filter, shallow| Ok(Can { filter, shallow });
        assert_eq!(of(&["version 2", "fetch=shallow filter"]), can(true, true));
        assert_eq!(of(&["version 2", "fetch=shallow"]), can(false, true));
        assert!(of(&["fetch=filter"]).is_err());
        assert!(of(&["version 2", "object-format=sha256"]).is_err());
    }
}
