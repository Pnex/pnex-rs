//! Front API client — relative URLs (same-origin), Bearer + X-Org-Id,
//! single-flight 401 refresh, error messages relayed as is.

pub mod agents;
pub mod ai;
/// Skills of hosted agents (D711).
pub mod ai_instructions;
pub mod analysis;
/// Annotations on media (D55–D60) — versioned layers + read model.
pub mod annotation_layers;
pub mod apps;
pub mod auth;
pub mod boards;
pub mod builds;
/// Cameras & recordings (vision.md D75–D80).
pub mod cameras;
pub mod cases;
pub mod charts;
pub mod client;
pub mod config;
/// Org controls (D125–D127): surfaces write, flows listen.
pub mod controls;
pub mod dashboard;
pub mod dashboards;
pub mod detection_rules;
pub mod fluid_mixtures;
/// Registry of PNeX server hosts (device wizard).
pub mod hosts;
/// Access management (iam.md §8).
pub mod iam;
pub mod kits;
pub mod meta;
// Used only by the capture360 pipeline (cfg android) — dead on the
// other targets, capture360/mod.rs pattern (documented allow(dead_code)).
pub mod devices;
// Pages (pages.md #21)
pub mod docs;
pub mod error;
/// Render-time error localization — code → fluent key (`err-<kebab>`).
pub mod error_i18n;
/// JSON events stored in OpenObserve logs (vision.md D84).
pub mod events;
/// Browser agents and their missions (browser-agents.md D254–D270).
pub mod extension;
/// Custom firmware IDE (firmware.md D87–D94).
pub mod firmware;
pub mod flows;
/// "Functions" registry ("Automation" group) — versioned functions.
pub mod functions;
pub mod geo;
pub mod governance;
pub mod hosted_agents;
pub mod lab;
pub mod mailboxes;
pub mod manifests;
pub mod markets;
pub mod media;
/// Vision model registry (vision.md D81).
pub mod media_streams;
pub mod memory;
pub mod ml_models;
pub mod mt5;
/// Notifications (D49–D54) — channels/templates/journal/tests.
pub mod named_requests;
pub mod notebooks;
pub mod notices;
pub mod notify;
pub mod ontology;
pub mod orgs;
pub mod ota;
pub mod outposts;
pub mod pins;
/// Site navigation rules and their runs (agents.md D323–D326).
pub mod pipelines;
pub mod proposals;
pub mod qr;
/// Cross-cutting organisation layer (D42).
pub mod resources;
pub mod rules;
/// Global search typeahead (D69).
pub mod search;
/// Org secrets vault (D110–D117).
pub mod secrets;
pub mod site_recipes;
pub mod stations;
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub mod stitch_jobs;
/// System (D72): O2 retention/cleanup + platform status.
pub mod system;
pub mod taxonomies;
pub mod telemetry;
pub mod thermo;
pub mod time_ranges;
/// TLS trust for native targets: pinned edge CA + discovery client (D70).
pub mod tls;
pub mod tours;
pub mod user;
pub mod viz;
pub mod voice_id;
pub mod web_search;
/// WiFi registry (device wizard).
pub mod wifi;
