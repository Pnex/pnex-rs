//! Station websockets (stations.md D1616, D1617).
//!
//! - `GET /ws/stations/link` + `Authorization: Bearer <station token>`: the relay of the
//!   pod. Binary frames are [`Envelope`]s both ways. The org comes from the token (R1).
//! - `GET /ws/stations/{id}/view?ticket=<one-time ticket>`: the owner's view. Binary frames
//!   are raw VNC bytes, for noVNC. Only the owner of the station, in its org, opens it.
//!
//! The relay and the view may sit on different server pods: both sides always go through
//! the bus, `pnex:station:<id>:up` towards the relay and `pnex:station:<id>:down` from it.
//! A gap on the bus breaks the VNC stream: the view closes, and noVNC connects again.
//! PNeX keeps none of these bytes (requirement 8). Close codes: 4001 bad token or ticket,
//! 4002 no ticket, 4004 station not found or deleted, 4006 not its owner, 4010 station
//! offline, 4410 the relay ended the view, 4500 bus unavailable.

use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use loco_rs::prelude::*;
use pnex_bus::{Bus, Event};
use pnex_core::stations::{Envelope, Kind, CHUNK_MAX, PING_SECS};
use serde::Deserialize;
use uuid::Uuid;

use crate::services::iam::audit;
use crate::services::stations;

/// A relay silent for longer is cut.
const LINK_WATCHDOG_SECS: u64 = 3 * PING_SECS;
const VIEW_HEARTBEAT_SECS: u64 = 30;
const VIEW_WATCHDOG_SECS: u64 = 90;

#[derive(Debug, Deserialize)]
pub struct ViewQuery {
    ticket: Option<String>,
}

pub fn routes() -> Routes {
    Routes::new()
        .prefix("/ws")
        .add("/stations/link", get(link))
        .add("/stations/{id}/view", get(view))
}

fn up(id: Uuid) -> String {
    format!("pnex:station:{id}:up")
}

fn down(id: Uuid) -> String {
    format!("pnex:station:{id}:down")
}

fn reject(ws: WebSocketUpgrade, code: u16, reason: &'static str) -> Response {
    ws.on_upgrade(move |socket| close(socket, code, reason))
        .into_response()
}

async fn close(mut socket: WebSocket, code: u16, reason: &'static str) {
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: reason.into(),
        })))
        .await;
}

async fn link(State(ctx): State<AppContext>, headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    let token = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let found = match token {
        Some(t) => stations::authenticate(&ctx.db, t).await.ok().flatten(),
        None => None,
    };
    let Some(station) = found else {
        return reject(ws, 4001, "Unknown or revoked station token");
    };
    let Some(bus) = crate::services::live_bus::bus(&ctx.config) else {
        return reject(ws, 4500, "Message bus unavailable");
    };
    let db = ctx.db.clone();
    let ws = ws.max_message_size(CHUNK_MAX + 1024);
    ws.on_upgrade(move |socket| async move {
        tracing::info!(station = %station.id, org_id = station.org_id, "stations: relay linked");
        link_loop(socket, &db, &bus, station.id).await;
        tracing::info!(station = %station.id, "stations: relay gone");
    })
    .into_response()
}

// shortcut: a second relay with the same token would also answer the view; the token is a
// secret of one pod, add a cross-pod claim (camera school) if stations ever scale out.
async fn link_loop(mut socket: WebSocket, db: &DatabaseConnection, bus: &Bus, id: Uuid) {
    let Ok(mut sub) = bus.subscribe(&[&up(id)]).await else {
        close(socket, 4500, "Message bus unavailable").await;
        return;
    };
    let down = down(id);
    // The view in progress, to end it on both sides when bytes were lost.
    let mut session: Option<Uuid> = None;
    let mut last_rx = tokio::time::Instant::now();
    let mut tick = tokio::time::interval(Duration::from_secs(PING_SECS));
    tick.tick().await;
    loop {
        tokio::select! {
            frame = socket.recv() => {
                let Some(Ok(frame)) = frame else { return };
                last_rx = tokio::time::Instant::now();
                match frame {
                    Message::Binary(bytes) => {
                        let Some(e) = Envelope::decode(&bytes) else { continue };
                        if bus.publish(&down, e.encode()).await.is_err() {
                            tracing::warn!(station = %id, "stations: bus send failed");
                        }
                    }
                    Message::Close(_) => return,
                    _ => {}
                }
            }
            event = sub.next() => match event {
                Some(Event::Message(m)) => {
                    let Some(e) = Envelope::decode(&m.payload) else { continue };
                    session = match e.kind {
                        Kind::Close => None,
                        _ => Some(e.session),
                    };
                    if socket.send(Message::Binary(e.encode().into())).await.is_err() {
                        return;
                    }
                }
                Some(Event::Gap) => {
                    if let Some(s) = session.take() {
                        let end = Envelope::new(s, Kind::Close, b"").encode();
                        let _ = socket.send(Message::Binary(end.clone().into())).await;
                        let _ = bus.publish(&down, end).await;
                    }
                }
                None => {
                    close(socket, 4500, "Message bus unavailable").await;
                    return;
                }
            },
            _ = tick.tick() => {
                if last_rx.elapsed() > Duration::from_secs(LINK_WATCHDOG_SECS) {
                    return;
                }
                match stations::seen(db, id).await {
                    Ok(false) => {
                        close(socket, 4004, "Station deleted").await;
                        return;
                    }
                    Ok(true) | Err(_) => {}
                }
            }
        }
    }
}

async fn view(
    State(ctx): State<AppContext>,
    Path(id): Path<Uuid>,
    Query(q): Query<ViewQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(ticket) = q.ticket.as_deref().filter(|t| !t.trim().is_empty()) else {
        return reject(ws, 4002, "No ticket provided");
    };
    let Some(who) = crate::services::ws_ticket::redeem(&ctx.config, ticket).await else {
        return reject(ws, 4001, "Invalid ticket");
    };
    if !may_view(&ctx.db, who.org_id, who.user_id, id).await {
        return reject(ws, 4006, "Only the owner opens the view");
    }
    let online = stations::get(&ctx.db, who.org_id, who.user_id, id)
        .await
        .ok()
        .flatten()
        .map(|s| s.online);
    match online {
        None => return reject(ws, 4004, "Station not found"),
        Some(false) => return reject(ws, 4010, "Station offline"),
        Some(true) => {}
    }
    let Some(bus) = crate::services::live_bus::bus(&ctx.config) else {
        return reject(ws, 4500, "Message bus unavailable");
    };
    let db = ctx.db.clone();
    let ws = ws.max_message_size(CHUNK_MAX + 1024);
    ws.on_upgrade(move |socket| async move {
        journal(who.org_id, who.user_id, "stations_view_open");
        view_loop(socket, &db, &bus, id, (who.org_id, who.user_id)).await;
        journal(who.org_id, who.user_id, "stations_view_close");
    })
    .into_response()
}

/// A member with `stations:read` who owns the station (D1617): an admin never sees it.
async fn may_view(db: &DatabaseConnection, org_id: i64, user_id: i64, id: Uuid) -> bool {
    let grants = crate::services::iam::store::member_grants(db, org_id, user_id).await;
    let member = matches!(grants, Ok(Some(ref g)) if g.can("stations:read"));
    member
        && stations::is_owner(db, org_id, user_id, id)
            .await
            .unwrap_or(false)
}

/// The start and the end of a view go to the audit trail, never what it showed.
fn journal(org_id: i64, user_id: i64, operation: &str) {
    audit::submit(audit::Entry {
        org_id,
        user_id,
        service_account_id: None,
        operation: operation.to_string(),
        permission: "stations:read".to_string(),
        allowed: true,
        status: 101,
        origin: "ui",
    });
}

async fn view_loop(
    mut socket: WebSocket,
    db: &DatabaseConnection,
    bus: &Bus,
    id: Uuid,
    (org_id, user_id): (i64, i64),
) {
    let Ok(mut sub) = bus.subscribe(&[&down(id)]).await else {
        close(socket, 4500, "Message bus unavailable").await;
        return;
    };
    let up = up(id);
    let session = Uuid::new_v4();
    let send =
        |kind: Kind, data: &[u8]| bus.publish(&up, Envelope::new(session, kind, data).encode());
    if send(Kind::Open, b"").await.is_err() {
        close(socket, 4500, "Message bus unavailable").await;
        return;
    }
    let mut last_rx = tokio::time::Instant::now();
    let mut tick = tokio::time::interval(Duration::from_secs(VIEW_HEARTBEAT_SECS));
    tick.tick().await;
    loop {
        tokio::select! {
            frame = socket.recv() => {
                let Some(Ok(frame)) = frame else { break };
                last_rx = tokio::time::Instant::now();
                match frame {
                    Message::Binary(bytes) => {
                        for chunk in bytes.chunks(CHUNK_MAX) {
                            if send(Kind::Data, chunk).await.is_err() {
                                close(socket, 4500, "Message bus unavailable").await;
                                let _ = send(Kind::Close, b"").await;
                                return;
                            }
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            event = sub.next() => match event {
                Some(Event::Message(m)) => {
                    let Some(e) = Envelope::decode(&m.payload).filter(|e| e.session == session) else {
                        continue;
                    };
                    match e.kind {
                        Kind::Data => {
                            if socket.send(Message::Binary(e.data.into())).await.is_err() {
                                break;
                            }
                        }
                        Kind::Close => {
                            close(socket, 4410, "The station ended the view").await;
                            return;
                        }
                        Kind::Open => {}
                    }
                }
                Some(Event::Gap) | None => {
                    close(socket, 1011, "Stream interrupted").await;
                    break;
                }
            },
            _ = tick.tick() => {
                if last_rx.elapsed() > Duration::from_secs(VIEW_WATCHDOG_SECS)
                    || !may_view(db, org_id, user_id, id).await
                {
                    close(socket, 4006, "Only the owner opens the view").await;
                    break;
                }
                if socket.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
        }
    }
    let _ = send(Kind::Close, b"").await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use pnex_core::stations::ONLINE_SECS;

    #[test]
    fn both_channels_are_of_the_station_family() {
        let id = Uuid::nil();
        assert!(up(id).starts_with("pnex:station:"));
        assert_ne!(up(id), down(id));
    }

    #[test]
    fn a_relay_is_offline_before_it_is_cut() {
        assert!(LINK_WATCHDOG_SECS as i64 >= ONLINE_SECS);
    }
}
