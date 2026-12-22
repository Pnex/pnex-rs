//! `k8s.list`, `k8s.logs` and `command.run`: the cluster the outpost runs in, through plain
//! calls to its API with the service account of the pod, as the runner does.

use std::cmp::Reverse;
use std::time::Duration;

use futures_util::StreamExt;
use pnex_core::outposts::{OutpostThing, THINGS_MAX};
use reqwest::{Response, StatusCode, Url};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::CertificateDer;
use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

use crate::policy::{Action, Cluster, Request, Resource};
use crate::sql::Rows;

const SA_DIR: &str = "/var/run/secrets/kubernetes.io/serviceaccount";
pub(crate) const OUTPUT_MAX: usize = 64 * 1024;
const LOG_MAX: usize = 512 * 1024;
/// Objects asked at a time, and the bytes of one page and of all the rows kept: the pod has
/// 64 MiB, and JSON takes many times its size once parsed.
const PAGE: &str = "50";
const PAGE_BYTES_MAX: usize = 4 * 1024 * 1024;
const ROWS_BYTES_MAX: usize = 2 * 1024 * 1024;
/// Never declared: the cluster must refuse it before a real command is asked.
const CANARY: &str = "/pnex-outpost-canary";

/// A value of a label, a name of a namespace: no comma, no slash, no space.
pub fn is_label(s: &str) -> bool {
    (1..=63).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && s.as_bytes()[0].is_ascii_alphanumeric()
}

struct Api {
    base: Url,
    ca: Vec<u8>,
    token: String,
}

impl Api {
    fn in_cluster() -> Result<Self, &'static str> {
        let var = |name| std::env::var(name).map_err(|_| "source_unreachable");
        let host = var("KUBERNETES_SERVICE_HOST")?;
        let port = var("KUBERNETES_SERVICE_PORT")?;
        let host = if host.contains(':') {
            format!("[{host}]")
        } else {
            host
        };
        Ok(Self {
            base: format!("https://{host}:{port}")
                .parse()
                .map_err(|_| "source_unreachable")?,
            ca: std::fs::read(format!("{SA_DIR}/ca.crt")).map_err(|_| "credentials_unreadable")?,
            // Read each time: Kubernetes renews it.
            token: crate::secret(format!("{SA_DIR}/token").as_ref())?,
        })
    }

    fn url(&self, path: &str, query: &[(&str, &str)]) -> Url {
        let mut url = self.base.clone();
        url.set_path(path);
        url.query_pairs_mut().extend_pairs(query);
        url
    }

    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Response, &'static str> {
        let ca = reqwest::Certificate::from_pem(&self.ca).map_err(|_| "credentials_unreadable")?;
        let res = reqwest::Client::builder()
            .use_rustls_tls()
            .tls_built_in_root_certs(false)
            .add_root_certificate(ca)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| "source_unreachable")?
            .get(self.url(path, query))
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|_| "source_unreachable")?;
        let code = match res.status() {
            s if s.is_success() => return Ok(res),
            StatusCode::UNAUTHORIZED => "credentials_refused",
            StatusCode::FORBIDDEN => "denied_by_source",
            StatusCode::NOT_FOUND => "not_found",
            s if s.is_client_error() => "query_invalid",
            _ => "source_unreachable",
        };
        tracing::warn!(code, "read refused by the cluster");
        Err(code)
    }

    /// Each object goes through `keep` page by page: whole, they would fill the memory.
    async fn list(
        &self,
        path: &str,
        query: &[(&str, &str)],
        keep: impl Fn(&Value) -> Value,
    ) -> Result<Vec<Value>, &'static str> {
        let (mut out, mut size) = (Vec::new(), 0);
        let mut next = String::new();
        loop {
            let mut query = query.to_vec();
            query.push(("limit", PAGE));
            if !next.is_empty() {
                query.push(("continue", &next));
            }
            let mut res = self.get(path, &query).await?;
            let mut text = Vec::new();
            while let Some(part) = res.chunk().await.map_err(|_| "source_unreachable")? {
                if text.len() + part.len() > PAGE_BYTES_MAX {
                    return Err("answer_too_large");
                }
                text.extend_from_slice(&part);
            }
            let body = pruned(&text).map_err(|_| "query_invalid")?;
            for object in body["items"].as_array().ok_or("query_invalid")? {
                let row = keep(object);
                size += row.to_string().len();
                if size > ROWS_BYTES_MAX {
                    return Err("answer_too_large");
                }
                out.push(row);
            }
            next = body["metadata"]["continue"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            if next.is_empty() {
                return Ok(out);
            }
        }
    }

    /// The end of a log: the last bytes are the ones that tell. With whether it was cut.
    async fn tail(
        &self,
        path: &str,
        query: &[(&str, &str)],
        max: usize,
    ) -> Result<(String, bool), &'static str> {
        let mut res = self.get(path, query).await?;
        let (mut text, mut cut) = (Vec::new(), false);
        while let Some(part) = res.chunk().await.map_err(|_| "source_unreachable")? {
            text.extend_from_slice(&part);
            if text.len() > max {
                text.drain(..text.len() - max);
                cut = true;
            }
        }
        let text = String::from_utf8_lossy(&text).into_owned();
        // The first line lost its start.
        let whole = match text.split_once('\n') {
            Some((_, rest)) if cut => rest.to_string(),
            None if cut => String::new(),
            _ => text,
        };
        Ok((whole, cut))
    }

    /// Opens the command. `None`: the cluster forbids it.
    async fn exec(
        &self,
        path: &str,
        container: Option<&str>,
        argv: &[&str],
    ) -> Result<Option<Socket>, &'static str> {
        let mut query = vec![("stdout", "true"), ("stderr", "true")];
        query.extend(container.map(|c| ("container", c)));
        query.extend(argv.iter().map(|w| ("command", *w)));
        let mut url = self.url(path, &query);
        url.set_scheme("wss").map_err(|()| "source_unreachable")?;
        let mut request = url
            .as_str()
            .into_client_request()
            .map_err(|_| "query_invalid")?;
        for (name, value) in [
            ("authorization", format!("Bearer {}", self.token)),
            ("sec-websocket-protocol", "v4.channel.k8s.io".into()),
        ] {
            let value = value.parse().map_err(|_| "credentials_unreadable")?;
            request.headers_mut().insert(name, value);
        }
        crate::tls_provider();
        let mut roots = rustls::RootCertStore::empty();
        for ca in CertificateDer::pem_slice_iter(&self.ca) {
            let ca = ca.map_err(|_| "credentials_unreadable")?;
            roots.add(ca).map_err(|_| "credentials_unreadable")?;
        }
        let tls = rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let tls = tokio_tungstenite::Connector::Rustls(std::sync::Arc::new(tls));
        match tokio_tungstenite::connect_async_tls_with_config(request, None, false, Some(tls))
            .await
        {
            Ok((socket, _)) => Ok(Some(socket)),
            Err(WsError::Http(res)) if res.status() == 403 => Ok(None),
            Err(WsError::Http(_)) => Err("query_invalid"),
            Err(_) => Err("source_unreachable"),
        }
    }
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Every key `row` and `container` read. The rest is skipped while the answer is read: an
/// object can be made to hold a huge list, and holds environment variables.
const KEYS: &[&str] = &[
    "items",
    "metadata",
    "ownerReferences",
    "labels",
    "pod-template-hash",
    "continue",
    "name",
    "creationTimestamp",
    "generation",
    "spec",
    "status",
    "phase",
    "reason",
    "nodeName",
    "containers",
    "image",
    "resources",
    "containerStatuses",
    "ready",
    "restartCount",
    "state",
    "lastState",
    "running",
    "waiting",
    "terminated",
    "startedAt",
    "finishedAt",
    "exitCode",
    "type",
    "involvedObject",
    "kind",
    "message",
    "count",
    "lastTimestamp",
    "eventTime",
    "replicas",
    "readyReplicas",
    "updatedReplicas",
    "template",
    "conditions",
    "lastTransitionTime",
    "desiredNumberScheduled",
    "numberReady",
    "updatedNumberScheduled",
    "startTime",
    "completionTime",
    "succeeded",
    "failed",
    "schedule",
    "suspend",
    "lastScheduleTime",
    "lastSuccessfulTime",
    "capacity",
    "storage",
    "storageClassName",
    "limits",
    "requests",
    "cpu",
    "memory",
    "ephemeral-storage",
    "clusterIP",
    "ports",
    "port",
    "targetPort",
    "nodePort",
    "protocol",
    "loadBalancer",
    "ingress",
    "ip",
    "hostname",
];

struct Pruned;

impl<'de> DeserializeSeed<'de> for Pruned {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Pruned {
    type Value = Value;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("JSON")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(v.into())
    }

    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(v.into())
    }

    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(v.into())
    }

    fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
        Ok(v.into())
    }

    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(v.into())
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut out = Vec::new();
        while let Some(v) = seq.next_element_seed(Pruned)? {
            out.push(v);
        }
        Ok(Value::Array(out))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut out = serde_json::Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if KEYS.contains(&key.as_str()) {
                out.insert(key, map.next_value_seed(Pruned)?);
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(Value::Object(out))
    }
}

fn pruned(text: &[u8]) -> serde_json::Result<Value> {
    let mut d = serde_json::Deserializer::from_slice(text);
    let value = Pruned.deserialize(&mut d)?;
    d.end()?;
    Ok(value)
}

/// The last state of a container, the reason of a restart included.
fn container(status: &Value, spec: Option<&Value>) -> Value {
    let (state, detail) = status["state"]
        .as_object()
        .and_then(|s| s.iter().next())
        .map_or(("unknown", &Value::Null), |(k, v)| (k.as_str(), v));
    let last = &status["lastState"]["terminated"];
    json!({
        "name": status["name"], "image": status["image"], "ready": status["ready"],
        "restarts": status["restartCount"], "state": state, "reason": detail["reason"],
        "since": detail["startedAt"], "last_exit_code": last["exitCode"],
        "last_reason": last["reason"], "last_finished_at": last["finishedAt"],
        "resources": spec.map(|s| &s["resources"]),
    })
}

/// `Kind/name` of what made an object. The ReplicaSet between a Deployment and its pods says
/// nothing: its name is the Deployment's, then the hash.
fn owner(meta: &Value) -> Value {
    let by = &meta["ownerReferences"][0];
    let (Some(kind), Some(name)) = (by["kind"].as_str(), by["name"].as_str()) else {
        return Value::Null;
    };
    let hash = meta["labels"]["pod-template-hash"].as_str();
    match hash.and_then(|h| name.strip_suffix(h)?.strip_suffix('-')) {
        Some(deployment) if kind == "ReplicaSet" => json!(format!("Deployment/{deployment}")),
        _ => json!(format!("{kind}/{name}")),
    }
}

/// The namespace, then the objects of the rows, each in what made it.
fn things(namespace: &str, resource: Resource, rows: &[Value]) -> Vec<OutpostThing> {
    let mut out = vec![OutpostThing {
        id: namespace.into(),
        kind: "Namespace".into(),
        name: namespace.into(),
        inside: None,
    }];
    let mut add = |object: &str, holder: String| -> Option<String> {
        let (kind, name) = object.split_once('/')?;
        let id = format!("{namespace}/{object}");
        if out.iter().any(|t| t.id == id) {
            return Some(id);
        }
        // An event names what it wants, at any length: PneX would refuse the whole read.
        if kind.is_empty() || name.is_empty() || id.len() > 400 || out.len() + 1 >= THINGS_MAX {
            return None;
        }
        out.push(OutpostThing {
            id: id.clone(),
            kind: kind.into(),
            name: name.into(),
            inside: Some(holder),
        });
        Some(id)
    };
    for row in rows {
        let object = match row["object"].as_str() {
            Some(object) => object.to_string(),
            None => format!("{}/{}", resource.kind(), name_of(row)),
        };
        let maker = row["owner"].as_str();
        let holder = maker.and_then(|o| add(o, namespace.into()));
        add(&object, holder.unwrap_or_else(|| namespace.into()));
    }
    out
}

/// What an investigation needs, and no more: an object holds environment variables.
fn row(resource: Resource, o: &Value) -> Value {
    let (meta, spec, status) = (&o["metadata"], &o["spec"], &o["status"]);
    let images = |pod: &Value| -> Value {
        let all = pod["containers"].as_array().into_iter().flatten();
        all.map(|c| c["image"].clone()).collect()
    };
    match resource {
        Resource::Pods => {
            let specs = spec["containers"].as_array();
            let of = |s: &Value| {
                let spec = specs.and_then(|all| all.iter().find(|c| c["name"] == s["name"]));
                container(s, spec)
            };
            let containers: Value = status["containerStatuses"]
                .as_array()
                .into_iter()
                .flatten()
                .map(of)
                .collect();
            json!({
                "name": meta["name"], "owner": owner(meta),
                "created_at": meta["creationTimestamp"],
                "phase": status["phase"], "reason": status["reason"],
                "node": spec["nodeName"], "containers": containers,
            })
        }
        Resource::Events => json!({
            "at": seen_at(o), "type": o["type"], "reason": o["reason"],
            "object": format!(
                "{}/{}",
                o["involvedObject"]["kind"].as_str().unwrap_or_default(),
                o["involvedObject"]["name"].as_str().unwrap_or_default()
            ),
            "message": o["message"], "count": o["count"],
        }),
        Resource::Deployments | Resource::StatefulSets => json!({
            "name": meta["name"], "desired": spec["replicas"], "ready": status["readyReplicas"],
            "updated": status["updatedReplicas"], "images": images(&spec["template"]["spec"]),
            "generation": meta["generation"], "conditions": conditions(status),
        }),
        Resource::DaemonSets => json!({
            "name": meta["name"], "desired": status["desiredNumberScheduled"],
            "ready": status["numberReady"], "updated": status["updatedNumberScheduled"],
            "images": images(&spec["template"]["spec"]), "generation": meta["generation"],
        }),
        Resource::Jobs => json!({
            "name": meta["name"], "owner": owner(meta), "started_at": status["startTime"],
            "completed_at": status["completionTime"], "succeeded": status["succeeded"],
            "failed": status["failed"], "conditions": conditions(status),
        }),
        Resource::CronJobs => json!({
            "name": meta["name"], "schedule": spec["schedule"], "suspended": spec["suspend"],
            "last_scheduled_at": status["lastScheduleTime"],
            "last_succeeded_at": status["lastSuccessfulTime"],
        }),
        Resource::PersistentVolumeClaims => json!({
            "name": meta["name"], "phase": status["phase"],
            "size": status["capacity"]["storage"], "class": spec["storageClassName"],
        }),
        // Not its selector: label keys are free text, which the pruning drops.
        Resource::Services => json!({
            "name": meta["name"], "type": spec["type"], "cluster_ip": spec["clusterIP"],
            "ports": spec["ports"], "external": status["loadBalancer"]["ingress"],
        }),
    }
}

fn conditions(status: &Value) -> Value {
    let all = status["conditions"].as_array().into_iter().flatten();
    all.map(|c| {
        json!({
            "type": c["type"], "status": c["status"], "reason": c["reason"],
            "at": c["lastTransitionTime"],
        })
    })
    .collect()
}

/// An event gives its time in one of three places.
fn seen_at(o: &Value) -> &str {
    [
        &o["lastTimestamp"],
        &o["eventTime"],
        &o["metadata"]["creationTimestamp"],
    ]
    .into_iter()
    .find_map(Value::as_str)
    .unwrap_or_default()
}

fn path_of(resource: Resource, namespace: &str) -> String {
    let (group, name) = match resource {
        Resource::Pods => ("api/v1", "pods"),
        Resource::Events => ("api/v1", "events"),
        Resource::PersistentVolumeClaims => ("api/v1", "persistentvolumeclaims"),
        Resource::Services => ("api/v1", "services"),
        Resource::Deployments => ("apis/apps/v1", "deployments"),
        Resource::StatefulSets => ("apis/apps/v1", "statefulsets"),
        Resource::DaemonSets => ("apis/apps/v1", "daemonsets"),
        Resource::Jobs => ("apis/batch/v1", "jobs"),
        Resource::CronJobs => ("apis/batch/v1", "cronjobs"),
    };
    format!("/{group}/namespaces/{namespace}/{name}")
}

async fn list(
    api: &Api,
    namespace: &str,
    action: &Action,
    resource: Resource,
) -> Result<Rows, &'static str> {
    let keep = |o: &Value| row(resource, o);
    let mut rows = api.list(&path_of(resource, namespace), &[], keep).await?;
    if resource == Resource::Events {
        rows.sort_by_cached_key(|o| Reverse(o["at"].as_str().map(str::to_string)));
    }
    let mut out = Rows::default();
    for o in rows {
        if !out.push(o, action.max_rows) {
            break;
        }
    }
    out.things = things(namespace, resource, &out.rows);
    Ok(out)
}

/// The pods of a selector, by name.
async fn pods(api: &Api, namespace: &str, selector: &str) -> Result<Vec<Value>, &'static str> {
    let path = path_of(Resource::Pods, namespace);
    let keep = |o: &Value| row(Resource::Pods, o);
    let mut pods = api
        .list(&path, &[("labelSelector", selector)], keep)
        .await?;
    pods.sort_by_cached_key(|p| name_of(p).to_string());
    Ok(pods)
}

fn name_of(pod: &Value) -> &str {
    pod["name"].as_str().unwrap_or_default()
}

async fn logs(
    api: &Api,
    namespace: &str,
    action: &Action,
    selector: &str,
    container: Option<&str>,
    previous: bool,
) -> Result<Rows, &'static str> {
    let pods = pods(api, namespace, selector).await?;
    let mut out = Rows::default();
    // Each pod has its share: the first must not hide the others.
    let shown = pods.len().min(action.max_rows).max(1);
    out.truncated = pods.len() > shown;
    out.things = things(namespace, Resource::Pods, &pods[..pods.len().min(shown)]);
    let share = action.max_rows / shown;
    let tail = share.to_string();
    for pod in pods.iter().take(shown) {
        let Some(container) = with_log(pod, container, previous)? else {
            continue;
        };
        let query = [
            ("tailLines", tail.as_str()),
            ("timestamps", "true"),
            ("previous", if previous { "true" } else { "false" }),
            ("container", container),
        ];
        let name = name_of(pod);
        let path = format!("{}/{name}/log", path_of(Resource::Pods, namespace));
        let (text, cut) = match api.tail(&path, &query, LOG_MAX / shown).await {
            Ok(found) => found,
            // It started or stopped since the list was read: the others still tell.
            Err("query_invalid" | "not_found") => continue,
            Err(code) => return Err(code),
        };
        // The node answers 200 with this when it already dropped the dead container.
        if text.starts_with("unable to retrieve container logs") {
            continue;
        }
        out.truncated |= cut || text.lines().count() >= share;
        for line in text.lines() {
            let (at, line) = line.split_once(' ').unwrap_or((line, ""));
            if !out.push(
                json!({ "pod": name, "at": at, "line": line }),
                action.max_rows,
            ) {
                return Ok(out);
            }
        }
    }
    Ok(out)
}

/// The container to read in a pod row. `None`: it has no such log yet, as when it never
/// started, or never restarted and the log before its death is asked.
fn with_log<'a>(
    pod: &'a Value,
    container: Option<&str>,
    previous: bool,
) -> Result<Option<&'a str>, &'static str> {
    let all = pod["containers"].as_array().ok_or("query_invalid")?;
    let found = match (container, all.as_slice()) {
        (Some(name), _) => all.iter().find(|c| c["name"] == name),
        (None, [] | [_]) => all.first(),
        // Never guessed: an empty answer would read as "nothing died".
        (None, _) => return Err("container_expected"),
    };
    if found.is_none() && !all.is_empty() {
        return Err("container_not_found");
    }
    Ok(found
        .filter(|c| {
            let restarted = c["restarts"].as_i64() > Some(0);
            restarted || (!previous && c["state"] != "waiting")
        })
        .and_then(|c| c["name"].as_str()))
}

/// The exit code in the last message of `exec`. `None`: the command did not start.
fn exit_code(status: &Value) -> Option<i64> {
    if status["status"] == "Success" {
        return Some(0);
    }
    let causes = status["details"]["causes"].as_array()?;
    let cause = causes.iter().find(|c| c["reason"] == "ExitCode")?;
    cause["message"].as_str()?.parse().ok()
}

async fn command(
    api: &Api,
    namespace: &str,
    action: &Action,
    selector: &str,
    container: Option<&str>,
    argv: &[String],
) -> Result<Rows, &'static str> {
    let pods = pods(api, namespace, selector).await?;
    let pod = pods
        .iter()
        .find(|p| p["phase"] == "Running")
        .ok_or("not_found")?;
    let name = name_of(pod);
    let path = format!("{}/{name}/exec", path_of(Resource::Pods, namespace));
    // The right to `exec` opens every command. Without the admission rule that closes it
    // again, nothing is played (D1330).
    if api.exec(&path, container, &[CANARY]).await?.is_some() {
        return Err("exec_not_locked");
    }
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    let at = chrono::Utc::now().to_rfc3339();
    let mut socket = api
        .exec(&path, container, &argv)
        .await?
        .ok_or("denied_by_source")?;
    let (mut output, mut truncated, mut status) = (Vec::new(), false, Value::Null);
    while let Some(message) = socket.next().await {
        let Ok(Message::Binary(frame)) = message else {
            match message {
                Ok(Message::Close(_)) | Err(_) => break,
                Ok(_) => continue,
            }
        };
        // The first byte is the channel: 1 and 2 are the outputs, 3 the end.
        match frame.split_first() {
            Some((1 | 2, bytes)) => {
                let left = OUTPUT_MAX - output.len();
                truncated |= bytes.len() > left;
                output.extend_from_slice(&bytes[..bytes.len().min(left)]);
            }
            Some((3, bytes)) => status = serde_json::from_slice(bytes).unwrap_or_default(),
            _ => {}
        }
        // An endless output must not hold the connection.
        if truncated || !status.is_null() {
            break;
        }
    }
    let exit = exit_code(&status);
    if exit.is_none() && !truncated {
        return Err("command_not_started");
    }
    let mut out = Rows::default();
    out.push(
        json!({
            "pod": name, "at": at, "exit_code": exit,
            // Two long outputs with the same start must not look the same.
            "sha256": (!truncated).then(|| crate::sha256(&output)),
            "output": String::from_utf8_lossy(&output), "truncated": truncated,
        }),
        action.max_rows,
    );
    out.truncated |= truncated;
    out.things = things(namespace, Resource::Pods, std::slice::from_ref(pod));
    Ok(out)
}

pub async fn read(
    target: &Cluster,
    action: &Action,
    request: &Request,
) -> Result<Rows, &'static str> {
    let api = Api::in_cluster()?;
    let ns = &target.namespace;
    let work = async {
        match request {
            Request::K8sList { resource } => list(&api, ns, action, *resource).await,
            Request::K8sLogs {
                selector,
                container,
                previous,
            } => logs(&api, ns, action, selector, container.as_deref(), *previous).await,
            Request::Command {
                argv,
                selector,
                container,
            } => command(&api, ns, action, selector, container.as_deref(), argv).await,
            _ => Err("not_in_policy"),
        }
    };
    tokio::time::timeout(Duration::from_secs(action.timeout_secs), work)
        .await
        .map_err(|_| "timeout")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pod_says_why_it_restarted_and_hides_its_environment() {
        let pod = json!({
            "metadata": { "name": "api-1" },
            "spec": { "containers": [{
                "name": "api", "env": [{ "name": "DB_PASSWORD", "value": "private" }],
                "resources": { "limits": { "memory": "64Mi" } },
            }] },
            "status": { "phase": "Running", "containerStatuses": [{
                "name": "api", "restartCount": 4,
                "state": { "waiting": { "reason": "CrashLoopBackOff" } },
                "lastState": { "terminated": { "exitCode": 137, "reason": "OOMKilled" } },
            }] },
        });
        let row = row(Resource::Pods, &pruned(pod.to_string().as_bytes()).unwrap());
        let c = &row["containers"][0];
        assert_eq!(c["state"], "waiting");
        assert_eq!(c["reason"], "CrashLoopBackOff");
        assert_eq!(c["last_reason"], "OOMKilled");
        assert_eq!(c["last_exit_code"], 137);
        assert_eq!(c["resources"]["limits"]["memory"], "64Mi");
        assert!(!row.to_string().contains("private"));
    }

    #[test]
    fn a_pod_is_in_its_deployment_and_an_object_is_told_once() {
        let made_by = |kind: &str, name: &str, hash: Value| {
            owner(
                &json!({ "ownerReferences": [{ "kind": kind, "name": name }],
                "labels": { "pod-template-hash": hash } }),
            )
        };
        assert_eq!(
            made_by("ReplicaSet", "shop-api-7d9f", json!("7d9f")),
            "Deployment/shop-api"
        );
        // Made by hand: no Deployment to name.
        assert_eq!(made_by("ReplicaSet", "api", Value::Null), "ReplicaSet/api");
        assert_eq!(made_by("StatefulSet", "db", Value::Null), "StatefulSet/db");
        assert_eq!(owner(&json!({})), Value::Null);

        let pods = [
            json!({ "name": "api-1", "owner": "Deployment/api" }),
            json!({ "name": "api-2", "owner": "Deployment/api" }),
            json!({ "name": "alone", "owner": null }),
        ];
        let seen = things("shop", Resource::Pods, &pods);
        let lines: Vec<_> = seen
            .iter()
            .map(|t| (t.id.as_str(), t.inside.as_deref()))
            .collect();
        let api = Some("shop/Deployment/api");
        assert_eq!(
            lines,
            [
                ("shop", None),
                ("shop/Deployment/api", Some("shop")),
                ("shop/Pod/api-1", api),
                ("shop/Pod/api-2", api),
                ("shop/Pod/alone", Some("shop")),
            ]
        );
        assert!(pnex_core::outposts::things_are_valid(&seen));
        // An event names its object; one without a name is no thing.
        let events = [json!({ "object": "Pod/api-1" }), json!({ "object": "/" })];
        assert_eq!(things("shop", Resource::Events, &events).len(), 2);
        // Past the limit, no object is left in a holder that is not told.
        let many: Vec<_> = (0..THINGS_MAX)
            .map(|i| json!({ "name": format!("p{i}"), "owner": format!("Job/j{i}") }))
            .collect();
        let seen = things("shop", Resource::Pods, &many);
        assert!(seen.len() < THINGS_MAX && pnex_core::outposts::things_are_valid(&seen));
    }

    /// A key that `row` reads and `KEYS` forgets would give an empty column, silently.
    #[test]
    fn no_column_is_lost_when_an_answer_is_pruned() {
        let meta = json!({ "name": "x", "creationTimestamp": "t", "generation": 2,
            "labels": { "pod-template-hash": "7d9f" },
            "ownerReferences": [{ "kind": "ReplicaSet", "name": "api-7d9f" }] });
        let conditions =
            json!([{ "type": "a", "status": "b", "reason": "c", "lastTransitionTime": "t" }]);
        let template = json!({ "spec": { "containers": [{ "name": "c", "image": "i" }] } });
        let ended = json!({ "terminated": { "reason": "Error", "exitCode": 1,
            "startedAt": "t", "finishedAt": "t" } });
        let cases = [
            (
                Resource::Pods,
                json!({ "metadata": meta, "spec": { "nodeName": "n", "containers": [
                    { "name": "c", "resources": { "limits": { "cpu": "1", "memory": "1Mi" } } }] },
                    "status": { "phase": "Failed", "reason": "Evicted", "containerStatuses": [
                    { "name": "c", "image": "i", "ready": false, "restartCount": 1,
                        "state": ended, "lastState": ended }] } }),
            ),
            (
                Resource::Events,
                json!({ "metadata": meta, "lastTimestamp": "t", "type": "Warning", "reason": "r",
                    "involvedObject": { "kind": "Pod", "name": "x" }, "message": "m", "count": 3 }),
            ),
            (
                Resource::Deployments,
                json!({ "metadata": meta, "spec": { "replicas": 1, "template": template },
                    "status": { "readyReplicas": 1, "updatedReplicas": 1,
                        "conditions": conditions } }),
            ),
            (
                Resource::DaemonSets,
                json!({ "metadata": meta, "spec": { "template": template }, "status": {
                    "desiredNumberScheduled": 1, "numberReady": 1,
                    "updatedNumberScheduled": 1 } }),
            ),
            (
                Resource::Jobs,
                json!({ "metadata": meta, "status": { "startTime": "t", "completionTime": "t",
                    "succeeded": 1, "failed": 1, "conditions": conditions } }),
            ),
            (
                Resource::CronJobs,
                json!({ "metadata": meta, "spec": { "schedule": "s", "suspend": false },
                    "status": { "lastScheduleTime": "t", "lastSuccessfulTime": "t" } }),
            ),
            (
                Resource::PersistentVolumeClaims,
                json!({ "metadata": meta, "spec": { "storageClassName": "c" },
                    "status": { "phase": "Bound", "capacity": { "storage": "1Gi" } } }),
            ),
            (
                Resource::Services,
                json!({ "metadata": meta, "spec": { "type": "LoadBalancer", "clusterIP": "10.0.0.1",
                    "ports": [{ "name": "http", "port": 80, "targetPort": "web",
                        "nodePort": 30080, "protocol": "TCP" }] },
                    "status": { "loadBalancer": { "ingress": [{ "ip": "1.2.3.4" }] } } }),
            ),
        ];
        for (resource, whole) in cases {
            let after = row(resource, &pruned(whole.to_string().as_bytes()).unwrap());
            assert_eq!(after, row(resource, &whole));
            assert!(!after.to_string().contains("null"), "{after}");
        }
        assert!(pruned(b"{} {}").is_err());
    }

    #[test]
    fn a_log_is_read_where_there_is_one() {
        let c = |name: &str, state: &str, restarts: i64| json!({ "name": name, "state": state, "restarts": restarts });
        let one = |c: Value| json!({ "containers": [c] });
        let crashed = one(c("api", "waiting", 3));
        assert_eq!(with_log(&crashed, None, true), Ok(Some("api")));
        assert_eq!(with_log(&crashed, None, false), Ok(Some("api")));
        assert_eq!(with_log(&one(c("api", "running", 0)), None, true), Ok(None));
        assert_eq!(
            with_log(&one(c("api", "waiting", 0)), None, false),
            Ok(None)
        );
        let two = json!({ "containers": [c("api", "running", 1), c("proxy", "running", 0)] });
        assert_eq!(with_log(&two, None, true), Err("container_expected"));
        assert_eq!(with_log(&two, Some("api"), true), Ok(Some("api")));
        assert_eq!(with_log(&two, Some("proxy"), true), Ok(None));
        assert_eq!(
            with_log(&two, Some("prxy"), true),
            Err("container_not_found")
        );
        assert_eq!(
            with_log(&json!({ "containers": [] }), Some("api"), true),
            Ok(None)
        );
    }

    #[test]
    fn a_value_names_one_label_only() {
        assert!(is_label("api-1.x_y"));
        for s in ["", "a,b", "a/b", "../x", "a b", "a=b", "-a", "a)"] {
            assert!(!is_label(s), "{s}");
        }
    }

    #[test]
    fn the_exit_code_is_read_and_a_missing_program_is_not_one() {
        assert_eq!(exit_code(&json!({ "status": "Success" })), Some(0));
        let failed = json!({ "status": "Failure", "reason": "NonZeroExitCode",
            "details": { "causes": [{ "reason": "ExitCode", "message": "3" }] } });
        assert_eq!(exit_code(&failed), Some(3));
        let absent = json!({ "status": "Failure", "reason": "InternalError" });
        assert_eq!(exit_code(&absent), None);
    }
}
