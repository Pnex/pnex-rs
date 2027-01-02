//! The flow node `named_request` (connectors.md D1165, D1237): the only way a flow calls
//! an outside system. It plays a saved request, or one written in the node.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{NamedQuery, NamedRequestResult, QueryKind, QueryMode};
use crate::ontology::flow::{FlowNodeRef, QueryOutput};
use crate::SecretSlot;

/// Stands for the connector of a request that has its own address, where the shared
/// checks want one.
const DIRECT: &str = "direct";

/// The saved request a node plays.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedRequest {
    /// A UUID, or `<pack>.<key>`.
    pub id: String,
    /// Pinned for a request of the org; a pack's follows its pack (D1163).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<i32>,
    /// Another connector of the org than the one the request names: a second instance
    /// of the same system (D1291).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connector: Option<String>,
    /// An address of its own instead of a connector, for this node only (D1291).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<DirectTarget>,
}

/// How a request written in the node proves who it is. Values go to the vault on save.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum DirectAuth {
    #[default]
    None,
    Basic {
        username: String,
        #[serde(default)]
        password: SecretSlot,
    },
    Bearer {
        #[serde(default)]
        token: SecretSlot,
    },
    /// A key in a header of its own (`X-Api-Key: …`).
    Header {
        name: String,
        #[serde(default)]
        value: SecretSlot,
    },
}

/// Outbound HTTP proxy of a request written in the node.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum DirectProxy {
    #[default]
    None,
    Custom {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        username: Option<String>,
        #[serde(default, skip_serializing_if = "SecretSlot::is_unset")]
        password: SecretSlot,
    },
}

/// The address of a request that uses no connector.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DirectTarget {
    /// Fixed: a value never changes the host. `request.path` goes after its path.
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub auth: DirectAuth,
    #[serde(default)]
    pub proxy: DirectProxy,
}

impl DirectTarget {
    /// Destination key of a secret field (R9): where its value may go.
    pub fn secret_destination(&self, field: &str) -> String {
        match (&self.proxy, field) {
            (DirectProxy::Custom { url, .. }, "proxy.password") => crate::destination_key(url),
            _ => crate::destination_key(&self.url),
        }
    }

    /// The secret fields, by stable field name.
    pub fn secret_slots(&self) -> Vec<(&'static str, &SecretSlot)> {
        let mut out = Vec::new();
        match &self.auth {
            DirectAuth::Basic { password, .. } => out.push(("auth.password", password)),
            DirectAuth::Bearer { token } => out.push(("auth.token", token)),
            DirectAuth::Header { value, .. } => out.push(("auth.value", value)),
            DirectAuth::None => {}
        }
        if let DirectProxy::Custom { password, .. } = &self.proxy {
            out.push(("proxy.password", password));
        }
        out
    }

    /// Mutable twin of [`Self::secret_slots`].
    pub fn secret_slots_mut(&mut self) -> Vec<(&'static str, &mut SecretSlot)> {
        let mut out = Vec::new();
        match &mut self.auth {
            DirectAuth::Basic { password, .. } => out.push(("auth.password", password)),
            DirectAuth::Bearer { token } => out.push(("auth.token", token)),
            DirectAuth::Header { value, .. } => out.push(("auth.value", value)),
            DirectAuth::None => {}
        }
        if let DirectProxy::Custom { password, .. } = &mut self.proxy {
            out.push(("proxy.password", password));
        }
        out
    }

    fn violations(&self, out: &mut Vec<String>) {
        let http = |u: &str| {
            (u.starts_with("https://") || u.starts_with("http://"))
                && u.len() > 8
                && !u.contains("{{")
                && !u.contains('#')
                && !u.chars().any(char::is_whitespace)
        };
        if self.url.trim().is_empty() {
            out.push("url required".into());
        } else if !http(&self.url) {
            out.push("url invalid".into());
        }
        let auth_ok = match &self.auth {
            DirectAuth::None => true,
            DirectAuth::Basic { username, .. } => !username.trim().is_empty(),
            DirectAuth::Bearer { token } => !token.is_unset(),
            DirectAuth::Header { name, value } => !name.trim().is_empty() && !value.is_unset(),
        };
        if !auth_ok {
            out.push("auth required".into());
        }
        if let DirectProxy::Custom { url, .. } = &self.proxy {
            if !http(url) {
                out.push("proxy.url invalid".into());
            }
        }
    }
}

/// A request written in the node, kept in the version of the flow.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InlineRequest {
    /// Absent: the definition names a connector of the org.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<DirectTarget>,
    pub definition: NamedQuery,
}

impl InlineRequest {
    /// What is wrong with it, as `field token`.
    pub fn violations(&self) -> Vec<String> {
        // It has no name of its own: the node has one.
        let mut checked = NamedQuery {
            name: "node".into(),
            ..self.definition.clone()
        };
        let mut out = Vec::new();
        // No target: the Tables of the org (D1240).
        if let Some(t) = &self.target {
            t.violations(&mut out);
            let http = matches!(checked.kind, QueryKind::Http | QueryKind::Graphql);
            if !checked.connector.is_empty() || !http {
                out.push("connector mismatch".into());
            }
            checked.connector = DIRECT.into();
        }
        out.extend(checked.saved_violations());
        out
    }
}

/// What the node does when the call fails.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnError {
    /// The message stops there, the node shows why.
    #[default]
    Reject,
    /// `payload` is null and `msg.error` says why: the graph decides.
    Passthrough,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NamedRequestConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<SavedRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline: Option<Box<InlineRequest>>,
    /// Values by parameter: fixed, or `$msg.<path>`, `$today`, `$now`.
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub params: serde_json::Map<String, Value>,
    /// Where `next` of the read before is, usually `$msg.next`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[serde(default)]
    pub output: QueryOutput,
    #[serde(default)]
    pub on_error: OnError,
}

impl NamedRequestConfig {
    /// The address of its own the node calls, written with a request or with a saved one.
    pub fn target(&self) -> Option<&DirectTarget> {
        match (&self.saved, &self.inline) {
            (Some(s), _) => s.target.as_ref(),
            (None, Some(i)) => i.target.as_ref(),
            (None, None) => None,
        }
    }

    /// Mutable twin of [`Self::target`].
    pub fn target_mut(&mut self) -> Option<&mut DirectTarget> {
        match (&mut self.saved, &mut self.inline) {
            (Some(s), _) => s.target.as_mut(),
            (None, Some(i)) => i.target.as_mut(),
            (None, None) => None,
        }
    }

    /// Save validation, without the database: the saved request is checked at deploy.
    pub fn check(&self) -> Option<(&'static str, String)> {
        match (&self.saved, &self.inline) {
            (Some(_), Some(_)) => Some((
                "named_request_invalid",
                "a saved request or one written here, not both".into(),
            )),
            (Some(s), None) if !s.id.trim().is_empty() => {
                let mut out = Vec::new();
                if let Some(t) = &s.target {
                    t.violations(&mut out);
                    if s.connector.is_some() {
                        out.push("connector mismatch".into());
                    }
                }
                if s.connector.as_deref().is_some_and(|c| c.trim().is_empty()) {
                    out.push("connector invalid".into());
                }
                out.into_iter().next().map(|v| ("named_request_invalid", v))
            }
            (None, Some(i)) => i
                .violations()
                .into_iter()
                .next()
                .map(|v| ("named_request_invalid", v)),
            _ => Some(("named_request_unset", "pick or write a request".into())),
        }
    }
}

/// `POST /internal/flow/named-request`: the node by its place in a deployed flow, and
/// the values of this message. The backend reads the request itself in the graph.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowNamedRequest {
    pub node: FlowNodeRef,
    #[serde(default)]
    pub params: serde_json::Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

pub type FlowNamedResult = NamedRequestResult;

/// The right a run needs: none for a request with its own address, which brings its own
/// (D1237, D1239); on the Tables, the one of any SQL on them (D1240).
pub fn right(definition: &NamedQuery, direct: bool) -> Option<&'static str> {
    match definition.mode {
        _ if direct => None,
        QueryMode::Write => Some("named-requests:write"),
        QueryMode::Read if definition.on_tables() => Some("analysis:run"),
        QueryMode::Read => Some("named-requests:run"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn config(v: Value) -> NamedRequestConfig {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn a_node_has_one_request_saved_or_written() {
        let code = |v: Value| config(v).check();
        assert_eq!(code(json!({})).unwrap().0, "named_request_unset");
        assert_eq!(code(json!({"saved": {"id": "gitlab.pipelines"}})), None);
        let own = json!({"target": {"url": "http://192.168.1.4/state?full=1"},
            "definition": {"name": "", "kind": "http", "request": {"path": ""}}});
        assert_eq!(code(json!({"inline": own})), None);
        assert_eq!(
            code(json!({"inline": own, "saved": {"id": "a.b"}}))
                .unwrap()
                .0,
            "named_request_invalid"
        );
        // A saved request on another connector, or on an address of its own.
        assert_eq!(
            code(json!({"saved": {"id": "gitlab.pipelines", "connector": "gitlab_onprem"}})),
            None
        );
        let saved = |v: Value| code(json!({ "saved": v })).unwrap().1;
        assert_eq!(
            saved(json!({"id": "a.b", "target": {"url": "https://{{h}}/a"}})),
            "url invalid"
        );
        assert_eq!(
            saved(json!({"id": "a.b", "connector": "c", "target": {"url": "https://a.example"}})),
            "connector mismatch"
        );
        assert_eq!(
            saved(json!({"id": "a.b", "connector": " "})),
            "connector invalid"
        );
        let wrong = |v: Value| code(json!({"inline": v})).unwrap().1;
        let def = json!({"name": "", "kind": "http", "request": {"path": ""}});
        // A value cannot pick the host.
        assert_eq!(
            wrong(json!({"target": {"url": "https://{{h}}/a"}, "definition": def})),
            "url invalid"
        );
        assert_eq!(
            wrong(json!({"target": {"url": "file:///etc/passwd"}, "definition": def})),
            "url invalid"
        );
        assert_eq!(wrong(json!({"definition": def})), "connector required");
        let sql = json!({"name": "", "sql": "SELECT 1"});
        // No connector: the Tables of the org, read only.
        assert_eq!(code(json!({"inline": {"definition": sql}})), None);
        let write = json!({"name": "", "mode": "write", "sql": "DELETE FROM t"});
        assert_eq!(wrong(json!({"definition": write})), "connector required");
        assert_eq!(
            wrong(json!({"target": {"url": "https://a.example"}, "definition": sql})),
            "connector mismatch"
        );
        assert_eq!(
            wrong(
                json!({"target": {"url": "https://a.example", "auth": {"mode": "bearer"}},
                         "definition": def})
            ),
            "auth required"
        );
    }
}
