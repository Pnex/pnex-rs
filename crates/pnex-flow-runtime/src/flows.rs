//! One process per flow (SEC-114). The parent runs no user code: it starts
//! this binary with `--flow` for each tab, forwards its events, and starts it
//! again when it dies. A crash, a memory limit or a busy loop stays in the
//! process of its flow.
//!
//! - Each process inherits the data-size limit the supervisor set
//!   (`RLIMIT_DATA`), so the limit is per flow.
//! - A dead flow is announced by `flow_error`, then started again after a
//!   delay that doubles up to a minute.
//! - In a container, the parent kills the biggest flows before the kernel kills
//!   the whole container ([`guard_memory`]).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{oneshot, Semaphore};
use tokio::time::{timeout, Instant};

use crate::engines::TabInput;
use crate::{emit, emit_flow_error, emit_flow_started};

/// Exit code of a flow process whose tab cannot run: no restart.
pub const REJECTED: u8 = 3;
/// Wait for the first answer of a new process before the next step.
const FIRST_ANSWER: Duration = Duration::from_secs(30);
/// Over the close timeout of a node (15 s).
const STOP_TIMEOUT: Duration = Duration::from_secs(20);
const RESTART_MAX_SECS: u64 = 60;
/// Share of the container memory past which the biggest flow is killed.
const MEMORY_PERCENT: u64 = 85;

/// Live flow processes: pid → killed by [`guard_memory`].
type Pids = Arc<Mutex<HashMap<u32, bool>>>;

/// A deployed flow: its process is running or waiting for its restart, or its
/// tab was rejected.
struct Flow {
    tab_id: String,
    hash: String,
    /// Why the flow is down now, `None` while it runs.
    down: Arc<Mutex<Option<String>>>,
    /// Newer tab refused by the check (hash, error): this flow kept running.
    refused: Option<(String, String)>,
    stop: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
}

impl Flow {
    async fn stop(self) {
        let _ = self.stop.send(());
        let _ = self.task.await;
    }

    fn error(&self) -> Option<String> {
        self.down.lock().expect("flow state").clone()
    }
}

pub struct Flows {
    home: PathBuf,
    flows: HashMap<i64, Flow>,
    /// Flows taken out of the artifact, until their process is gone.
    stopping: HashMap<i64, tokio::task::JoinHandle<()>>,
    pids: Pids,
}

impl Flows {
    pub fn new(home: &Path) -> Self {
        raise_file_limit();
        let pids = Pids::default();
        if let Some(max) = pnex_core::container_memory_max() {
            tokio::spawn(guard_memory(max, pids.clone()));
        }
        Self {
            home: home.to_path_buf(),
            flows: HashMap::new(),
            stopping: HashMap::new(),
            pids,
        }
    }

    /// Brings the processes in line with the artifact and answers for every
    /// tab (`flow_started`, `flow_error`, `flow_stopped`). An unchanged flow is
    /// never touched. Returns the number of changes applied.
    pub async fn apply(&mut self, tabs: Vec<TabInput>) -> u32 {
        let ids: HashSet<i64> = tabs.iter().map(|t| t.flow_id).collect();
        let parallel = std::thread::available_parallelism().map_or(2, |n| n.get());
        let permits = Arc::new(Semaphore::new(parallel));
        let mut swaps = tokio::task::JoinSet::new();
        for tab in tabs {
            if let Some(flow) = self.flows.get(&tab.flow_id) {
                let error = match &flow.refused {
                    _ if flow.hash == tab.hash => Some(flow.error()),
                    Some((hash, error)) if *hash == tab.hash => Some(Some(error.clone())),
                    _ => None,
                };
                match error {
                    Some(None) => {
                        emit_flow_started(tab.flow_id, &tab.tab_id, &tab.hash);
                        continue;
                    }
                    Some(Some(e)) => {
                        emit_flow_error(tab.flow_id, &tab.tab_id, &e);
                        continue;
                    }
                    None => {}
                }
            }
            let old = self.flows.remove(&tab.flow_id);
            let dir = self.home.join(format!("flow-{}", tab.flow_id));
            let (pids, permits) = (self.pids.clone(), permits.clone());
            let stopping = self.stopping.remove(&tab.flow_id);
            swaps.spawn(async move {
                // Back before its last process was gone: never two on the same graph.
                if let Some(stopping) = stopping {
                    let _ = stopping.await;
                }
                let _permit = permits.acquire_owned().await;
                let id = tab.flow_id;
                (id, swap(dir, tab, old, pids).await)
            });
        }
        let mut changed = 0;
        while let Some(done) = swaps.join_next().await {
            match done {
                Ok((id, Some(flow))) => {
                    if flow.refused.is_none() && flow.error().is_none() {
                        changed += 1;
                    }
                    self.flows.insert(id, flow);
                }
                Ok((_, None)) => {}
                Err(e) => log::error!("flow swap: {e}"),
            }
        }

        let gone: Vec<i64> = self
            .flows
            .keys()
            .copied()
            .filter(|id| !ids.contains(id))
            .collect();
        // Not waited for: a slow stop would hold the deploys of the other orgs.
        self.stopping.retain(|_, stop| !stop.is_finished());
        for id in gone {
            let Some(flow) = self.flows.remove(&id) else {
                continue;
            };
            let dir = self.home.join(format!("flow-{id}"));
            let stop = tokio::spawn(async move {
                let tab_id = flow.tab_id.clone();
                flow.stop().await;
                let _ = std::fs::remove_dir_all(dir);
                emit(
                    "flow_stopped",
                    serde_json::json!({ "flow": id, "tab": tab_id }),
                );
            });
            self.stopping.insert(id, stop);
        }
        changed
    }

    pub async fn stop_all(self) {
        let mut stops = tokio::task::JoinSet::new();
        for flow in self.flows.into_values() {
            stops.spawn(flow.stop());
        }
        for stop in self.stopping.into_values() {
            let _ = stop.await;
        }
        while stops.join_next().await.is_some() {}
    }
}

/// Starts `tab` in place of `old`. A running flow is replaced only by a tab
/// that passes the check, and stops before the new one starts: two processes on
/// the same graph would double the injects.
async fn swap(dir: PathBuf, tab: TabInput, old: Option<Flow>, pids: Pids) -> Option<Flow> {
    let file = dir.join("flow.json");
    let candidate = dir.join("candidate.json");
    let written = std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&candidate, tab.array.to_string()))
        .map_err(|e| format!("cannot write {}: {e}", candidate.display()));
    let refused = match (&written, &old) {
        (Err(e), _) => Some(e.clone()),
        (Ok(()), Some(_)) => check(&candidate).await.err(),
        (Ok(()), None) => None,
    };
    if let Some(error) = refused {
        emit_flow_error(tab.flow_id, &tab.tab_id, &error);
        return old.map(|flow| Flow {
            refused: Some((tab.hash, error)),
            ..flow
        });
    }
    if let Some(old) = old {
        old.stop().await;
    }
    if let Err(e) = std::fs::rename(&candidate, &file) {
        let error = format!("cannot write {}: {e}", file.display());
        emit_flow_error(tab.flow_id, &tab.tab_id, &error);
        return None;
    }

    let (stop, stopped) = oneshot::channel();
    let (first, answered) = oneshot::channel();
    let down = Arc::new(Mutex::new(None));
    let task = tokio::spawn(
        Supervised {
            file,
            flow_id: tab.flow_id,
            tab_id: tab.tab_id.clone(),
            down: down.clone(),
            first: Some(first),
            pids,
        }
        .run(stopped),
    );
    let _ = timeout(FIRST_ANSWER, answered).await;
    Some(Flow {
        tab_id: tab.tab_id,
        hash: tab.hash,
        down,
        refused: None,
        stop,
        task,
    })
}

/// How a flow process ended.
enum End {
    /// Stopped on request.
    Stopped,
    /// Its tab cannot run: a restart would fail the same way.
    Rejected,
    Died(String),
}

struct Supervised {
    file: PathBuf,
    flow_id: i64,
    tab_id: String,
    down: Arc<Mutex<Option<String>>>,
    /// Fired by the first `flow_started` or `flow_error`.
    first: Option<oneshot::Sender<()>>,
    pids: Pids,
}

impl Supervised {
    async fn run(mut self, mut stop: oneshot::Receiver<()>) {
        let mut delay = 1;
        loop {
            let started = Instant::now();
            let end = match command(&self.file, "--flow").spawn() {
                Ok(child) => self.follow(child, &mut stop).await,
                Err(e) => End::Died(format!("cannot start the flow process: {e}")),
            };
            let why = match end {
                End::Stopped => return,
                End::Rejected => {
                    if self.down.lock().expect("flow state").is_none() {
                        self.announce_error("the flow cannot run, see the runtime logs".into());
                    }
                    return;
                }
                End::Died(why) => why,
            };
            if started.elapsed() >= Duration::from_secs(RESTART_MAX_SECS) {
                delay = 1;
            }
            self.announce_error(format!("{why}; next start in {delay} s"));
            tokio::select! {
                _ = &mut stop => return,
                _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
            }
            delay = (delay * 2).min(RESTART_MAX_SECS);
        }
    }

    /// Forwards the events of the process until it ends.
    async fn follow(&mut self, mut child: Child, stop: &mut oneshot::Receiver<()>) -> End {
        let pid = child.id().unwrap_or_default();
        self.pids.lock().expect("flow pids").insert(pid, false);
        let mut lines = BufReader::new(child.stdout.take().expect("stdout piped")).lines();
        let stopping = loop {
            tokio::select! {
                _ = &mut *stop => break true,
                line = lines.next_line() => match line {
                    Ok(Some(line)) => self.forward(&line),
                    Ok(None) => break false,
                    Err(e) => {
                        log::warn!("flow {}: unreadable output: {e}", self.flow_id);
                        let _ = child.start_kill();
                        break false;
                    }
                },
            }
        };
        if stopping {
            interrupt(pid);
            let closed = timeout(STOP_TIMEOUT, async {
                while let Ok(Some(line)) = lines.next_line().await {
                    self.forward(&line);
                }
                let _ = child.wait().await;
            });
            if closed.await.is_err() {
                log::warn!("flow {}: killed, its stop took too long", self.flow_id);
                let _ = child.kill().await;
            }
        }
        let status = child.wait().await;
        let for_memory = self.pids.lock().expect("flow pids").remove(&pid);
        match status {
            _ if stopping => End::Stopped,
            Ok(s) if s.code() == Some(i32::from(REJECTED)) => End::Rejected,
            _ if for_memory == Some(true) => End::Died(
                "the flow was stopped, the worker was out of memory and this flow used the most"
                    .into(),
            ),
            // Rust aborts when an allocation is refused.
            #[cfg(unix)]
            Ok(s) if std::os::unix::process::ExitStatusExt::signal(&s) == Some(libc::SIGABRT) => {
                End::Died("the flow crashed, it probably went over its memory limit".into())
            }
            Ok(s) => End::Died(format!("the flow process stopped ({s})")),
            Err(e) => End::Died(format!("the flow process was lost: {e}")),
        }
    }

    fn forward(&mut self, line: &str) {
        println!("{line}");
        // Cheap filter: debug lines can be large and need no parsing here.
        if !(line.contains("\"flow_started\"") || line.contains("\"flow_error\"")) {
            return;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            return;
        };
        let error = match v["event"].as_str() {
            Some("flow_started") => None,
            Some("flow_error") => Some(v["error"].as_str().unwrap_or_default().to_string()),
            _ => return,
        };
        self.set_down(error);
    }

    fn announce_error(&mut self, error: String) {
        emit_flow_error(self.flow_id, &self.tab_id, &error);
        self.set_down(Some(error));
    }

    fn set_down(&mut self, error: Option<String>) {
        *self.down.lock().expect("flow state") = error;
        if let Some(first) = self.first.take() {
            let _ = first.send(());
        }
    }
}

/// This binary in another mode. Its logs go straight to the supervisor.
fn command(file: &Path, mode: &str) -> Command {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("pnex-flow-runtime"));
    let mut cmd = Command::new(exe);
    cmd.arg(mode)
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    if std::env::var_os("TOKIO_WORKER_THREADS").is_none() {
        cmd.env("TOKIO_WORKER_THREADS", "2");
    }
    #[cfg(unix)]
    cmd.process_group(0);
    // The flows die with the parent, which dies with its server (D106).
    #[cfg(target_os = "linux")]
    // SAFETY: one async-signal-safe syscall between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd
}

/// Builds the tab in its own process, without starting it.
async fn check(file: &Path) -> Result<(), String> {
    let run = command(file, "--check").output();
    let out = match timeout(FIRST_ANSWER, run).await {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => return Err(format!("cannot start the check: {e}")),
        Err(_) => return Err("the check of the flow took too long".into()),
    };
    if out.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .find_map(|v| v["error"].as_str().map(str::to_string))
        .unwrap_or_else(|| format!("the check of the flow stopped ({})", out.status)))
}

#[cfg(unix)]
fn interrupt(pid: u32) {
    // SAFETY: plain syscall; the child is not reaped yet, so the pid is ours.
    unsafe { libc::kill(pid as libc::pid_t, libc::SIGINT) };
}

#[cfg(not(unix))]
fn interrupt(_pid: u32) {}

/// Each flow holds a pipe and a process handle: the usual soft limit of 1024
/// files would stop a worker at about 500 flows.
#[cfg(unix)]
fn raise_file_limit() {
    let mut lim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: plain syscalls on a valid struct.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) == 0 {
            lim.rlim_cur = lim.rlim_max;
            libc::setrlimit(libc::RLIMIT_NOFILE, &lim);
        }
    }
}

#[cfg(not(unix))]
fn raise_file_limit() {}

/// Kills the biggest flows when the container is almost out of memory. Left
/// alone, the kernel can kill the whole container, with every flow.
async fn guard_memory(max: u64, pids: Pids) {
    // One small file per tick; several flows can fill a small container in
    // half a second.
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        // `anon` leaves out the page cache, which the kernel takes back.
        let used = std::fs::read_to_string("/sys/fs/cgroup/memory.stat")
            .ok()
            .and_then(|s| field(&s, "anon "));
        let limit = max / 100 * MEMORY_PERCENT;
        let Some(used) = used.filter(|used| *used > limit) else {
            continue;
        };
        let mut pids = pids.lock().expect("flow pids");
        let groups = group_sizes(&pids);
        for (pid, size) in victims(&groups, used, limit) {
            pids.insert(pid, true);
            log::error!("worker out of memory: flow process {pid} killed, {size} bytes");
            // Its group: the sandboxes of the flow go with it.
            // SAFETY: plain syscall; a pid leaves the map as soon as it is reaped.
            #[cfg(unix)]
            unsafe {
                libc::kill(-(pid as libc::pid_t), libc::SIGKILL)
            };
        }
    }
}

/// A flow process with its children (function sandboxes).
#[derive(Clone, Copy)]
struct Group {
    pid: u32,
    size: u64,
    killed: bool,
}

/// Memory of each flow. Its process leads a group that its children inherit.
#[cfg(unix)]
fn group_sizes(pids: &HashMap<u32, bool>) -> Vec<Group> {
    let mut sizes: HashMap<u32, u64> = pids.keys().map(|pid| (*pid, 0)).collect();
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else {
            continue;
        };
        // SAFETY: plain syscall; -1 for a process already gone.
        let group = unsafe { libc::getpgid(pid) } as u32;
        if let Some(size) = sizes.get_mut(&group) {
            let status = std::fs::read_to_string(entry.path().join("status")).unwrap_or_default();
            *size += field(&status, "RssAnon:").unwrap_or(0) * 1024;
        }
    }
    let group = |(pid, size)| Group {
        pid,
        size,
        killed: pids[&pid],
    };
    sizes.into_iter().map(group).collect()
}

#[cfg(not(unix))]
fn group_sizes(_pids: &HashMap<u32, bool>) -> Vec<Group> {
    Vec::new()
}

/// The flows to kill, the biggest first, until the memory is back under `limit`.
/// None when the flows are small beside the rest of the container: the server
/// itself is growing, and killing them one by one would not stop it.
fn victims(groups: &[Group], used: u64, limit: u64) -> Vec<(u32, u64)> {
    // A killed process takes a moment to give its memory back: count it first.
    let leaving: u64 = groups.iter().filter(|g| g.killed).map(|g| g.size).sum();
    let mut excess = used.saturating_sub(limit).saturating_sub(leaving);
    let mut live: Vec<&Group> = groups.iter().filter(|g| !g.killed).collect();
    live.sort_by_key(|g| std::cmp::Reverse(g.size));
    let total: u64 = live.iter().map(|g| g.size).sum();
    let biggest = live.first().map_or(0, |g| g.size);
    if total < used / 2 && biggest < limit / 10 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for g in live {
        if excess == 0 {
            break;
        }
        excess = excess.saturating_sub(g.size);
        out.push((g.pid, g.size));
    }
    out
}

/// Number after `name` in a `/proc` or cgroup file.
fn field(text: &str, name: &str) -> Option<u64> {
    text.lines()
        .find_map(|l| l.strip_prefix(name))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::{field, victims, Group};

    fn groups(sizes: &[(u64, bool)]) -> Vec<Group> {
        let group = |(i, (size, killed)): (usize, &(u64, bool))| Group {
            pid: i as u32 + 1,
            size: *size,
            killed: *killed,
        };
        sizes.iter().enumerate().map(group).collect()
    }

    #[test]
    fn the_flow_that_fills_the_worker_is_killed_alone() {
        let flows = groups(&[(5, false), (60, false), (10, false)]);
        assert_eq!(victims(&flows, 90, 85), [(2, 60)]);
        // Already killed, its memory not back yet: nobody else pays for it.
        let flows = groups(&[(5, false), (60, true), (10, false)]);
        assert_eq!(victims(&flows, 90, 85), []);
    }

    #[test]
    fn small_flows_do_not_pay_for_the_server() {
        let flows = groups(&[(5, false), (3, false)]);
        assert_eq!(victims(&flows, 90, 85), []);
        // Many small ones that fill the worker together do.
        let flows = groups(&[(7, false); 12]);
        assert_eq!(victims(&flows, 95, 85).len(), 2);
    }

    /// A function of the flow holds its memory in a child of its process.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_memory_of_a_flow_counts_its_children() {
        use std::os::unix::process::CommandExt;
        let mut leader = std::process::Command::new("sh")
            .args(["-c", "sleep 30 & sleep 30 & wait"])
            .process_group(0)
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let pid = leader.id();
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
        let alone = field(&status, "RssAnon:").unwrap() * 1024;
        let all = super::group_sizes(&[(pid, false)].into())[0].size;
        unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) };
        leader.wait().unwrap();
        assert!(all > alone, "{all} {alone}");
    }

    #[test]
    fn field_reads_proc_and_cgroup_files() {
        assert_eq!(field("anon 4096\nfile 12\n", "anon "), Some(4096));
        assert_eq!(field("anon_thp 1\nanon 7\n", "anon "), Some(7));
        assert_eq!(
            field("VmRSS:\t 9 kB\nRssAnon:\t  51 kB\n", "RssAnon:"),
            Some(51)
        );
        assert_eq!(field("file 12\n", "anon "), None);
    }
}
