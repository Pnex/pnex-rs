//! App pages. Each page is a routed component (see `app::Route`);
//! `shell::Shell` is the root layout (sidebar + session guard).

/// Dedicated annotations page (D55 + D60(3) gate) — canonical flow of
/// layers, independent of tours.
/// Access management of the org (iam.md §9).
pub mod access;
pub mod admin_status;
/// Skills tab of the Agents page (D711).
pub mod ai_instructions;
pub mod annotations;
pub mod apps;
pub mod auth_callback;
/// Cameras: live view, capture settings and recordings (vision.md D80).
pub mod calendar;
pub mod cameras;
pub mod catalog;
pub mod charts;
pub mod controls;
pub mod dashboard;
pub mod dashboards;
pub mod detection_coverage;
pub mod detection_rules;
pub mod devices;
// Pages (pages.md #21)
pub mod branches;
/// Browser agents and their missions (browser-agents.md D254–D270).
pub mod browser_agents;
/// Investigation cases (cases.md).
pub mod cases;
pub mod docs;
/// Edge references (WiFi / PNeX servers) — CRUD used by the device
/// wizard and the firmware build queue.
pub mod edge_refs;
pub mod equipment_parts;
/// JSON events written by flows (vision.md D84).
pub mod events;
pub mod field_note;
pub mod firmware;
pub mod flows;
pub mod fluid_mixtures;
pub mod functions;
pub mod gate;
pub mod hosted_agents;
pub mod kit_share;
pub mod kit_taps;
pub mod kits;
/// Consented voice profiles (media.md §3.12).
pub mod lab;
pub mod lan_scan;
pub mod login;
pub mod mailbox_messages;
pub mod mailbox_outbox;
pub mod mailboxes;
pub mod map;
pub mod market_decisions;
pub mod media;
/// Vision model registry (vision.md D81).
pub mod models;
pub mod mt5_terminals;
pub mod named_requests;
pub mod not_found;
pub mod notebooks;
pub mod notifications;
/// Ontology explorer, object page, type editor (ontology.md D186).
pub mod ontology;
pub mod orgs;
pub mod outposts;
pub mod parts;
pub mod pipelines;
pub mod processes;
pub mod profile;
/// Web sites and their navigation studio (agents.md D323–D326).
pub mod proposals;
pub mod qr;
pub mod rules;
pub mod scan;
pub mod scenarios;
pub mod secrets;
pub mod server_url;
pub mod share;
pub mod shell;
/// CRUD foundation showcase (/_showcase) — local fixtures, outside nav.
pub mod showcase;
pub mod site_pages;
pub mod stations;
pub mod streams;
pub mod studio;
pub mod system;
/// Trust-on-first-use dialog for a self-hosted server root CA (D70).
pub mod trust_ca;
pub mod voice_id;
pub mod web_sites;

pub use admin_status::AdminStatus;
pub use annotations::Annotations;
pub use auth_callback::AuthCallback;
pub use calendar::Calendar;
pub use cameras::Cameras;
pub use cases::{CaseWorkspace, Cases};
pub use catalog::Catalog;
pub use controls::Controls;
pub use dashboard::Dashboard;
pub use dashboards::Dashboards;
pub use devices::Devices;
pub use docs::Docs;
pub use events::Events;
pub use firmware::Firmware;
pub use flows::Flows;
pub use fluid_mixtures::FluidMixtures;
pub use functions::Functions;
pub use lab::{Lab, LabProjectPage};
pub use map::{Map, Sites};
pub use media::{Media, MediaReview, MediaSheet};
pub use models::Models;
pub use not_found::NotFound;
pub use notifications::Notifications;
pub use ontology::{Ontology, OntologyObject, OntologyType};
pub use orgs::{Orgs, OrgsCurrent};
pub use profile::Profile;
pub use secrets::Secrets;
pub use share::ShareTour;
pub use showcase::Showcase;
pub use streams::{StreamReview, Streams};
pub use studio::Studio;
pub use system::System;
pub use voice_id::VoiceId;
