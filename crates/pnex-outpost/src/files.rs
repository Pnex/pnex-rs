//! `file.stat`: size, date and fingerprint of a file in a folder mounted read-only.

use std::io::Read;
use std::path::Path;

use rustix::fs::{openat2, Mode, OFlags, ResolveFlags};
use rustix::io::Errno;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::policy::{Action, Folder, Request};
use crate::sql::Rows;

/// Past this, size and date are given without a fingerprint.
const HASH_MAX: u64 = 256 * 1024 * 1024;

pub(crate) fn sha256_of(mut content: impl Read) -> std::io::Result<String> {
    let (mut hash, mut part) = (Sha256::new(), [0; 64 * 1024]);
    loop {
        match content.read(&mut part)? {
            0 => return Ok(hex::encode(hash.finalize())),
            n => hash.update(&part[..n]),
        }
    }
}

fn stat(root: &Path, path: &str) -> Result<Option<Value>, &'static str> {
    let code = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::PermissionDenied => "denied_by_source",
        _ => "source_unreachable",
    };
    let root = std::fs::File::open(root).map_err(code)?;
    // The kernel keeps the whole way inside the folder, links included, as a ConfigMap has.
    // Everything after reads this one open file: no link can take its place in between.
    let opened = openat2(
        &root,
        path,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_MAGICLINKS,
    );
    let mut file = match opened {
        Ok(file) => std::fs::File::from(file),
        Err(Errno::NOENT) => return Ok(None),
        Err(Errno::XDEV | Errno::LOOP) => return Err("denied_by_source"),
        Err(e) => return Err(code(e.into())),
    };
    let meta = file.metadata().map_err(code)?;
    // A pipe or a device would block or never end.
    if !meta.is_file() {
        return Err("query_invalid");
    }
    let mut sha256 = None;
    if meta.len() <= HASH_MAX {
        sha256 = Some(sha256_of((&mut file).take(HASH_MAX)).map_err(code)?);
    }
    let modified = meta
        .modified()
        .map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339());
    Ok(Some(json!({
        "path": path, "size": meta.len(), "modified_at": modified.ok(), "sha256": sha256,
        "at": chrono::Utc::now().to_rfc3339(),
    })))
}

/// No row says that the file is absent, which is an answer.
pub async fn read(
    target: &Folder,
    action: &Action,
    request: &Request,
) -> Result<Rows, &'static str> {
    let Request::FileStat { path } = request else {
        return Err("not_in_policy");
    };
    let (root, path) = (target.root.clone(), path.clone());
    let work = tokio::task::spawn_blocking(move || stat(&root, &path));
    let found = tokio::time::timeout(std::time::Duration::from_secs(action.timeout_secs), work)
        .await
        .map_err(|_| "timeout")?
        .map_err(|_| "source_unreachable")??;
    let mut out = Rows::default();
    if let Some(row) = found {
        out.push(row, action.max_rows);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_described_and_a_link_never_leaves_the_folder() {
        let base = std::env::temp_dir().join(format!("pnex-outpost-files-{}", std::process::id()));
        let root = base.join("root");
        std::fs::create_dir_all(root.join("..data")).unwrap();
        std::fs::write(root.join("..data/app.yaml"), "mode: demo\n").unwrap();
        std::fs::write(base.join("outside"), "private").unwrap();
        // As Kubernetes mounts a ConfigMap.
        let _ = std::os::unix::fs::symlink("..data/app.yaml", root.join("app.yaml"));
        let _ = std::os::unix::fs::symlink("../outside", root.join("leak"));
        let row = stat(&root, "app.yaml").unwrap().unwrap();
        assert_eq!(row["size"], 11);
        assert_eq!(row["sha256"], crate::sha256(b"mode: demo\n"));
        assert_eq!(stat(&root, "absent"), Ok(None));
        assert_eq!(stat(&root, "leak"), Err("denied_by_source"));
        assert_eq!(stat(&root, "..data"), Err("query_invalid"));
        std::fs::remove_dir_all(base).unwrap();
    }
}
