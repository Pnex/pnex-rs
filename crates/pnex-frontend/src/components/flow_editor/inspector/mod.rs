//! Configuration inspector of the selected node — one component per kind.
//!
//! Remounted by `key` on every selection change: the fields start again
//! from the node config, clean local state (devices' `MetadataEditor`
//! pattern: local text + invalid flag for JSON).

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::{
    CalcConfig, CameraSourceConfig, CoolPropConfig, DebugConfig, DeviceReadConfig,
    DeviceWriteConfig, FlowNode, FlowNodeKind, FunctionNodeConfig, InjectConfig, JsonMergeConfig,
    JsonSplitConfig, MetricConfig, NotifyNodeConfig, RegPidConfig, RegTtConfig, SafeState,
    ValueConfig, VideoRecordConfig,
};

use super::{geometry, state, EditorCx};
use crate::api;
use crate::components::code_highlight::JsonEditor;
use crate::components::confirm::ConfirmDialog;

#[component]
pub(crate) fn InspectorBody(mut cx: EditorCx, can_write: bool, flow_id: i64) -> Element {
    let Some(node_id) = cx.selected_node.cloned() else {
        return rsx! {};
    };
    let graph = cx.graph.cloned();
    let Some(node) = graph.nodes.iter().find(|n| n.id == node_id).cloned() else {
        return rsx! {};
    };

    // Node violations — messages resolved at render via machine code
    // (`err-<kebab>`), verbatim fallback for unknown codes.
    let node_violations = cx.violations_of(&node_id);
    let mut confirm_delete = use_signal(|| false);

    rsx! {
        div { class: "space-y-3",
            label { class: "block",
                span { class: FIELD_LABEL, {t!("flows-node-name")} }
                input {
                    class: "w-full px-2 py-1.5 border border-gray-300 rounded-lg text-sm disabled:bg-gray-50 disabled:text-gray-400",
                    r#type: "text",
                    value: "{node.name.clone().unwrap_or_default()}",
                    disabled: !can_write,
                    oninput: move |event| patch_selected(
                        &mut cx,
                        move |node: &mut FlowNode| {
                            let value = event.value();
                            node.name = if value.trim().is_empty() { None } else { Some(value) };
                        },
                    ),
                }
            }
            {kind_form(&node, cx, can_write, flow_id)}
            {llm_usage_of(&node, flow_id)}

            if !node_violations.is_empty() {
                div { class: "rounded-lg bg-red-50 border border-red-200 p-2 space-y-1",
                    for violation in node_violations {
                        p { class: "text-xs text-red-700",
                            {crate::api::error_i18n::localize_violation(&violation)}
                        }
                    }
                }
            }

            if can_write {
                button {
                    class: "{BTN_DANGER} w-full",
                    onclick: move |_| confirm_delete.set(true),
                    {t!("flows-node-delete")}
                }
            }

            if confirm_delete() {
                ConfirmDialog {
                    title: t!("flows-node-delete"),
                    message: format!("#{}", node.id),
                    confirm_label: t!("flows-node-delete"),
                    on_confirm: move |_| {
                        confirm_delete.set(false);
                        remove_selected(&mut cx);
                        cx.selected_node.set(None);
                    },
                    on_cancel: move |_| confirm_delete.set(false),
                }
            }
        }
    }
}

/// LLM consumption under the form of an LLM node (D1110); nothing else.
fn llm_usage_of(node: &FlowNode, flow_id: i64) -> Element {
    match node.kind {
        FlowNodeKind::LlmText { .. }
        | FlowNodeKind::VisionCaption { .. }
        | FlowNodeKind::MediaFuse { .. } => rsx! {
            crate::components::llm_usage::NodeLlmUsage { flow_id, node_id: node.id.clone() }
        },
        _ => rsx! {},
    }
}

/// Kind-specific form — one component per variant (isolated hooks).
fn kind_form(node: &FlowNode, cx: EditorCx, can_write: bool, flow_id: i64) -> Element {
    match &node.kind {
        FlowNodeKind::Inject { config } => rsx! {
            InjectForm {
                cx,
                initial: config.clone(),
                can_write,
                flow_id,
                node_id: node.id.clone(),
            }
        },
        FlowNodeKind::DeviceRead { config } => rsx! {
            DeviceReadForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::DeviceWrite { config } => rsx! {
            DeviceWriteForm {
                cx,
                initial: config.clone(),
                can_write,
                flow_id,
            }
        },
        FlowNodeKind::Calc { config } => rsx! {
            CalcForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::Value { config } => rsx! {
            ValueForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::Metric { config } => rsx! {
            MetricForm {
                cx,
                initial: config.clone(),
                can_write,
                flow_id,
            }
        },
        FlowNodeKind::CoolProp { config } => rsx! {
            CoolPropForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::PnexNotify { config } => rsx! {
            NotifyForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::NamedRequest { config } => rsx! {
            NamedRequestForm { cx, initial: config.clone(), can_write }
        },
        // Remounted by `key` on every change of function/pinned version:
        // the form starts again from the config (MetadataEditor pattern).
        FlowNodeKind::PnexFunction { config } => rsx! {
            FunctionForm {
                key: "{config.function_id}-{config.version_number}",
                cx,
                initial: config.clone(),
                can_write,
            }
        },
        FlowNodeKind::JsonSplit { config } => rsx! {
            JsonSplitForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::JsonMerge { config } => rsx! {
            JsonMergeForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::CameraSource { config } => rsx! {
            CameraSourceForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::VideoRecord { config } => rsx! {
            VideoRecordForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::VisionDetect { config } => rsx! {
            VisionDetectForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::TextDecide { config } => rsx! {
            TextDecideForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::VisionCaption { config } => rsx! {
            VisionCaptionForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::PagePdf { config } => rsx! {
            PagePdfForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::PageWrite { config } => rsx! {
            PageWriteForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::LlmText { config } => rsx! {
            LlmTextForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::MediaFuse { config } => rsx! {
            MediaFuseForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::VisionTrack { config } => rsx! {
            VisionTrackForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::VisionZone { config } => rsx! {
            VisionZoneForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::EventLog { config } => rsx! {
            EventLogForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::MemoryWrite { config } => rsx! {
            MemoryWriteForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::MemoryRead { config } => rsx! {
            MemoryReadForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::ControlSource { config } => rsx! {
            ControlSourceForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::MailReceived { config } => rsx! {
            MailReceivedForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::OutpostRead { config } => rsx! {
            OutpostReadForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::PipelineAsk { config } => rsx! {
            PipelineAskForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::OntologyTrigger { config } => rsx! {
            OntologyTriggerForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::PipelineTrigger { config } => rsx! {
            PipelineTriggerForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::TableConsumer { config } => rsx! {
            TableConsumerForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::DatasetTrigger { config } => rsx! {
            DatasetTriggerForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::AgentRun { config } => rsx! {
            AgentRunForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::AgentRunFinished { config } => rsx! {
            AgentRunFinishedForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::ApiIn { config } => rsx! {
            ApiInForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::ApiOut { config } => rsx! {
            ApiOutForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::ActionTrigger { config } => rsx! {
            ActionTriggerForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::OntologyQuery { config } => rsx! {
            OntologyQueryForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::OntologyAggregate { config } => rsx! {
            OntologyAggregateForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::OntologyOutboxRead { config } => rsx! {
            OutboxForm {
                cx,
                initial: config.clone(),
                can_write,
                read: true,
            }
        },
        FlowNodeKind::OntologyOutboxAck { config } => rsx! {
            OutboxForm {
                cx,
                initial: config.clone(),
                can_write,
                read: false,
            }
        },
        FlowNodeKind::ObjectUpsert { config } => rsx! {
            ObjectUpsertForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::LinkUpsert { config } => rsx! {
            LinkUpsertForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::CaseDetection { config } => rsx! {
            CaseDetectionForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::IdentityMatch { config } => rsx! {
            IdentityMatchForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::CheckRecord { .. } => rsx! {
            p { class: "text-xs text-gray-500", {t!("flows-check-record-help")} }
        },
        FlowNodeKind::DocumentText { .. } => rsx! {
            p { class: "text-xs text-gray-500", {t!("flows-document-text-help")} }
        },
        FlowNodeKind::GeoGeocode { .. } => rsx! {
            p { class: "text-xs text-gray-500", {t!("flows-geo-geocode-help")} }
        },
        FlowNodeKind::SheetWrite { .. } => rsx! {
            p { class: "text-xs text-gray-500", {t!("flows-sheet-write-help")} }
        },
        FlowNodeKind::WebSearch { config } => rsx! {
            WebSearchForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::MailSend { config } => rsx! {
            MailSendForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::OrgResolve { config } => rsx! {
            OrgResolveForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::WebVisit { config } => rsx! {
            WebVisitForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::SiteCrawl { config } => rsx! {
            SiteCrawlForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::MediaSource { config } => rsx! {
            MediaSourceForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::TopicClassify { config } => rsx! {
            TopicClassifyForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::RangeUpsert { config } => rsx! {
            RangeUpsertForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::Weather { config } => rsx! {
            WeatherForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::Anomaly { config } => rsx! {
            AnomalyForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::Forecast { config } => rsx! {
            ForecastForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::Debug { config } => rsx! {
            DebugForm { cx, initial: config.clone(), can_write }
        },
        FlowNodeKind::Display { .. } => rsx! {
            DisplayForm { can_write }
        },
        FlowNodeKind::RegTtHeat { config } => rsx! {
            RegTtForm {
                cx,
                initial: config.clone(),
                can_write,
                heat: true,
                flow_id,
            }
        },
        FlowNodeKind::RegTtCool { config } => rsx! {
            RegTtForm {
                cx,
                initial: config.clone(),
                can_write,
                heat: false,
                flow_id,
            }
        },
        FlowNodeKind::RegPid { config } => rsx! {
            RegPidForm {
                cx,
                initial: config.clone(),
                can_write,
                flow_id,
            }
        },
    }
}

mod action_trigger;
mod agent_run;
mod api_node;
mod camera_source;
mod control_source;
mod coolprop;
mod dataset_trigger;
mod device;
mod event_log;
mod function;
mod group;
mod table_consumer;
pub(crate) use group::GroupInspector;
mod helpers;
mod inject;
mod json;
mod mail_received;
mod media_source;
mod memory;
mod named_request;
mod notify;
mod ontology;
mod ontology_trigger;
mod org_resolve;
mod outpost_read;
mod page;
mod pipeline_ask;
mod pipeline_trigger;
mod predict;
mod range_upsert;
mod reg;
mod simple;
mod site_crawl;
mod site_recipe;
mod text_decide;
mod topic_classify;
mod value;
mod video_record;
mod vision_ai;
mod vision_detect;
mod vision_track;
mod vision_zone;
mod weather;
mod web_search;
mod web_visit;

use crate::components::ui::BTN_DANGER;
use crate::components::ui::FIELD_LABEL;
use action_trigger::ActionTriggerForm;
use agent_run::{AgentRunFinishedForm, AgentRunForm};
use api_node::{ApiInForm, ApiOutForm};
pub(crate) use api_node::{CallbackKeyModal, CallbackKeyShown};
use camera_source::CameraSourceForm;
use control_source::ControlSourceForm;
use coolprop::CoolPropForm;
use dataset_trigger::DatasetTriggerForm;
use device::{DeviceReadForm, DeviceWriteForm};
use event_log::EventLogForm;
use function::FunctionForm;
use helpers::{patch_selected, remove_selected};
use inject::InjectForm;
use json::{JsonMergeForm, JsonSplitForm};
use mail_received::{MailReceivedForm, MailSendForm};
use media_source::MediaSourceForm;
use memory::{MemoryReadForm, MemoryWriteForm};
use named_request::NamedRequestForm;
use notify::NotifyForm;
use ontology::{
    CaseDetectionForm, IdentityMatchForm, LinkUpsertForm, ObjectUpsertForm, OntologyAggregateForm,
    OntologyQueryForm, OutboxForm,
};
use ontology_trigger::OntologyTriggerForm;
use org_resolve::OrgResolveForm;
use outpost_read::OutpostReadForm;
use page::{PagePdfForm, PageWriteForm};
use pipeline_ask::PipelineAskForm;
use pipeline_trigger::PipelineTriggerForm;
use predict::{AnomalyForm, ForecastForm};
use range_upsert::RangeUpsertForm;
use reg::{RegPidForm, RegTtForm};
use simple::{DebugForm, DisplayForm, MetricForm};
use site_crawl::SiteCrawlForm;
use table_consumer::TableConsumerForm;
use text_decide::TextDecideForm;
use topic_classify::TopicClassifyForm;
use value::{CalcForm, ValueForm};
use video_record::VideoRecordForm;
use vision_ai::{LlmTextForm, MediaFuseForm, VisionCaptionForm};
use vision_detect::VisionDetectForm;
use vision_track::VisionTrackForm;
use vision_zone::VisionZoneForm;
use weather::WeatherForm;
use web_search::WebSearchForm;
use web_visit::WebVisitForm;
