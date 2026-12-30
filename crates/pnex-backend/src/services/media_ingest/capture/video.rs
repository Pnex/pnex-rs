//! Video frames of a stream (media.md D175): [`publish`] puts each
//! frame cut by [`JpegSplitter`] on the camera bus of the stream (`SET`
//! with the frame TTL, then a `BusFrameMeta` on the bus), in the stream key
//! space — never a device key.

use pnex_core::camera::{BusFrameMeta, FRAME_TTL_SECS};
pub use pnex_media_capture::video::*;
use redis::aio::ConnectionManager;

/// Publishes one frame of stream `slug` on the camera bus (D74 format,
/// D175 key space). Best effort: an error is logged by the caller.
pub async fn publish(
    conn: &mut ConnectionManager,
    bus: &pnex_bus::Bus,
    org_id: i64,
    slug: &str,
    seq: u32,
    frame: &Jpeg,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let key = pnex_core::media_ingest::frame_key(org_id, slug, seq);
    let meta = BusFrameMeta {
        seq,
        ts_ms: chrono::Utc::now().timestamp_millis(),
        width: frame.width,
        height: frame.height,
        size: frame.bytes.len() as u32,
        key: key.clone(),
    };
    let meta = serde_json::to_string(&meta).unwrap_or_default();
    redis::AsyncCommands::set_ex::<_, _, ()>(conn, &key, frame.bytes.as_slice(), FRAME_TTL_SECS)
        .await?;
    bus.publish(&pnex_core::media_ingest::frame_channel(org_id, slug), meta)
        .await?;
    Ok(())
}
