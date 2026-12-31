//! PNEX interoperability contract — single source of truth app ↔ server.
//!
//! Embedded by the backend AND the front (wasm32 and native): the contract
//! number compiled into each binary is compared at runtime via
//! `GET {META_VERSION_PATH}` — an outdated app facing a newer server
//! (or the reverse) is rejected cleanly at boot instead of producing opaque
//! API errors. Bump rule: any API break increments
//! `CONTRACT` here, both sides switch together on the next build.
//!
//! wasm-safe (serde only) — same requirement as `pnex-core`.

use serde::{Deserialize, Serialize};

/// What the MCP exposes, and what the `pnex` CLI asks `--yes` for.
pub mod exposure;

/// Who may call each operation and assistant tool (iam.md D289).
pub mod iam;

/// The `kind` of every configuration object, for the YAML manifests.
pub mod kinds;

/// Temporal semantics of each read operation (markets-research.md D899).
pub mod as_of;

/// Contract version expected by THIS binary. A bump = API break.
///
/// 2 (2026-09-12, D43): `Poi.device_id` (single column) replaced by
/// `Poi.devices: Vec<DevicePlacement>` — several devices per POI;
/// attach via `POST /pois/{id}/devices`, move via
/// `PATCH /pois/placements/{id}` (no more PATCH `device_id` on the POI).
///
/// 3 (2026-10-17, D238–D244): harmonized contract — one error shape
/// (`ErrorDetail`, `errors.fields` / `errors.violations`), every list
/// paginated, typed ids/dates/enums, GET for reads, English descriptions.
///
/// 4 (2026-10-24, web-presence.md D359): the flow node kind `ingest` and
/// `GET /flows/{id}/ingest-steps` are removed; an import carries its steps.
///
/// 5 (2026-10-28): the data classification enum is English on the wire
/// (`public`, `internal`, `personal`, `sensitive`).
///
/// 6 (2026-10-29, flow-engine.md D497): a function's interface is sent as
/// `inputs`/`outputs` (create, save, ad-hoc test), never read from `@input`/
/// `@output` comments in the code; `function-directive-invalid` is replaced
/// by field errors (`inputs.<i>.name`…).
///
/// 7 (2026-11-07, SEC-72/SEC-75): `POST /orgs/{id}/members` is replaced by
/// invitations (`/orgs/{id}/invitations`, `/invitations`); the `/orgs/{id}`
/// routes need `X-Org-Id` equal to the path org; leaving is `POST /orgs/{id}/leave`.
///
/// 8 (2026-11-07, agents.md D781, D785): `AgentSpec.environment_id` and
/// `AgentRun.environment_id` may be `null` (internal agents); a run carries its `engine`.
///
/// 9 (2026-11-07, agents.md D780, lot U4): `MissionSpec` loses
/// `capture_profile` and `capture_people` (default navigation rules now); the two
/// capture routes answer a `ProfileCapture` instead of a `Mission`. `PageSnapshot`,
/// `RunInput` and `SiteRecipeRun` carry the rule engine and the new rule steps.
/// 10 (2026-11-18, pipelines.md D999): the person search routes
/// (`/extension/people/{id}/matches`) are removed; a person's profile is found
/// by the pack's flows (action `find_profile`), its state read on the person.
/// 11 (2026-11-21, api.md D241): closed sets become enums (same wire names):
/// case proposals, signals and reads, tour mode and link kind, device type,
/// agent key kind, firmware chip family, OTA state, document index status.
/// An unknown tour mode or link kind is now refused at parse time.
/// 12 (2026-11-21, agents.md D786): `DeployFlow` loses `force` (no flow waits for a
/// rule run any more, `flow-collecting` is gone); the `site_recipe` node folds into
/// `agent_run`, whose ends `agent_run_finished` filters by rule and outcome.
/// 13 (2026-11-21, pipelines.md D934): a pipeline document is an engine
/// document (`key`, `steps`, `tests`), no longer `transforms`; the check
/// route answers `PipelineCheck`; a lineage link of a pack pipeline has no
/// `pipeline_id`.
/// 14 (2026-11-23, pipelines.md PE5.5): a site rule is an org pipeline:
/// `/site-recipes` is gone, its runs move to `/navigations` (a draft is a
/// pipeline `document`), its flows to `/pipelines/{id}/flows`; a pipeline
/// and its check carry `rule`; `site-recipes:*` gives way to `pipelines:*`
/// and `browse:use`.
/// 15 (2026-11-25, pipelines.md D1050): imports are gone: `/ontology/imports*`
/// and its schemas, `BuildTargetKind::import`, a build step's `retries` and a
/// table's `import_name`. An import is an org pipeline that writes objects.
/// 16 (2026-11-30, markets-research.md D927): a trading account is keyed by
/// `platform` and `account_id`: `/markets/account-trades` and its import take
/// them in place of `account`, an `AccountTrade` carries them in place of
/// `account_ref`; the import answers the account object as `object_id`.
/// 17 (2026-12-03, ontology.md D1066): every version carries its provenance
/// (`source_ref`, `ai_generated`, `ai_model`, `approved_by` as a user id,
/// `approved_at`) in place of `author` and `created_by`; flow, tour and
/// annotation layer writes no longer take `author`.
/// 18 (2026-12-05, pipeline-observation.md D1077): `GET /pipelines/{id}/runs` lists
/// the run journal (`PipelineRunLine`) in place of the org's jobs; a queued
/// run is not listed. `GET …/runs/{run_id}` takes a journal line's id too.
/// 19 (2026-12-06, flow-engine.md D1100): `FlowSummary` carries `usage_7d`,
/// the consumption of the flow's functions; `GET /flows/{id}/usage` reads it.
/// 20 (2026-12-08, firmware.md D1124): `GET /edge/hosts/default`
/// (`DefaultHost`) replaces `GET /edge/hosts/locked` (`LockedHost`). The
/// deployment host is only the default: the host referential stays writable
/// and a build keeps the host it is sent.
/// 21 (2026-12-11, ai-instructions.md D1171): `/agent-skills` becomes
/// `/instructions` (`Instruction` with `kind`, versions with `params`),
/// `skills:*` becomes `instructions:*`, the proposal kind `skill_version`
/// becomes `instruction_version`, revisions name `instruction_id`.
/// 22 (2026-12-18, viz.md D1184): the dashboard widget types `line` and
/// `range_bars` and their option `aggregate` are gone, `chart` draws both.
/// 23 (2026-12-26, security.md SEC-47): the list of tours no longer carries `share_token`; the
/// detail gives it to a writer.
/// 24 (2026-12-27, api.md D1569): an update of an item without a version number requires
/// `expected_revision`, the `revision` its read gives. Missing: 400
/// `item-revision-required`. Changed since: 409 `item-version-conflict`.
/// 25 (2026-12-31, hub.md D1517): the count of manifests of a kit is `object_count`; `objects`
/// stays the list of the detail, which held the key twice.
pub const CONTRACT: u32 = 25;

/// Routes under this prefix act on the org of their `{id}`, which must also be
/// the `X-Org-Id` (SEC-75): generated clients send the path org there instead
/// of their default org.
pub const ORG_PATH_PREFIX: &str = "/api/v1/orgs/{id}";

/// Identity announced by the meta endpoint — aligned with
/// `pnex_core::SERVICE_NAME` (the service is `pnex-server`). The LAN scan compares this field to tell a PNEX
/// server apart from anything else answering on :5150.
pub const SERVICE: &str = "pnex-server";

/// Path of the meta endpoint (LAN scan + compatibility gate).
pub const META_VERSION_PATH: &str = "/api/v1/meta/version";

/// Public download of the root CA that signs the TLS edge certificate
/// (D70, local mode). Native apps pin it after a trust-on-first-use
/// confirmation; phones and browsers install it from there. 404 when the
/// server has no local CA to hand out (no edge, or public Let's Encrypt).
pub const META_CA_PATH: &str = "/api/v1/meta/ca";

/// Identity card of the server, served by `GET {META_VERSION_PATH}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ServerInfo {
    /// Always [`SERVICE`] for a PNEX server.
    pub service: String,
    /// Composite version (`"0.1.0 (dev)"`: semver + build sha).
    pub version: String,
    /// API contract version served by this binary.
    pub contract: u32,
    /// Canonical public origin of the deployment (`https://pnex.local`),
    /// when the server knows it. A native app that reached the server by IP
    /// (LAN scan, typed address) switches to it: OIDC redirect URIs and the
    /// certificate name are registered for this origin, not for the IP.
    /// Absent when the server does not know its public name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// App ↔ server compatibility: strict equality of contracts (no
/// tolerance window — a mismatch is a break, we name it).
#[must_use]
pub fn compatible(a: u32, b: u32) -> bool {
    a == b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_info_serde_roundtrip() {
        let info = ServerInfo {
            service: SERVICE.into(),
            version: "0.1.0 (dev)".into(),
            contract: CONTRACT,
            origin: Some("https://pnex.local".into()),
        };
        let back: ServerInfo =
            serde_json::from_str(&serde_json::to_string(&info).unwrap()).expect("roundtrip");
        assert_eq!(back, info);
    }

    #[test]
    fn server_info_without_origin_still_parses() {
        // Body of a server that predates `origin`: same contract, no field.
        let old = r#"{"service":"pnex-server","version":"0.1.0 (x)","contract":2}"#;
        let info: ServerInfo = serde_json::from_str(old).expect("old body");
        assert_eq!(info.origin, None);
        assert!(!serde_json::to_string(&info).unwrap().contains("origin"));
    }

    #[test]
    fn strict_compatibility() {
        assert!(compatible(CONTRACT, CONTRACT));
        assert!(!compatible(1, 2));
        assert!(!compatible(2, 1));
    }

    #[test]
    fn service_identity_is_pnex_server() {
        // The LAN scan rejects anything that does not announce itself exactly so.
        assert_eq!(SERVICE, "pnex-server");
    }
}
