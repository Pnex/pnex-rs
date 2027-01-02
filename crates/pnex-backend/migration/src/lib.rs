#![allow(elided_lifetimes_in_paths)]
#![allow(clippy::wildcard_imports)]
//! SeaORM migrations of the PNeX backend (Loco).
//!
//! `m20261009_000001_baseline` is the whole schema of 0.1.0, as plain
//! PostgreSQL (`baseline/postgres.sql`). It replaces the
//! pre-release chain: a database created before it is refused (its applied
//! migrations no longer exist) and must be recreated. Every later change
//! is a new migration following docs/architecture/runtime.md.
//! PostgreSQL is the only supported backend (decision #19).

pub use sea_orm_migration::prelude::*;

mod m20261009_000001_baseline;
pub mod m20261011_000002_ontology;
mod m20261011_000003_doc_search;
mod m20261011_000004_pages;
mod m20261011_000005_geo_providers;
mod m20261011_000010_placed_at_links;
mod m20261011_000011_media_ingest_catchup;
mod m20261011_000012_voice_profiles;
mod m20261012_000013_case_workspace;
mod m20261013_000014_vision_lab;
mod m20261013_000015_lab_frame_position;
mod m20261013_000016_lab_training_runs;
mod m20261013_000017_lab_image_luma;
mod m20261013_000018_lab_review_queue;
mod m20261013_000019_doc_version_review;
mod m20261013_000020_doc_version_exports;
mod m20261014_000021_drop_firmware_artifacts;
mod m20261015_000022_label_purge;
mod m20261016_000023_llm_usages;
mod m20261016_000024_media_analyses;
mod m20261018_000025_browser_agents;
mod m20261018_000026_extension_mission_cursor;
mod m20261018_000027_social_videos;
mod m20261018_000028_media_stream_pace;
mod m20261018_000029_media_runs;
mod m20261018_000030_speech_attributions;
mod m20261018_000031_extension_agent_mode;
mod m20261019_000032_object_imports;
mod m20261019_000033_notify_dynamic_sends;
mod m20261019_000034_site_pages_and_proofs;
mod m20261019_000035_iam_roles_teams;
mod m20261019_000036_iam_service_accounts;
mod m20261020_000037_ingest_steps;
mod m20261020_000038_site_recipes;
mod m20261020_000039_browser_endpoints;
mod m20261020_000040_site_recipe_versions;
mod m20261021_000041_prospection_oppositions;
mod m20261022_000042_import_run_heartbeat;
mod m20261022_000043_edge_ends_given;
mod m20261022_000044_web_search_providers;
mod m20261022_000045_import_per_object_cursor;
mod m20261022_000046_proposals;
mod m20261022_000047_pending_links_to_proposals;
mod m20261022_000048_pack_settings;
mod m20261023_000049_case_proposals_to_proposals;
mod m20261023_000050_pack_display;
mod m20261023_000051_import_run_state_args;
mod m20261024_000052_import_pack_written;
mod m20261024_000053_drop_flow_import_runs;
mod m20261025_000054_ontology_changes;
mod m20261025_000055_apps;
mod m20261025_000056_app_object_sets;
mod m20261026_000057_object_erased_at;
mod m20261026_000058_mailboxes;
mod m20261026_000059_mail_flow_cursors;
mod m20261027_000060_mail_invitations;
mod m20261028_000061_prospecting_oppositions;
mod m20261028_000062_check_states;
mod m20261029_000063_function_signature_out_of_code;
mod m20261029_000064_asr_profile_default;
mod m20261029_000065_mail_send;
mod m20261031_000066_llm_provider_timeout;
mod m20261102_000067_app_screens;
mod m20261102_000068_extension_agent_common;
mod m20261102_000069_market_observations;
mod m20261104_000070_datasets;
mod m20261104_000071_pipelines;
mod m20261104_000072_dataset_erasure;
mod m20261104_000073_import_dataset_transactions;
mod m20261104_000074_import_skipped_keys;
mod m20261104_000075_dataset_guards;
mod m20261104_000076_worker_reads_fingerprints;
mod m20261104_000077_data_builds;
mod m20261104_000078_runners;
mod m20261105_000078_connectors;
mod m20261105_000079_lease_version;
mod m20261105_000080_pipeline_version_author;
mod m20261105_000090_image_registries;
mod m20261105_000091_environments;
mod m20261105_000092_environment_builds;
mod m20261105_000093_environment_scans;
mod m20261105_000094_environment_active_build;
mod m20261105_000095_environment_sbom;
mod m20261105_000096_dataset_uploads;
mod m20261105_000097_media_uploads;
mod m20261105_000098_agent_runs;
mod m20261106_000099_agent_artifacts;
mod m20261106_000100_dataset_retention;
mod m20261106_000101_agents;
mod m20261106_000102_worker_schema_usage;
mod m20261106_000103_agent_run_sources;
mod m20261106_000104_scan_policy;
mod m20261106_000105_agent_run_caches;
mod m20261106_000106_environment_isolation;
mod m20261107_000107_org_invitations;
mod m20261107_000110_agent_chains;
mod m20261107_000111_agent_skills;
mod m20261107_000112_agent_run_merge_requests;
mod m20261107_000113_run_engines;
mod m20261107_000114_recipe_runs;
mod m20261107_000120_tool_call_proposals;
mod m20261107_000121_capture_missions_to_rules;
mod m20261107_000122_person_matches;
mod m20261107_000123_connector_settings;
mod m20261107_000124_import_cursor;
mod m20261108_000125_webhook_inbox;
mod m20261108_000126_mysql_connectors;
mod m20261108_000127_markings;
mod m20261108_000128_object_markings;
mod m20261108_000129_dataset_mark_proposals;
mod m20261108_000130_market_session_summaries;
mod m20261108_000131_analysis_queries;
mod m20261108_000132_rules;
mod m20261108_000133_market_history_partitions;
mod m20261108_000134_validation_gate;
mod m20261108_000135_market_history_years;
mod m20261109_000136_mt5_terminals;
mod m20261109_000137_market_decisions;
mod m20261109_000138_point_in_time_keys;
mod m20261109_000139_object_versions;
mod m20261109_000140_device_events;
mod m20261109_000141_frozen_conversations;
mod m20261110_000142_link_versions;
mod m20261110_000143_pack_history;
mod m20261110_000144_prediction_markets;
mod m20261110_000145_histdata_registry_reset;
mod m20261110_000146_account_trades;
mod m20261110_000147_account_trades_lots_optional;
mod m20261112_000148_pipeline_items;
mod m20261112_000149_pipeline_step_jobs;
mod m20261112_000150_pipeline_step_kinds;
mod m20261114_000151_geo_layers;
mod m20261114_000152_network_connections;
mod m20261116_000153_asr_profile_guard;
mod m20261117_000154_prediction_tables_to_pipelines;
mod m20261117_000155_pipeline_items_waiting;
mod m20261118_000156_drop_person_matches;
mod m20261119_000157_proposal_create_link;
mod m20261119_000158_qr_tags;
mod m20261120_000159_marking_names_unique;
mod m20261120_000160_proposal_author;
mod m20261120_000161_rule_propose;
mod m20261121_000162_site_recipe_node_fold;
mod m20261121_000163_type_roles;
mod m20261121_000164_drop_legacy_history;
mod m20261121_000165_connection_shares;
mod m20261121_000166_org_pipelines;
mod m20261123_000167_pipeline_cursors;
mod m20261123_000168_import_steps_retired;
mod m20261123_000169_site_rules_to_pipelines;
mod m20261123_000170_pipeline_job_rows;
mod m20261124_000171_pipeline_object_bases;
mod m20261124_000172_pipeline_pack_copies;
mod m20261125_000173_imports_dropped;
mod m20261125_000174_dataset_loaders;
mod m20261125_000175_dataset_syncs;
mod m20261125_000176_session_summary_rules;
mod m20261125_000177_personal_orgs;
mod m20261125_000178_org_erasure_fingerprints;
mod m20261125_000179_identity_column_spec;
mod m20261127_000180_agent_chain_ticket;
mod m20261127_000181_flow_null_inputs;
mod m20261130_000182_account_trades_account_id;
mod m20261130_000183_external_ids;
mod m20261203_000184_share_bases_per_member;
mod m20261203_000185_pack_shipped_properties;
mod m20261203_000186_label_purge_agent_kinds;
mod m20261203_000187_version_provenance;
mod m20261203_000188_version_journal;
mod m20261203_000189_object_ai_mark;
mod m20261203_000190_ml_model_versions;
mod m20261203_000191_object_label_kind;
mod m20261203_000192_label_purge_mail_tables;
mod m20261203_000193_proposal_routing;
mod m20261203_000194_user_notices;
mod m20261203_000195_notice_sends;
mod m20261203_000196_outbox_consumers;
mod m20261204_000197_proposal_approvals;
mod m20261204_000198_transition_trace;
mod m20261204_000199_write_backs;
mod m20261204_000200_ai_pending_turn;
mod m20261205_000201_pipeline_observation;
mod m20261205_000202_pipeline_concurrency;
mod m20261205_000203_pipeline_run_job;
mod m20261205_000204_pipeline_lot4;
mod m20261205_000205_pipeline_lineage;
mod m20261205_000206_pipeline_jobs_by_org;
mod m20261206_000207_secret_data_keys;
mod m20261206_000208_llm_provider_capabilities;
mod m20261208_000209_dataset_compaction;
mod m20261209_000210_case_story_layout;
mod m20261210_000211_skill_learning;
mod m20261210_000212_property_marks;
mod m20261210_000213_changed_keys_marks;
mod m20261211_000214_ai_instructions;
mod m20261212_000215_run_prompt_values;
mod m20261212_000216_catalog_natives;
mod m20261212_000217_transaction_run;
mod m20261213_000218_named_requests;
mod m20261213_000219_external_calls;
mod m20261214_000220_named_request_provenance;
mod m20261214_000221_background_queries;
mod m20261215_000222_named_request_collections;
mod m20261215_000223_llm_call_settings;
mod m20261215_000224_pipeline_raw_files;
mod m20261215_000225_pipeline_step_result;
mod m20261216_000226_iceberg_tables;
mod m20261216_000227_step_heartbeat;
mod m20261216_000228_api_services;
mod m20261216_000229_extract_step;
mod m20261216_000230_outposts;
mod m20261217_000231_outpost_reads;
mod m20261217_000232_outpost_approvals;
mod m20261217_000233_outpost_llm_rows;
mod m20261217_000234_outpost_approval_rules;
mod m20261218_000235_outpost_journal_stream;
mod m20261218_000236_charts;
mod m20261218_000237_object_keys;
mod m20261218_000238_notebooks;
mod m20261218_000239_page_links;
mod m20261218_000240_secret_references;
mod m20261218_000242_git_connectors;
mod m20261218_000243_manifest_launches;
mod m20261219_000241_outpost_subscriptions;
mod m20261219_000244_identity_links;
mod m20261219_000245_flow_events;
mod m20261219_000246_flow_table_cursors;
mod m20261219_000247_pipeline_stalls;
mod m20261219_000248_webhook_series;
mod m20261220_000249_transition_rules;
mod m20261220_000250_converted_history;
mod m20261220_000251_action_runs;
mod m20261220_000252_object_sets;
mod m20261220_000253_process_delays;
mod m20261220_000260_detection_rules;
mod m20261220_000261_stream_detection;
mod m20261220_000262_detection_sources;
mod m20261220_000263_detection_exceptions;
mod m20261220_000264_detection_chains;
mod m20261220_000265_detection_exception_proposals;
mod m20261221_000254_proposal_validation;
mod m20261221_000270_outpost_things;
mod m20261221_000271_action_run_proposals;
mod m20261221_000272_member_attributes;
mod m20261221_000273_link_end_kind_length;
mod m20261221_000274_row_policies;
mod m20261221_000275_pack_definition;
mod m20261221_000277_type_plans;
mod m20261221_000278_process_reminders;
mod m20261222_000279_geo_provider_auth;
mod m20261222_000280_flow_runs;
mod m20261222_000281_flow_run_waits;
mod m20261223_000282_flow_run_acts_as;
mod m20261223_000283_flow_run_callbacks;
mod m20261223_000284_scenarios;
mod m20261223_000285_agent_run_flow_run;
mod m20261223_000286_agent_run_scope;
mod m20261223_000287_branches;
mod m20261224_000288_scenario_days;
mod m20261224_000289_flow_trials;
mod m20261224_000290_scenario_routing;
mod m20261225_000291_kit_installs;
mod m20261226_000292_tour_link_sealed;
mod m20261226_000293_dataset_append_items;
mod m20261226_000294_kit_install_binds;
mod m20261228_000295_scim_directory;
mod m20261228_000296_scim_groups;
mod m20261228_000297_audit_export;
mod m20261228_000298_assistant_launches;
mod m20261229_000299_kit_taps;
mod m20261229_000300_agent_run_actions;
mod m20261230_000301_pipeline_streams;
mod m20261231_000302_stations;
mod m20270101_000303_pipeline_luau_call;
mod m20270102_000304_sqlserver_connectors;
mod m20270102_000305_clickhouse_connectors;
mod m20270102_000306_mongodb_connectors;
mod m20270102_000307_trino_connectors;
mod m20270102_000308_elasticsearch_connectors;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20261009_000001_baseline::Migration),
            Box::new(m20261011_000002_ontology::Migration),
            Box::new(m20261011_000003_doc_search::Migration),
            Box::new(m20261011_000004_pages::Migration),
            Box::new(m20261011_000005_geo_providers::Migration),
            Box::new(m20261011_000010_placed_at_links::Migration),
            Box::new(m20261011_000011_media_ingest_catchup::Migration),
            Box::new(m20261011_000012_voice_profiles::Migration),
            Box::new(m20261012_000013_case_workspace::Migration),
            Box::new(m20261013_000014_vision_lab::Migration),
            Box::new(m20261013_000015_lab_frame_position::Migration),
            Box::new(m20261013_000016_lab_training_runs::Migration),
            Box::new(m20261013_000017_lab_image_luma::Migration),
            Box::new(m20261013_000018_lab_review_queue::Migration),
            Box::new(m20261013_000019_doc_version_review::Migration),
            Box::new(m20261013_000020_doc_version_exports::Migration),
            Box::new(m20261014_000021_drop_firmware_artifacts::Migration),
            Box::new(m20261015_000022_label_purge::Migration),
            Box::new(m20261016_000023_llm_usages::Migration),
            Box::new(m20261016_000024_media_analyses::Migration),
            Box::new(m20261018_000025_browser_agents::Migration),
            Box::new(m20261018_000026_extension_mission_cursor::Migration),
            Box::new(m20261018_000027_social_videos::Migration),
            Box::new(m20261018_000028_media_stream_pace::Migration),
            Box::new(m20261018_000029_media_runs::Migration),
            Box::new(m20261018_000030_speech_attributions::Migration),
            Box::new(m20261018_000031_extension_agent_mode::Migration),
            Box::new(m20261019_000032_object_imports::Migration),
            Box::new(m20261019_000033_notify_dynamic_sends::Migration),
            Box::new(m20261019_000034_site_pages_and_proofs::Migration),
            Box::new(m20261019_000035_iam_roles_teams::Migration),
            Box::new(m20261019_000036_iam_service_accounts::Migration),
            Box::new(m20261020_000037_ingest_steps::Migration),
            Box::new(m20261020_000038_site_recipes::Migration),
            Box::new(m20261020_000039_browser_endpoints::Migration),
            Box::new(m20261020_000040_site_recipe_versions::Migration),
            Box::new(m20261021_000041_prospection_oppositions::Migration),
            Box::new(m20261022_000042_import_run_heartbeat::Migration),
            Box::new(m20261022_000043_edge_ends_given::Migration),
            Box::new(m20261022_000044_web_search_providers::Migration),
            Box::new(m20261022_000045_import_per_object_cursor::Migration),
            Box::new(m20261022_000046_proposals::Migration),
            Box::new(m20261022_000047_pending_links_to_proposals::Migration),
            Box::new(m20261022_000048_pack_settings::Migration),
            Box::new(m20261023_000049_case_proposals_to_proposals::Migration),
            Box::new(m20261023_000050_pack_display::Migration),
            Box::new(m20261023_000051_import_run_state_args::Migration),
            Box::new(m20261024_000052_import_pack_written::Migration),
            Box::new(m20261024_000053_drop_flow_import_runs::Migration),
            Box::new(m20261025_000054_ontology_changes::Migration),
            Box::new(m20261025_000055_apps::Migration),
            Box::new(m20261025_000056_app_object_sets::Migration),
            Box::new(m20261026_000057_object_erased_at::Migration),
            Box::new(m20261026_000058_mailboxes::Migration),
            Box::new(m20261026_000059_mail_flow_cursors::Migration),
            Box::new(m20261027_000060_mail_invitations::Migration),
            Box::new(m20261028_000061_prospecting_oppositions::Migration),
            Box::new(m20261028_000062_check_states::Migration),
            Box::new(m20261029_000063_function_signature_out_of_code::Migration),
            Box::new(m20261029_000064_asr_profile_default::Migration),
            Box::new(m20261029_000065_mail_send::Migration),
            Box::new(m20261031_000066_llm_provider_timeout::Migration),
            Box::new(m20261102_000067_app_screens::Migration),
            Box::new(m20261102_000068_extension_agent_common::Migration),
            Box::new(m20261102_000069_market_observations::Migration),
            Box::new(m20261104_000070_datasets::Migration),
            Box::new(m20261104_000071_pipelines::Migration),
            Box::new(m20261104_000072_dataset_erasure::Migration),
            Box::new(m20261104_000073_import_dataset_transactions::Migration),
            Box::new(m20261104_000074_import_skipped_keys::Migration),
            Box::new(m20261104_000075_dataset_guards::Migration),
            Box::new(m20261104_000076_worker_reads_fingerprints::Migration),
            Box::new(m20261104_000077_data_builds::Migration),
            Box::new(m20261105_000078_connectors::Migration),
            Box::new(m20261105_000079_lease_version::Migration),
            Box::new(m20261105_000080_pipeline_version_author::Migration),
            Box::new(m20261104_000078_runners::Migration),
            Box::new(m20261105_000090_image_registries::Migration),
            Box::new(m20261105_000091_environments::Migration),
            Box::new(m20261105_000092_environment_builds::Migration),
            Box::new(m20261105_000093_environment_scans::Migration),
            Box::new(m20261105_000094_environment_active_build::Migration),
            Box::new(m20261105_000095_environment_sbom::Migration),
            Box::new(m20261105_000096_dataset_uploads::Migration),
            Box::new(m20261105_000097_media_uploads::Migration),
            Box::new(m20261105_000098_agent_runs::Migration),
            Box::new(m20261106_000099_agent_artifacts::Migration),
            Box::new(m20261106_000100_dataset_retention::Migration),
            Box::new(m20261106_000101_agents::Migration),
            Box::new(m20261106_000102_worker_schema_usage::Migration),
            Box::new(m20261106_000103_agent_run_sources::Migration),
            Box::new(m20261106_000104_scan_policy::Migration),
            Box::new(m20261106_000105_agent_run_caches::Migration),
            Box::new(m20261106_000106_environment_isolation::Migration),
            Box::new(m20261107_000107_org_invitations::Migration),
            Box::new(m20261107_000110_agent_chains::Migration),
            Box::new(m20261107_000111_agent_skills::Migration),
            Box::new(m20261107_000112_agent_run_merge_requests::Migration),
            Box::new(m20261107_000113_run_engines::Migration),
            Box::new(m20261107_000114_recipe_runs::Migration),
            Box::new(m20261107_000120_tool_call_proposals::Migration),
            Box::new(m20261107_000121_capture_missions_to_rules::Migration),
            Box::new(m20261107_000122_person_matches::Migration),
            Box::new(m20261107_000123_connector_settings::Migration),
            Box::new(m20261107_000124_import_cursor::Migration),
            Box::new(m20261108_000125_webhook_inbox::Migration),
            Box::new(m20261108_000126_mysql_connectors::Migration),
            Box::new(m20261108_000127_markings::Migration),
            Box::new(m20261108_000128_object_markings::Migration),
            Box::new(m20261108_000129_dataset_mark_proposals::Migration),
            Box::new(m20261108_000130_market_session_summaries::Migration),
            Box::new(m20261108_000131_analysis_queries::Migration),
            Box::new(m20261108_000132_rules::Migration),
            Box::new(m20261108_000133_market_history_partitions::Migration),
            Box::new(m20261108_000134_validation_gate::Migration),
            Box::new(m20261108_000135_market_history_years::Migration),
            Box::new(m20261109_000136_mt5_terminals::Migration),
            Box::new(m20261109_000137_market_decisions::Migration),
            Box::new(m20261109_000138_point_in_time_keys::Migration),
            Box::new(m20261109_000139_object_versions::Migration),
            Box::new(m20261109_000140_device_events::Migration),
            Box::new(m20261109_000141_frozen_conversations::Migration),
            Box::new(m20261110_000142_link_versions::Migration),
            Box::new(m20261110_000143_pack_history::Migration),
            Box::new(m20261110_000144_prediction_markets::Migration),
            Box::new(m20261110_000145_histdata_registry_reset::Migration),
            Box::new(m20261110_000146_account_trades::Migration),
            Box::new(m20261110_000147_account_trades_lots_optional::Migration),
            Box::new(m20261112_000148_pipeline_items::Migration),
            Box::new(m20261112_000149_pipeline_step_jobs::Migration),
            Box::new(m20261112_000150_pipeline_step_kinds::Migration),
            Box::new(m20261114_000151_geo_layers::Migration),
            Box::new(m20261114_000152_network_connections::Migration),
            Box::new(m20261116_000153_asr_profile_guard::Migration),
            Box::new(m20261117_000154_prediction_tables_to_pipelines::Migration),
            Box::new(m20261117_000155_pipeline_items_waiting::Migration),
            Box::new(m20261118_000156_drop_person_matches::Migration),
            Box::new(m20261119_000157_proposal_create_link::Migration),
            Box::new(m20261119_000158_qr_tags::Migration),
            Box::new(m20261120_000159_marking_names_unique::Migration),
            Box::new(m20261120_000160_proposal_author::Migration),
            Box::new(m20261120_000161_rule_propose::Migration),
            Box::new(m20261121_000162_site_recipe_node_fold::Migration),
            Box::new(m20261121_000163_type_roles::Migration),
            Box::new(m20261121_000164_drop_legacy_history::Migration),
            Box::new(m20261121_000165_connection_shares::Migration),
            Box::new(m20261121_000166_org_pipelines::Migration),
            Box::new(m20261123_000167_pipeline_cursors::Migration),
            Box::new(m20261123_000168_import_steps_retired::Migration),
            Box::new(m20261123_000169_site_rules_to_pipelines::Migration),
            Box::new(m20261123_000170_pipeline_job_rows::Migration),
            Box::new(m20261124_000171_pipeline_object_bases::Migration),
            Box::new(m20261124_000172_pipeline_pack_copies::Migration),
            Box::new(m20261125_000173_imports_dropped::Migration),
            Box::new(m20261125_000174_dataset_loaders::Migration),
            Box::new(m20261125_000175_dataset_syncs::Migration),
            Box::new(m20261125_000176_session_summary_rules::Migration),
            Box::new(m20261125_000177_personal_orgs::Migration),
            Box::new(m20261125_000178_org_erasure_fingerprints::Migration),
            Box::new(m20261125_000179_identity_column_spec::Migration),
            Box::new(m20261127_000180_agent_chain_ticket::Migration),
            Box::new(m20261127_000181_flow_null_inputs::Migration),
            Box::new(m20261130_000182_account_trades_account_id::Migration),
            Box::new(m20261130_000183_external_ids::Migration),
            Box::new(m20261203_000184_share_bases_per_member::Migration),
            Box::new(m20261203_000185_pack_shipped_properties::Migration),
            Box::new(m20261203_000186_label_purge_agent_kinds::Migration),
            Box::new(m20261203_000187_version_provenance::Migration),
            Box::new(m20261203_000188_version_journal::Migration),
            Box::new(m20261203_000189_object_ai_mark::Migration),
            Box::new(m20261203_000190_ml_model_versions::Migration),
            Box::new(m20261203_000191_object_label_kind::Migration),
            Box::new(m20261203_000192_label_purge_mail_tables::Migration),
            Box::new(m20261203_000193_proposal_routing::Migration),
            Box::new(m20261203_000194_user_notices::Migration),
            Box::new(m20261203_000195_notice_sends::Migration),
            Box::new(m20261203_000196_outbox_consumers::Migration),
            Box::new(m20261204_000197_proposal_approvals::Migration),
            Box::new(m20261204_000198_transition_trace::Migration),
            Box::new(m20261204_000199_write_backs::Migration),
            Box::new(m20261204_000200_ai_pending_turn::Migration),
            Box::new(m20261205_000201_pipeline_observation::Migration),
            Box::new(m20261205_000202_pipeline_concurrency::Migration),
            Box::new(m20261205_000203_pipeline_run_job::Migration),
            Box::new(m20261205_000204_pipeline_lot4::Migration),
            Box::new(m20261205_000205_pipeline_lineage::Migration),
            Box::new(m20261205_000206_pipeline_jobs_by_org::Migration),
            Box::new(m20261206_000207_secret_data_keys::Migration),
            Box::new(m20261206_000208_llm_provider_capabilities::Migration),
            Box::new(m20261208_000209_dataset_compaction::Migration),
            Box::new(m20261209_000210_case_story_layout::Migration),
            Box::new(m20261210_000211_skill_learning::Migration),
            Box::new(m20261210_000212_property_marks::Migration),
            Box::new(m20261210_000213_changed_keys_marks::Migration),
            Box::new(m20261211_000214_ai_instructions::Migration),
            Box::new(m20261212_000215_run_prompt_values::Migration),
            Box::new(m20261212_000216_catalog_natives::Migration),
            Box::new(m20261212_000217_transaction_run::Migration),
            Box::new(m20261213_000218_named_requests::Migration),
            Box::new(m20261213_000219_external_calls::Migration),
            Box::new(m20261214_000220_named_request_provenance::Migration),
            Box::new(m20261214_000221_background_queries::Migration),
            Box::new(m20261215_000222_named_request_collections::Migration),
            Box::new(m20261215_000223_llm_call_settings::Migration),
            Box::new(m20261215_000224_pipeline_raw_files::Migration),
            Box::new(m20261215_000225_pipeline_step_result::Migration),
            Box::new(m20261216_000226_iceberg_tables::Migration),
            Box::new(m20261216_000227_step_heartbeat::Migration),
            Box::new(m20261216_000228_api_services::Migration),
            Box::new(m20261216_000229_extract_step::Migration),
            Box::new(m20261216_000230_outposts::Migration),
            Box::new(m20261217_000231_outpost_reads::Migration),
            Box::new(m20261217_000232_outpost_approvals::Migration),
            Box::new(m20261217_000233_outpost_llm_rows::Migration),
            Box::new(m20261217_000234_outpost_approval_rules::Migration),
            Box::new(m20261218_000235_outpost_journal_stream::Migration),
            Box::new(m20261218_000236_charts::Migration),
            Box::new(m20261218_000237_object_keys::Migration),
            Box::new(m20261218_000238_notebooks::Migration),
            Box::new(m20261218_000239_page_links::Migration),
            Box::new(m20261218_000240_secret_references::Migration),
            Box::new(m20261219_000241_outpost_subscriptions::Migration),
            Box::new(m20261218_000242_git_connectors::Migration),
            Box::new(m20261218_000243_manifest_launches::Migration),
            Box::new(m20261219_000244_identity_links::Migration),
            Box::new(m20261219_000245_flow_events::Migration),
            Box::new(m20261219_000246_flow_table_cursors::Migration),
            Box::new(m20261219_000247_pipeline_stalls::Migration),
            Box::new(m20261219_000248_webhook_series::Migration),
            Box::new(m20261220_000249_transition_rules::Migration),
            Box::new(m20261220_000250_converted_history::Migration),
            Box::new(m20261220_000251_action_runs::Migration),
            Box::new(m20261220_000252_object_sets::Migration),
            Box::new(m20261220_000253_process_delays::Migration),
            Box::new(m20261220_000260_detection_rules::Migration),
            Box::new(m20261220_000261_stream_detection::Migration),
            Box::new(m20261220_000262_detection_sources::Migration),
            Box::new(m20261220_000263_detection_exceptions::Migration),
            Box::new(m20261220_000264_detection_chains::Migration),
            Box::new(m20261220_000265_detection_exception_proposals::Migration),
            Box::new(m20261221_000254_proposal_validation::Migration),
            Box::new(m20261221_000270_outpost_things::Migration),
            Box::new(m20261221_000271_action_run_proposals::Migration),
            Box::new(m20261221_000272_member_attributes::Migration),
            Box::new(m20261221_000273_link_end_kind_length::Migration),
            Box::new(m20261221_000274_row_policies::Migration),
            Box::new(m20261221_000275_pack_definition::Migration),
            Box::new(m20261221_000277_type_plans::Migration),
            Box::new(m20261221_000278_process_reminders::Migration),
            Box::new(m20261222_000279_geo_provider_auth::Migration),
            Box::new(m20261222_000280_flow_runs::Migration),
            Box::new(m20261222_000281_flow_run_waits::Migration),
            Box::new(m20261223_000282_flow_run_acts_as::Migration),
            Box::new(m20261223_000283_flow_run_callbacks::Migration),
            Box::new(m20261223_000284_scenarios::Migration),
            Box::new(m20261223_000285_agent_run_flow_run::Migration),
            Box::new(m20261223_000286_agent_run_scope::Migration),
            Box::new(m20261223_000287_branches::Migration),
            Box::new(m20261224_000288_scenario_days::Migration),
            Box::new(m20261224_000289_flow_trials::Migration),
            Box::new(m20261224_000290_scenario_routing::Migration),
            Box::new(m20261225_000291_kit_installs::Migration),
            Box::new(m20261226_000292_tour_link_sealed::Migration),
            Box::new(m20261226_000293_dataset_append_items::Migration),
            Box::new(m20261226_000294_kit_install_binds::Migration),
            Box::new(m20261228_000295_scim_directory::Migration),
            Box::new(m20261228_000296_scim_groups::Migration),
            Box::new(m20261228_000297_audit_export::Migration),
            Box::new(m20261228_000298_assistant_launches::Migration),
            Box::new(m20261229_000299_kit_taps::Migration),
            Box::new(m20261229_000300_agent_run_actions::Migration),
            Box::new(m20261230_000301_pipeline_streams::Migration),
            Box::new(m20261231_000302_stations::Migration),
            Box::new(m20270101_000303_pipeline_luau_call::Migration),
            Box::new(m20270102_000304_sqlserver_connectors::Migration),
            Box::new(m20270102_000305_clickhouse_connectors::Migration),
            Box::new(m20270102_000306_mongodb_connectors::Migration),
            Box::new(m20270102_000307_trino_connectors::Migration),
            Box::new(m20270102_000308_elasticsearch_connectors::Migration),
        ]
    }
}
