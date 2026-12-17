//! Confinement of the media decoder (media.md D160, R10).
//!
//! ffmpeg decodes untrusted bytes. It gets them on stdin and writes PCM on
//! stdout; it needs no network and no file write. Bubblewrap needs user
//! namespaces, refused on hardened hosts (Ubuntu 24.04 AppArmor) and in
//! unprivileged containers, so the default confinement only uses what an
//! unprivileged process may apply to itself before `exec` (`pnex-confine`): a read-only
//! filesystem, no network, bounded memory and files.
//!
//! [`SandboxMode::Bwrap`] adds bubblewrap on top where namespaces work.

use pnex_confine::{landlock_available, Level, Rules};

/// How the decoder is confined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxMode {
    /// seccomp + Landlock + rlimits (default).
    Kernel,
    /// [`SandboxMode::Kernel`] inside bubblewrap with empty namespaces.
    Bwrap {
        program: String,
        ro_binds: Vec<String>,
    },
    /// Rlimits and parent-death signal only (development).
    None,
}

/// Address-space cap of the decoder process (ffmpeg needs little).
pub const DECODER_MAX_MEMORY: u64 = 1024 * 1024 * 1024;
/// Open file cap of the decoder process.
const DECODER_MAX_FILES: u64 = 64;

/// Wraps `argv` for the mode (bubblewrap prefix), returns the final argv.
pub fn wrap_argv(mode: &SandboxMode, argv: Vec<String>) -> Vec<String> {
    let SandboxMode::Bwrap { program, ro_binds } = mode else {
        return argv;
    };
    let mut out = vec![program.clone()];
    for dir in ["/usr", "/lib", "/lib64", "/bin", "/sbin", "/etc"] {
        out.extend(["--ro-bind-try".into(), dir.into(), dir.into()]);
    }
    for dir in ro_binds {
        out.extend(["--ro-bind-try".into(), dir.clone(), dir.clone()]);
    }
    out.extend(
        [
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/tmp",
            "--unshare-all",
            "--die-with-parent",
            "--new-session",
            "--clearenv",
            "--",
        ]
        .map(String::from),
    );
    out.extend(argv);
    out
}

/// Installs the confinement on `cmd`, applied in the child right before `exec`.
/// `max_memory`: `RLIMIT_AS` in bytes, 0 = none (an ONNX runtime reserves far more address
/// space than it touches).
pub fn confine(cmd: &mut tokio::process::Command, mode: &SandboxMode, max_memory: u64) {
    let rules = Rules {
        read: vec!["/".into()],
        execute: vec!["/".into()],
        address_space: max_memory,
        open_files: DECODER_MAX_FILES,
        ..Rules::default()
    };
    let level = match mode {
        SandboxMode::None => Level::Limits,
        _ => Level::BestEffort,
    };
    if level == Level::BestEffort && !landlock_available() {
        tracing::warn!("Landlock unavailable: media decoder confined by seccomp and rlimits only");
    }
    // Best effort never fails.
    let _ = pnex_confine::confine(cmd, &rules, level);
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::process::Stdio;

    async fn run(script: &str, mode: Option<&SandboxMode>) -> std::process::Output {
        let mut cmd = tokio::process::Command::new("/bin/bash");
        cmd.arg("-c")
            .arg(script)
            .env_clear()
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(mode) = mode {
            confine(&mut cmd, mode, DECODER_MAX_MEMORY);
        }
        cmd.output().await.expect("spawn bash")
    }

    async fn run_confined(script: &str) -> std::process::Output {
        run(script, Some(&SandboxMode::Kernel)).await
    }

    #[tokio::test]
    async fn confined_child_has_no_network() {
        if !std::path::Path::new("/bin/bash").exists() {
            return;
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                drop(sock);
            }
        });
        let script = format!("exec 3<>/dev/tcp/127.0.0.1/{port} && echo connected");
        // Control: the same script reaches the listener when unconfined.
        let open = run(&script, None).await;
        assert!(String::from_utf8_lossy(&open.stdout).contains("connected"));
        let out = run_confined(&script).await;
        assert!(
            !String::from_utf8_lossy(&out.stdout).contains("connected"),
            "socket must be refused"
        );
    }

    #[tokio::test]
    async fn confined_child_cannot_write_files() {
        if !std::path::Path::new("/bin/bash").exists() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("pnex-sandbox-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let control = dir.join("control");
        let ok = run(&format!("echo x > {}", control.display()), None).await;
        assert!(ok.status.success() && control.exists(), "control write");
        let target = dir.join("x");
        let out = run_confined(&format!("echo pwned > {} && echo wrote", target.display())).await;
        assert!(!String::from_utf8_lossy(&out.stdout).contains("wrote"));
        let written = std::fs::read_to_string(&target).unwrap_or_default();
        assert!(written.is_empty(), "file must stay empty or absent");
        // An empty file escapes RLIMIT_FSIZE: only Landlock refuses it.
        let empty = dir.join("empty");
        run_confined(&format!(": > {}", empty.display())).await;
        if landlock_available() {
            assert!(!empty.exists(), "Landlock must refuse file creation");
        } else {
            eprintln!("Landlock unavailable: creation check skipped");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn confined_child_still_runs_and_pipes() {
        if !std::path::Path::new("/bin/bash").exists() {
            return;
        }
        let out = run_confined("printf ok").await;
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "ok");
    }

    #[test]
    fn bwrap_prefix_isolates_everything() {
        let argv = wrap_argv(
            &SandboxMode::Bwrap {
                program: "bwrap".into(),
                ro_binds: vec!["/opt/ffmpeg".into()],
            },
            vec!["ffmpeg".into(), "-i".into(), "pipe:0".into()],
        );
        assert_eq!(argv[0], "bwrap");
        assert!(argv
            .windows(3)
            .any(|w| w == ["--ro-bind-try", "/opt/ffmpeg", "/opt/ffmpeg"]));
        assert!(argv.contains(&"--unshare-all".to_string()));
        let sep = argv.iter().position(|a| a == "--").unwrap();
        assert_eq!(&argv[sep + 1..], ["ffmpeg", "-i", "pipe:0"]);
        assert_eq!(
            wrap_argv(&SandboxMode::Kernel, vec!["ffmpeg".into()]),
            ["ffmpeg"]
        );
    }
}
