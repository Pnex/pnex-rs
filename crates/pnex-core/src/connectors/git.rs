//! What a pipeline reads on a `git` connector (code-map.md D1368): the history
//! of some repositories of one git server, over HTTP.

use serde::{Deserialize, Serialize};

pub const REPOSITORIES_MAX: usize = 50;
pub const REFS_MAX: usize = 20;
/// Bytes of a file taken with `contents`: a larger one is data, not code.
pub const FILE_MAX: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GitQuery {
    /// Paths on the server, as in their clone address (`group/shop-api.git`).
    pub repositories: Vec<String>,
    /// Branches read in each repository; absent = its default branch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<String>,
    /// Instead of branches, the last tag of each repository that matches this glob
    /// (`v*`): numbers in the names compare as numbers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_tag: Option<String>,
    /// The files of each branch as they are now, for a `read` of `format:
    /// code`, instead of the history without them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub contents: bool,
}

/// The name a repository has in the rows: its path without `.git`.
pub fn repo_name(path: &str) -> &str {
    path.strip_suffix(".git").unwrap_or(path)
}

/// The last of these tags by version: `v1.10` comes after `v1.9`.
/// shortcut: `v1.0-rc1` comes after `v1.0`, name them apart with the glob.
pub fn latest<'a>(tags: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    // Runs of digits and of other characters, in turn.
    let parts = |t: &str| {
        let mut out: Vec<(u64, String)> = Vec::new();
        for run in t
            .as_bytes()
            .chunk_by(|a, b| a.is_ascii_digit() == b.is_ascii_digit())
        {
            let run = String::from_utf8_lossy(run).into_owned();
            out.push(match run.parse() {
                Ok(n) => (n, String::new()),
                Err(_) => (0, run),
            });
        }
        out
    };
    tags.max_by(|a, b| parts(a).cmp(&parts(b)).then(a.cmp(b)))
}

impl GitQuery {
    /// The field that is wrong.
    pub fn check(&self) -> Option<&'static str> {
        let path = |p: &String| {
            p.len() <= super::FIELD_MAX
                && p.split('/').all(|s| !matches!(s, "" | "." | ".."))
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "/._-~".contains(c))
        };
        // A branch goes in a line of the git protocol: no space, no control.
        let branch = |b: &String| {
            !b.is_empty() && b.len() <= super::FIELD_MAX && b.chars().all(|c| c.is_ascii_graphic())
        };
        let mut names = std::collections::HashSet::new();
        let repositories = (1..=REPOSITORIES_MAX).contains(&self.repositories.len())
            && self.repositories.iter().all(path)
            && self.repositories.iter().all(|p| names.insert(repo_name(p)));
        if !repositories {
            return Some("repositories");
        }
        if self.refs.len() > REFS_MAX || !self.refs.iter().all(branch) {
            return Some("refs");
        }
        let tag = |t: &String| branch(t) && self.refs.is_empty();
        (!self.latest_tag.iter().all(tag)).then_some("latest_tag")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repository_is_a_plain_path_named_once() {
        let of = |repositories: &[&str], refs: &[&str]| {
            GitQuery {
                repositories: repositories.iter().map(|s| s.to_string()).collect(),
                refs: refs.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            }
            .check()
        };
        assert_eq!(of(&["shop/api.git", "shop/front"], &["main"]), None);
        for wrong in [
            "",
            "/shop/api",
            "shop/../x",
            "shop//x",
            "a?b",
            "a b",
            "a%2fb",
        ] {
            assert_eq!(of(&[wrong], &[]), Some("repositories"), "{wrong}");
        }
        assert_eq!(of(&[], &[]), Some("repositories"));
        assert_eq!(of(&["a/b", "a/b.git"], &[]), Some("repositories"));
        assert_eq!(of(&["a/b"], &["ma in"]), Some("refs"));
        assert_eq!(of(&["a/b"], &["main\n"]), Some("refs"));
        let mut q = GitQuery {
            repositories: vec!["a/b".into()],
            latest_tag: Some("v*".into()),
            ..Default::default()
        };
        assert_eq!(q.check(), None);
        q.refs = vec!["main".into()];
        assert_eq!(q.check(), Some("latest_tag"));
    }

    #[test]
    fn the_last_tag_is_the_highest_version() {
        for (tags, last) in [
            (&["v1.9", "v1.10", "v1.2.30"][..], Some("v1.10")),
            (
                &["r2025-12-31", "r2026-07-01", "r2026-04-01"],
                Some("r2026-07-01"),
            ),
            (&["v1.0", "v1.0.1"], Some("v1.0.1")),
            (&[], None),
        ] {
            assert_eq!(latest(tags.iter().copied()), last, "{tags:?}");
        }
    }
}
