//! Org controls (D125–D127, `docs/architecture/viz.md`) —
//! value store and listeners.
//!
//! A surface writes the value of a control; the server validates it
//! (`ControlSpec::accepts`), stores the `ControlEvent` under
//! `pnex:ctl:v1:{org}:{id}` (no TTL: the last command persists) and
//! publishes it on the org channel, where the `control-source` nodes of the deployed flows
//! listen. The server never sends anything to a device from here (D128).
//!
//! Unlike the memory read path, a write is not degraded silently: without
//! Valkey or the bus the user must know the command was not sent.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use loco_rs::prelude::*;
use redis::aio::ConnectionManager;
use uuid::Uuid;

use pnex_core::ui_control::{
    control_channel, control_value_key, ControlEvent, ControlListener, ControlValue,
    CONTROL_WRITE_MIN_INTERVAL_MS,
};

/// Hard bound of one Valkey round trip.
const VALKEY_TIMEOUT: Duration = Duration::from_secs(2);
/// O2 event stream of the control writes (audit: who, when, what, where).
pub const CONTROL_EVENT_STREAM: &str = "ev_controls";

/// Why a write did not go through.
#[derive(Debug, PartialEq, Eq)]
pub enum WriteError {
    /// Same control written less than `CONTROL_WRITE_MIN_INTERVAL_MS` ago.
    RateLimited,
    /// Valkey or the message bus not configured, unreachable or timed out.
    Unavailable,
}

/// Rate-limit marker of one control (`SET NX PX`, cross-pod).
fn rate_key(org_id: i64, control_id: Uuid) -> String {
    format!("{}:rl", control_value_key(org_id, control_id))
}

/// Puts the value before a write back, unless another write came since.
const UNDO: &str = "if redis.call('GET', KEYS[1]) == ARGV[1] then \
     if ARGV[2] == '' then redis.call('DEL', KEYS[1]) \
     else redis.call('SET', KEYS[1], ARGV[2]) end end";

/// Stores and publishes one value (rate limit first).
pub async fn write_value(
    conn: Option<ConnectionManager>,
    bus: Option<pnex_bus::Bus>,
    org_id: i64,
    event: &ControlEvent,
) -> Result<(), WriteError> {
    let (Some(mut conn), Some(bus)) = (conn, bus) else {
        return Err(WriteError::Unavailable);
    };
    // The stored entry is the whole event (key included): the node replays
    // it at start (`emit_on_start`) with the same shape as a live frame.
    let frame = serde_json::to_string(event).map_err(|_| WriteError::Unavailable)?;
    let stored = frame.clone();
    let mut undo = conn.clone();
    let op = async move {
        let fresh: Option<String> = redis::cmd("SET")
            .arg(rate_key(org_id, event.control_id))
            .arg(1)
            .arg("NX")
            .arg("PX")
            .arg(CONTROL_WRITE_MIN_INTERVAL_MS)
            .query_async(&mut conn)
            .await?;
        if fresh.is_none() {
            return Ok(None);
        }
        let before: Option<String> = redis::cmd("SET")
            .arg(control_value_key(org_id, event.control_id))
            .arg(stored)
            .arg("GET")
            .query_async(&mut conn)
            .await?;
        Ok::<_, redis::RedisError>(Some(before))
    };
    match tokio::time::timeout(VALKEY_TIMEOUT, op).await {
        Ok(Ok(Some(before))) => {
            let sent = bus.publish(&control_channel(org_id), frame.clone()).await;
            let Err(e) = sent else { return Ok(()) };
            tracing::warn!(error = %e, "control write: not published");
            // Kept, a node would send it at its next start, long after this refusal.
            let mut undone = redis::cmd("EVAL");
            undone
                .arg(UNDO)
                .arg(1)
                .arg(control_value_key(org_id, event.control_id))
                .arg(frame)
                .arg(before.unwrap_or_default());
            let undone = undone.query_async::<()>(&mut undo);
            if !matches!(
                tokio::time::timeout(VALKEY_TIMEOUT, undone).await,
                Ok(Ok(()))
            ) {
                tracing::error!("control write: a value not sent stays stored");
            }
            Err(WriteError::Unavailable)
        }
        Ok(Ok(None)) => Err(WriteError::RateLimited),
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "control write: valkey error");
            Err(WriteError::Unavailable)
        }
        Err(_) => {
            tracing::warn!("control write: valkey timeout");
            Err(WriteError::Unavailable)
        }
    }
}

/// Last commanded values (`None` = never written or unreadable). Degraded
/// read: Valkey down = every value `None`, never an error.
pub async fn read_values(
    conn: Option<ConnectionManager>,
    org_id: i64,
    ids: &[Uuid],
) -> BTreeMap<Uuid, Option<ControlValue>> {
    let mut out: BTreeMap<Uuid, Option<ControlValue>> = ids.iter().map(|id| (*id, None)).collect();
    let (Some(mut conn), false) = (conn, ids.is_empty()) else {
        return out;
    };
    let keys: Vec<String> = ids
        .iter()
        .map(|id| control_value_key(org_id, *id))
        .collect();
    let op = async move {
        let raw: Vec<Option<String>> = redis::AsyncCommands::mget(&mut conn, &keys).await?;
        Ok::<_, redis::RedisError>(raw)
    };
    if let Ok(Ok(raw)) = tokio::time::timeout(VALKEY_TIMEOUT, op).await {
        for (id, raw) in ids.iter().zip(raw) {
            let value = raw
                .and_then(|r| serde_json::from_str::<ControlEvent>(&r).ok())
                .map(|e| e.value);
            out.insert(*id, value);
        }
    }
    out
}

/// Deletes the stored value of a removed control (best effort: an orphan
/// value is harmless, no node can list a deleted control at deploy).
pub async fn forget_value(conn: Option<ConnectionManager>, org_id: i64, control_id: Uuid) {
    let Some(mut conn) = conn else {
        return;
    };
    let op = async move {
        redis::AsyncCommands::del::<_, ()>(&mut conn, control_value_key(org_id, control_id)).await
    };
    let _ = tokio::time::timeout(VALKEY_TIMEOUT, op).await;
}

/// Deployed flows listening to each control of the org (`control-source`
/// nodes of their deployed version), oldest flow first.
pub async fn listeners_by_control(
    ctx: &AppContext,
    org_id: i64,
) -> Result<HashMap<Uuid, Vec<ControlListener>>> {
    let deployed = crate::controllers::flows::deployed_flows_with_versions(&ctx.db, org_id).await?;
    let mut out: HashMap<Uuid, Vec<ControlListener>> = HashMap::new();
    for (flow, version) in deployed {
        let Ok(graph) = serde_json::from_value::<pnex_core::FlowGraph>(version.graph) else {
            continue;
        };
        for id in pnex_core::control_refs_of(&graph) {
            out.entry(id).or_default().push(ControlListener {
                flow_id: flow.id,
                flow_name: flow.name.clone(),
            });
        }
    }
    Ok(out)
}

/// Value of a control read from its output pin level: a digital level is
/// the switch's on/off value, a PWM duty is the value itself.
pub fn value_of_level(
    spec: &pnex_core::ui_control::ControlSpec,
    level: &serde_json::Value,
) -> Option<f64> {
    match level {
        serde_json::Value::Bool(on) => Some(if *on {
            spec.on_value()
        } else {
            spec.off_value()
        }),
        serde_json::Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

/// A device reported the level of an output pin: every control wired
/// straight to that pin by a deployed flow takes this level as its value
/// (audit 2026-12-05 #14). Only the stored value changes: nothing is
/// published, so no flow runs and nothing goes back to the device (D123).
pub async fn reconcile_pin_level(
    ctx: &AppContext,
    org_id: i64,
    device_id: &str,
    pin_label: &str,
    level: &serde_json::Value,
) -> Result<()> {
    use crate::models::_entities::controls;
    let pin = pin_label.trim().to_ascii_lowercase();
    let deployed = crate::controllers::flows::deployed_flows_with_versions(&ctx.db, org_id).await?;
    let mut ids: Vec<Uuid> = Vec::new();
    for (_, version) in deployed {
        let Ok(graph) = serde_json::from_value::<pnex_core::FlowGraph>(version.graph) else {
            continue;
        };
        ids.extend(
            pnex_core::control_pin_refs_of(&graph)
                .into_iter()
                .filter(|r| r.device_id == device_id && r.pin == pin)
                .map(|r| r.control_id),
        );
    }
    if ids.is_empty() {
        return Ok(());
    }
    let rows = controls::Entity::find()
        .filter(controls::Column::OrgId.eq(org_id))
        .filter(controls::Column::Id.is_in(ids))
        .all(&ctx.db)
        .await?;
    let Some(mut conn) = crate::services::shared_valkey::conn(&ctx.config).await else {
        return Ok(());
    };
    let current = read_values(
        Some(conn.clone()),
        org_id,
        &rows.iter().map(|r| r.id).collect::<Vec<_>>(),
    )
    .await;
    let via =
        Some(format!("device:{device_id}")).filter(|v| pnex_core::ui_control::valid_control_via(v));
    for row in rows {
        let Ok(spec) = serde_json::from_value::<pnex_core::ui_control::ControlSpec>(row.spec)
        else {
            continue;
        };
        let Some(v) = value_of_level(&spec, level) else {
            continue;
        };
        if current
            .get(&row.id)
            .and_then(|c| c.as_ref())
            .is_some_and(|c| c.v == v)
        {
            continue;
        }
        let event = ControlEvent {
            control_id: row.id,
            key: row.key,
            value: ControlValue {
                v,
                ts_ms: chrono::Utc::now().timestamp_millis(),
                by: None,
                via: via.clone(),
                option: spec.symbol_of(v),
            },
        };
        let Ok(stored) = serde_json::to_string(&event) else {
            continue;
        };
        let op = redis::AsyncCommands::set::<_, _, ()>(
            &mut conn,
            control_value_key(org_id, row.id),
            stored,
        );
        if !matches!(tokio::time::timeout(VALKEY_TIMEOUT, op).await, Ok(Ok(()))) {
            tracing::warn!(control = %row.id, "control reconcile: valkey write failed");
        }
    }
    Ok(())
}

/// Audit trail of one write in the O2 events stream (D86 school), fired
/// in the background: the write never waits for OpenObserve.
pub fn record_write_event(ctx: &AppContext, org_id: i64, event: &ControlEvent) {
    let ctx = ctx.clone();
    let ev = pnex_core::events::EventInput {
        org_id,
        stream: CONTROL_EVENT_STREAM.to_string(),
        level: pnex_core::events::EventLevel::Info,
        message: format!("control {} = {}", event.key, event.value.v),
        topic: Some(event.key.clone()),
        flow_id: None,
        node_id: String::new(),
        payload: serde_json::json!({
            "control_id": event.control_id,
            "key": event.key,
            "value": event.value.v,
            "by": event.value.by,
            "via": event.value.via,
        }),
    };
    tokio::spawn(async move {
        if let Err(e) = crate::services::events::record(&ctx, &ev).await {
            tracing::debug!(error = %e, "control write: audit event not recorded");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use pnex_core::ui_control::{ControlKind, ControlSpec};

    #[test]
    fn a_pin_level_maps_to_the_control_value() {
        let switch = ControlSpec::new(ControlKind::Switch);
        let low = value_of_level(&switch, &serde_json::json!(false));
        assert_eq!(low, Some(switch.off_value()));
        let high = value_of_level(&switch, &serde_json::json!(true));
        assert_eq!(high, Some(switch.on_value()));
        let slider = ControlSpec::new(ControlKind::Slider);
        assert_eq!(value_of_level(&slider, &serde_json::json!(40)), Some(40.0));
        assert_eq!(value_of_level(&slider, &serde_json::json!("x")), None);
    }
}
