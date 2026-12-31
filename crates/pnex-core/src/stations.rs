//! Contract between the server and the `pnex-station-relay` binary (stations.md D1615-D1629).
//!
//! A station is a permanent pod with a graphic application served by VNC on a Unix socket.
//! Its relay opens one outbound websocket to the server. Every binary frame on that link,
//! and on the bus between server pods, is an [`Envelope`]: the view session it belongs to,
//! what it is, and the VNC bytes. One view at a time: a new session replaces the last one.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The flavors an image exists for (`Pnex/pnex-images`, `stations/<flavor>`).
pub const FLAVORS: &[&str] = &["firefox"];
pub const NAME_MAX: usize = 64;
/// VNC bytes in one envelope at most: the relay reads the socket by this much.
pub const CHUNK_MAX: usize = 64 * 1024;
/// A relay silent for longer is offline.
pub const ONLINE_SECS: i64 = 90;
/// The relay pings at this period, and the server notes it as seen.
pub const PING_SECS: u64 = 30;
/// The relay token starts with it, so a leaked one is easy to find.
pub const TOKEN_PREFIX: &str = "pnex_st_";

pub fn name_is_valid(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty() && name.chars().count() <= NAME_MAX
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StationCreate {
    pub name: String,
    /// One of [`FLAVORS`].
    pub flavor: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StationView {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub name: String,
    pub flavor: String,
    #[cfg_attr(feature = "openapi", schema(format = "int64"))]
    pub owner_id: i64,
    pub owner_name: String,
    /// The caller owns it: only the owner opens the view (D1617).
    pub mine: bool,
    /// Its relay was seen within [`ONLINE_SECS`].
    pub online: bool,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub last_seen_at: Option<String>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub created_at: String,
}

/// The relay token is shown once; the server keeps its hash only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StationCreated {
    pub station: StationView,
    pub token: String,
    /// What the relay connects to: `wss://…/ws/stations/link`.
    pub link_url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// VNC bytes.
    Data = 0,
    /// A view starts: the relay opens the VNC socket again.
    Open = 1,
    /// The view ends: the relay closes the VNC socket.
    Close = 2,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    pub session: Uuid,
    pub kind: Kind,
    pub data: Vec<u8>,
}

const HEADER: usize = 17;

impl Envelope {
    pub fn new(session: Uuid, kind: Kind, data: &[u8]) -> Self {
        Self {
            session,
            kind,
            data: data.to_vec(),
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER + self.data.len());
        out.extend_from_slice(self.session.as_bytes());
        out.push(self.kind as u8);
        out.extend_from_slice(&self.data);
        out
    }

    /// `None` for a frame of another shape: the reader drops it.
    pub fn decode(frame: &[u8]) -> Option<Self> {
        if frame.len() < HEADER || frame.len() > HEADER + CHUNK_MAX {
            return None;
        }
        let session = Uuid::from_slice(&frame[..16]).ok()?;
        let kind = match frame[16] {
            0 => Kind::Data,
            1 => Kind::Open,
            2 => Kind::Close,
            _ => return None,
        };
        let data = &frame[HEADER..];
        // Only data carries bytes.
        if kind != Kind::Data && !data.is_empty() {
            return None;
        }
        Some(Self::new(session, kind, data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_envelope_survives_the_trip() {
        let s = Uuid::new_v4();
        for e in [
            Envelope::new(s, Kind::Open, b""),
            Envelope::new(s, Kind::Data, b"RFB 003.008\n"),
            Envelope::new(s, Kind::Data, &vec![7u8; CHUNK_MAX]),
            Envelope::new(s, Kind::Close, b""),
        ] {
            assert_eq!(Envelope::decode(&e.encode()), Some(e));
        }
    }

    #[test]
    fn a_frame_of_another_shape_is_dropped() {
        let s = Uuid::new_v4();
        let mut bad_kind = Envelope::new(s, Kind::Data, b"x").encode();
        bad_kind[16] = 9;
        let mut open_with_bytes = Envelope::new(s, Kind::Open, b"").encode();
        open_with_bytes.push(1);
        let too_long = Envelope::new(s, Kind::Data, &vec![0u8; CHUNK_MAX + 1]).encode();
        for frame in [&b""[..], &[0u8; 16], &bad_kind, &open_with_bytes, &too_long] {
            assert_eq!(Envelope::decode(frame), None);
        }
    }

    #[test]
    fn names_are_bounded() {
        assert!(name_is_valid(" whatsapp "));
        assert!(!name_is_valid("  "));
        assert!(!name_is_valid(&"a".repeat(NAME_MAX + 1)));
    }
}
