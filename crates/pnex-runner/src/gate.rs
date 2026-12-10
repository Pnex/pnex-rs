//! The egress gate (SEC-E4): a `NetworkPolicy` holds some seconds after it exists, so the
//! first container of a job pod waits until an address the rule refuses stops answering.
//! Build and scan pods may reach the internet, not the cluster: their probe is the runner's
//! own pod, which listens on [`PORT`] for that alone. The gate runs from the runner's image
//! (`pnex-runner egress-gate`): a TCP connect, nothing the job image has to provide.

use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

/// Where the runner listens for the gates of its pods: it accepts and closes, nothing more.
pub const PORT: u16 = 7171;
pub const TRIES: u32 = 60;

/// Waits while `reachable()` holds, one try a second; `true` once it no longer does.
pub fn wait_until_blocked(
    mut reachable: impl FnMut() -> bool,
    tries: u32,
    pause: Duration,
) -> bool {
    for _ in 0..tries {
        if !reachable() {
            return true;
        }
        std::thread::sleep(pause);
    }
    false
}

/// `pnex-runner egress-gate`: exit 0 once the rule holds, 1 after a minute without it.
pub fn run() -> i32 {
    let Some(probe) = std::env::var("PNEX_EGRESS_PROBE")
        .ok()
        .and_then(|p| p.parse::<SocketAddr>().ok())
    else {
        eprintln!("PNEX_EGRESS_PROBE is not an address: not starting");
        return 1;
    };
    let open = |a: &SocketAddr| TcpStream::connect_timeout(a, Duration::from_secs(2)).is_ok();
    if !wait_until_blocked(|| open(&probe), TRIES, Duration::from_secs(1)) {
        eprintln!("egress rule not applied after a minute: not starting");
        return 1;
    }
    let env = |k: &str| std::env::var(k).ok();
    let apis = match cluster_apis(
        env("PNEX_NODE_IP").as_deref(),
        env("KUBERNETES_SERVICE_HOST").as_deref(),
        env("KUBERNETES_SERVICE_PORT").as_deref(),
    ) {
        Ok(apis) => apis,
        Err(e) => {
            eprintln!("egress gate: {e}: not starting");
            return 1;
        }
    };
    if let Some(api) = apis.iter().find(|a| open(a)) {
        eprintln!("egress gate: {api} answers: not starting");
        return 1;
    }
    println!("egress rule in place");
    0
}

/// SEC-E5: what a job must never reach, whatever its rule exempts: the cluster's API and the
/// node's (API server on 6443 or 16443, kubelet on 10250). No node address = refused.
pub fn cluster_apis(
    node: Option<&str>,
    service_host: Option<&str>,
    service_port: Option<&str>,
) -> Result<Vec<SocketAddr>, String> {
    let node: std::net::IpAddr = node
        .and_then(|n| n.parse().ok())
        .ok_or("node address unknown")?;
    let mut apis: Vec<SocketAddr> = [6443, 16443, 10250]
        .into_iter()
        .map(|p| SocketAddr::new(node, p))
        .collect();
    if let Some(host) = service_host.and_then(|h| h.parse().ok()) {
        let port = service_port.and_then(|p| p.parse().ok()).unwrap_or(443);
        apis.push(SocketAddr::new(host, port));
    }
    Ok(apis)
}

/// The runner's side: accepts connections from gates and drops them, in the background.
pub async fn listen() {
    let listener = match tokio::net::TcpListener::bind(("0.0.0.0", PORT)).await {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!("egress gate probe not listening on {PORT}: {e}");
            return;
        }
    };
    loop {
        if let Ok((stream, _)) = listener.accept().await {
            drop(stream);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gate_opens_when_the_probe_stops_answering_and_never_otherwise() {
        let mut answers = vec![true, true, false].into_iter();
        assert!(wait_until_blocked(
            || answers.next().unwrap(),
            5,
            Duration::ZERO
        ));
        assert!(
            !wait_until_blocked(|| true, 3, Duration::ZERO),
            "still open: never starts"
        );
    }

    #[test]
    fn the_gate_checks_the_cluster_and_node_apis_and_needs_the_node_address() {
        let apis = cluster_apis(Some("fd00::2"), Some("10.96.0.1"), Some("6443")).unwrap();
        let shown: Vec<String> = apis.iter().map(ToString::to_string).collect();
        assert_eq!(
            shown,
            [
                "[fd00::2]:6443",
                "[fd00::2]:16443",
                "[fd00::2]:10250",
                "10.96.0.1:6443"
            ]
        );
        assert_eq!(
            cluster_apis(Some("172.18.0.2"), None, None).unwrap().len(),
            3
        );
        assert!(cluster_apis(None, Some("10.96.0.1"), None).is_err());
        assert!(cluster_apis(Some("not-an-ip"), None, None).is_err());
    }
}
