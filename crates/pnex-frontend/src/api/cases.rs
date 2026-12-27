//! Cases API (cases.md): `/api/v1/cases/*`. Edits of an event's
//! title or date, and of the case itself, go through the ontology API.

use pnex_core::ontology::api::{
    CaseAttachInput, CaseBoard, CaseDetachInput, CaseDetected, CaseEventInput, CaseExport,
    CaseImported, CaseLayout, CaseOpenInput, CasePageInput, CaseProposal, CasePurgeInput,
    CasePurged, CaseRead, CaseSignals, CaseSnapshot, CaseSnapshotFull, CaseSnapshotInput,
    CaseTracks, CaseTracksQuery, CaseWorkspace, DetectQuery, ExpandInput, ExpandResult, LinkView,
    ObjectRef, ObjectView, PageTemplate, ProposalReject, ProposalRetain, SignalsQuery, TrackImport,
    TrackImportInput, TrackImportPreview,
};
use pnex_core::pages::DocSummary;
use reqwest::Method;

use crate::api::client;
use crate::api::error::ApiError;
use crate::api::media::urlencode;

fn body<T: serde::Serialize>(input: &T) -> Option<serde_json::Value> {
    Some(serde_json::to_value(input).unwrap_or_default())
}

fn path(id: &str, rest: &str) -> String {
    format!("/api/v1/cases/{}/{rest}", urlencode(id))
}

/// Opens a case, possibly from a dated alert (its first event).
pub async fn open(input: &CaseOpenInput) -> Result<ObjectView, ApiError> {
    client::request(Method::POST, "/api/v1/cases", body(input)).await
}

/// Events with their attachments, and undated pieces.
pub async fn workspace(id: &str) -> Result<CaseWorkspace, ApiError> {
    client::request(Method::GET, &path(id, "workspace"), None).await
}

/// A new event and its first attachments, in one gesture.
pub async fn create_event(id: &str, input: &CaseEventInput) -> Result<CaseWorkspace, ApiError> {
    client::request(Method::POST, &path(id, "events"), body(input)).await
}

/// Attach to an event, change a role, or put among the undated pieces.
pub async fn attach(id: &str, input: &CaseAttachInput) -> Result<CaseWorkspace, ApiError> {
    client::request(Method::POST, &path(id, "attach"), body(input)).await
}

/// Detach from an event, or remove from the case.
pub async fn detach(id: &str, input: &CaseDetachInput) -> Result<CaseWorkspace, ApiError> {
    client::request(Method::POST, &path(id, "detach"), body(input)).await
}

/// Raw signals around the members over a window.
pub async fn signals(id: &str, q: &SignalsQuery) -> Result<CaseSignals, ApiError> {
    let query = client::filter_query(&[("from", q.from.as_deref()), ("to", q.to.as_deref())]);
    client::request(
        Method::GET,
        &format!("{}{query}", path(id, "signals")),
        None,
    )
    .await
}

/// Tracks of the members over a window, generalised for the zoom level.
pub async fn tracks(id: &str, q: &CaseTracksQuery) -> Result<CaseTracks, ApiError> {
    let (resolution, gap) = (
        q.resolution_ms.map(|v| v.to_string()),
        q.signal_gap_s.map(|v| v.to_string()),
    );
    let query = client::filter_query(&[
        ("from", Some(q.from.as_str())),
        ("to", Some(q.to.as_str())),
        ("resolution_ms", resolution.as_deref()),
        ("signal_gap_s", gap.as_deref()),
    ]);
    client::request(Method::GET, &format!("{}{query}", path(id, "tracks")), None).await
}

/// Previews (dry run) or imports a track file onto a case member.
pub async fn import_track(
    id: &str,
    input: &TrackImportInput,
) -> Result<TrackImportPreview, ApiError> {
    client::request(Method::POST, &path(id, "tracks/import"), body(input)).await
}

pub async fn track_imports(id: &str) -> Result<Vec<TrackImport>, ApiError> {
    client::request_all(&path(id, "tracks/imports")).await
}

pub async fn delete_track_import(id: &str, iid: &str) -> Result<(), ApiError> {
    let p = path(id, &format!("tracks/imports/{}", urlencode(iid)));
    client::request_opt::<serde_json::Value>(Method::DELETE, &p, None)
        .await
        .map(|_| ())
}

/// Runs the detectors over a window; new proposals only.
pub async fn detect(id: &str, q: &DetectQuery) -> Result<CaseDetected, ApiError> {
    client::request(Method::POST, &path(id, "detect"), body(q)).await
}

pub async fn proposals(id: &str) -> Result<Vec<CaseProposal>, ApiError> {
    client::request_all(&path(id, "proposals")).await
}

/// Retains a proposal: its event, in the user's words.
pub async fn retain(
    id: &str,
    pid: &str,
    input: &ProposalRetain,
) -> Result<CaseWorkspace, ApiError> {
    let p = path(id, &format!("proposals/{}/retain", urlencode(pid)));
    client::request(Method::POST, &p, body(input)).await
}

/// Rejects a proposal (it is never proposed again); answers the case's
/// proposals as they are now.
pub async fn reject(
    id: &str,
    pid: &str,
    input: &ProposalReject,
) -> Result<Vec<CaseProposal>, ApiError> {
    let p = path(id, &format!("proposals/{}/reject", urlencode(pid)));
    client::request::<CaseProposal>(Method::POST, &p, body(input)).await?;
    proposals(id).await
}

pub async fn board(id: &str) -> Result<CaseBoard, ApiError> {
    client::request(Method::GET, &path(id, "board"), None).await
}

/// The whole case as a `pnex.case/1` document.
pub async fn export(id: &str) -> Result<CaseExport, ApiError> {
    client::request(Method::GET, &path(id, "export"), None).await
}

/// Freezes the case as it is now (K33).
pub async fn freeze(id: &str, input: &CaseSnapshotInput) -> Result<CaseSnapshot, ApiError> {
    client::request(Method::POST, &path(id, "snapshots"), body(input)).await
}

/// Frozen states of the case, newest first.
pub async fn snapshots(id: &str) -> Result<Vec<CaseSnapshot>, ApiError> {
    client::request_all(&path(id, "snapshots")).await
}

/// One frozen state, its content as fingerprinted.
pub async fn snapshot(id: &str, seq: i32) -> Result<CaseSnapshotFull, ApiError> {
    client::request(Method::GET, &path(id, &format!("snapshots/{seq}")), None).await
}

/// Ontology relations among the members, closed ones included (K31).
pub async fn relations(id: &str) -> Result<Vec<LinkView>, ApiError> {
    client::request_all(&path(id, "relations")).await
}

/// Neighbours of a graph node: counted facets, or the picked ones (K31).
pub async fn expand(id: &str, input: &ExpandInput) -> Result<ExpandResult, ApiError> {
    client::request(Method::POST, &path(id, "graph/query"), body(input)).await
}

/// The team's arrangement of the case graph (empty = automatic layout).
pub async fn layout(id: &str) -> Result<CaseLayout, ApiError> {
    client::request(Method::GET, &path(id, "layout"), None).await
}

/// Saves the arrangement; empty positions bring the automatic layout back.
pub async fn save_layout(
    id: &str,
    revision: &str,
    input: &CaseLayout,
) -> Result<CaseLayout, ApiError> {
    client::request(
        Method::PUT,
        &client::expecting(&path(id, "layout"), revision),
        body(input),
    )
    .await
}

/// The last logged reads of persons' tracks (K38), newest first; a 503
/// `case-reads-unavailable` when the log cannot be read.
pub async fn reads(id: &str, limit: usize) -> Result<Vec<CaseRead>, ApiError> {
    let page: pnex_core::Paginated<CaseRead> = client::request(
        Method::GET,
        &format!("{}?limit={limit}", path(id, "reads")),
        None,
    )
    .await?;
    Ok(page.results)
}

/// A new case from a `pnex.case/1` export.
pub async fn import_case(doc: &CaseExport) -> Result<CaseImported, ApiError> {
    client::request(Method::POST, "/api/v1/cases/import", body(doc)).await
}

/// Page templates of the packs the org installed.
pub async fn templates() -> Result<Vec<PageTemplate>, ApiError> {
    client::request_all("/api/v1/cases/templates").await
}

/// New page of the case, filled from a template; it joins as an undated piece.
pub async fn add_page(id: &str, input: &CasePageInput) -> Result<DocSummary, ApiError> {
    client::request(Method::POST, &path(id, "pages"), body(input)).await
}

/// Persons and identifiers only this case holds.
pub async fn purge_candidates(id: &str) -> Result<Vec<ObjectRef>, ApiError> {
    client::request_all(&path(id, "purge")).await
}

/// Deletes them for good; the case must be archived.
pub async fn purge(id: &str, input: &CasePurgeInput) -> Result<CasePurged, ApiError> {
    client::request(Method::POST, &path(id, "purge"), body(input)).await
}
