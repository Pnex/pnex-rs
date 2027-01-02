//! Business services (outside HTTP controllers): telemetry, liveness lease,
//! OpenObserve, dashboard, firmware settings, ETL flow engine (D18).

pub mod agent_artifacts;
pub mod agent_chains;
pub mod agent_gate;
pub mod agent_gateway;
pub mod agent_ops;
pub mod agent_runs;
pub mod agent_watch;
pub mod agents;
pub mod ai;
pub mod ai_instructions;
pub mod analysis;
/// Media annotations (D55–D60) — writes of the versioned layers.
pub mod annotation_layer;
pub mod apps;
pub mod artifact_store;
pub mod audit_export;
pub mod build_cache;
/// Per-device build history retention (keeps the newest records).
pub mod build_retention;
/// Byte-range serving of stored files (seek and cast in players).
pub mod byte_range;
/// Large public files into tables: AIS, ADS-B, DVF (markets-research.md MK22–MK24).
pub mod camera;
pub mod charts;
pub(crate) mod clickhouse;
pub mod cmd_acks;
/// Per-pod concurrency caps (CoolProp, vision, runtime checks, uploads).
pub mod compute_limits;
pub mod connection_shares;
pub mod connectors;
pub mod controls;
pub mod crawl;
pub mod dashboard;
pub mod dashboards;
pub mod data_builds;
pub mod datasets;
/// Cross-pod serialization helpers (advisory locks, unique violations).
pub mod db_lock;
pub mod decide;
pub mod detection_coverage;
pub mod detection_exceptions;
pub mod detection_rules;
pub mod detection_sources;
pub mod device_bus;
pub mod device_liveness;
pub mod device_pki;
pub mod directory;
pub mod doc_search;
/// Graceful drain of buffered background writers at shutdown.
pub mod drain;
pub mod edge_agent;
pub mod environments;
pub mod events;
pub mod extension;
pub mod external_calls;
pub mod fabric_settings;
pub mod firmware;
pub mod firmware_projects;
pub mod flow;
pub mod flow_ai;
pub mod flow_cluster;
pub mod flow_events;
pub mod flow_runs;
pub mod flow_supervisor;
pub mod flow_usage;
pub mod forge;
pub mod functions;
pub mod geo;
pub mod governance;
pub mod hooks;
pub mod hub;
/// Authorization engine and action registry checks (iam.md D285–D299).
pub mod iam;
pub mod image_registries;
pub mod ingest;
pub mod instruction_replay;
pub mod internal_agents;
pub mod item_revision;
pub mod job_logs;
/// Live last-value telemetry cache (Valkey) — write side (pnex-device-read
/// acceleration).
pub mod lab;
pub mod lab_train;
pub mod last_cache;
pub mod lineage;
pub mod live_bus;
pub mod mail;
pub mod manifest_launches;
pub mod manifests;
pub mod markets;
pub mod mcp;
pub mod media;
pub mod media_analyses;
pub mod media_attributions;
pub mod media_detect;
pub mod media_ingest;
pub mod media_runs;
pub mod media_sniff;
/// Media files sent in parts (pipelines.md §3.12).
pub mod media_uploads;
pub mod memory;
/// MT5 terminals as registered data sources (markets-research.md D847–D849).
pub(crate) mod mongo;
pub(crate) mod mssql;
pub mod mt5;
pub mod named_requests;
pub mod network_connections;
pub mod notebooks;
/// Notifications (D49–D54) — WS broker, journal, pruner, delivery.
pub mod notice_sends;
pub mod notices;
pub mod notify;
pub mod notify_journal;
pub mod notify_recipients;
pub mod notify_templates;
pub mod object_keys;
/// Office documents read and written by flows (partners.md D416, D420).
pub mod office;
pub mod ontology;
pub mod openobserve;
pub mod org_resolve;
pub mod ota;
pub mod ota_signing;
pub mod outpost_flow;
pub mod outpost_series;
pub mod outposts;
pub(crate) mod outside_rows;
pub mod pages;
pub mod pipeline_engine;
pub mod pipeline_stream;
pub mod pipelines;
pub mod pois;
pub mod profiles;
pub mod proofs;
pub mod provenance;
pub mod provisioning;
pub mod qr_tags;
/// Cross-pod rate limiting of unauthenticated / sensitive routes.
pub mod rate_limit;
/// Shared inputs of the causal chain detector (cases.md D905).
pub mod rca;
pub mod references;
pub mod regulator;
/// Cross-cutting organization layer (D42): labels / containment / edges.
pub mod resources;
pub mod retention;
pub mod revisions;
pub mod rule_turn;
pub mod rules;
pub mod runners;
/// Shared Valkey connection for small cross-pod auth/security state.
pub mod runtime_local;
pub mod scan_journal;
/// Org secrets vault (D110–D118): keyring + AEAD at rest.
pub(crate) mod search;
pub mod secrets;
pub mod settings;
pub mod shared_valkey;
pub mod singleton;
pub mod site_crawl;
/// Site navigation rules and the server browser (agents.md D323–D326).
pub mod site_recipes;
pub mod software_supply;
pub mod stations;
pub mod stitch;
pub mod stop;
pub mod storage_reconcile;
pub mod stream_detection;
pub mod surface_controls;
pub mod system_mail;
pub mod system_status;
pub mod table_consumer;
pub mod telemetry;
/// Time ranges (media.md D169): CRUD, upsert, CSV/ICS import.
pub mod telemetry_aggregate;
pub mod time_ranges;
pub mod tour;
pub(crate) mod trino;
pub mod video;
pub mod video_annotations;
pub mod vision;
pub mod visualization;
pub mod voice_id;
pub mod web_search;
pub mod web_visit;
pub mod webhook_series;
pub mod ws_ticket;
