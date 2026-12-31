//! App routing — **static** routes only.
//!
//! An organisation's detail is driven by the global `ORG` signal (not
//! by a dynamic segment): route props are not signals and do not
//! restart `use_resource` — documented pitfall (dioxus #2784).
//!
//! On web, `dioxus-web` provides the default `WebHistory` at launch: the
//! bare `Router` gets deep links and browser back/forward without
//! configuration.

// The `Routable` derive emits code after an infallible parse; rustc flags it.
#![allow(unreachable_code)]

use crate::pages::access::Access;
use crate::pages::ai_instructions::{Prompts, Skills};
use crate::pages::apps::{AppBuild, AppRun, Apps};
use crate::pages::branches::Branches;
use crate::pages::browser_agents::BrowserAgents;
use crate::pages::charts::Charts;
use crate::pages::detection_coverage::DetectionCoveragePage;
use crate::pages::detection_rules::DetectionRules;
use crate::pages::edge_refs::EdgeRefs;
use crate::pages::hosted_agents::{AgentTooling, HostedAgents};
use crate::pages::kits::Kits;
use crate::pages::mailbox_messages::MailboxMessages;
use crate::pages::mailboxes::Mailboxes;
use crate::pages::market_decisions::MarketDecisions;
use crate::pages::mt5_terminals::{Mt5TerminalDetail, Mt5Terminals};
use crate::pages::named_requests::NamedRequests;
use crate::pages::notebooks::Notebooks;
use crate::pages::outposts::{OutpostDetail, Outposts};
use crate::pages::parts::Parts;
use crate::pages::pipelines::{PackPipeline, PipelineStudio, PipelineTable, Pipelines};
use crate::pages::processes::Processes;
use crate::pages::proposals::Proposals;
use crate::pages::qr::{QrScan, QrSheet, QrTags};
use crate::pages::rules::Rules;
use crate::pages::scan::Scan;
use crate::pages::scenarios::Scenarios;
use crate::pages::stations::{StationDetail, Stations};
use crate::pages::web_sites::{WebSiteStudio, WebSites};
use crate::pages::{
    self, AdminStatus, Annotations, AuthCallback, Calendar, Cameras, CaseWorkspace, Cases, Catalog,
    Controls, Dashboard, Dashboards, Devices, Docs, Events, Firmware, Flows, FluidMixtures,
    Functions, Lab, LabProjectPage, Map, Media, MediaReview, MediaSheet, Models, NotFound,
    Notifications, Ontology, OntologyObject, OntologyType, Orgs, OrgsCurrent, Profile, Secrets,
    ShareTour, Showcase, Sites, StreamReview, Streams, Studio, System, VoiceId,
};
use dioxus::prelude::*;

#[derive(Clone, Debug, PartialEq, Routable)]
#[rustfmt::skip]
pub enum Route {
    // OAuth callback — OUTSIDE the shell (full-page redirect from the Rauthy IdP).
    // Query segments are infallible: absent → empty string, test
    // with is_empty().
    #[route("/auth/callback?:code&:error&:error_description")]
    AuthCallback { code: String, error: String, error_description: String },

    // PUBLIC tour (share link) — outside the shell: the Shell carries the session
    // guard, here viewing is anonymous (token = the only key).
    #[route("/share/:token")]
    ShareTour { token: String },

    // Printable sheet of QR labels (parts-docs.md D963) — outside the shell
    // so only the labels print; its reads carry the session like any page.
    #[route("/qr-sheet?:tokens")]
    QrSheet { tokens: String },

    #[layout(pages::shell::Shell)]
        #[route("/")]
        Dashboard {},


        #[route("/map")]
        Map {},

        #[route("/sites")]
        Sites {},

        #[route("/dashboards?:id&:mode")]
        Dashboards { id: String, mode: String },

        // Applications built on the ontology (app-builder.md D513).
        #[route("/apps")]
        Apps {},

        #[route("/apps/:app/build")]
        AppBuild { app: String },

        // `?v.<name>=<value>` fills a variable (D509).
        #[route("/apps/:app/:screen?:..query")]
        AppRun { app: String, screen: String, query: String },

        // `?label=` pre-fills the label filter (links from the PNeX recorder).
        #[route("/media?:label")]
        Media { label: String },

        // Page of one media: its content, panels on demand (design-system.md D223).
        #[route("/media/:id")]
        MediaSheet { id: String },

        // Review of an audio or video file: media, transcript, speakers (media.md D271).
        #[route("/media/:id/review")]
        MediaReview { id: String },

        // Collaborative pages (pages.md #21); `?id=` opens the live editor.
        #[route("/pages?:id")]
        Docs { id: String },

        // Camera live view, settings and recordings (vision.md D80).
        #[route("/cameras")]
        Cameras {},

        // Vision model registry (vision.md D81).
        #[route("/models")]
        Models {},

        // Captured audio streams, transcribed by the queue (media.md P2.13).
        #[route("/streams")]
        Streams {},

        // Review of a window of a stream: text, speakers, kept audio (media.md D271).
        #[route("/streams/:id/review")]
        StreamReview { id: String },

        // Consented voice profiles of persons (media.md §3.12).
        #[route("/voice-id")]
        VoiceId {},

        // Vision Lab: datasets of custom object detectors (vision.md D198).
        #[route("/lab")]
        Lab {},

        #[route("/lab/:id")]
        LabProjectPage { id: String },

        // JSON events stored in OpenObserve (vision.md D84).
        #[route("/events")]
        Events {},

        #[route("/studio")]
        Studio {},

        #[route("/annotations")]
        Annotations {},

        #[route("/controls")]
        Controls {},

        // Org time ranges, recurrence occurrences included (gmao.md annex B).
        #[route("/calendar")]
        Calendar {},

        // Spare parts found by any spelling of a reference (parts-docs.md PD0).
        #[route("/parts")]
        Parts {},

        // QR tags (parts-docs.md D962): a scan opens /q/<token>.
        #[route("/q/:token")]
        QrScan { token: String },

        #[route("/qr-tags")]
        QrTags {},

        // In-app QR reader (parts-docs.md PD1, C-QR2).
        #[route("/scan")]
        Scan {},

        // Investigation cases and their workspace (cases.md).
        #[route("/cases")]
        Cases {},

        #[route("/cases/:id")]
        CaseWorkspace { id: String },

        // Ontology explorer, object page and type editor (ontology.md D186).
        // `filter`: `<property>:<value>`, the filter the list opens with.
        #[route("/ontology?:tab&:type_key&:filter")]
        Ontology { tab: String, type_key: String, filter: String },

        #[route("/ontology/object/:id")]
        OntologyObject { id: String },

        #[route("/ontology/types/:type_key")]
        OntologyType { type_key: String },

        // Hosted agents and their runs (agents.md D757, D761).
        #[route("/agents")]
        HostedAgents {},

        // What they run on: environments, image registries, runners.
        #[route("/agent-tooling?:tab")]
        AgentTooling { tab: String },

        // Texts for an LLM (ai-instructions.md D1178); `?id=` opens one.
        #[route("/prompts?:id")]
        Prompts { id: String },

        #[route("/skills?:id")]
        Skills { id: String },

        // What machines proposed, waiting for a human (proposals.md D374).
        // `?origin=` narrows to one origin, such as an agent's (D785).
        #[route("/proposals?:origin")]
        Proposals { origin: String },

        #[route("/devices")]
        Devices {},

        #[route("/mixtures")]
        FluidMixtures {},

        // `?id=` keeps the open flow across a reload (O31).
        #[route("/flows?:id")]
        Flows { id: String },

        // `?id=` opens a function directly (link from a flow's function node).
        #[route("/functions?:id")]
        Functions { id: String },

        // Custom firmware IDE (firmware.md D87–D94).
        #[route("/firmware")]
        Firmware {},

        #[route("/notifications")]
        Notifications {},

        #[route("/catalog")]
        Catalog {},

        // Edge references (WiFi / PNeX servers) used by the device wizard
        // and the firmware build queue.
        #[route("/edges/refs")]
        EdgeRefs {},

        // Browser agents and their missions (browser-agents.md D255).
        #[route("/edges/browser-agents")]
        BrowserAgents {},

        // Web sites and their navigation studio (agents.md D323–D326).
        #[route("/web-sites")]
        WebSites {},

        // Mailboxes polled by PneX (mail.md D453).
        #[route("/mailboxes")]
        Mailboxes {},

        #[route("/mailboxes/:id")]
        MailboxMessages { id: String },

        #[route("/web-sites/:site")]
        WebSiteStudio { site: String },

        // Data pipelines: tables, studio, chained runs, connectors (pipelines.md §6.3).
        #[route("/pipelines")]
        Pipelines {},

        // Decisions of external models, advice only (markets-research.md D897).
        #[route("/market-decisions")]
        MarketDecisions {},

        // MetaTrader 5 terminals as data sources (markets-research.md D847–D849).
        #[route("/mt5-terminals")]
        Mt5Terminals {},

        #[route("/mt5-terminals/:id")]
        Mt5TerminalDetail { id: String },

        // Outposts: declared, enrolled, cut, and what they read (it-operations.md D1018).
        #[route("/outposts")]
        Outposts {},

        #[route("/outposts/:id")]
        OutpostDetail { id: String },
        // Stations: a graphic app in a pod, its screen for its owner (stations.md D1615).
        #[route("/stations")]
        Stations {},
        #[route("/stations/:id")]
        StationDetail { id: String },

        // Rules: conditions that notify, and their replay (analysis.md D829–D830).
        #[route("/rules")]
        Rules {},

        // Processes: the states of the objects and who decides (business-automation.md D1480).
        #[route("/processes?:id")]
        Processes { id: String },
        // Kits of the hub, and the kits the org installed (hub.md D1519).
        #[route("/kits?:name&:tap")]
        Kits { name: String, tap: String },

        // Branches: definitions changed together, merged at once (ontology-evolution.md D1449).
        #[route("/branches?:id")]
        Branches { id: String },

        // Scenarios: actions played over the real data, merged as one agreement (ontology-evolution.md D1448).
        #[route("/scenarios?:id")]
        Scenarios { id: String },

        // Detection rules on events (detection-rules.md D1460); `?id=` opens one.
        #[route("/detection-rules?:id")]
        DetectionRules { id: String },

        // What the rules watch, technique by technique of ATT&CK (detection-rules.md D1470).
        #[route("/detection-rules/coverage")]
        DetectionCoveragePage {},

        // Named requests on outside systems (connectors.md D1160–D1239).
        #[route("/named-requests?:id")]
        NamedRequests { id: String },

        // Charts as code (viz.md D1179); `?id=` opens one.
        #[route("/charts?:id")]
        Charts { id: String },

        // Notebooks of cells (notebooks.md D1314); `?id=` opens one.
        #[route("/notebooks?:id")]
        Notebooks { id: String },

        #[route("/pipelines/tables/:id")]
        PipelineTable { id: String },

        #[route("/pipelines/packs/:pack/:pipeline")]
        PackPipeline { pack: String, pipeline: String },

        #[route("/pipelines/:id")]
        PipelineStudio { id: String },

        #[route("/orgs")]
        Orgs {},

        // Detail of the current org opened directly (deep-link target).
        #[route("/orgs/current")]
        OrgsCurrent {},

        // Org secrets vault (D110–D117): names and usages, never a value.
        #[route("/secrets")]
        Secrets {},

        // Access management (iam.md §9): roles, teams, assignments,
        // service accounts and their access keys.
        #[route("/access?:tab")]
        Access { tab: String },

        #[route("/profile")]
        Profile {},

        // System (D72): O2 retention + cleanup of the current org.
        #[route("/system")]
        System {},

        // Platform status (D72) — platform admins only (server enforces).
        #[route("/admin/status")]
        AdminStatus {},

        // CRUD foundation showcase (dev visual reference, outside nav — direct
        // URL access; session guard carried by the Shell).
        #[route("/_showcase")]
        Showcase {},

        // Unknown route: rendered inside the shell (O57).
        // The shell layout runs to the end of the enum: no `#[end_layout]` after the last variant.
        #[route("/:..route")]
        NotFound { route: Vec<String> },
}

#[cfg(test)]
mod tests {
    use super::Route;

    /// The links the server gives to an MCP client open a page of the app.
    #[test]
    fn object_pages_are_routes() {
        for (api, _) in pnex_core::pages::OBJECT_PAGES {
            let link = pnex_core::pages::written_page(&format!("{api}/{{id}}"), "7").unwrap();
            let route: Route = link.parse().unwrap_or_else(|_| panic!("{link}"));
            assert!(!matches!(route, Route::NotFound { .. }), "{link}");
            assert!(route.to_string().contains('7'), "{link} drops the id");
        }
        let below = pnex_core::pages::written_page("/api/v1/docs/{id}/comments", "7");
        assert_eq!(below, None);
    }
}
