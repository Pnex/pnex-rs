//! Custom PNeX Flow node `pnex-notify` (D49–D54) — multi-channel
//! notification rendered from an org minijinja template.
//!
//! D50 doctrine (snapshot at deploy): this node carries in the artefact a
//! **snapshot** resolved by the backend (`pnex_notify_channels` enabled-only +
//! `pnex_notify_template`) — it does **no** resolution nor backend
//! round-trip at send (the backend never links the engine). Editing a
//! channel/template does not mutate already deployed flows: redeploy.
//!
//! D53 semantics: **lenient by default** — a send failure does not bring
//! the flow down (warn + passthrough); `strict: true` → the message is
//! rejected (error routed to `flow.handle_error`, isolated flow_error,
//! never a crash-loop). The msg is **always** forwarded to the output.
//!
//! Named-anchor mode (non-empty template vars stamped in the snapshot):
//! "complete set then clear" accumulation — each message fills the vars
//! (topic = name via the deploy taggers, else the keys of an object
//! payload), **last value wins** so a waiting set always carries the most
//! recent data; render + send only happen once the set is complete, then
//! reset. Snapshot without vars ⇒ immediate mode: render + send on every
//! message; with the trigger wired (always, see below) that template has no
//! data anchor, so the trigger's rising edge (false → true) renders + sends
//! it once; it fires again only after a `false` (O23). Anti-spam (fixed window "max N / D s"): the first send opens the
//! window, the surplus is a warn — in anchor mode the send is deferred (set
//! kept and kept up to date), never lost.
//!
//! Boolean trigger gate (deploy-derived `pnex_notify_trigger`): when a wire
//! is annotated on the permanent `trigger` input row, the projection
//! inserts a tagger stamping `topic = "trigger"` and sets the flag. A
//! message on that topic is a gate update — never template data — and is
//! consumed (no passthrough): the payload arms/disarms the node (Node-RED
//! style truthiness: booleans, non-zero numbers, `"true"`/`"false"`/`"1"`/
//! `"0"` strings; anything else disarms); data sends only flow while armed,
//! and an armed `true` commits a pending complete set (accumulation mode).
//! The commit is not immediate: it fires after a short grace window
//! (`COMMIT_GRACE`) so data fanned out from the same source tick as the
//! trigger — which may reach this node after the trigger — is folded into
//! the set before rendering (otherwise the previous tick's values are sent).
//! The gate is MANDATORY: an artifact without the flag (unwired trigger) is
//! refused at build — the old always-send semantics spammed on fast sources.
//!
//! Secrets: `websocket` channels get their coordinates
//! (`PNEX_NOTIFY_DELIVER_URL`/`_TOKEN`) from the runtime env — missing at
//! build ⇒ explicit `BadFlowsJson`.
//!
//! Vault (security.md D115, lot S4): the snapshot only carries
//! `{"secret_id"}` references. The node fetches their values from
//! `PNEX_FLOW_SECRET_URL` on its first send (the backend only serves a
//! secret once the flow is marked deployed, which happens right after the
//! runtime acknowledged the artifact) and keeps them in memory until the
//! next deploy (D118). Values are never logged.
//!
//! Attachment (D209): `attach_field` names the media id of a PDF exported by
//! `page_pdf` in the render context; the node reads it once per send from
//! `PNEX_FLOW_MEDIA_URL` and hands it to the channels that carry files
//! (`smtp`). No value at the path = sent without attachment.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use async_trait::async_trait;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use pnex_flow_core::runtime::context::*;
use pnex_flow_core::runtime::flow::*;
use pnex_flow_core::runtime::model::json::*;
use pnex_flow_core::runtime::model::*;
use pnex_flow_core::runtime::nodes::*;
use pnex_flow_core::{PnexFlowError, Result};
use pnex_flow_macro::*;

/// Anchor referenced by the `pnex-flow-runtime` binary: guarantees that
/// linking keeps this crate's `inventory` submissions.
pub fn registered() {}

/// Resolved channel of the snapshot — the artefact never carries disabled
/// channels (filtered at deploy, see `resolve_notify_snapshots`).
#[derive(Debug, Deserialize)]
struct ChannelSnapshot {
    id: String,
    kind: String,
    #[serde(default)]
    config: serde_json::Value,
}

#[derive(Debug, Deserialize)]
struct TemplateSnapshot {
    #[serde(default)]
    subject: Option<String>,
    body: String,
    /// Template vars stamped at deploy from the merged column
    /// ("detected + declared") — non-empty ⇒ "complete set then clear"
    /// accumulation mode: each message fills the vars (topic = name
    /// via the taggers, otherwise keys of the object payload), render + send
    /// only happen once the set is complete, then reset. Empty ⇒ immediate mode
    /// (render + send on every message, old flows unchanged).
    #[serde(default)]
    vars: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct PnexNotifyNodeConfig {
    /// Deploy traceability stamps.
    #[serde(default)]
    pnex_flow_id: i64,
    #[serde(default)]
    pnex_org_id: i64,
    /// Template of the node (journal context only).
    #[serde(default)]
    template_id: Option<String>,
    /// Graph node id stamped at deploy (journal + message meta).
    #[serde(default)]
    pnex_node_id: String,
    /// A send failure rejects the message (strict) or is silently ignored
    /// (lenient, default).
    #[serde(default)]
    strict: bool,
    /// Node overrides — literal OR `{{ msg.x }}` (2-level composition).
    #[serde(default)]
    vars: BTreeMap<String, String>,
    /// Channel snapshot (resolved at deploy, keys stamped by the
    /// backend) — **required**: an artefact without a snapshot is a stale
    /// artefact (explicit refusal at build).
    #[serde(rename = "pnex_notify_channels")]
    channels: Vec<ChannelSnapshot>,
    /// Template snapshot — **required** likewise.
    #[serde(rename = "pnex_notify_template")]
    template: TemplateSnapshot,
    /// Anti-spam — fixed window "max N sends / window of D seconds":
    /// the first send opens the window, the surplus is blocked (warn,
    /// the send is deferred — not lost — when vars are accumulated;
    /// dropped in immediate mode). `None` = no limit.
    #[serde(default)]
    anti_spam: Option<pnex_core::AntiSpamConfig>,
    /// Boolean gate input, deploy-derived (true iff a wire is annotated on
    /// the `trigger` row): a message arriving with `topic = "trigger"`
    /// arms/disarms the node and gates every send. Absent in old artifacts
    /// — `ensure_trigger_wired` refuses to build them (mandatory gate).
    #[serde(default, rename = "pnex_notify_trigger")]
    trigger: bool,
    /// Path of the media id to attach (D209); empty = none.
    #[serde(default)]
    attach_field: String,
    /// Paths of the recipient and copy addresses read from the message
    /// (D313); empty = the channels' fixed recipients.
    #[serde(default)]
    to_field: String,
    #[serde(default)]
    cc_field: String,
    #[serde(default)]
    pnex_version: i64,
}

/// Mutable node state (vendor join.rs pattern: std `Mutex`, short scopes,
/// never held across `.await`) — var accumulation (named-anchor
/// mode) + anti-spam window.
#[derive(Debug, Default)]
struct NotifyNodeState {
    /// Vars filled while waiting for the complete set (accumulation mode).
    filled: BTreeMap<String, serde_json::Value>,
    /// Start of the current anti-spam window (None = not opened yet).
    window_start: Option<Instant>,
    /// Sends counted in the current window.
    sent_in_window: u32,
    /// Window whose first blocked send was already logged at warn level.
    blocked_warned: Option<Instant>,
    /// Trigger gate: data messages only render+send while armed (meaningful
    /// only when the trigger input is wired, `config.trigger`).
    armed: bool,
    /// A complete accumulated set is waiting for the trigger to commit it.
    ready: bool,
    /// Deferred trigger commit: when set, the pending set is rendered and
    /// sent at that instant by the commit task (data messages arriving
    /// meanwhile only refresh the set, they never send on their own).
    commit_at: Option<Instant>,
}

/// Grace window between an armed trigger and the commit of the pending set.
/// Fan-out from one source tick reaches this node within microseconds, so
/// this is only a bound on the extra latency of an alert.
const COMMIT_GRACE: std::time::Duration = std::time::Duration::from_millis(250);

/// What an accumulation-mode data message leads to.
#[derive(Debug, PartialEq)]
enum DataOutcome {
    /// The stamped set is not complete yet.
    Incomplete,
    /// Complete, but the trigger is disarmed: the set waits (and keeps
    /// being refreshed by later messages).
    Disarmed,
    /// A trigger commit is scheduled: the commit task will send the set.
    AwaitingCommit,
    /// Complete and armed: render + send this context now.
    Send(serde_json::Value),
}

impl NotifyNodeState {
    /// Snapshot of the accumulated vars as a render context.
    fn context(&self) -> serde_json::Value {
        serde_json::Value::Object(
            self.filled
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        )
    }

    /// Applies a trigger message; returns true when a commit was newly
    /// scheduled (the commit task must be woken up).
    fn apply_trigger(&mut self, value: Option<bool>, now: Instant) -> bool {
        let has_pending = !self.filled.is_empty();
        let outcome = trigger_gate_update(&mut self.armed, &mut self.ready, has_pending, value);
        if outcome == TriggerOutcome::Commit && self.commit_at.is_none() {
            self.commit_at = Some(now + COMMIT_GRACE);
            return true;
        }
        false
    }

    /// Applies an accumulation-mode data message (fill, last value wins).
    fn apply_data(
        &mut self,
        stamped: &[String],
        topic: Option<&str>,
        payload: &serde_json::Value,
        wired: bool,
    ) -> DataOutcome {
        if !fill_vars(&mut self.filled, stamped, topic, payload) {
            return DataOutcome::Incomplete;
        }
        if wired {
            self.ready = true;
        }
        if self.commit_at.is_some() {
            return DataOutcome::AwaitingCommit;
        }
        if !trigger_allows_send(self.armed, wired) {
            return DataOutcome::Disarmed;
        }
        DataOutcome::Send(self.context())
    }

    /// Takes a due trigger commit: clears the schedule and returns the
    /// context to send (the latest values), if a complete set is pending.
    fn take_due_commit(&mut self, now: Instant) -> Option<serde_json::Value> {
        match self.commit_at {
            Some(at) if at <= now => self.commit_at = None,
            _ => return None,
        }
        (self.ready && !self.filled.is_empty()).then(|| self.context())
    }
}

#[derive(Debug)]
#[flow_node("pnex-notify", red_name = "pnex-notify")]
struct PnexNotifyNode {
    base: BaseFlowNodeState,
    config: PnexNotifyNodeConfig,
    /// Channels ready to send: (kind, effective config) — websocket
    /// channels get their config composed here from the env (once).
    resolved: Vec<(String, serde_json::Value)>,
    /// Channel ids, aligned with `resolved` (journal entries).
    channel_ids: Vec<uuid::Uuid>,
    /// Delivery journal endpoint + token (D86) — `None` when the runtime
    /// env lacks them (entries are then only logged).
    journal: Option<(String, String)>,
    /// Vault endpoint + runtime token (D115) — set when a channel holds a
    /// secret reference.
    secret_source: Option<(String, String)>,
    /// Media endpoint + runtime token (D209) — set when `attach_field` is.
    media_source: Option<(String, String)>,
    /// Recipient check endpoint + token (D313) — set when `to_field` is.
    recipient_check: Option<(String, String)>,
    /// Sendable configs resolved from the vault, by channel index.
    secret_cache: Mutex<BTreeMap<usize, serde_json::Value>>,
    /// Mutable state: accumulation + anti-spam.
    state: Mutex<NotifyNodeState>,
    /// Wakes the commit task when a trigger commit gets scheduled.
    commit_wake: tokio::sync::Notify,
}

impl PnexNotifyNode {
    fn build(
        _flow: &Flow,
        base_node: BaseFlowNodeState,
        config: &RedFlowNodeConfig,
        _options: Option<&config::Config>,
    ) -> Result<Box<dyn FlowNodeBehavior>> {
        let cfg = PnexNotifyNodeConfig::deserialize(&config.rest).map_err(|e| {
            let hint = if e.to_string().contains("missing field") {
                " — notify snapshot missing: redeploy the flow (D50)"
            } else {
                ""
            };
            PnexFlowError::BadFlowsJson(format!("pnex-notify: invalid config: {e}{hint}"))
        })?;
        ensure_trigger_wired(&cfg)?;
        let mut resolved = Vec::with_capacity(cfg.channels.len());
        let channel_ids = cfg
            .channels
            .iter()
            .map(|ch| uuid::Uuid::parse_str(&ch.id).unwrap_or_default())
            .collect();
        let journal = match (
            std::env::var("PNEX_NOTIFY_JOURNAL_URL"),
            std::env::var("PNEX_NOTIFY_DELIVER_TOKEN"),
        ) {
            (Ok(url), Ok(token)) if !url.is_empty() && !token.is_empty() => Some((url, token)),
            _ => {
                log::warn!(
                    "pnex-notify: PNEX_NOTIFY_JOURNAL_URL/_DELIVER_TOKEN missing from the runtime \
                     environment — deliveries will not be journaled"
                );
                None
            }
        };
        for ch in &cfg.channels {
            if ch.kind == "websocket" {
                // Coordinates injected by the supervisor ( FlowSettings
                // .notify_deliver → apply_runtime_env). Never in flows.json.
                let url = std::env::var("PNEX_NOTIFY_DELIVER_URL").map_err(|_| {
                    PnexFlowError::InvalidOperation(
                        "pnex-notify: PNEX_NOTIFY_DELIVER_URL missing from the runtime \
                         environment (internal_token not configured on the server?)"
                            .into(),
                    )
                })?;
                let token = std::env::var("PNEX_NOTIFY_DELIVER_TOKEN").map_err(|_| {
                    PnexFlowError::InvalidOperation(
                        "pnex-notify: PNEX_NOTIFY_DELIVER_TOKEN missing from the runtime \
                         environment"
                            .into(),
                    )
                })?;
                resolved.push((
                    "websocket".into(),
                    serde_json::json!({
                        "deliver_url": url,
                        "token": token,
                        "org_id": cfg.pnex_org_id,
                        "channel_id": ch.id,
                    }),
                ));
            } else {
                resolved.push((ch.kind.clone(), ch.config.clone()));
            }
        }
        let needs_vault = resolved
            .iter()
            .any(|(kind, config)| !pnex_notify::secrets::secret_refs(kind, config).is_empty());
        let secret_source =
            if needs_vault {
                let url = std::env::var("PNEX_FLOW_SECRET_URL")
                    .ok()
                    .filter(|v| !v.is_empty());
                let token = std::env::var("PNEX_FLOW_WRITE_TOKEN")
                    .ok()
                    .filter(|v| !v.is_empty());
                match (url, token) {
                    (Some(url), Some(token)) => Some((url, token)),
                    _ => return Err(PnexFlowError::InvalidOperation(
                        "pnex-notify: PNEX_FLOW_SECRET_URL/PNEX_FLOW_WRITE_TOKEN missing from the \
                         runtime environment (runtime_token not configured on the server?)"
                            .into(),
                    )
                    .into()),
                }
            } else {
                None
            };

        let media_source = if cfg.attach_field.trim().is_empty() {
            None
        } else {
            match (
                std::env::var("PNEX_FLOW_MEDIA_URL"),
                std::env::var("PNEX_FLOW_WRITE_TOKEN"),
            ) {
                (Ok(url), Ok(token)) if !url.is_empty() && !token.is_empty() => Some((url, token)),
                _ => {
                    return Err(PnexFlowError::InvalidOperation(
                        "pnex-notify: PNEX_FLOW_MEDIA_URL/PNEX_FLOW_WRITE_TOKEN missing from the \
                         runtime environment (attachment configured)"
                            .into(),
                    )
                    .into())
                }
            }
        };

        // D313: no server check, no message recipient.
        let recipient_check =
            match (cfg.to_field.trim().is_empty(), &journal) {
                (true, _) => None,
                (false, Some((url, token))) => Some((
                    url.replace("/internal/notify/journal", "/internal/notify/recipient"),
                    token.clone(),
                )),
                (false, None) => return Err(PnexFlowError::InvalidOperation(
                    "pnex-notify: PNEX_NOTIFY_JOURNAL_URL/_DELIVER_TOKEN missing from the runtime \
                     environment (recipient read from the message)"
                        .into(),
                )
                .into()),
            };
        Ok(Box::new(PnexNotifyNode {
            base: base_node,
            config: cfg,
            resolved,
            channel_ids,
            journal,
            secret_source,
            media_source,
            recipient_check,
            secret_cache: Mutex::new(BTreeMap::new()),
            state: Mutex::new(NotifyNodeState::default()),
            commit_wake: tokio::sync::Notify::new(),
        }))
    }

    /// The config of channel `index` with its vault references replaced by
    /// their values (fetched once, then cached until the next deploy).
    async fn sendable(
        &self,
        index: usize,
        kind: &str,
        config: &serde_json::Value,
    ) -> std::result::Result<serde_json::Value, pnex_notify::NotifyError> {
        let refs = pnex_notify::secrets::secret_refs(kind, config);
        if refs.is_empty() {
            return Ok(config.clone());
        }
        if let Some(hit) = self
            .secret_cache
            .lock()
            .expect("pnex-notify secret cache")
            .get(&index)
        {
            return Ok(hit.clone());
        }
        let Some((url, token)) = &self.secret_source else {
            return Err(pnex_notify::NotifyError::Config(
                "secret endpoint not configured".into(),
            ));
        };
        let mut values = Vec::with_capacity(refs.len());
        for (field, id) in refs {
            values.push((
                field,
                fetch_secret(url, token, self.config.pnex_org_id, id).await?,
            ));
        }
        let ready = pnex_notify::secrets::with_values(config, &values);
        self.secret_cache
            .lock()
            .expect("pnex-notify secret cache")
            .insert(index, ready.clone());
        Ok(ready)
    }

    /// Graph node id (stamped at deploy), else the runtime name.
    fn node_ref(&self) -> String {
        if self.config.pnex_node_id.is_empty() {
            self.name().to_string()
        } else {
            self.config.pnex_node_id.clone()
        }
    }

    /// Reports one attempt to the delivery journal (detached: never delays
    /// nor fails the send).
    fn journal_attempt(
        &self,
        index: usize,
        msg: &pnex_notify::Message,
        status: &str,
        http_status: Option<u16>,
        error: Option<String>,
        recipient_hash: Option<String>,
    ) {
        let entry = pnex_core::NotifyDeliveryEntry {
            org_id: self.config.pnex_org_id,
            channel_id: self.channel_ids.get(index).copied().unwrap_or_default(),
            channel_kind: self
                .resolved
                .get(index)
                .map(|(k, _)| k.clone())
                .unwrap_or_default(),
            template_id: self
                .config
                .template_id
                .as_deref()
                .and_then(|t| uuid::Uuid::parse_str(t).ok()),
            source: "flow".into(),
            status: status.into(),
            http_status,
            error,
            subject: msg.subject.clone(),
            flow_id: Some(self.config.pnex_flow_id).filter(|f| *f > 0),
            node_id: Some(self.node_ref()).filter(|n| !n.is_empty()),
            delivered: None,
            recipient_hash,
        };
        let Some((url, token)) = self.journal.clone() else {
            log::debug!(
                "pnex-notify [{}] : journal disabled, {status} not reported",
                self.name()
            );
            return;
        };
        let node = self.name().to_string();
        tokio::spawn(async move {
            if let Err(e) = pnex_notify::journal::post(&url, &token, &entry).await {
                log::warn!("pnex-notify [{node}] : journal write failed: {e}");
            }
        });
    }

    /// One incoming message → (anchor mode: accumulation until the set is
    /// complete) → `deliver` → passthrough of the original message (always,
    /// even after a lenient failure). Trigger messages are consumed.
    async fn execute(&self, msg: MsgHandle, cancel: CancellationToken) -> Result<()> {
        log::debug!("pnex-notify [{}] : message received", self.name());

        // 1) Payload + topic outside the guard (never await under a lock).
        let (payload, topic) = {
            let m = msg.read().await;
            let payload = match m.get("payload").cloned() {
                Some(v) => serde_json::to_value(&v).map_err(|e| {
                    PnexFlowError::InvalidOperation(format!(
                        "pnex-notify [{}] : payload is not serializable: {e}",
                        self.name()
                    ))
                })?,
                None => serde_json::Value::Null,
            };
            let topic = m.get("topic").and_then(|v| v.as_str()).map(str::to_string);
            (payload, topic)
        };

        // 2) Render context. Three paths: a trigger update (gate only, the
        // commit itself is deferred to the commit task), the immediate mode (no
        // template vars: render+send on every message), and accumulation
        // (fill until the stamped set is complete).
        let context_payload =
            if self.config.trigger && topic.as_deref() == Some(pnex_core::NOTIFY_TRIGGER_PIN) {
                // Gate update, never template data: the boolean arms/disarms the
                // node; an armed `true` schedules the commit of a pending
                // complete set. The raw boolean is consumed (no passthrough).
                let boolean = coerce_trigger_bool(&payload);
                let (scheduled, was_armed, armed) = {
                    let mut st = self.state.lock().expect("pnex-notify state");
                    let was_armed = st.armed;
                    (
                        st.apply_trigger(boolean, Instant::now()),
                        was_armed,
                        st.armed,
                    )
                };
                if scheduled {
                    self.commit_wake.notify_one();
                }
                log::debug!(
                    "pnex-notify [{}] : trigger {} (armed={armed}, commit scheduled={scheduled})",
                    self.name(),
                    match boolean {
                        Some(true) => "true",
                        Some(false) => "false",
                        None => "unrecognized (treated as false)",
                    },
                );
                // A template without variables has no data anchor: nothing
                // can fill a set, so the trigger itself is the alert — sent
                // on its rising edge only (O23: a trigger held `true` by a
                // periodic inject must not resend every tick).
                if alert_on_trigger(self.config.template.vars.is_empty(), was_armed, armed) {
                    self.deliver(serde_json::json!({})).await?;
                }
                return Ok(());
            } else if self.config.template.vars.is_empty() {
                // Immediate mode — gated by the armed flag when the trigger input
                // is wired (a disarmed message passes through, unsent).
                if !trigger_allows_send(
                    self.state.lock().expect("pnex-notify state").armed,
                    self.config.trigger,
                ) {
                    log::debug!(
                        "pnex-notify [{}] : message dropped (trigger disarmed)",
                        self.name()
                    );
                    return self.fan_out_one(Envelope { port: 0, msg }, cancel).await;
                }
                payload
            } else {
                // Accumulation: fill (last value wins) until the stamped set is
                // complete; a disarmed or commit-pending set waits — deferred,
                // never lost, always refreshed with the latest values.
                let outcome = self.state.lock().expect("pnex-notify state").apply_data(
                    &self.config.template.vars,
                    topic.as_deref(),
                    &payload,
                    self.config.trigger,
                );
                match outcome {
                    DataOutcome::Send(ctx) => ctx,
                    DataOutcome::Incomplete => {
                        return self.fan_out_one(Envelope { port: 0, msg }, cancel).await;
                    }
                    DataOutcome::Disarmed | DataOutcome::AwaitingCommit => {
                        log::debug!(
                            "pnex-notify [{}] : complete set waiting for the trigger ({outcome:?})",
                            self.name()
                        );
                        return self.fan_out_one(Envelope { port: 0, msg }, cancel).await;
                    }
                }
            };

        self.deliver(context_payload).await?;
        self.fan_out_one(Envelope { port: 0, msg }, cancel).await
    }

    /// Render → anti-spam gate → send on every channel → reset of the
    /// accumulated set. `Err` only in strict mode (render or send failure);
    /// a lenient failure or an anti-spam block keeps the set pending.
    async fn deliver(&self, context_payload: serde_json::Value) -> Result<()> {
        let meta = serde_json::json!({
            "flow": self.config.pnex_flow_id,
            "node": self.node_ref(),
            "template": self.config.template_id,
            "ts": chrono::Utc::now().to_rfc3339(),
            "org": self.config.pnex_org_id,
        });

        let attachment = self.attachment(&context_payload).await;
        // D313: the recipient read from the message, refused before render
        // when it is not one valid address.
        let recipient = match recipient_of(&context_payload, &self.config) {
            Ok(r) => r,
            Err(why) => {
                log::warn!("pnex-notify [{}] : message dropped — {why}", self.name());
                return Ok(());
            }
        };

        // 1) Render (once, shared by every channel).
        let rendered = match pnex_notify::render(
            self.config.template.subject.as_deref(),
            &self.config.template.body,
            &self.config.vars,
            context_payload,
            meta,
        ) {
            Ok(m) => m,
            Err(e) => {
                if self.config.strict {
                    return Err(PnexFlowError::InvalidOperation(format!(
                        "pnex-notify [{}] : render failed: {e}",
                        self.name()
                    ))
                    .into());
                }
                log::warn!(
                    "pnex-notify [{}] : render failed (lenient): {e}",
                    self.name()
                );
                return Ok(());
            }
        };

        // 2) Anti-spam gate (fixed "count × duration" window): a blocked send
        // is a warn — never an error, even in strict mode (blocking is the
        // node's job, not a failure). In accumulation mode the set stays
        // pending: the send is deferred, not lost.
        if let Some(anti) = self.config.anti_spam {
            let (allowed, first_block) = {
                let mut st = self.state.lock().expect("pnex-notify state");
                let NotifyNodeState {
                    window_start,
                    sent_in_window,
                    blocked_warned,
                    ..
                } = &mut *st;
                let allowed = anti_spam_gate(window_start, sent_in_window, anti, Instant::now());
                // One warn per window: a chatty input would log every message.
                let first_block = !allowed && *blocked_warned != *window_start;
                if first_block {
                    *blocked_warned = *window_start;
                }
                (allowed, first_block)
            };
            if !allowed {
                let level = if first_block {
                    log::Level::Warn
                } else {
                    log::Level::Debug
                };
                log::log!(
                    level,
                    "pnex-notify [{}] : send blocked (anti-spam max {} / {} s)",
                    self.name(),
                    anti.max_msgs,
                    anti.window_secs
                );
                for i in 0..self.resolved.len() {
                    self.journal_attempt(
                        i,
                        &rendered,
                        pnex_core::DELIVERY_BLOCKED,
                        None,
                        Some(format!(
                            "anti-spam: max {} / {} s",
                            anti.max_msgs, anti.window_secs
                        )),
                        None,
                    );
                }
                return Ok(());
            }
        }

        // 3) Send per channel (at-least-once retry, D53). Lenient: each
        // failure is a warn, the flow goes on; strict: first error rejected
        // (isolated flow_error).
        for (i, (kind, config)) in self.resolved.iter().enumerate() {
            let Some(ch) = pnex_notify::channel(kind) else {
                log::warn!(
                    "pnex-notify [{}] : kind \"{}\" unknown to the registry (runtime \
                    older than the server?)",
                    self.name(),
                    kind
                );
                continue;
            };
            let mut sendable = self.sendable(i, kind, config).await;
            let mut hash = None;
            if let (Some((to, cc)), Ok(c)) = (&recipient, &mut sendable) {
                if kind == "smtp" {
                    hash = Some(pnex_notify::recipient_hash(to));
                    if let Err(code) = self.check_recipient(i, to, cc.as_deref()).await {
                        log::warn!(
                            "pnex-notify [{}] : recipient refused by the server ({code})",
                            self.name()
                        );
                        self.journal_attempt(
                            i,
                            &rendered,
                            pnex_core::DELIVERY_BLOCKED,
                            None,
                            Some(code),
                            hash,
                        );
                        continue;
                    }
                    c["to"] = serde_json::json!(to);
                    if let Some(cc) = cc {
                        c["cc"] = serde_json::json!(cc);
                    }
                }
            }
            let outcome = match sendable {
                Ok(config) if ch.carries_attachments() => match &attachment {
                    Ok(files) => {
                        pnex_notify::with_retry(|| {
                            ch.send_with_attachments(&config, &rendered, files)
                        })
                        .await
                    }
                    // No partial report: a channel that carries files fails
                    // with its attachment.
                    Err(e) => Err(pnex_notify::NotifyError::Config(e.clone())),
                },
                Ok(config) => pnex_notify::with_retry(|| ch.send(&config, &rendered)).await,
                Err(e) => Err(e),
            };
            // The websocket success is journaled by the backend deliver
            // endpoint; everything else is reported from here.
            match &outcome {
                Ok(()) if kind != "websocket" => self.journal_attempt(
                    i,
                    &rendered,
                    pnex_core::DELIVERY_SENT,
                    None,
                    None,
                    hash.clone(),
                ),
                Ok(()) => {}
                Err(e) => self.journal_attempt(
                    i,
                    &rendered,
                    pnex_core::DELIVERY_FAILED,
                    pnex_notify::journal::http_status(e),
                    Some(e.to_string()),
                    hash.clone(),
                ),
            }
            match outcome {
                Ok(()) => {
                    log::debug!("pnex-notify [{}] : sent on \"{kind}\"", self.name());
                }
                Err(e) => {
                    if self.config.strict {
                        return Err(PnexFlowError::InvalidOperation(format!(
                            "pnex-notify [{}] : send on \"{kind}\" failed: {e}",
                            self.name()
                        ))
                        .into());
                    }
                    log::warn!(
                        "pnex-notify [{}] : send on \"{kind}\" failed (lenient): {e}",
                        self.name()
                    );
                }
            }
        }

        // 4) Set sent: reset the accumulation (the anti-spam window survives).
        if !self.config.template.vars.is_empty() {
            let mut st = self.state.lock().expect("pnex-notify state");
            st.filled.clear();
            st.ready = false;
        }
        Ok(())
    }

    /// Server check of a message recipient on channel `index` (D313).
    async fn check_recipient(
        &self,
        index: usize,
        to: &str,
        cc: Option<&str>,
    ) -> Result<(), String> {
        let Some((url, token)) = &self.recipient_check else {
            return Err("notify-recipient-check-unconfigured".into());
        };
        let req = pnex_core::RecipientCheck {
            org_id: self.config.pnex_org_id,
            flow_id: self.config.pnex_flow_id,
            version: self.config.pnex_version,
            node_id: self.config.pnex_node_id.clone(),
            channel_id: self.channel_ids.get(index).copied().unwrap_or_default(),
            to: to.to_string(),
            cc: cc.map(str::to_string),
        };
        pnex_notify::journal::check_recipient(url, token, &req).await
    }

    /// The file named by `attach_field` in the render context (D209):
    /// empty when not configured or when the message has no id there.
    async fn attachment(
        &self,
        context: &serde_json::Value,
    ) -> std::result::Result<Vec<pnex_notify::Attachment>, String> {
        let Some((url, token)) = &self.media_source else {
            return Ok(Vec::new());
        };
        let Some(id) = attachment_id(context, &self.config.attach_field) else {
            log::debug!(
                "pnex-notify [{}] : no media id at \"{}\", sent without attachment",
                self.name(),
                self.config.attach_field
            );
            return Ok(Vec::new());
        };
        pnex_notify::attachments::fetch(url, token, self.config.pnex_org_id, id)
            .await
            .map(|f| vec![f])
            .map_err(|e| format!("attachment {id}: {e}"))
    }

    /// Commit task (one per node, alongside the message loop): waits for a
    /// scheduled trigger commit, then renders and sends the latest values
    /// of the pending set once the grace window has elapsed.
    async fn commit_loop(self: Arc<Self>, stop: CancellationToken) {
        loop {
            let due = self.state.lock().expect("pnex-notify state").commit_at;
            match due {
                None => tokio::select! {
                    _ = stop.cancelled() => return,
                    _ = self.commit_wake.notified() => continue,
                },
                Some(at) => tokio::select! {
                    _ = stop.cancelled() => return,
                    _ = tokio::time::sleep_until(tokio::time::Instant::from_std(at)) => {}
                },
            }
            let ctx = self
                .state
                .lock()
                .expect("pnex-notify state")
                .take_due_commit(Instant::now());
            if let Some(ctx) = ctx {
                // No message to reject here: a strict failure is only logged.
                if let Err(e) = self.deliver(ctx).await {
                    log::warn!("pnex-notify [{}] : trigger commit failed: {e}", self.name());
                }
            }
        }
    }
}

/// Fills `filled` from an incoming message: topic = stamped var ⇒ the whole
/// payload fills that var; otherwise the keys of an object payload ∩ stamped
/// vars fill their vars. **Last value wins**: a set waiting for the trigger
/// or for the anti-spam window always renders the most recent data, never a
/// value frozen at the time the set first became complete. Returns true when
/// the stamped set is complete.
/// One vault secret, retried briefly on 404: right after a first deploy
/// the backend may not have marked the flow deployed yet.
async fn fetch_secret(
    url: &str,
    token: &str,
    org_id: i64,
    id: uuid::Uuid,
) -> std::result::Result<String, pnex_notify::NotifyError> {
    let mut attempt = 0;
    loop {
        match pnex_notify::secrets::fetch(url, token, org_id, id).await {
            Err(pnex_notify::NotifyError::Http { status: 404 }) if attempt < 3 => {
                attempt += 1;
                tokio::time::sleep(std::time::Duration::from_millis(500 * attempt)).await;
            }
            other => {
                return other.map_err(|e| match e {
                    pnex_notify::NotifyError::Http { status: 404 } => {
                        pnex_notify::NotifyError::Config(
                            "secret not available: channel disabled or not referenced by a \
                             deployed flow"
                                .into(),
                        )
                    }
                    e => e,
                })
            }
        }
    }
}

/// Media id at `path`: a uuid string, or an object holding `asset_id` (the
/// whole `page_pdf` output).
/// The recipient (and copy) read from the render context (D313): `None`
/// without `to_field`; `Err` when an address is missing or not one valid
/// e-mail (no lists: one recipient, one copy).
fn recipient_of(
    context: &serde_json::Value,
    cfg: &PnexNotifyNodeConfig,
) -> std::result::Result<Option<(String, Option<String>)>, String> {
    if cfg.to_field.trim().is_empty() {
        return Ok(None);
    }
    let read = |path: &str| {
        pnex_core::resolve_msg_path(context, path.trim())
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let valid = pnex_core::ontology::import::valid_email;
    let to = read(&cfg.to_field).ok_or("no recipient address in the message")?;
    if !valid(&to) {
        return Err("the recipient is not one valid e-mail address".into());
    }
    let cc = match cfg.cc_field.trim() {
        "" => None,
        path => read(path),
    };
    if cc.as_deref().is_some_and(|c| !valid(c)) {
        return Err("the copy is not one valid e-mail address".into());
    }
    Ok(Some((to, cc)))
}

fn attachment_id(context: &serde_json::Value, path: &str) -> Option<uuid::Uuid> {
    let v = pnex_core::resolve_msg_path(context, path.trim())?;
    let s = v.get("asset_id").unwrap_or(v).as_str()?;
    uuid::Uuid::parse_str(s).ok()
}

fn fill_vars(
    filled: &mut BTreeMap<String, serde_json::Value>,
    stamped: &[String],
    topic: Option<&str>,
    payload: &serde_json::Value,
) -> bool {
    let mut fill = |name: &str, value: serde_json::Value| {
        filled.insert(name.to_string(), value);
    };
    match topic {
        Some(t) if stamped.iter().any(|v| v == t) => fill(t, payload.clone()),
        _ => {
            if let serde_json::Value::Object(map) = payload {
                for (k, v) in map {
                    if stamped.iter().any(|name| name == k) {
                        fill(k, v.clone());
                    }
                }
            }
        }
    }
    stamped.iter().all(|v| filled.contains_key(v))
}

/// Fixed-window anti-spam gate: true = send allowed. The first send
/// opens the window; `max_msgs` sends are allowed in it, then refused
/// until expiry (`window_secs`), then the window reopens.
fn anti_spam_gate(
    window_start: &mut Option<Instant>,
    sent_in_window: &mut u32,
    cfg: pnex_core::AntiSpamConfig,
    now: Instant,
) -> bool {
    let expired = match *window_start {
        Some(start) => now.duration_since(start).as_secs() >= cfg.window_secs,
        None => true,
    };
    if expired {
        *window_start = Some(now);
        *sent_in_window = 1;
        return true;
    }
    if *sent_in_window < cfg.max_msgs {
        *sent_in_window += 1;
        return true;
    }
    false
}

/// What the node does with a message arriving on the `trigger` topic.
#[derive(Debug, PartialEq, Eq)]
enum TriggerOutcome {
    /// An armed `true` committed a pending complete set: render + send the
    /// accumulated vars now.
    Commit,
    /// The gate was updated only — the message is consumed (no passthrough:
    /// the raw boolean never reaches downstream nodes).
    Consumed,
}

/// Applies one trigger message to the gate state: `value` arms/disarms the
/// node (an unrecognized payload disarms); an armed `true` commits a pending
/// complete set (`ready` with accumulated vars) — the wired logic function
/// decides whether the notification is sent.
fn trigger_gate_update(
    armed: &mut bool,
    ready: &mut bool,
    has_pending: bool,
    value: Option<bool>,
) -> TriggerOutcome {
    *armed = value.unwrap_or(false);
    if *armed && *ready && has_pending {
        TriggerOutcome::Commit
    } else {
        TriggerOutcome::Consumed
    }
}

/// Variable-free template: the alert fires on the trigger's rising edge
/// (false/unrecognized → true); a `false` re-arms it for the next edge.
fn alert_on_trigger(vars_empty: bool, was_armed: bool, armed: bool) -> bool {
    vars_empty && armed && !was_armed
}

/// Mandatory trigger gate: a snapshot without the deploy-derived flag is a
/// stale artifact of the always-send era — refused loudly (D50 school,
/// isolated flow_error) so no unsolicited notification can ever go out.
/// The fix is a redeploy with the trigger input wired.
fn ensure_trigger_wired(cfg: &PnexNotifyNodeConfig) -> Result<()> {
    if cfg.trigger {
        return Ok(());
    }
    Err(PnexFlowError::BadFlowsJson(
        "pnex-notify: the trigger input is not wired — wire a boolean logic-function output \
         to the trigger anchor (mandatory anti-spam gate) and redeploy the flow"
            .into(),
    )
    .into())
}

/// Coerces a trigger payload to its boolean gate value (Node-RED style
/// truthiness): JSON booleans pass through, numbers are true when non-zero,
/// the strings `true`/`false`/`1`/`0` are accepted case-insensitively;
/// anything else disarms (fail-safe).
fn coerce_trigger_bool(value: &serde_json::Value) -> Option<bool> {
    match value {
        serde_json::Value::Bool(b) => Some(*b),
        serde_json::Value::Number(n) => Some(n.as_f64().is_some_and(|f| f != 0.0)),
        serde_json::Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// Gate for data messages: messages only render+send while the trigger is
/// armed. The unwired case (`wired = false`, deploy flag absent) cannot
/// reach the runtime anymore — `ensure_trigger_wired` refuses it at build —
/// but the helper keeps the unwired-passes behavior for tests and defense.
fn trigger_allows_send(armed: bool, wired: bool) -> bool {
    !wired || armed
}

#[async_trait]
impl FlowNodeBehavior for PnexNotifyNode {
    fn get_base(&self) -> &BaseFlowNodeState {
        &self.base
    }

    async fn run(self: Arc<Self>, stop_token: CancellationToken) {
        let committer = tokio::spawn(self.clone().commit_loop(stop_token.clone()));
        while !stop_token.is_cancelled() {
            let cancel = stop_token.child_token();
            with_uow(
                self.as_ref(),
                cancel.child_token(),
                |node: &PnexNotifyNode, msg: MsgHandle| async move {
                    // `with_uow` routes errors to `flow.handle_error` without
                    // logging them: we log here for operations.
                    match node.execute(msg.clone(), cancel.child_token()).await {
                        Ok(()) => Ok(()),
                        Err(e) => {
                            log::warn!("pnex-notify [{}] : message rejected: {e}", node.name());
                            Err(e)
                        }
                    }
                },
            )
            .await;
        }
        committer.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_id_from_a_string_or_a_page_pdf_output() {
        let id = "6f1c2b9e-0d4a-4c7e-9a51-2f6d8e3b7c10";
        let ctx = serde_json::json!({"asset_id": id, "report": {"asset_id": id}, "n": 3});
        let want = uuid::Uuid::parse_str(id).ok();
        assert_eq!(attachment_id(&ctx, "asset_id"), want);
        assert_eq!(attachment_id(&ctx, "report"), want);
        assert_eq!(attachment_id(&ctx, "n"), None);
        assert_eq!(attachment_id(&ctx, "missing"), None);
    }
    use pnex_flow_core::runtime::registry::RegistryBuilder;

    #[test]
    fn node_is_in_the_registry() {
        let reg = RegistryBuilder::default().build().expect("registry");
        let meta = reg
            .get("pnex-notify")
            .expect("pnex-notify node missing from the registry");
        assert_eq!(meta.type_, "pnex-notify");
    }

    #[test]
    fn registered_does_not_panic() {
        registered();
    }

    /// The stale artefact (without snapshot) is refused with an explicit
    /// "redeploy" message — never a silent node without channels.
    #[test]
    fn config_rejects_missing_snapshot() {
        let err = serde_json::from_str::<PnexNotifyNodeConfig>(
            r#"{"channel_ids":["x"],"template_id":null}"#,
        )
        .unwrap_err();
        assert!(err.to_string().contains("missing field"), "{err}");
    }

    #[test]
    fn config_accepts_complete_snapshot() {
        let cfg: PnexNotifyNodeConfig = serde_json::from_str(
            r#"{
                "pnex_flow_id": 12, "pnex_org_id": 7, "strict": true,
                "vars": {"seuil": "{{ msg.value }}"},
                "pnex_notify_channels": [{"id": "3f2e", "kind": "websocket"}],
                "pnex_notify_template": {"subject": "[{{ device }}]", "body": "{{ value }}"},
                "anti_spam": {"max_msgs": 3, "window_secs": 600}
            }"#,
        )
        .expect("complete snapshot deserializable");
        assert!(cfg.strict);
        assert_eq!(cfg.channels.len(), 1);
        assert_eq!(cfg.template.body, "{{ value }}");
        // New: snapshot vars (accumulation mode) + anti-spam.
        assert!(cfg.template.vars.is_empty());
        assert_eq!(
            cfg.anti_spam,
            Some(pnex_core::AntiSpamConfig {
                max_msgs: 3,
                window_secs: 600
            })
        );
        // Old artifacts carry no trigger flag — refused at build (see
        // `ensure_trigger_wired`), the deserializer itself stays tolerant.
        assert!(!cfg.trigger);
    }

    #[test]
    fn recipient_is_one_valid_address_from_the_message() {
        let mut cfg: PnexNotifyNodeConfig = serde_json::from_str(
            r#"{"pnex_notify_channels": [], "pnex_notify_template": {"body": "x"},
                "to_field": "payload.contact", "cc_field": "payload.copie"}"#,
        )
        .unwrap();
        let ctx = |c: serde_json::Value| serde_json::json!({ "payload": c });
        assert_eq!(
            recipient_of(&ctx(serde_json::json!({"contact": " a@b.fr "})), &cfg).unwrap(),
            Some(("a@b.fr".to_string(), None))
        );
        assert!(
            recipient_of(&ctx(serde_json::json!({"contact": "a@b.fr, c@d.fr"})), &cfg).is_err()
        );
        assert!(recipient_of(&ctx(serde_json::json!({})), &cfg).is_err());
        assert!(recipient_of(
            &ctx(serde_json::json!({"contact": "a@b.fr", "copie": "nope"})),
            &cfg
        )
        .is_err());
        cfg.to_field.clear();
        assert_eq!(
            recipient_of(&ctx(serde_json::json!({})), &cfg).unwrap(),
            None
        );
    }

    #[test]
    fn build_refuses_missing_trigger() {
        // Anti-spam guarantee: no trigger flag = always-send era artifact —
        // never built, so the node can never send unsolicited notifications.
        let cfg: PnexNotifyNodeConfig = serde_json::from_str(
            r#"{
                "pnex_notify_channels": [],
                "pnex_notify_template": {"body": "x"}
            }"#,
        )
        .expect("snapshot without flag deserializable");
        let err = ensure_trigger_wired(&cfg).unwrap_err();
        assert!(
            err.to_string().contains("trigger input is not wired"),
            "{err}"
        );
    }

    #[test]
    fn config_accepts_trigger_flag() {
        let cfg: PnexNotifyNodeConfig = serde_json::from_str(
            r#"{
                "pnex_notify_channels": [],
                "pnex_notify_template": {"body": "x"},
                "pnex_notify_trigger": true
            }"#,
        )
        .expect("trigger flag deserializable");
        assert!(cfg.trigger);
    }

    #[test]
    fn trigger_gate_arms_disarms_and_commits() {
        let mut armed = false;
        let mut ready = false;
        // Disarmed by default: a true arms the gate, nothing pending yet.
        assert_eq!(
            trigger_gate_update(&mut armed, &mut ready, false, Some(true)),
            TriggerOutcome::Consumed
        );
        assert!(armed);
        // A false disarms.
        assert_eq!(
            trigger_gate_update(&mut armed, &mut ready, false, Some(false)),
            TriggerOutcome::Consumed
        );
        assert!(!armed);
        // Pending set + armed true → commit (the logic function decides).
        ready = true;
        assert_eq!(
            trigger_gate_update(&mut armed, &mut ready, true, Some(true)),
            TriggerOutcome::Commit
        );
        assert!(armed);
        // Disarmed trigger never commits, even with a pending set.
        assert_eq!(
            trigger_gate_update(&mut armed, &mut ready, true, Some(false)),
            TriggerOutcome::Consumed
        );
        // Non-boolean payload disarms (fail-safe), never commits.
        assert_eq!(
            trigger_gate_update(&mut armed, &mut ready, true, None),
            TriggerOutcome::Consumed
        );
        assert!(!armed);
    }

    #[test]
    fn trigger_gate_allows_sending_only_when_armed() {
        // Unwired: immediate always-send.
        assert!(trigger_allows_send(false, false));
        assert!(trigger_allows_send(true, false));
        // Wired: only an armed gate lets data messages through.
        assert!(!trigger_allows_send(false, true));
        assert!(trigger_allows_send(true, true));
    }

    #[test]
    fn coerce_trigger_bool_style_node_red() {
        assert_eq!(coerce_trigger_bool(&serde_json::json!(true)), Some(true));
        assert_eq!(coerce_trigger_bool(&serde_json::json!(false)), Some(false));
        // Numbers: Node-RED truthiness — non-zero arms, zero disarms.
        assert_eq!(coerce_trigger_bool(&serde_json::json!(1)), Some(true));
        assert_eq!(coerce_trigger_bool(&serde_json::json!(0)), Some(false));
        assert_eq!(coerce_trigger_bool(&serde_json::json!(-2.5)), Some(true));
        // Strings, case-insensitive, trimmed.
        assert_eq!(coerce_trigger_bool(&serde_json::json!("TRUE")), Some(true));
        assert_eq!(coerce_trigger_bool(&serde_json::json!(" 0 ")), Some(false));
        assert_eq!(coerce_trigger_bool(&serde_json::json!("on")), None);
        // Anything else disarms (fail-safe).
        assert_eq!(coerce_trigger_bool(&serde_json::json!({"a": 1})), None);
        assert_eq!(coerce_trigger_bool(&serde_json::json!(null)), None);
    }

    #[test]
    fn snapshot_accepts_template_vars() {
        let cfg: PnexNotifyNodeConfig = serde_json::from_str(
            r#"{
                "pnex_notify_channels": [],
                "pnex_notify_template": {"body": "x", "vars": ["seuil", "value"]}
            }"#,
        )
        .expect("snapshot vars deserializable");
        assert_eq!(
            cfg.template.vars,
            vec!["seuil".to_string(), "value".to_string()]
        );
    }

    #[test]
    fn fill_by_topic_then_by_payload_keys() {
        let stamped = vec!["seuil".to_string(), "value".to_string()];
        let mut filled = BTreeMap::new();
        // Tagger: topic = var, whole payload = the var's value.
        assert!(!fill_vars(
            &mut filled,
            &stamped,
            Some("seuil"),
            &serde_json::json!(80),
        ));
        // Object payload: the stamped keys fill their vars.
        assert!(fill_vars(
            &mut filled,
            &stamped,
            None,
            &serde_json::json!({"value": 82.5, "ignore": true}),
        ));
        assert_eq!(filled["seuil"], serde_json::json!(80));
        assert_eq!(filled["value"], serde_json::json!(82.5));
        // Last value wins: a refill overwrites (the set stays complete).
        assert!(fill_vars(
            &mut filled,
            &stamped,
            Some("value"),
            &serde_json::json!(99)
        ));
        assert_eq!(filled["value"], serde_json::json!(99));
    }

    /// Replays trigger values through the gate; counts variable-free alerts.
    fn variable_free_alerts(seq: &[Option<bool>]) -> usize {
        let (mut armed, mut ready) = (false, false);
        seq.iter()
            .filter(|v| {
                let was_armed = armed;
                trigger_gate_update(&mut armed, &mut ready, false, **v);
                alert_on_trigger(true, was_armed, armed)
            })
            .count()
    }

    #[test]
    fn variable_free_template_alerts_on_rising_edge_only() {
        // O23: an inject holding the trigger true must not resend each tick.
        assert_eq!(variable_free_alerts(&[Some(true); 3]), 1);
        assert_eq!(
            variable_free_alerts(&[Some(true), Some(false), Some(true)]),
            2
        );
        // An unrecognized payload disarms, so the next true is a new edge.
        assert_eq!(variable_free_alerts(&[Some(true), None, Some(true)]), 2);
        assert_eq!(variable_free_alerts(&[Some(false), Some(false)]), 0);
        // Templates with variables never alert from the trigger alone.
        assert!(!alert_on_trigger(false, false, true));
    }

    fn vars(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn disarmed_set_renders_latest_values_on_commit() {
        // O10: trigger false → complete set → newer values → trigger true →
        // the committed context carries the newest values, not the first.
        let stamped = vars(&["eta"]);
        let mut st = NotifyNodeState::default();
        let t0 = Instant::now();
        assert!(!st.apply_trigger(Some(false), t0));
        assert_eq!(
            st.apply_data(&stamped, Some("eta"), &serde_json::json!(0), true),
            DataOutcome::Disarmed
        );
        assert_eq!(
            st.apply_data(&stamped, Some("eta"), &serde_json::json!(17), true),
            DataOutcome::Disarmed
        );
        assert!(st.apply_trigger(Some(true), t0));
        assert_eq!(
            st.take_due_commit(t0),
            None,
            "not due before the grace window"
        );
        assert_eq!(
            st.take_due_commit(t0 + COMMIT_GRACE),
            Some(serde_json::json!({"eta": 17}))
        );
        // The schedule is consumed.
        assert_eq!(st.take_due_commit(t0 + COMMIT_GRACE), None);
    }

    #[test]
    fn trigger_before_data_commits_the_same_tick_values() {
        // O11: pending set from tick t-1, then trigger(t) arrives before
        // data(t): the commit waits the grace window and sends data(t).
        let stamped = vars(&["vibration"]);
        let mut st = NotifyNodeState::default();
        let t0 = Instant::now();
        st.apply_trigger(Some(false), t0);
        st.apply_data(&stamped, Some("vibration"), &serde_json::json!(2.06), true);
        assert!(st.apply_trigger(Some(true), t0));
        // data(t) arrives while the commit is pending: refresh only, no send.
        assert_eq!(
            st.apply_data(&stamped, Some("vibration"), &serde_json::json!(10.71), true),
            DataOutcome::AwaitingCommit
        );
        assert_eq!(
            st.take_due_commit(t0 + COMMIT_GRACE),
            Some(serde_json::json!({"vibration": 10.71}))
        );
    }

    #[test]
    fn data_before_trigger_still_commits() {
        let stamped = vars(&["vibration"]);
        let mut st = NotifyNodeState::default();
        let t0 = Instant::now();
        st.apply_trigger(Some(false), t0);
        st.apply_data(&stamped, Some("vibration"), &serde_json::json!(11), true);
        assert!(st.apply_trigger(Some(true), t0));
        // A second trigger during the grace window does not reschedule.
        assert!(!st.apply_trigger(Some(true), t0 + COMMIT_GRACE / 2));
        assert_eq!(
            st.take_due_commit(t0 + COMMIT_GRACE),
            Some(serde_json::json!({"vibration": 11}))
        );
    }

    #[test]
    fn armed_complete_set_sends_immediately() {
        // Nothing pending when the trigger arms: the next complete set sends
        // right away (no commit scheduled).
        let stamped = vars(&["a", "b"]);
        let mut st = NotifyNodeState::default();
        let t0 = Instant::now();
        assert!(!st.apply_trigger(Some(true), t0));
        assert_eq!(
            st.apply_data(&stamped, Some("a"), &serde_json::json!(1), true),
            DataOutcome::Incomplete
        );
        assert_eq!(
            st.apply_data(&stamped, Some("b"), &serde_json::json!(2), true),
            DataOutcome::Send(serde_json::json!({"a": 1, "b": 2}))
        );
    }

    #[test]
    fn anti_spam_deferred_set_keeps_refreshing() {
        // A set blocked by the anti-spam stays pending (not cleared) and is
        // refreshed by later values: once the window expires the next send
        // carries the latest data.
        let stamped = vars(&["v"]);
        let mut st = NotifyNodeState::default();
        let t0 = Instant::now();
        st.apply_trigger(Some(true), t0);
        assert!(matches!(
            st.apply_data(&stamped, Some("v"), &serde_json::json!(1), true),
            DataOutcome::Send(_)
        ));
        // Blocked by the anti-spam: `deliver` does not clear the set.
        assert_eq!(
            st.apply_data(&stamped, Some("v"), &serde_json::json!(5), true),
            DataOutcome::Send(serde_json::json!({"v": 5}))
        );
    }

    #[test]
    fn fill_immediate_mode_complete_on_first_msg() {
        // Without a stamped var, no accumulation (immediate mode is handled
        // upstream by the vars.is_empty() branch — here we check that fill
        // on an empty set is trivially complete).
        let mut filled = BTreeMap::new();
        assert!(fill_vars(
            &mut filled,
            &[],
            Some("x"),
            &serde_json::json!(1)
        ));
    }

    #[test]
    fn fill_non_object_payload_without_topic_fills_nothing() {
        let stamped = vec!["a".to_string()];
        let mut filled = BTreeMap::new();
        assert!(!fill_vars(
            &mut filled,
            &stamped,
            None,
            &serde_json::json!(42)
        ));
        assert!(filled.is_empty());
    }

    #[test]
    fn anti_spam_fixed_window() {
        let cfg = pnex_core::AntiSpamConfig {
            max_msgs: 3,
            window_secs: 600,
        };
        let mut start = None;
        let mut count = 0;
        let t0 = Instant::now();
        // Fresh window: max sends allowed.
        assert!(anti_spam_gate(&mut start, &mut count, cfg, t0));
        assert!(anti_spam_gate(&mut start, &mut count, cfg, t0));
        assert!(anti_spam_gate(&mut start, &mut count, cfg, t0));
        // 4th in the window: blocked.
        assert!(!anti_spam_gate(&mut start, &mut count, cfg, t0));
        // After expiry: the window reopens (counter reset).
        assert!(anti_spam_gate(
            &mut start,
            &mut count,
            cfg,
            t0 + std::time::Duration::from_secs(600)
        ));
        assert_eq!(count, 1);
    }

    #[test]
    fn anti_spam_first_send_opens_the_window() {
        let cfg = pnex_core::AntiSpamConfig {
            max_msgs: 2,
            window_secs: 60,
        };
        let mut start = None;
        let mut count = 0;
        // Instant::now() "far" in the future of a start=None: no
        // expiry possible, the window opens on the 1st call.
        let t0 = Instant::now();
        assert!(anti_spam_gate(&mut start, &mut count, cfg, t0));
        assert_eq!(start, Some(t0));
        assert_eq!(count, 1);
    }
}
