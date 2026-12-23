//! `tool.run`: a third-party program, run confined with a command the policy fixes (D1344).
//! It sees its own folders, ports and variables, never the identity of the outpost.

use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use pnex_confine::{Level, Rules};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::k8s::OUTPUT_MAX;
use crate::policy::{Action, Request, Tool, ToolOutput};
use crate::sql::{Rows, BYTES_MAX};

const OPEN_FILES: u64 = 256;
/// What a program needs to find a host and check its certificate.
const NETWORK_FILES: &[&str] = &[
    "/etc/resolv.conf",
    "/etc/hosts",
    "/etc/nsswitch.conf",
    "/etc/ssl",
    "/etc/pki",
];

/// The program of the policy, open, or the reason to run nothing.
fn program(path: &Path, sha256: &str) -> Result<std::fs::File, &'static str> {
    let mut file = std::fs::File::open(path).map_err(|_| "tool_missing")?;
    let found = crate::files::sha256_of(&mut file).map_err(|_| "tool_missing")?;
    if found != sha256 {
        return Err("tool_changed");
    }
    Ok(file)
}

/// Up to `max` bytes. The rest is read and dropped: a full pipe would block the program.
async fn drain(mut from: impl AsyncRead + Unpin, max: usize) -> std::io::Result<(Vec<u8>, bool)> {
    let mut kept = Vec::new();
    (&mut from).take(max as u64).read_to_end(&mut kept).await?;
    let more = tokio::io::copy(&mut from, &mut tokio::io::sink()).await?;
    Ok((kept, more > 0))
}

/// The text without the secrets given to the program.
fn masked(output: &[u8], secrets: &[String]) -> String {
    let mut text = String::from_utf8_lossy(output).into_owned();
    for secret in secrets.iter().filter(|s| !s.is_empty()) {
        // A JSON output escapes quotes, backslashes and line ends.
        let escaped = json!(secret).to_string();
        for form in [secret.as_str(), &escaped[1..escaped.len() - 1]] {
            text = text.replace(form, "***");
        }
    }
    text
}

/// Ends the program and what it started.
struct Group(Option<rustix::process::Pid>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
    }
}

pub async fn run(target: &Tool, action: &Action, request: &Request) -> Result<Rows, &'static str> {
    play(target, action, request, false).await
}

/// `local`: its ports are ours on the loopback, so it needs no name and no UDP.
pub(crate) async fn play(
    target: &Tool,
    action: &Action,
    request: &Request,
    local: bool,
) -> Result<Rows, &'static str> {
    let Request::ToolRun { argv, output } = request else {
        return Err("not_in_policy");
    };
    let sha256 = target
        .sha256
        .get(std::env::consts::ARCH)
        .ok_or("tool_missing")?
        .clone();
    let path = target.path.clone();
    let file = tokio::task::spawn_blocking(move || program(&path, &sha256))
        .await
        .map_err(|_| "tool_missing")??;
    // The file that was checked, whatever takes its place on the disk.
    let checked = PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));

    let mut cmd = tokio::process::Command::new(&checked);
    cmd.arg0(target.path.file_name().unwrap_or_default())
        .args(argv)
        .env_clear()
        .envs(target.ca_file.iter().map(|ca| ("SSL_CERT_FILE", ca)))
        .envs(&target.env)
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    let mut secrets = Vec::new();
    for (name, from) in &target.env_files {
        let secret = crate::secret(from)?;
        cmd.env(name, &secret);
        secrets.push(secret);
    }
    let mut read = target.read.clone();
    read.extend(target.ca_file.clone());
    if read.iter().any(|p| !p.exists()) {
        return Err("source_unreachable");
    }
    if !target.ports.is_empty() && !local {
        let present = NETWORK_FILES.iter().map(PathBuf::from);
        read.extend(present.filter(|p| p.exists()));
    }
    let rules = Rules {
        read,
        execute: vec![checked],
        connect: target.ports.clone(),
        tcp_only: local,
        data: target.memory_mb << 20,
        open_files: OPEN_FILES,
        ..Rules::default()
    };
    pnex_confine::confine(&mut cmd, &rules, Level::Strict).map_err(|e| {
        tracing::error!("the kernel cannot confine a tool: {e}");
        "tool_not_confined"
    })?;

    let at = chrono::Utc::now().to_rfc3339();
    let mut child = cmd.spawn().map_err(|e| {
        tracing::error!("a tool did not start: {e}");
        "tool_not_started"
    })?;
    let pid = child.id().and_then(|id| i32::try_from(id).ok());
    let group = Group(pid.and_then(rustix::process::Pid::from_raw));
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err("tool_not_started");
    };
    let max = match output {
        ToolOutput::Text => OUTPUT_MAX,
        ToolOutput::Json => BYTES_MAX,
    };
    let work = async {
        let (out, err, status) = tokio::join!(drain(stdout, max), drain(stderr, max), child.wait());
        Ok::<_, std::io::Error>((out?, err?, status?))
    };
    let done = tokio::time::timeout(Duration::from_secs(action.timeout_secs), work).await;
    drop(group);
    let ((out, long), (err, _), status) =
        done.map_err(|_| "timeout")?.map_err(|_| "tool_failed")?;
    let out = masked(&out, &secrets);

    let mut rows = Rows::default();
    match output {
        // An exit code is an answer, as for a probe.
        ToolOutput::Text => {
            let row = json!({
                "at": at, "exit_code": status.code(),
                // Two long outputs with the same start must not look the same.
                "sha256": (!long).then(|| crate::sha256(out.as_bytes())),
                "output": out, "errors": masked(&err, &secrets), "truncated": long,
            });
            rows.push(row, action.max_rows);
            rows.truncated |= long;
        }
        ToolOutput::Json => {
            if !status.success() {
                tracing::warn!(code = status.code(), "a tool failed");
                return Err("tool_failed");
            }
            if long {
                return Err("output_too_long");
            }
            let found = match serde_json::from_str(&out).map_err(|_| "output_invalid")? {
                Value::Array(items) => items,
                one => vec![one],
            };
            for row in found {
                if !rows.push(row, action.max_rows) {
                    break;
                }
            }
        }
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::{Policy, Target};

    const EXAMPLE: &str = include_str!("../../../deploy/outpost/policy.example.yaml");
    const TOOL: &str = include_str!("../tests/tool.c");

    #[test]
    fn a_secret_is_masked_in_json_too() {
        let secret = r#"a"b\c"#.to_string();
        let out = format!("{secret} {}", json!({ "pass": secret }));
        let masked = masked(out.as_bytes(), &[secret]);
        assert_eq!(masked, r#"*** {"pass":"***"}"#);
    }

    struct Trial {
        dir: PathBuf,
        target: Tool,
        action: Action,
    }

    impl Trial {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("pnex-tool-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(dir.join("open")).unwrap();
            std::fs::write(dir.join("secret"), "s3cr3t-value\n").unwrap();
            std::fs::write(dir.join("open/data.json"), r#"[{"a":1},{"a":2},{"a":3}]"#).unwrap();
            std::fs::write(dir.join("tool.c"), TOOL).unwrap();
            let path = dir.join("tool");
            let built = std::process::Command::new("cc")
                .args(["-static", "-o"])
                .args([&path, &dir.join("tool.c")])
                .status()
                .expect("a C compiler");
            assert!(built.success());
            let mut policy = Policy::parse(EXAMPLE).unwrap();
            let Some(Target::Tool(mut target)) = policy.targets.remove("backup-store") else {
                panic!("a tool in the example");
            };
            let sum = crate::sha256(&std::fs::read(&path).unwrap());
            target.sha256 = [(std::env::consts::ARCH.to_string(), sum)].into();
            target.path = path;
            target.env = [("PLAIN".to_string(), "shown".to_string())].into();
            target.env_files = [("SECRET".to_string(), dir.join("secret"))].into();
            target.read = vec![dir.join("open")];
            target.ports = vec![];
            target.ca_file = None;
            let mut action = policy.actions.remove(0);
            (action.timeout_secs, action.max_rows) = (5, 2);
            Self {
                dir,
                target,
                action,
            }
        }

        async fn run(&self, output: ToolOutput, argv: &[&str]) -> Result<Rows, &'static str> {
            let argv = argv.iter().map(|s| s.to_string()).collect();
            run(
                &self.target,
                &self.action,
                &Request::ToolRun { argv, output },
            )
            .await
        }
    }

    impl Drop for Trial {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[tokio::test]
    async fn a_tool_gives_rows_or_a_dated_text_without_its_secrets() {
        let t = Trial::new();
        let data = t.dir.join("open/data.json");
        let data = data.to_str().unwrap();
        let rows = t.run(ToolOutput::Json, &["cat", data]).await.unwrap();
        assert_eq!((rows.rows.len(), rows.truncated), (2, true));
        assert_eq!(rows.rows[0], json!({ "a": 1 }));

        let rows = t.run(ToolOutput::Text, &["env"]).await.unwrap();
        let row = &rows.rows[0];
        assert_eq!(
            row["output"], "PLAIN=shown\nSECRET=***\n",
            "nothing else is given"
        );
        assert_eq!(row["exit_code"], 0);
        let rows = t.run(ToolOutput::Text, &["fail"]).await.unwrap();
        assert_eq!(
            (&rows.rows[0]["exit_code"], &rows.rows[0]["errors"]),
            (&json!(3), &json!("broken\n"))
        );

        assert_eq!(
            t.run(ToolOutput::Json, &["fail"]).await.unwrap_err(),
            "tool_failed"
        );
        assert_eq!(
            t.run(ToolOutput::Json, &["env"]).await.unwrap_err(),
            "output_invalid"
        );
    }

    #[tokio::test]
    async fn a_tool_is_stopped_with_what_it_started_and_never_floods() {
        let mut t = Trial::new();
        t.action.timeout_secs = 1;
        let started = std::time::Instant::now();
        assert_eq!(
            t.run(ToolOutput::Text, &["hang"]).await.unwrap_err(),
            "timeout"
        );
        assert!(started.elapsed() < Duration::from_secs(4));
        t.action.timeout_secs = 20;
        let rows = t.run(ToolOutput::Text, &["flood"]).await.unwrap();
        assert!(rows.truncated && rows.rows[0]["sha256"].is_null());
        assert_eq!(
            t.run(ToolOutput::Json, &["flood"]).await.unwrap_err(),
            "output_too_long"
        );
    }

    #[tokio::test]
    async fn a_tool_is_the_one_of_the_policy_and_stays_in_its_folders() {
        let mut t = Trial::new();
        let private = t.dir.join("secret");
        let outside = [private.to_str().unwrap(), "/proc/self/environ"];
        for path in outside {
            let rows = t.run(ToolOutput::Text, &["cat", path]).await.unwrap();
            assert_eq!(rows.rows[0]["exit_code"], 1, "{path}");
            assert_eq!(rows.rows[0]["output"], "");
        }
        let path = t.target.path.clone();
        let mut changed = std::fs::read(&path).unwrap();
        changed.push(0);
        std::fs::write(&path, changed).unwrap();
        assert_eq!(
            t.run(ToolOutput::Text, &["env"]).await.unwrap_err(),
            "tool_changed"
        );
        t.target.path = t.dir.join("absent");
        assert_eq!(
            t.run(ToolOutput::Text, &["env"]).await.unwrap_err(),
            "tool_missing"
        );
        t.target.sha256.clear();
        assert_eq!(
            t.run(ToolOutput::Text, &["env"]).await.unwrap_err(),
            "tool_missing"
        );
    }
}
