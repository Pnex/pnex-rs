//! The `git` format (code-map.md D1368): a git bundle, as `git bundle` writes
//! it, into commits, changed files or the files of each branch. Nothing of the
//! repository is ever run. File contents are not needed: a bundle without its
//! blobs reads the same.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read as _};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use gix_hash::ObjectId;
use gix_object::bstr::ByteSlice;
use gix_object::tree::EntryKind;
use gix_object::{CommitRef, Kind, TreeRefIter};
use gix_pack::cache::lru::StaticLinkedList;
use pnex_core::pipeline::doc::Read;
use serde_json::{json, Value};

use super::secrets;
use super::source::Source;
use super::typed::{push_record, Typed};
use super::{fail, text, Cols, Emit, Failure};

/// Bytes of one decoded commit or tree, and of a file's copy on disk.
const OBJECT_MAX: usize = 64 * 1024 * 1024;
/// Bytes of a source file: a larger one is data.
const FILE_MAX: usize = pnex_core::connectors::git::FILE_MAX;
const PACK_MAX: u64 = 8 * 1024 * 1024 * 1024;
const HEADER_MAX: u64 = 1024 * 1024;
/// Rows of one repository: trees that name each other many times would give
/// a row count without end.
const ROWS_MAX: u64 = 20_000_000;
const DEPTH_MAX: usize = 256;
/// Bytes of a path, and of the paths held while a tree is walked.
const PATH_MAX: usize = 4096;
const PATHS_MAX: usize = 512 * 1024 * 1024;
/// How long one repository may take: every org shares the worker, and trees
/// that name each other may give no row at all.
const REPOSITORY_TIME: Duration = Duration::from_secs(3600);

fn bad(_: impl std::fmt::Display) -> Failure {
    fail("unreadable", json!({ "what": "git" }))
}

pub(crate) struct Repo {
    pack: gix_pack::Bundle,
    inflate: gix_zlib::Inflate,
    cache: StaticLinkedList<64>,
    rows: u64,
    until: Instant,
    /// Holds the pack; removed with it.
    _dir: tempfile::TempDir,
}

#[derive(Clone, PartialEq)]
struct Entry {
    name: String,
    kind: EntryKind,
    id: ObjectId,
}

/// The branches of a bundle, then its pack. No pack for an empty repository.
pub(crate) fn open<S: Source>(
    file: &S,
) -> Result<(Vec<(String, ObjectId)>, Option<Repo>), Failure> {
    if file.len() > PACK_MAX {
        return Err(fail("too_large", json!({ "max": PACK_MAX })));
    }
    let mut from = BufReader::new(file.reader());
    let mut heads = Vec::new();
    let mut left = HEADER_MAX;
    let mut line = |from: &mut BufReader<_>| -> Result<String, Failure> {
        let mut l = Vec::new();
        let n = from
            .by_ref()
            .take(left)
            .read_until(b'\n', &mut l)
            .map_err(bad)? as u64;
        left -= n;
        match l.pop() {
            Some(b'\n') => String::from_utf8(l).map_err(bad),
            _ => Err(bad("header")),
        }
    };
    if line(&mut from)? != "# v2 git bundle" {
        return Err(bad("signature"));
    }
    loop {
        let l = line(&mut from)?;
        if l.is_empty() {
            break;
        }
        // `-<id>`: the bundle needs commits it does not hold.
        let (id, name) = l.split_once(' ').ok_or_else(|| bad("ref"))?;
        let id = ObjectId::from_hex(id.as_bytes()).map_err(bad)?;
        heads.push((name.to_string(), id));
    }
    if heads.is_empty() {
        return Ok((heads, None));
    }
    let dir = tempfile::tempdir().map_err(|_| fail("storage", json!({ "what": "git" })))?;
    let options = gix_pack::bundle::write::Options {
        thread_limit: Some(2),
        alloc_limit_bytes: Some(OBJECT_MAX),
        ..Default::default()
    };
    let written = gix_pack::Bundle::write_to_directory(
        &mut from,
        Some(dir.path()),
        &mut gix_utils::progress::Discard,
        &AtomicBool::new(false),
        None::<gix_object::find::Never>,
        gix_hash::Kind::Sha1,
        options,
    )
    .map_err(bad)?;
    let mut pack = written
        .to_bundle()
        .ok_or_else(|| bad("pack"))?
        .map_err(bad)?;
    pack.pack = pack.pack.with_alloc_limit_bytes(Some(OBJECT_MAX));
    let repo = Repo {
        pack,
        inflate: Default::default(),
        cache: Default::default(),
        rows: 0,
        until: Instant::now() + REPOSITORY_TIME,
        _dir: dir,
    };
    Ok((heads, Some(repo)))
}

impl Repo {
    /// From now on, no more than `time`.
    pub(crate) fn within(&mut self, time: Duration) {
        self.until = Instant::now() + time;
    }

    fn on_time(&self) -> Result<(), Failure> {
        match Instant::now() > self.until {
            true => Err(fail("too_large", json!({ "what": "time" }))),
            false => Ok(()),
        }
    }

    fn object(&mut self, id: &ObjectId, kind: Kind) -> Result<Vec<u8>, Failure> {
        self.on_time()?;
        let mut out = Vec::new();
        let found = self
            .pack
            .find(id, &mut out, &mut self.inflate, &mut self.cache)
            .map_err(bad)?;
        match found {
            Some((d, _)) if d.kind == kind => Ok(out),
            _ => Err(bad("object")),
        }
    }

    /// A file; `Missing` for one the server left out, or too large to open.
    fn content(&mut self, id: &ObjectId) -> Result<Content, Failure> {
        self.on_time()?;
        let mut out = Vec::new();
        let found = self
            .pack
            .find(id, &mut out, &mut self.inflate, &mut self.cache);
        match found {
            Ok(Some((d, _))) if d.kind == Kind::Blob => match out.len() > FILE_MAX {
                true => Ok(Content::Missing),
                false => Ok(Content::Bytes(out)),
            },
            Ok(Some(_)) => Err(bad("object")),
            Ok(None) | Err(_) => Ok(Content::Missing),
        }
    }

    /// The entries of a tree by name; none for no tree.
    fn tree(&mut self, id: Option<&ObjectId>) -> Result<BTreeMap<String, Entry>, Failure> {
        let Some(id) = id else {
            return Ok(BTreeMap::new());
        };
        let bytes = self.object(id, Kind::Tree)?;
        TreeRefIter::from_bytes(&bytes, gix_hash::Kind::Sha1)
            .map(|e| {
                let e = e.map_err(bad)?;
                let name = e.filename.to_str_lossy().into_owned();
                let entry = Entry {
                    name: name.clone(),
                    kind: e.mode.kind(),
                    id: e.oid.to_owned(),
                };
                Ok((name, entry))
            })
            .collect()
    }

    /// The tree of a commit.
    fn tree_of(&mut self, commit: &ObjectId) -> Result<ObjectId, Failure> {
        let bytes = self.object(commit, Kind::Commit)?;
        let c = CommitRef::from_bytes(&bytes, gix_hash::Kind::Sha1).map_err(bad)?;
        Ok(c.tree())
    }

    fn count(&mut self) -> Result<(), Failure> {
        self.rows += 1;
        match self.rows > ROWS_MAX {
            true => Err(fail("too_large", json!({ "max_rows": ROWS_MAX }))),
            false => Ok(()),
        }
    }

    /// The files that differ between two trees: path, before, after. Equal
    /// subtrees are never opened.
    fn diff(
        &mut self,
        before: Option<&ObjectId>,
        after: Option<&ObjectId>,
        out: &mut dyn FnMut(String, Option<Entry>, Option<Entry>) -> Result<(), Failure>,
    ) -> Result<(), Failure> {
        // Trees left to compare; a stack of its own, since a path may be deep.
        let mut left = vec![(String::new(), 0, before.copied(), after.copied())];
        let mut held = 0;
        while let Some((base, depth, before, after)) = left.pop() {
            held -= base.len();
            if depth > DEPTH_MAX {
                return Err(bad("depth"));
            }
            let mut old = self.tree(before.as_ref())?;
            let new = self.tree(after.as_ref())?;
            let mut pairs: Vec<(Option<Entry>, Option<Entry>)> = new
                .into_iter()
                .map(|(name, e)| (old.remove(&name), Some(e)))
                .collect();
            pairs.extend(old.into_values().map(|e| (Some(e), None)));
            for (old, new) in pairs {
                if old == new {
                    continue;
                }
                let Some(name) = new.as_ref().or(old.as_ref()).map(|e| e.name.as_str()) else {
                    continue;
                };
                let path = match base.is_empty() {
                    true => name.to_string(),
                    false => format!("{base}/{name}"),
                };
                if path.len() > PATH_MAX {
                    return Err(bad("path"));
                }
                let is_tree = |e: &Entry| e.kind == EntryKind::Tree;
                let (old_tree, old) = split(old, is_tree);
                let (new_tree, new) = split(new, is_tree);
                if old_tree.is_some() || new_tree.is_some() {
                    self.count()?;
                    held += path.len();
                    if held > PATHS_MAX {
                        return Err(fail("too_large", json!({ "what": "paths" })));
                    }
                    left.push((path.clone(), depth + 1, old_tree, new_tree));
                }
                if old.is_some() || new.is_some() {
                    self.count()?;
                    out(path, old, new)?;
                }
            }
        }
        Ok(())
    }
}

/// What a bundle holds of a file.
pub(crate) enum Content {
    Bytes(Vec<u8>),
    Missing,
}

/// Where a file is.
pub(crate) struct FileAt<'a> {
    pub branch: &'a str,
    /// The commit read.
    pub head: &'a str,
    pub path: &'a str,
    pub blob: &'a str,
}

/// The files of each branch with their contents; links and submodules have none.
pub(crate) fn each_file(
    repo: &mut Repo,
    heads: &[(String, ObjectId)],
    out: &mut dyn FnMut(FileAt<'_>, Content) -> Result<(), Failure>,
) -> Result<(), Failure> {
    for (head, id) in heads {
        let tree = repo.tree_of(id)?;
        let (mut files, mut held) = (Vec::new(), 0);
        repo.diff(None, Some(&tree), &mut |path, _, new| {
            held += path.len();
            if held > PATHS_MAX {
                return Err(fail("too_large", json!({ "what": "paths" })));
            }
            files.extend(new.map(|e| (path, e)));
            Ok(())
        })?;
        let (branch, commit) = (branch_of(head), id.to_string());
        for (path, e) in files {
            if !matches!(e.kind, EntryKind::Blob | EntryKind::BlobExecutable) {
                continue;
            }
            let content = repo.content(&e.id)?;
            let at = FileAt {
                branch,
                head: &commit,
                path: &path,
                blob: &e.id.to_string(),
            };
            out(at, content)?;
        }
    }
    Ok(())
}

/// The files under `prefix` of the first branch of a bundle, with the commit read:
/// what the hub of kits holds (hub.md D1517). Past `max` bytes of files, it fails.
pub fn files_under(
    bundle: bytes::Bytes,
    prefix: &str,
    max: u64,
) -> Result<(String, Vec<(String, Vec<u8>)>), Failure> {
    let (heads, repo) = open(&bundle)?;
    let (Some(mut repo), Some(first)) = (repo, heads.first().cloned()) else {
        return Ok((String::new(), Vec::new()));
    };
    let (mut files, mut held) = (Vec::new(), 0u64);
    each_file(
        &mut repo,
        std::slice::from_ref(&first),
        &mut |at, content| {
            let Content::Bytes(b) = content else {
                return Ok(());
            };
            if !at.path.starts_with(prefix) {
                return Ok(());
            }
            held += b.len() as u64;
            if held > max {
                return Err(fail("too_large", json!({ "max": max })));
            }
            files.push((at.path.to_string(), b));
            Ok(())
        },
    )?;
    Ok((first.1.to_string(), files))
}

fn branch_of(head: &str) -> &str {
    head.strip_prefix("refs/heads/")
        .or_else(|| head.strip_prefix("refs/tags/"))
        .unwrap_or(head)
}

/// An entry as a tree or as a file: a name may go from one to the other.
fn split(e: Option<Entry>, is_tree: impl Fn(&Entry) -> bool) -> (Option<ObjectId>, Option<Entry>) {
    match e {
        Some(e) if is_tree(&e) => (Some(e.id), None),
        e => (None, e),
    }
}

fn kind(k: EntryKind) -> &'static str {
    match k {
        EntryKind::Tree => "tree",
        EntryKind::Blob => "file",
        EntryKind::BlobExecutable => "executable",
        EntryKind::Link => "symlink",
        EntryKind::Commit => "submodule",
    }
}

/// The text with each e-mail address left out: trailers carry many.
fn without_emails(s: &str) -> String {
    static EMAIL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"\s*<?[\p{L}\p{N}._%+-]+@[\p{L}\p{N}-]+(\.[\p{L}\p{N}-]+)*\.\p{L}{2,}\b>?",
        )
        .expect("a valid pattern")
    });
    EMAIL.replace_all(s, "").into_owned()
}

/// Tickets a message names: `#12`, `SHOP-345`.
fn tickets(message: &str) -> Vec<String> {
    static TICKET: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?:^|[\s(\[,:])(#[0-9]{1,9}|[A-Z][A-Z0-9]{1,9}-[0-9]{1,9})\b")
            .expect("a valid pattern")
    });
    // Names of standards read the same.
    const STANDARDS: [&str; 7] = ["AES-", "CVE-", "ISO-", "RFC-", "SHA-", "UTF-", "CWE-"];
    let mut seen = HashSet::new();
    TICKET
        .captures_iter(message)
        .map(|c| c[1].to_string())
        .filter(|t| !STANDARDS.iter().any(|s| t.starts_with(s)))
        .filter(|t| seen.insert(t.clone()))
        .collect()
}

fn commit_row(id: &ObjectId, c: &CommitRef<'_>) -> Result<Value, Failure> {
    let (author, committer) = (c.author().map_err(bad)?, c.committer().map_err(bad)?);
    let message = c.message.to_str_lossy();
    let (message, _) = secrets::masked(&message, false);
    let mut helpers: Vec<String> = Vec::new();
    for line in message.lines() {
        let Some((token, value)) = line.split_once(':') else {
            continue;
        };
        let name = without_emails(value).trim().to_string();
        if token.trim().eq_ignore_ascii_case("co-authored-by") && !helpers.contains(&name) {
            helpers.push(name);
        }
    }
    let clean = without_emails(&message);
    let parents: Vec<String> = c.parents().map(|p| p.to_string()).collect();
    Ok(json!({
        "sha": id.to_string(),
        "parents": parents,
        "author": without_emails(&author.name.to_str_lossy()).trim(),
        "author_email": author.email.to_str_lossy().to_lowercase(),
        "authored_at": author.time().ok().map(|t| t.seconds),
        "committer": without_emails(&committer.name.to_str_lossy()).trim(),
        "committed_at": committer.time().ok().map(|t| t.seconds),
        "subject": clean.lines().next().unwrap_or_default().trim(),
        "message": clean.trim(),
        "co_authors": helpers,
        "tickets": tickets(&clean),
    }))
}

/// `records`: `commits` (each once), `changes` (each file a commit changed
/// from its parent; a merge has none) or `files` (those of each branch now).
pub(crate) fn read_git<'a, S: Source>(
    r: &Read,
    row: &Cols,
    file: &S,
    out: &'a mut Emit<'a>,
) -> Result<(), Failure> {
    let what = r.records.as_deref().unwrap_or_default();
    let r = r.with_record_columns();
    let (heads, repo) = open(file)?;
    let name = text(row, "repo").unwrap_or_default();
    let mut typed = Typed::new(&r, row, &[], out)?;
    let Some(mut repo) = repo else {
        return typed.finish();
    };
    let mut line = 0;
    let mut push = |mut rec: Value| -> Result<(), Failure> {
        rec["repo"] = json!(name);
        line += 1;
        push_record(&mut typed, line, &rec)
    };
    let mut trees: HashMap<ObjectId, ObjectId> = HashMap::new();
    if what == "files" {
        for (head, id) in &heads {
            let tree = repo.tree_of(id)?;
            let branch = branch_of(head);
            repo.diff(None, Some(&tree), &mut |path, _, new| match new {
                Some(e) => push(json!({
                    "branch": branch, "head": id.to_string(), "path": path,
                    "kind": kind(e.kind), "blob": e.id.to_string(),
                })),
                None => Ok(()),
            })?;
        }
        return typed.finish();
    }
    let mut branches = match what {
        "commits" => branches_of(&mut repo, &heads)?,
        _ => HashMap::new(),
    };
    let mut left: Vec<ObjectId> = heads.iter().map(|(_, id)| *id).collect();
    let mut seen: HashSet<ObjectId> = left.iter().copied().collect();
    left.dedup();
    while let Some(id) = left.pop() {
        repo.count()?;
        let bytes = repo.object(&id, Kind::Commit)?;
        let c = CommitRef::from_bytes(&bytes, gix_hash::Kind::Sha1).map_err(bad)?;
        let parents: Vec<ObjectId> = c.parents().collect();
        if what == "commits" {
            let mut rec = commit_row(&id, &c)?;
            let of = branches.remove(&id).unwrap_or(1);
            let names = heads.iter().enumerate();
            rec["branches"] = names
                .filter(|(i, _)| of & (1 << i) != 0)
                .map(|(_, (head, _))| branch_of(head))
                .collect();
            push(rec)?;
        } else if parents.len() < 2 {
            let before = match parents.first() {
                None => None,
                Some(p) => Some(match trees.get(p) {
                    Some(t) => *t,
                    None => {
                        let t = repo.tree_of(p)?;
                        trees.insert(*p, t);
                        t
                    }
                }),
            };
            changes(&mut repo, &id, before, c.tree(), &mut push)?;
        }
        left.extend(parents.into_iter().filter(|p| seen.insert(*p)));
    }
    typed.finish()
}

/// The branches that hold each commit: bit `n` for the `n`-th head. Empty for a
/// single head, which holds them all.
fn branches_of(
    repo: &mut Repo,
    heads: &[(String, ObjectId)],
) -> Result<HashMap<ObjectId, u64>, Failure> {
    let mut out: HashMap<ObjectId, u64> = HashMap::new();
    if heads.len() < 2 {
        return Ok(out);
    }
    // A connector gives fewer; a bundle from elsewhere may hold any number.
    if heads.len() > u64::BITS as usize {
        return Err(fail("too_large", json!({ "max_branches": u64::BITS })));
    }
    let mut left: Vec<(ObjectId, u64)> = Vec::new();
    for (i, (_, id)) in heads.iter().enumerate() {
        left.push((*id, 1 << i));
        // One branch at a time: a commit is opened once per branch at most.
        while let Some((id, bit)) = left.pop() {
            let of = out.entry(id).or_default();
            if *of & bit != 0 {
                continue;
            }
            *of |= bit;
            if out.len() as u64 > ROWS_MAX {
                return Err(fail("too_large", json!({ "max_rows": ROWS_MAX })));
            }
            let bytes = repo.object(&id, Kind::Commit)?;
            let c = CommitRef::from_bytes(&bytes, gix_hash::Kind::Sha1).map_err(bad)?;
            left.extend(c.parents().map(|p| (p, bit)));
        }
    }
    Ok(out)
}

fn changes(
    repo: &mut Repo,
    id: &ObjectId,
    before: Option<ObjectId>,
    after: ObjectId,
    push: &mut dyn FnMut(Value) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let (mut gone, mut come, mut held) = (Vec::new(), Vec::new(), 0);
    let sha = id.to_string();
    let row = |change: &str, path: &str, e: &Entry, from: Option<(&str, &Entry)>| {
        json!({
            "sha": sha, "path": path, "change": change, "kind": kind(e.kind),
            "blob": (change != "deleted").then(|| e.id.to_string()),
            "previous_path": from.map(|(p, _)| p).filter(|p| *p != path),
            "previous_blob": from.map(|(_, e)| e.id.to_string()),
        })
    };
    repo.diff(before.as_ref(), Some(&after), &mut |path, old, new| {
        if old.is_none() || new.is_none() {
            held += path.len();
            if held > PATHS_MAX {
                return Err(fail("too_large", json!({ "what": "paths" })));
            }
        }
        match (old, new) {
            (Some(o), Some(n)) => {
                let r = row("modified", &path, &n, Some((&path, &o)));
                push(r)?
            }
            (Some(o), None) => gone.push((path, o)),
            (None, Some(n)) => come.push((path, n)),
            (None, None) => {}
        }
        Ok(())
    })?;
    // The same content under another path is a move. Without the contents, a
    // move with an edit reads as a file gone and another come.
    let mut by_id: HashMap<ObjectId, Vec<usize>> = HashMap::new();
    for (i, (_, e)) in gone.iter().enumerate().rev() {
        by_id.entry(e.id).or_default().push(i);
    }
    let mut moved = HashSet::new();
    for (path, e) in &come {
        match by_id.get_mut(&e.id).and_then(Vec::pop) {
            Some(i) => {
                moved.insert(i);
                let (from, old) = &gone[i];
                push(row("renamed", path, e, Some((from, old))))?;
            }
            None => push(row("added", path, e, None))?,
        }
    }
    for (i, (path, e)) in gone.iter().enumerate() {
        if !moved.contains(&i) {
            push(row("deleted", path, e, Some((path, e))))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use super::*;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(dir)
            .args([
                "-c",
                "user.name=Ada",
                "-c",
                "user.email=Ada@Example.org",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn bundle(dir: &Path, refs: &[&str]) -> bytes::Bytes {
        git(
            dir,
            &[&["bundle", "create", "../out.bundle"], refs].concat(),
        );
        std::fs::read(dir.join("../out.bundle")).unwrap().into()
    }

    fn rows(file: &bytes::Bytes, records: &str) -> Result<Vec<Value>, Failure> {
        rows_of("git", file, records)
    }

    fn rows_of(format: &str, file: &bytes::Bytes, records: &str) -> Result<Vec<Value>, Failure> {
        let r: Read = serde_json::from_value(
            json!({ "as": "t", "from": "f", "format": format, "records": records }),
        )
        .unwrap();
        let mut cols = Cols::new();
        cols.insert("repo".into(), json!("shop/api"));
        let mut out = Vec::new();
        let mut emit = |b: arrow_array::RecordBatch| {
            let fields = b.schema();
            for i in 0..b.num_rows() {
                let mut row = serde_json::Map::new();
                for (f, c) in fields.fields().iter().zip(b.columns()) {
                    let v = arrow_cast::display::array_value_to_string(c, i).unwrap();
                    row.insert(f.name().clone(), v.into());
                }
                out.push(Value::Object(row));
            }
            Ok(())
        };
        crate::read(&r, &cols, file, None, &mut emit)?;
        Ok(out)
    }

    #[test]
    fn files_under_keeps_one_folder_of_the_first_branch() {
        let top = tempfile::tempdir().unwrap();
        let dir = top.path().join("repo");
        std::fs::create_dir_all(dir.join("kits/cold-room")).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("kits/cold-room/kit.yaml"), "kind: Kit\n").unwrap();
        std::fs::write(dir.join("README.md"), "hub\n").unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "start"]);
        let head = git(&dir, &["rev-parse", "HEAD"]);
        let file = bundle(&dir, &["main"]);
        let (commit, files) = files_under(file.clone(), "kits/", 1024).unwrap();
        assert_eq!(commit, head);
        assert_eq!(
            files,
            vec![(
                "kits/cold-room/kit.yaml".to_string(),
                b"kind: Kit\n".to_vec()
            )]
        );
        assert!(files_under(file, "kits/", 4).is_err(), "past its max");
    }

    #[test]
    fn a_bundle_gives_its_commits_their_changes_and_the_files_of_each_branch() {
        let top = tempfile::tempdir().unwrap();
        let dir = top.path().join("repo");
        std::fs::create_dir_all(dir.join("src/deep")).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("src/deep/a.rs"), "fn a() {}\n").unwrap();
        std::fs::write(dir.join("b.txt"), "b\n").unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "feat: start (#12)\n\nSee SHOP-7, in UTF-8, ask bob@example.org.\n\nCo-Authored-By: Helper Bot <bot@example.com>"]);
        let first = git(&dir, &["rev-parse", "HEAD"]);
        git(&dir, &["checkout", "-qb", "side"]);
        git(&dir, &["mv", "src/deep/a.rs", "src/c.rs"]);
        git(&dir, &["commit", "-qm", "move"]);
        git(&dir, &["checkout", "-q", "main"]);
        // A file becomes a folder of the same name.
        std::fs::remove_file(dir.join("b.txt")).unwrap();
        std::fs::create_dir(dir.join("b.txt")).unwrap();
        std::fs::write(dir.join("b.txt/in"), "b2\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-qm", "folder"]);
        git(&dir, &["merge", "-q", "--no-ff", "-m", "merge", "side"]);

        let file = bundle(&dir, &["main", "side"]);
        let commits = rows(&file, "commits").unwrap();
        assert_eq!(commits.len(), 4, "{commits:?}");
        let c = commits.iter().find(|c| c["sha"] == first).unwrap();
        assert_eq!(
            (&c["repo"], &c["author"]),
            (&json!("shop/api"), &json!("Ada"))
        );
        assert_eq!(c["author_email"], "ada@example.org");
        assert_eq!(c["subject"], "feat: start (#12)");
        assert_eq!(c["tickets"], r##"["#12","SHOP-7"]"##);
        assert_eq!(c["co_authors"], r#"["Helper Bot"]"#);
        // Each branch that holds the commit; `side` never got what came after it.
        let on = |subject: &str| {
            let c = commits.iter().find(|c| c["subject"] == subject).unwrap();
            c["branches"].as_str().unwrap().to_string()
        };
        assert_eq!(c["branches"], r#"["main","side"]"#);
        assert_eq!(on("move"), r#"["main","side"]"#);
        assert_eq!(on("folder"), r#"["main"]"#);
        assert_eq!(on("merge"), r#"["main"]"#);
        assert!(!c["message"].as_str().unwrap().contains('@'), "{c}");
        assert!(c["authored_at"].as_str().unwrap().starts_with("20"), "{c}");

        let changes = rows(&file, "changes").unwrap();
        let mut seen: Vec<String> = changes
            .iter()
            .map(|c| {
                let of = |k: &str| c[k].as_str().unwrap().to_string();
                format!("{} {} {}", of("change"), of("path"), of("previous_path"))
            })
            .collect();
        seen.sort();
        assert_eq!(
            seen,
            [
                "added b.txt ",
                "added b.txt/in ",
                "added src/deep/a.rs ",
                "deleted b.txt ",
                "renamed src/c.rs src/deep/a.rs"
            ]
        );

        let files = rows(&file, "files").unwrap();
        let of = |branch: &str| {
            let mut v: Vec<&str> = files
                .iter()
                .filter(|f| f["branch"] == branch)
                .map(|f| f["path"].as_str().unwrap())
                .collect();
            v.sort();
            v
        };
        assert_eq!(of("main"), ["b.txt/in", "src/c.rs"]);
        assert_eq!(of("side"), ["b.txt", "src/c.rs"]);
    }

    #[test]
    fn an_address_leaves_a_text_and_a_version_stays() {
        for (said, left) in [
            ("Ada <ada@example.org> did it", "Ada did it"),
            ("jos\u{e9}@ex\u{e4}mple.org", ""),
            ("bump react@18.2.0", "bump react@18.2.0"),
        ] {
            assert_eq!(without_emails(said), left);
        }
    }

    #[test]
    fn a_bundle_gives_its_code_and_says_what_it_could_not_read() {
        let top = tempfile::tempdir().unwrap();
        let dir = top.path().join("repo");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        let write = |name: &str, content: &[u8]| std::fs::write(dir.join(name), content).unwrap();
        write(
            "src/pay.rs",
            b"/// Pays.\npub fn pay() {\n    let api_key = \"q8w7e6r5t4\";\n    total(api_key);\n}\n",
        );
        write("README.md", b"# Shop\n\nHow to pay.\n");
        write("logo.png", b"\x89PNG\0\0");
        write("big.rs", "// x\n".repeat(300_000).as_bytes());
        write(
            "app.min.js",
            format!("var a={}1;", "1+".repeat(9_000)).as_bytes(),
        );
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "one"]);
        let head = git(&dir, &["rev-parse", "HEAD"]);
        let file = bundle(&dir, &["main"]);

        let mut states: Vec<String> = rows_of("code", &file, "files")
            .unwrap()
            .iter()
            .map(|f| {
                let of = |k: &str| f[k].as_str().unwrap().to_string();
                format!("{} {} {}", of("path"), of("state"), of("masked"))
            })
            .collect();
        states.sort();
        assert_eq!(
            states,
            [
                "README.md text 0",
                "app.min.js generated ",
                "big.rs too_large ",
                "logo.png binary ",
                "src/pay.rs read 1"
            ]
        );

        let symbols = rows_of("code", &file, "symbols").unwrap();
        assert_eq!(symbols.len(), 1, "{symbols:?}");
        let s = &symbols[0];
        assert_eq!((&s["full_name"], &s["line"]), (&json!("pay"), &json!("2")));
        assert_eq!(s["signature"], "pub fn pay() {");
        assert_eq!((&s["head"], &s["branch"]), (&json!(head), &json!("main")));

        let uses = rows_of("code", &file, "references").unwrap();
        assert_eq!(uses.len(), 1, "{uses:?}");
        assert_eq!(
            (&uses[0]["name"], &uses[0]["in_symbol"], &uses[0]["line"]),
            (&json!("total"), &json!("pay"), &json!("4"))
        );

        let passages = rows_of("code", &file, "passages").unwrap();
        assert_eq!(passages.len(), 2, "{passages:?}");
        let all = json!(passages).to_string();
        assert!(all.contains("How to pay."), "{all}");
        assert!(!all.contains("q8w7e6r5t4"), "{all}");
    }

    #[test]
    fn a_damaged_bundle_is_refused_and_an_empty_one_has_no_row() {
        let top = tempfile::tempdir().unwrap();
        let dir = top.path().join("repo");
        std::fs::create_dir(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a"), "a\n").unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "one"]);
        let file = bundle(&dir, &["main"]);
        assert!(rows(&file.slice(..file.len() - 30), "commits").is_err());
        let mut flipped = file.to_vec();
        let n = flipped.len();
        flipped[n - 25] ^= 0xff;
        assert!(rows(&flipped.into(), "commits").is_err());
        assert!(rows(&bytes::Bytes::from_static(b"hello\n"), "commits").is_err());
        let empty = bytes::Bytes::from_static(b"# v2 git bundle\n\n");
        assert_eq!(rows(&empty, "commits").unwrap().len(), 0);
    }

    /// The code of a real repository: how long it takes, what it could not read.
    #[test]
    #[ignore]
    fn a_real_repository_gives_its_code() {
        let dir = std::path::PathBuf::from(std::env::var("PNEX_TEST_REPO").unwrap());
        let top = tempfile::tempdir().unwrap();
        let at = top.path().join("b");
        // The files as they are now: one commit without those before it.
        let one = top.path().join("one.git");
        let from = format!("file://{}", dir.display());
        let to = one.to_str().unwrap();
        git(
            &dir,
            &[
                "clone",
                "-q",
                "--bare",
                "--depth=1",
                "--branch=main",
                &from,
                to,
            ],
        );
        git(&one, &["bundle", "create", at.to_str().unwrap(), "main"]);
        let file = bytes::Bytes::from(std::fs::read(&at).unwrap());
        println!("{} bytes", file.len());
        for records in pnex_core::pipeline::doc::CODE_RECORDS {
            let start = std::time::Instant::now();
            let got = rows_of("code", &file, records).unwrap();
            println!("{records}: {} rows in {:?}", got.len(), start.elapsed());
            if records == "files" {
                let mut states = BTreeMap::new();
                for f in &got {
                    *states.entry(f["state"].to_string()).or_insert(0) += 1;
                }
                println!("{states:?}");
            }
            assert!(!got.is_empty());
        }
    }

    /// `PNEX_TEST_REPO=<path> cargo test … -- --ignored`: the rows of a real
    /// repository against what git itself says.
    #[test]
    #[ignore]
    fn a_real_repository_reads_as_git_reads_it() {
        let dir = std::path::PathBuf::from(std::env::var("PNEX_TEST_REPO").unwrap());
        let top = tempfile::tempdir().unwrap();
        let at = top.path().join("b");
        git(
            &dir,
            &[
                "bundle",
                "create",
                "--version=3",
                at.to_str().unwrap(),
                "--filter=blob:none",
                "main",
            ],
        );
        // Version 3 only adds `@` lines for what a v2 reader cannot know.
        let raw = std::fs::read(&at).unwrap();
        let end = raw.find(b"\n\n").unwrap();
        let head: Vec<String> = String::from_utf8_lossy(&raw[..end])
            .lines()
            .skip(1)
            .filter(|l| !l.starts_with('@'))
            .map(str::to_string)
            .collect();
        let mut v2 = format!("# v2 git bundle\n{}\n\n", head.join("\n")).into_bytes();
        v2.extend_from_slice(&raw[end + 2..]);
        let file = bytes::Bytes::from(v2);
        println!("{} bytes", file.len());
        let count = |args: &[&str]| git(&dir, args).lines().filter(|l| !l.is_empty()).count();
        for (records, want) in [
            ("commits", count(&["rev-list", "main"])),
            (
                "changes",
                count(&["log", "--format=", "--name-status", "-M100%", "main"]),
            ),
            ("files", count(&["ls-tree", "-r", "main"])),
        ] {
            let start = std::time::Instant::now();
            let got = rows(&file, records).unwrap().len();
            println!("{records}: {got} rows in {:?}", start.elapsed());
            assert_eq!(got, want, "{records}");
        }
    }
}
