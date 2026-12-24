//! Confines a child process (it-operations.md D1344, media.md D160, R10), with what an
//! unprivileged process may give up by itself before `exec`. It works in a hardened
//! container, where the user namespaces that bubblewrap needs are refused.
//!
//! - Landlock: only the files and the TCP ports of the [`Rules`], never a write;
//! - seccomp: no socket without a port in the rules, else TCP and UDP over IP only. No
//!   `io_uring`, which goes round seccomp. A foreign syscall ABI kills the process;
//! - rlimits: memory, open files, no file growth, no core dump;
//! - `PR_SET_PDEATHSIG`: the child dies with its parent.
//!
//! UDP stays open next to a TCP port, because a name needs it: Landlock has no rule for it.
//! `tcp_only` closes it. Landlock knows the port, not the host.
//! The network around the process bounds where it goes.

use std::path::PathBuf;

/// What the child may use. Everything else is refused.
#[derive(Debug, Clone, Default)]
pub struct Rules {
    /// Files and folders it may read.
    pub read: Vec<PathBuf>,
    /// Programs it may run, or folders of programs.
    pub execute: Vec<PathBuf>,
    /// TCP ports it may connect to.
    pub connect: Vec<u16>,
    /// No UDP next to these ports: for a program that is given an address, not a name.
    pub tcp_only: bool,
    /// `RLIMIT_AS` in bytes, 0 = none. A Go or ONNX program reserves far more than it uses.
    pub address_space: u64,
    /// `RLIMIT_DATA` in bytes, 0 = none: the memory it can really write.
    pub data: u64,
    pub open_files: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// Rlimits and parent-death signal only (development).
    Limits,
    /// Goes on without Landlock when the kernel has none.
    BestEffort,
    /// Refuses to start when the kernel cannot apply every rule (Linux 6.2, or 6.7 with a port).
    Strict,
}

#[cfg(target_os = "linux")]
mod linux {
    use std::io::{Error, Result};
    use std::path::Path;

    use super::{Level, Rules};
    use landlock::{
        Access, AccessFs, AccessNet, BitFlags, CompatLevel, Compatible, NetPort, PathBeneath,
        PathFd, Ruleset, RulesetAttr, RulesetCreated, RulesetCreatedAttr, RulesetStatus, Scope,
        ABI,
    };

    const AUDIT_ARCH: u32 = if cfg!(target_arch = "x86_64") {
        0xC000_003E
    } else if cfg!(target_arch = "aarch64") {
        0xC000_00B7
    } else {
        0
    };
    /// x32 syscalls on x86_64 carry this bit: denied with the rest.
    const X32_SYSCALL_BIT: u32 = 0x4000_0000;
    const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
    const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
    const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;

    fn jump(code: u32, k: u32, jt: u8, jf: u8) -> libc::sock_filter {
        libc::sock_filter {
            code: code as u16,
            jt,
            jf,
            k,
        }
    }

    fn stmt(code: u32, k: u32) -> libc::sock_filter {
        jump(code, k, 0, 0)
    }

    /// Low half of argument `i` in `seccomp_data`: both architectures are little-endian.
    fn arg(i: u32) -> u32 {
        16 + 8 * i
    }

    /// `network`: TCP and UDP sockets over IP are allowed, and no other.
    fn seccomp_program(network: bool, tcp_only: bool) -> Vec<libc::sock_filter> {
        let load = |at| stmt(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, at);
        let eq = |k, jt, jf| jump(libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K, k, jt, jf);
        let ge = |k, jt, jf| jump(libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K, k, jt, jf);
        let has = |k, jt, jf| jump(libc::BPF_JMP | libc::BPF_JSET | libc::BPF_K, k, jt, jf);
        let ret = |k| stmt(libc::BPF_RET | libc::BPF_K, k);
        let allow = ret(SECCOMP_RET_ALLOW);
        let deny = ret(SECCOMP_RET_ERRNO | libc::EACCES as u32);
        let mut p = vec![
            load(4),
            eq(AUDIT_ARCH, 1, 0),
            ret(SECCOMP_RET_KILL_PROCESS),
            load(0),
            ge(X32_SYSCALL_BIT, 0, 1),
            deny,
            eq(libc::SYS_io_uring_setup as u32, 0, 1),
            deny,
        ];
        if network {
            // TCP fast open connects without `connect`, the only call Landlock checks.
            for (call, flags) in [
                (libc::SYS_sendto, 3),
                (libc::SYS_sendmsg, 2),
                (libc::SYS_sendmmsg, 3),
            ] {
                p.extend([
                    eq(call as u32, 0, 4),
                    load(arg(flags)),
                    has(libc::MSG_FASTOPEN as u32, 0, 1),
                    deny,
                    allow,
                ]);
            }
            if tcp_only {
                p.extend([
                    eq(libc::SYS_socket as u32, 0, 5),
                    load(arg(1)),
                    stmt(libc::BPF_ALU | libc::BPF_AND | libc::BPF_K, 0xf),
                    eq(libc::SOCK_DGRAM as u32, 0, 1),
                    deny,
                    load(0),
                ]);
            }
            // The protocol counts: Landlock does not see a connection over MPTCP or SCTP.
            p.extend([
                eq(libc::SYS_socket as u32, 0, 15),
                load(arg(0)),
                eq(libc::AF_INET as u32, 1, 0),
                eq(libc::AF_INET6 as u32, 0, 11),
                load(arg(1)),
                stmt(libc::BPF_ALU | libc::BPF_AND | libc::BPF_K, 0xf),
                eq(libc::SOCK_STREAM as u32, 0, 3),
                load(arg(2)),
                eq(0, 5, 0),
                eq(libc::IPPROTO_TCP as u32, 4, 5),
                eq(libc::SOCK_DGRAM as u32, 0, 4),
                load(arg(2)),
                eq(0, 1, 0),
                eq(libc::IPPROTO_UDP as u32, 0, 1),
                allow,
                deny,
            ]);
        } else {
            p.extend([eq(libc::SYS_socket as u32, 0, 1), deny]);
        }
        p.push(allow);
        p
    }

    fn refused(e: impl std::fmt::Display) -> Error {
        Error::other(e.to_string())
    }

    fn rule(path: &Path, access: BitFlags<AccessFs>) -> Result<PathBeneath<PathFd>> {
        let fd = PathFd::new(path).map_err(refused)?;
        // The kernel refuses the rights of a folder on a file.
        let access = if path.is_dir() {
            access
        } else {
            access & AccessFs::from_file(ABI::V4)
        };
        Ok(PathBeneath::new(fd, access))
    }

    /// Prepared in the parent: nothing may allocate after the fork.
    fn landlock_ruleset(rules: &Rules, strict: bool) -> Result<RulesetCreated> {
        // Without a socket, the network rules add nothing: an older kernel is enough.
        let network = !strict || !rules.connect.is_empty();
        let level = if strict {
            CompatLevel::HardRequirement
        } else {
            CompatLevel::BestEffort
        };
        // V3: without it, a file can be emptied by its path.
        let fs = if strict { ABI::V3 } else { ABI::V4 };
        let mut asked = Ruleset::default()
            .set_compatibility(level)
            .handle_access(AccessFs::from_all(fs))
            .map_err(refused)?;
        if network {
            asked = asked
                .handle_access(AccessNet::from_all(ABI::V4))
                .map_err(refused)?;
        }
        // Signals to the parent: a bonus of Linux 6.12.
        let mut set = asked
            .set_compatibility(CompatLevel::BestEffort)
            .scope(Scope::from_all(ABI::V6))
            .map_err(refused)?
            .set_compatibility(level)
            .create()
            .map_err(refused)?;
        for path in &rules.read {
            let read = AccessFs::ReadFile | AccessFs::ReadDir;
            set = set.add_rule(rule(path, read)?).map_err(refused)?;
        }
        for path in &rules.execute {
            // To run a file, the kernel also opens it for reading.
            let run = AccessFs::Execute | AccessFs::ReadFile;
            set = set.add_rule(rule(path, run)?).map_err(refused)?;
        }
        for port in &rules.connect {
            set = set
                .add_rule(NetPort::new(*port, AccessNet::ConnectTcp))
                .map_err(refused)?;
        }
        Ok(set)
    }

    /// Whether this kernel (and the seccomp profile of the container) has Landlock.
    pub fn landlock_available() -> bool {
        let abi = unsafe {
            // SAFETY: with a null attribute and this flag, the call only gives a version.
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                std::ptr::null::<u8>(),
                0usize,
                1u32,
            )
        };
        abi > 0
    }

    /// Installs the confinement on `cmd`, applied in the child right before `exec`.
    pub fn confine(cmd: &mut tokio::process::Command, rules: &Rules, level: Level) -> Result<()> {
        let kernel = level != Level::Limits;
        let strict = level == Level::Strict;
        let program = seccomp_program(!rules.connect.is_empty(), rules.tcp_only);
        let mut landlock = match level {
            Level::Limits => None,
            Level::BestEffort => landlock_ruleset(rules, false).ok(),
            Level::Strict => Some(landlock_ruleset(rules, true)?),
        };
        let limits = [
            (libc::RLIMIT_AS, rules.address_space),
            (libc::RLIMIT_DATA, rules.data),
        ]
        .map(|(what, max)| (what, (max > 0).then_some(max)));
        let open_files = rules.open_files;
        // SAFETY: the closure runs in the forked child before exec; it only calls
        // async-signal-safe syscalls (prctl, setrlimit, seccomp, landlock_restrict_self) on
        // data prepared before the fork.
        unsafe {
            cmd.pre_exec(move || {
                let checked = |done| {
                    if done == 0 {
                        Ok(())
                    } else {
                        Err(Error::last_os_error())
                    }
                };
                checked(libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL))?;
                for (what, max) in limits.into_iter().chain([
                    (libc::RLIMIT_NOFILE, Some(open_files)),
                    (libc::RLIMIT_FSIZE, Some(0)),
                    (libc::RLIMIT_CORE, Some(0)),
                ]) {
                    let Some(max) = max else { continue };
                    let lim = libc::rlimit {
                        rlim_cur: max as libc::rlim_t,
                        rlim_max: max as libc::rlim_t,
                    };
                    checked(libc::setrlimit(what, &lim))?;
                }
                if !kernel {
                    return Ok(());
                }
                checked(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0))?;
                if let Some(ruleset) = landlock.take() {
                    let denied = || Error::from_raw_os_error(libc::EPERM);
                    let status = ruleset.restrict_self().map_err(|_| denied())?;
                    if strict && status.ruleset == RulesetStatus::NotEnforced {
                        return Err(denied());
                    }
                }
                let prog = libc::sock_fprog {
                    len: program.len() as u16,
                    filter: program.as_ptr() as *mut libc::sock_filter,
                };
                checked(libc::prctl(
                    libc::PR_SET_SECCOMP,
                    libc::SECCOMP_MODE_FILTER,
                    &prog as *const libc::sock_fprog,
                ))
            });
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub use linux::{confine, landlock_available};

#[cfg(not(target_os = "linux"))]
pub fn confine(
    _cmd: &mut tokio::process::Command,
    _rules: &Rules,
    level: Level,
) -> std::io::Result<()> {
    if level == Level::Strict {
        return Err(std::io::ErrorKind::Unsupported.into());
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn landlock_available() -> bool {
    false
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    const PROBE: &str = include_str!("../tests/probe.c");

    struct Trial {
        dir: PathBuf,
        probe: PathBuf,
    }

    impl Trial {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("pnex-confine-{name}-{}", std::process::id()));
            std::fs::create_dir_all(dir.join("open")).unwrap();
            std::fs::write(dir.join("open/file"), "open").unwrap();
            std::fs::write(dir.join("private"), "private").unwrap();
            let source = dir.join("probe.c");
            std::fs::write(&source, PROBE).unwrap();
            let probe = dir.join("probe");
            let built = std::process::Command::new("cc")
                .args(["-static", "-o"])
                .args([&probe, &source])
                .status()
                .expect("a C compiler");
            assert!(built.success());
            Self { dir, probe }
        }

        fn rules(&self, connect: Vec<u16>) -> Rules {
            Rules {
                read: vec![self.dir.join("open")],
                execute: vec![self.probe.clone()],
                connect,
                data: 64 << 20,
                open_files: 32,
                ..Rules::default()
            }
        }

        /// What the probe managed to do, or `None` when it could not even start.
        async fn run(&self, rules: Option<&Rules>, args: &[&str]) -> Option<String> {
            let mut cmd = tokio::process::Command::new(&self.probe);
            cmd.args(args).current_dir(&self.dir).env_clear();
            if let Some(rules) = rules {
                confine(&mut cmd, rules, Level::Strict).expect("a kernel with Landlock");
            }
            let out = cmd
                .output()
                .await
                .map_err(|e| eprintln!("{args:?}: {e}"))
                .ok()?;
            Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
        }
    }

    impl Drop for Trial {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// Every attempt works without the rules, so a refusal below is theirs.
    #[tokio::test]
    async fn a_confined_program_has_its_files_and_nothing_else() {
        let t = Trial::new("files");
        let rules = t.rules(vec![]);
        for attempt in [
            vec!["read", "private"],
            vec!["read", "/proc/1/status"],
            vec!["create", "open/new"],
            vec!["create", "new"],
            vec!["truncate", "private"],
            vec!["exec", "/bin/true"],
            vec!["signal"],
            vec!["allocate", "128"],
        ] {
            // The kernel learned to keep signals in with Linux 6.12.
            if attempt == ["signal"] && !scoped() {
                continue;
            }
            assert_eq!(
                t.run(None, &attempt).await.as_deref(),
                Some("done"),
                "{attempt:?}"
            );
            std::fs::write(t.dir.join("private"), "private").unwrap();
            let _ = std::fs::remove_file(t.dir.join("open/new"));
            let _ = std::fs::remove_file(t.dir.join("new"));
            assert_eq!(
                t.run(Some(&rules), &attempt).await.as_deref(),
                Some("refused"),
                "{attempt:?}"
            );
        }
        assert_eq!(std::fs::read(t.dir.join("private")).unwrap(), b"private");
        for attempt in [vec!["read", "open/file"], vec!["allocate", "16"]] {
            assert_eq!(t.run(Some(&rules), &attempt).await.as_deref(), Some("done"));
        }
    }

    #[tokio::test]
    async fn a_confined_program_reaches_its_ports_and_no_other() {
        let t = Trial::new("ports");
        let listen = || async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            tokio::spawn(async move { while listener.accept().await.is_ok() {} });
            port
        };
        let (open, closed) = (listen().await, listen().await);
        let (o, c) = (open.to_string(), closed.to_string());
        let rules = t.rules(vec![open]);
        assert_eq!(
            t.run(Some(&rules), &["connect", &o]).await.as_deref(),
            Some("done")
        );
        assert_eq!(t.run(Some(&rules), &["udp"]).await.as_deref(), Some("done"));
        for attempt in [
            ["connect", &c],
            ["fastopen", &c],
            ["mptcp", &c],
            ["listen", "0"],
        ] {
            assert_eq!(
                t.run(Some(&rules), &attempt).await.as_deref(),
                Some("refused"),
                "{attempt:?}"
            );
        }
        assert_eq!(t.run(None, &["connect", &c]).await.as_deref(), Some("done"));
        assert_eq!(t.run(None, &["unix"]).await.as_deref(), Some("done"));
        assert_eq!(
            t.run(Some(&rules), &["unix"]).await.as_deref(),
            Some("refused")
        );
        let tcp_only = Rules {
            tcp_only: true,
            ..rules.clone()
        };
        for (attempt, result) in [
            (vec!["connect", &o], "done"),
            (vec!["connect", &c], "refused"),
            (vec!["udp"], "refused"),
            (vec!["unix"], "refused"),
        ] {
            let got = t.run(Some(&tcp_only), &attempt).await;
            assert_eq!(got.as_deref(), Some(result), "{attempt:?}");
        }
        // Without a port, no socket at all.
        let none = t.rules(vec![]);
        for attempt in [vec!["connect", &o], vec!["udp"], vec!["unix"]] {
            assert_eq!(
                t.run(Some(&none), &attempt).await.as_deref(),
                Some("refused")
            );
        }
    }

    #[tokio::test]
    async fn a_rule_about_an_absent_file_stops_everything() {
        let t = Trial::new("absent");
        let mut rules = t.rules(vec![]);
        rules.read.push(t.dir.join("absent"));
        let mut cmd = tokio::process::Command::new(&t.probe);
        assert!(confine(&mut cmd, &rules, Level::Strict).is_err());
    }

    fn scoped() -> bool {
        let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap();
        let mut parts = release.split(['.', '-']).map(|n| n.parse().unwrap_or(0));
        (parts.next(), parts.next()) >= (Some(6), Some(12))
    }
}
