use super::*;

/// Canonical list of the kinds offered for adding (mockup order).
pub(crate) const PALETTE_KINDS: [PaletteKind; 67] = [
    PaletteKind::Inject,
    PaletteKind::ControlSource,
    PaletteKind::ActionTrigger,
    PaletteKind::DatasetTrigger,
    PaletteKind::TableConsumer,
    PaletteKind::PipelineTrigger,
    PaletteKind::OntologyTrigger,
    PaletteKind::AgentRunFinished,
    PaletteKind::ApiIn,
    PaletteKind::MailReceived,
    PaletteKind::Weather,
    PaletteKind::Value,
    PaletteKind::DeviceRead,
    PaletteKind::DeviceWrite,
    PaletteKind::Calc,
    PaletteKind::Metric,
    PaletteKind::CoolProp,
    PaletteKind::Display,
    PaletteKind::RegTtHeat,
    PaletteKind::RegTtCool,
    PaletteKind::RegPid,
    PaletteKind::PnexNotify,
    PaletteKind::MailSend,
    PaletteKind::AgentRun,
    PaletteKind::PipelineAsk,
    PaletteKind::NamedRequest,
    PaletteKind::OutpostRead,
    PaletteKind::ApiOut,
    PaletteKind::Function,
    PaletteKind::JsonSplit,
    PaletteKind::JsonMerge,
    PaletteKind::CameraSource,
    PaletteKind::MediaSource,
    PaletteKind::TopicClassify,
    PaletteKind::VideoRecord,
    PaletteKind::VisionDetect,
    PaletteKind::VisionTrack,
    PaletteKind::VisionZone,
    PaletteKind::VisionCaption,
    PaletteKind::MediaFuse,
    PaletteKind::LlmText,
    PaletteKind::TextDecide,
    PaletteKind::RangeUpsert,
    PaletteKind::OntologyQuery,
    PaletteKind::OntologyAggregate,
    PaletteKind::OutboxRead,
    PaletteKind::OutboxAck,
    PaletteKind::ObjectUpsert,
    PaletteKind::LinkUpsert,
    PaletteKind::IdentityMatch,
    PaletteKind::CaseDetection,
    PaletteKind::CheckRecord,
    PaletteKind::WebSearch,
    PaletteKind::OrgResolve,
    PaletteKind::GeoGeocode,
    PaletteKind::WebVisit,
    PaletteKind::SiteCrawl,
    PaletteKind::PageWrite,
    PaletteKind::PagePdf,
    PaletteKind::DocumentText,
    PaletteKind::SheetWrite,
    PaletteKind::EventLog,
    PaletteKind::MemoryWrite,
    PaletteKind::MemoryRead,
    PaletteKind::Anomaly,
    PaletteKind::Forecast,
    PaletteKind::Debug,
];

/// Stable key of a kind — palette pick key (plain data, never an
/// array index).
pub(crate) fn kind_key(kind: PaletteKind) -> &'static str {
    match kind {
        PaletteKind::Inject => "inject",
        PaletteKind::Value => "value",
        PaletteKind::DeviceRead => "device-read",
        PaletteKind::DeviceWrite => "device-write",
        PaletteKind::Calc => "calc",
        PaletteKind::Metric => "metric",
        PaletteKind::CoolProp => "coolprop",
        PaletteKind::Display => "display",
        PaletteKind::RegTtHeat => "reg-tt-heat",
        PaletteKind::RegTtCool => "reg-tt-cool",
        PaletteKind::RegPid => "reg-pid",
        PaletteKind::PnexNotify => "notify",
        PaletteKind::MailSend => "mail-send",
        PaletteKind::NamedRequest => "named-request",
        PaletteKind::OutpostRead => "outpost-read",
        PaletteKind::Function => "function",
        PaletteKind::JsonSplit => "json-split",
        PaletteKind::JsonMerge => "json-merge",
        PaletteKind::CameraSource => "camera-source",
        PaletteKind::MediaSource => "media-source",
        PaletteKind::TopicClassify => "topic-classify",
        PaletteKind::RangeUpsert => "range-upsert",
        PaletteKind::VideoRecord => "video-record",
        PaletteKind::VisionDetect => "vision-detect",
        PaletteKind::VisionTrack => "vision-track",
        PaletteKind::VisionZone => "vision-zone",
        PaletteKind::VisionCaption => "vision-caption",
        PaletteKind::MediaFuse => "media-fuse",
        PaletteKind::LlmText => "llm-text",
        PaletteKind::PageWrite => "page-write",
        PaletteKind::PagePdf => "page-pdf",
        PaletteKind::DocumentText => "document-text",
        PaletteKind::SheetWrite => "sheet-write",
        PaletteKind::TextDecide => "text-decide",
        PaletteKind::EventLog => "event-log",
        PaletteKind::MemoryWrite => "memory-write",
        PaletteKind::MemoryRead => "memory-read",
        PaletteKind::ControlSource => "control-source",
        PaletteKind::ActionTrigger => "action-trigger",
        PaletteKind::DatasetTrigger => "dataset-trigger",
        PaletteKind::TableConsumer => "table-consumer",
        PaletteKind::PipelineTrigger => "pipeline-trigger",
        PaletteKind::OntologyTrigger => "ontology-trigger",
        PaletteKind::AgentRun => "agent-run",
        PaletteKind::PipelineAsk => "pipeline-ask",
        PaletteKind::AgentRunFinished => "agent-run-finished",
        PaletteKind::ApiIn => "api-in",
        PaletteKind::ApiOut => "api-out",
        PaletteKind::MailReceived => "mail-received",
        PaletteKind::OntologyQuery => "ontology-query",
        PaletteKind::OntologyAggregate => "ontology-aggregate",
        PaletteKind::OutboxRead => "outbox-read",
        PaletteKind::OutboxAck => "outbox-ack",
        PaletteKind::ObjectUpsert => "object-upsert",
        PaletteKind::LinkUpsert => "link-upsert",
        PaletteKind::IdentityMatch => "identity-match",
        PaletteKind::CaseDetection => "case-detection",
        PaletteKind::CheckRecord => "check-record",
        PaletteKind::WebSearch => "web-search",
        PaletteKind::OrgResolve => "org-resolve",
        PaletteKind::GeoGeocode => "geo-geocode",
        PaletteKind::WebVisit => "web-visit",
        PaletteKind::SiteCrawl => "site-crawl",
        PaletteKind::Weather => "weather",
        PaletteKind::Anomaly => "anomaly",
        PaletteKind::Forecast => "forecast",
        PaletteKind::Debug => "debug",
    }
}

/// Kind from the pick key — inverse of `kind_key` (a simple find on the
/// canonical list: impossible to desynchronise the two).
pub(crate) fn kind_from_key(key: &str) -> Option<PaletteKind> {
    PALETTE_KINDS
        .iter()
        .find(|kind| kind_key(**kind) == key)
        .copied()
}

/// Icon + tile of a kind (palette, inspector header, canvas): the icon is the
/// kind's own, the tile takes the tone of its family (D1111).
pub(crate) fn kind_icon(kind: PaletteKind) -> (PaletteIcon, &'static str) {
    (kind_glyph(kind), kind_family(kind).tile_class())
}

/// Family of a kind, from its palette category (D109, D1111).
pub(crate) fn kind_family(kind: PaletteKind) -> Family {
    match kind_category(kind) {
        PaletteCategory::Triggers => Family::Source,
        PaletteCategory::Data | PaletteCategory::Code | PaletteCategory::Control => {
            Family::Transform
        }
        PaletteCategory::Ai => Family::Ai,
        PaletteCategory::Storage | PaletteCategory::Ontology | PaletteCategory::Ingestion => {
            Family::Data
        }
        PaletteCategory::Devices | PaletteCategory::Integrations => Family::Action,
        PaletteCategory::Debug => Family::Display,
    }
}

fn kind_glyph(kind: PaletteKind) -> PaletteIcon {
    match kind {
        PaletteKind::Inject => PaletteIcon::Activity,
        PaletteKind::Value => PaletteIcon::Hash,
        PaletteKind::DeviceRead => PaletteIcon::Cpu,
        PaletteKind::DeviceWrite => PaletteIcon::Cpu,
        PaletteKind::Calc => PaletteIcon::Calculator,
        PaletteKind::Metric => PaletteIcon::LineChart,
        PaletteKind::CoolProp => PaletteIcon::Thermometer,
        PaletteKind::Display => PaletteIcon::Eye,
        PaletteKind::RegTtHeat => PaletteIcon::Thermometer,
        PaletteKind::RegTtCool => PaletteIcon::Snowflake,
        PaletteKind::RegPid => PaletteIcon::Gauge,
        PaletteKind::PnexNotify => PaletteIcon::Bell,
        PaletteKind::MailSend => PaletteIcon::Mail,
        PaletteKind::NamedRequest | PaletteKind::OutpostRead => PaletteIcon::Globe,
        PaletteKind::Function => PaletteIcon::Braces,
        PaletteKind::JsonSplit => PaletteIcon::Layers,
        PaletteKind::JsonMerge => PaletteIcon::Layers,
        PaletteKind::CameraSource => PaletteIcon::Camera,
        PaletteKind::MediaSource => PaletteIcon::Activity,
        PaletteKind::TopicClassify => PaletteIcon::Layers,
        PaletteKind::RangeUpsert => PaletteIcon::History,
        PaletteKind::VideoRecord => PaletteIcon::Video,
        PaletteKind::VisionDetect => PaletteIcon::Eye,
        PaletteKind::VisionTrack => PaletteIcon::Activity,
        PaletteKind::VisionZone => PaletteIcon::Layers,
        PaletteKind::VisionCaption => PaletteIcon::Eye,
        PaletteKind::MediaFuse => PaletteIcon::Braces,
        PaletteKind::LlmText => PaletteIcon::Sparkles,
        PaletteKind::PageWrite => PaletteIcon::FileText,
        PaletteKind::PagePdf => PaletteIcon::FileText,
        PaletteKind::DocumentText => PaletteIcon::FileText,
        PaletteKind::SheetWrite => PaletteIcon::Database,
        PaletteKind::TextDecide => PaletteIcon::Sparkles,
        PaletteKind::EventLog => PaletteIcon::History,
        PaletteKind::MemoryWrite => PaletteIcon::Database,
        PaletteKind::MemoryRead => PaletteIcon::Database,
        PaletteKind::ControlSource => PaletteIcon::SlidersHorizontal,
        PaletteKind::ActionTrigger => PaletteIcon::Zap,
        PaletteKind::DatasetTrigger => PaletteIcon::Zap,
        PaletteKind::TableConsumer => PaletteIcon::Zap,
        PaletteKind::PipelineTrigger => PaletteIcon::Workflow,
        PaletteKind::OntologyTrigger => PaletteIcon::Zap,
        PaletteKind::AgentRun => PaletteIcon::Sparkles,
        PaletteKind::PipelineAsk => PaletteIcon::Workflow,
        PaletteKind::AgentRunFinished | PaletteKind::ApiIn => PaletteIcon::Zap,
        PaletteKind::ApiOut => PaletteIcon::Globe,
        PaletteKind::MailReceived => PaletteIcon::Mail,
        PaletteKind::OntologyQuery => PaletteIcon::Database,
        PaletteKind::OntologyAggregate => PaletteIcon::Gauge,
        PaletteKind::OutboxRead => PaletteIcon::Database,
        PaletteKind::OutboxAck => PaletteIcon::Database,
        PaletteKind::ObjectUpsert => PaletteIcon::Database,
        PaletteKind::LinkUpsert => PaletteIcon::Layers,
        PaletteKind::IdentityMatch => PaletteIcon::Search,
        PaletteKind::CaseDetection => PaletteIcon::Search,
        PaletteKind::CheckRecord => PaletteIcon::CheckCircle,
        PaletteKind::WebSearch => PaletteIcon::Search,
        PaletteKind::OrgResolve => PaletteIcon::Building,
        PaletteKind::GeoGeocode => PaletteIcon::Globe,
        PaletteKind::WebVisit => PaletteIcon::Eye,
        PaletteKind::SiteCrawl => PaletteIcon::Globe,
        PaletteKind::Weather => PaletteIcon::Home("home-partly-cloudy"),
        PaletteKind::Anomaly => PaletteIcon::Activity,
        PaletteKind::Forecast => PaletteIcon::Spline,
        PaletteKind::Debug => PaletteIcon::Bug,
    }
}

/// Kind of an existing node (inspector header: icon + label).
pub(crate) fn kind_of(kind: &FlowNodeKind) -> PaletteKind {
    match kind {
        FlowNodeKind::Inject { .. } => PaletteKind::Inject,
        FlowNodeKind::Value { .. } => PaletteKind::Value,
        FlowNodeKind::DeviceRead { .. } => PaletteKind::DeviceRead,
        FlowNodeKind::DeviceWrite { .. } => PaletteKind::DeviceWrite,
        FlowNodeKind::Calc { .. } => PaletteKind::Calc,
        FlowNodeKind::Metric { .. } => PaletteKind::Metric,
        FlowNodeKind::CoolProp { .. } => PaletteKind::CoolProp,
        FlowNodeKind::Display { .. } => PaletteKind::Display,
        FlowNodeKind::RegTtHeat { .. } => PaletteKind::RegTtHeat,
        FlowNodeKind::RegTtCool { .. } => PaletteKind::RegTtCool,
        FlowNodeKind::RegPid { .. } => PaletteKind::RegPid,
        FlowNodeKind::PnexNotify { .. } => PaletteKind::PnexNotify,
        FlowNodeKind::MailSend { .. } => PaletteKind::MailSend,
        FlowNodeKind::NamedRequest { .. } => PaletteKind::NamedRequest,
        FlowNodeKind::OutpostRead { .. } => PaletteKind::OutpostRead,
        FlowNodeKind::PnexFunction { .. } => PaletteKind::Function,
        FlowNodeKind::JsonSplit { .. } => PaletteKind::JsonSplit,
        FlowNodeKind::JsonMerge { .. } => PaletteKind::JsonMerge,
        FlowNodeKind::CameraSource { .. } => PaletteKind::CameraSource,
        FlowNodeKind::MediaSource { .. } => PaletteKind::MediaSource,
        FlowNodeKind::TopicClassify { .. } => PaletteKind::TopicClassify,
        FlowNodeKind::RangeUpsert { .. } => PaletteKind::RangeUpsert,
        FlowNodeKind::VideoRecord { .. } => PaletteKind::VideoRecord,
        FlowNodeKind::VisionDetect { .. } => PaletteKind::VisionDetect,
        FlowNodeKind::VisionTrack { .. } => PaletteKind::VisionTrack,
        FlowNodeKind::VisionZone { .. } => PaletteKind::VisionZone,
        FlowNodeKind::VisionCaption { .. } => PaletteKind::VisionCaption,
        FlowNodeKind::MediaFuse { .. } => PaletteKind::MediaFuse,
        FlowNodeKind::LlmText { .. } => PaletteKind::LlmText,
        FlowNodeKind::PageWrite { .. } => PaletteKind::PageWrite,
        FlowNodeKind::PagePdf { .. } => PaletteKind::PagePdf,
        FlowNodeKind::DocumentText { .. } => PaletteKind::DocumentText,
        FlowNodeKind::SheetWrite { .. } => PaletteKind::SheetWrite,
        FlowNodeKind::TextDecide { .. } => PaletteKind::TextDecide,
        FlowNodeKind::EventLog { .. } => PaletteKind::EventLog,
        FlowNodeKind::MemoryWrite { .. } => PaletteKind::MemoryWrite,
        FlowNodeKind::MemoryRead { .. } => PaletteKind::MemoryRead,
        FlowNodeKind::ControlSource { .. } => PaletteKind::ControlSource,
        FlowNodeKind::ActionTrigger { .. } => PaletteKind::ActionTrigger,
        FlowNodeKind::DatasetTrigger { .. } => PaletteKind::DatasetTrigger,
        FlowNodeKind::TableConsumer { .. } => PaletteKind::TableConsumer,
        FlowNodeKind::PipelineTrigger { .. } => PaletteKind::PipelineTrigger,
        FlowNodeKind::OntologyTrigger { .. } => PaletteKind::OntologyTrigger,
        FlowNodeKind::AgentRun { .. } => PaletteKind::AgentRun,
        FlowNodeKind::PipelineAsk { .. } => PaletteKind::PipelineAsk,
        FlowNodeKind::AgentRunFinished { .. } => PaletteKind::AgentRunFinished,
        FlowNodeKind::ApiIn { .. } => PaletteKind::ApiIn,
        FlowNodeKind::ApiOut { .. } => PaletteKind::ApiOut,
        FlowNodeKind::MailReceived { .. } => PaletteKind::MailReceived,
        FlowNodeKind::OntologyQuery { .. } => PaletteKind::OntologyQuery,
        FlowNodeKind::OntologyAggregate { .. } => PaletteKind::OntologyAggregate,
        FlowNodeKind::OntologyOutboxRead { .. } => PaletteKind::OutboxRead,
        FlowNodeKind::OntologyOutboxAck { .. } => PaletteKind::OutboxAck,
        FlowNodeKind::ObjectUpsert { .. } => PaletteKind::ObjectUpsert,
        FlowNodeKind::LinkUpsert { .. } => PaletteKind::LinkUpsert,
        FlowNodeKind::IdentityMatch { .. } => PaletteKind::IdentityMatch,
        FlowNodeKind::CaseDetection { .. } => PaletteKind::CaseDetection,
        FlowNodeKind::CheckRecord { .. } => PaletteKind::CheckRecord,
        FlowNodeKind::WebSearch { .. } => PaletteKind::WebSearch,
        FlowNodeKind::OrgResolve { .. } => PaletteKind::OrgResolve,
        FlowNodeKind::GeoGeocode { .. } => PaletteKind::GeoGeocode,
        FlowNodeKind::WebVisit { .. } => PaletteKind::WebVisit,
        FlowNodeKind::SiteCrawl { .. } => PaletteKind::SiteCrawl,
        FlowNodeKind::Weather { .. } => PaletteKind::Weather,
        FlowNodeKind::Anomaly { .. } => PaletteKind::Anomaly,
        FlowNodeKind::Forecast { .. } => PaletteKind::Forecast,
        FlowNodeKind::Debug { .. } => PaletteKind::Debug,
    }
}

/// Palette sections (D109) — one category per kind, flat data.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PaletteCategory {
    Triggers,
    Devices,
    Control,
    Data,
    Code,
    Storage,
    Ontology,
    Ingestion,
    Ai,
    Integrations,
    Debug,
}

/// Section order in the palette: the path of a flow (source → processing →
/// output), debug last.
pub(crate) const PALETTE_CATEGORIES: [PaletteCategory; 11] = [
    PaletteCategory::Triggers,
    PaletteCategory::Devices,
    PaletteCategory::Control,
    PaletteCategory::Data,
    PaletteCategory::Code,
    PaletteCategory::Storage,
    PaletteCategory::Ontology,
    PaletteCategory::Ingestion,
    PaletteCategory::Ai,
    PaletteCategory::Integrations,
    PaletteCategory::Debug,
];

/// Category of a kind — exhaustive match, so a new kind cannot be added
/// without picking its section.
pub(crate) fn kind_category(kind: PaletteKind) -> PaletteCategory {
    match kind {
        PaletteKind::Inject
        | PaletteKind::ControlSource
        | PaletteKind::ActionTrigger
        | PaletteKind::DatasetTrigger
        | PaletteKind::TableConsumer
        | PaletteKind::PipelineTrigger
        | PaletteKind::OntologyTrigger
        | PaletteKind::AgentRunFinished
        | PaletteKind::ApiIn
        | PaletteKind::MailReceived
        | PaletteKind::CameraSource
        | PaletteKind::MediaSource
        | PaletteKind::Weather => PaletteCategory::Triggers,
        PaletteKind::DeviceRead | PaletteKind::DeviceWrite => PaletteCategory::Devices,
        PaletteKind::RegTtHeat | PaletteKind::RegTtCool | PaletteKind::RegPid => {
            PaletteCategory::Control
        }
        PaletteKind::Value
        | PaletteKind::Calc
        | PaletteKind::JsonSplit
        | PaletteKind::JsonMerge
        | PaletteKind::TopicClassify
        | PaletteKind::CoolProp => PaletteCategory::Data,
        PaletteKind::Function => PaletteCategory::Code,
        PaletteKind::Metric
        | PaletteKind::MemoryWrite
        | PaletteKind::MemoryRead
        | PaletteKind::VideoRecord
        | PaletteKind::RangeUpsert
        | PaletteKind::PageWrite
        | PaletteKind::PagePdf
        | PaletteKind::DocumentText
        | PaletteKind::SheetWrite
        | PaletteKind::EventLog => PaletteCategory::Storage,
        PaletteKind::OntologyQuery
        | PaletteKind::OntologyAggregate
        | PaletteKind::OutboxRead
        | PaletteKind::OutboxAck
        | PaletteKind::ObjectUpsert
        | PaletteKind::LinkUpsert
        | PaletteKind::IdentityMatch
        | PaletteKind::CaseDetection
        | PaletteKind::CheckRecord => PaletteCategory::Ontology,
        PaletteKind::WebSearch
        | PaletteKind::OrgResolve
        | PaletteKind::GeoGeocode
        | PaletteKind::WebVisit
        | PaletteKind::SiteCrawl => PaletteCategory::Ingestion,
        PaletteKind::VisionDetect
        | PaletteKind::VisionTrack
        | PaletteKind::VisionZone
        | PaletteKind::VisionCaption
        | PaletteKind::MediaFuse
        | PaletteKind::LlmText
        | PaletteKind::TextDecide
        | PaletteKind::Anomaly
        | PaletteKind::Forecast => PaletteCategory::Ai,
        PaletteKind::PnexNotify
        | PaletteKind::MailSend
        | PaletteKind::AgentRun
        | PaletteKind::PipelineAsk
        | PaletteKind::NamedRequest
        | PaletteKind::OutpostRead
        | PaletteKind::ApiOut => PaletteCategory::Integrations,
        // Display is an inline probe, not a device node (O49).
        PaletteKind::Debug | PaletteKind::Display => PaletteCategory::Debug,
    }
}

/// Section header of a category (literal keys required by `t!`).
pub(crate) fn category_label(category: PaletteCategory) -> String {
    match category {
        PaletteCategory::Triggers => t!("flows-category-triggers").to_string(),
        PaletteCategory::Devices => t!("flows-category-devices").to_string(),
        PaletteCategory::Control => t!("flows-category-control").to_string(),
        PaletteCategory::Data => t!("flows-category-data").to_string(),
        PaletteCategory::Code => t!("flows-category-code").to_string(),
        PaletteCategory::Storage => t!("flows-category-storage").to_string(),
        PaletteCategory::Ontology => t!("flows-category-ontology").to_string(),
        PaletteCategory::Ingestion => t!("flows-category-ingestion").to_string(),
        PaletteCategory::Ai => t!("flows-category-ai").to_string(),
        PaletteCategory::Integrations => t!("flows-category-integrations").to_string(),
        PaletteCategory::Debug => t!("flows-category-debug").to_string(),
    }
}

/// Kinds in palette order: grouped by category (section order), canonical
/// order inside each section.
pub(crate) fn ordered_kinds() -> Vec<PaletteKind> {
    PALETTE_CATEGORIES
        .iter()
        .flat_map(|category| {
            PALETTE_KINDS
                .iter()
                .copied()
                .filter(move |kind| kind_category(*kind) == *category)
        })
        .collect()
}

/// Shell palette items — i18n labels + icons + descriptions, grouped into
/// category sections (D109).
pub(crate) fn palette_items() -> Vec<PaletteItem> {
    ordered_kinds()
        .into_iter()
        .map(|kind| {
            let (label, help) = kind_labels(kind);
            let (icon, tile) = kind_icon(kind);
            PaletteItem::new(kind_key(kind), label)
                .with_description(help)
                .with_icon(icon, tile)
                .with_group(category_label(kind_category(kind)))
        })
        .collect()
}

/// i18n labels of a kind (literals required for `t!`).
pub(crate) fn kind_labels(kind: PaletteKind) -> (String, String) {
    match kind {
        PaletteKind::Inject => (
            t!("flows-palette-inject").to_string(),
            t!("flows-palette-inject-help").to_string(),
        ),
        PaletteKind::Value => (
            t!("flows-palette-value").to_string(),
            t!("flows-palette-value-help").to_string(),
        ),
        PaletteKind::DeviceRead => (
            t!("flows-palette-device-read").to_string(),
            t!("flows-palette-device-read-help").to_string(),
        ),
        PaletteKind::DeviceWrite => (
            t!("flows-palette-device-write").to_string(),
            t!("flows-palette-device-write-help").to_string(),
        ),
        PaletteKind::Calc => (
            t!("flows-palette-calc").to_string(),
            t!("flows-palette-calc-help").to_string(),
        ),
        PaletteKind::Metric => (
            t!("flows-palette-metric").to_string(),
            t!("flows-palette-metric-help").to_string(),
        ),
        PaletteKind::CoolProp => (
            t!("flows-palette-coolprop").to_string(),
            t!("flows-palette-coolprop-help").to_string(),
        ),
        PaletteKind::Display => (
            t!("flows-palette-display").to_string(),
            t!("flows-palette-display-help").to_string(),
        ),
        PaletteKind::RegTtHeat => (
            t!("flows-palette-reg-tt-heat").to_string(),
            t!("flows-palette-reg-tt-heat-help").to_string(),
        ),
        PaletteKind::RegTtCool => (
            t!("flows-palette-reg-tt-cool").to_string(),
            t!("flows-palette-reg-tt-cool-help").to_string(),
        ),
        PaletteKind::RegPid => (
            t!("flows-palette-reg-pid").to_string(),
            t!("flows-palette-reg-pid-help").to_string(),
        ),
        PaletteKind::PnexNotify => (
            t!("flows-palette-notify").to_string(),
            t!("flows-palette-notify-help").to_string(),
        ),
        PaletteKind::NamedRequest => (
            t!("flows-palette-named-request").to_string(),
            t!("flows-palette-named-request-help").to_string(),
        ),
        PaletteKind::OutpostRead => (
            t!("flows-palette-outpost-read").to_string(),
            t!("flows-palette-outpost-read-help").to_string(),
        ),
        PaletteKind::Function => (
            t!("flows-palette-function").to_string(),
            t!("flows-palette-function-help").to_string(),
        ),
        PaletteKind::JsonSplit => (
            t!("flows-palette-json-split").to_string(),
            t!("flows-palette-json-split-help").to_string(),
        ),
        PaletteKind::JsonMerge => (
            t!("flows-palette-json-merge").to_string(),
            t!("flows-palette-json-merge-help").to_string(),
        ),
        PaletteKind::CameraSource => (
            t!("flows-palette-camera-source").to_string(),
            t!("flows-palette-camera-source-help").to_string(),
        ),
        PaletteKind::VideoRecord => (
            t!("flows-palette-video-record").to_string(),
            t!("flows-palette-video-record-help").to_string(),
        ),
        PaletteKind::VisionDetect => (
            t!("flows-palette-vision-detect").to_string(),
            t!("flows-palette-vision-detect-help").to_string(),
        ),
        PaletteKind::VisionTrack => (
            t!("flows-palette-vision-track").to_string(),
            t!("flows-palette-vision-track-help").to_string(),
        ),
        PaletteKind::VisionZone => (
            t!("flows-palette-vision-zone").to_string(),
            t!("flows-palette-vision-zone-help").to_string(),
        ),
        PaletteKind::VisionCaption => (
            t!("flows-palette-vision-caption").to_string(),
            t!("flows-palette-vision-caption-help").to_string(),
        ),
        PaletteKind::MediaFuse => (
            t!("flows-palette-media-fuse").to_string(),
            t!("flows-palette-media-fuse-help").to_string(),
        ),
        PaletteKind::LlmText => (
            t!("flows-palette-llm-text").to_string(),
            t!("flows-palette-llm-text-help").to_string(),
        ),
        PaletteKind::PageWrite => (
            t!("flows-palette-page-write").to_string(),
            t!("flows-palette-page-write-help").to_string(),
        ),
        PaletteKind::PagePdf => (
            t!("flows-palette-page-pdf").to_string(),
            t!("flows-palette-page-pdf-help").to_string(),
        ),
        PaletteKind::TextDecide => (
            t!("flows-palette-text-decide").to_string(),
            t!("flows-palette-text-decide-help").to_string(),
        ),
        PaletteKind::EventLog => (
            t!("flows-palette-event-log").to_string(),
            t!("flows-palette-event-log-help").to_string(),
        ),
        PaletteKind::MemoryWrite => (
            t!("flows-palette-memory-write").to_string(),
            t!("flows-palette-memory-write-help").to_string(),
        ),
        PaletteKind::MemoryRead => (
            t!("flows-palette-memory-read").to_string(),
            t!("flows-palette-memory-read-help").to_string(),
        ),
        PaletteKind::ControlSource => (
            t!("flows-palette-control-source").to_string(),
            t!("flows-palette-control-source-help").to_string(),
        ),
        PaletteKind::ActionTrigger => (
            t!("flows-palette-action-trigger").to_string(),
            t!("flows-palette-action-trigger-help").to_string(),
        ),
        PaletteKind::DatasetTrigger => (
            t!("flows-palette-dataset-trigger").to_string(),
            t!("flows-palette-dataset-trigger-help").to_string(),
        ),
        PaletteKind::TableConsumer => (
            t!("flows-palette-table-consumer").to_string(),
            t!("flows-palette-table-consumer-help").to_string(),
        ),
        PaletteKind::PipelineTrigger => (
            t!("flows-palette-pipeline-trigger").to_string(),
            t!("flows-palette-pipeline-trigger-help").to_string(),
        ),
        PaletteKind::OntologyTrigger => (
            t!("flows-palette-ontology-trigger").to_string(),
            t!("flows-palette-ontology-trigger-help").to_string(),
        ),
        PaletteKind::PipelineAsk => (
            t!("flows-palette-pipeline-ask").to_string(),
            t!("flows-palette-pipeline-ask-help").to_string(),
        ),
        PaletteKind::AgentRun => (
            t!("flows-palette-agent-run").to_string(),
            t!("flows-palette-agent-run-help").to_string(),
        ),
        PaletteKind::AgentRunFinished => (
            t!("flows-palette-agent-run-finished").to_string(),
            t!("flows-palette-agent-run-finished-help").to_string(),
        ),
        PaletteKind::ApiIn => (
            t!("flows-palette-api-in").to_string(),
            t!("flows-palette-api-in-help").to_string(),
        ),
        PaletteKind::ApiOut => (
            t!("flows-palette-api-out").to_string(),
            t!("flows-palette-api-out-help").to_string(),
        ),
        PaletteKind::MailReceived => (
            t!("flows-palette-mail-received").to_string(),
            t!("flows-palette-mail-received-help").to_string(),
        ),
        PaletteKind::MailSend => (
            t!("flows-palette-mail-send").to_string(),
            t!("flows-palette-mail-send-help").to_string(),
        ),
        PaletteKind::OntologyQuery => (
            t!("flows-palette-ontology-query").to_string(),
            t!("flows-palette-ontology-query-help").to_string(),
        ),
        PaletteKind::OntologyAggregate => (
            t!("flows-palette-ontology-aggregate").to_string(),
            t!("flows-palette-ontology-aggregate-help").to_string(),
        ),
        PaletteKind::OutboxRead => (
            t!("flows-palette-outbox-read").to_string(),
            t!("flows-palette-outbox-read-help").to_string(),
        ),
        PaletteKind::OutboxAck => (
            t!("flows-palette-outbox-ack").to_string(),
            t!("flows-palette-outbox-ack-help").to_string(),
        ),
        PaletteKind::ObjectUpsert => (
            t!("flows-palette-object-upsert").to_string(),
            t!("flows-palette-object-upsert-help").to_string(),
        ),
        PaletteKind::LinkUpsert => (
            t!("flows-palette-link-upsert").to_string(),
            t!("flows-palette-link-upsert-help").to_string(),
        ),
        PaletteKind::CaseDetection => (
            t!("flows-palette-case-detection").to_string(),
            t!("flows-palette-case-detection-help").to_string(),
        ),
        PaletteKind::IdentityMatch => (
            t!("flows-palette-identity-match").to_string(),
            t!("flows-palette-identity-match-help").to_string(),
        ),
        PaletteKind::CheckRecord => (
            t!("flows-palette-check-record").to_string(),
            t!("flows-palette-check-record-help").to_string(),
        ),
        PaletteKind::DocumentText => (
            t!("flows-palette-document-text").to_string(),
            t!("flows-palette-document-text-help").to_string(),
        ),
        PaletteKind::SheetWrite => (
            t!("flows-palette-sheet-write").to_string(),
            t!("flows-palette-sheet-write-help").to_string(),
        ),
        PaletteKind::WebSearch => (
            t!("flows-palette-web-search").to_string(),
            t!("flows-palette-web-search-help").to_string(),
        ),
        PaletteKind::OrgResolve => (
            t!("flows-palette-org-resolve").to_string(),
            t!("flows-palette-org-resolve-help").to_string(),
        ),
        PaletteKind::GeoGeocode => (
            t!("flows-palette-geo-geocode").to_string(),
            t!("flows-palette-geo-geocode-help").to_string(),
        ),
        PaletteKind::WebVisit => (
            t!("flows-palette-web-visit").to_string(),
            t!("flows-palette-web-visit-help").to_string(),
        ),
        PaletteKind::SiteCrawl => (
            t!("flows-palette-site-crawl").to_string(),
            t!("flows-palette-site-crawl-help").to_string(),
        ),
        PaletteKind::MediaSource => (
            t!("flows-palette-media-source").to_string(),
            t!("flows-palette-media-source-help").to_string(),
        ),
        PaletteKind::TopicClassify => (
            t!("flows-palette-topic-classify").to_string(),
            t!("flows-palette-topic-classify-help").to_string(),
        ),
        PaletteKind::RangeUpsert => (
            t!("flows-palette-range-upsert").to_string(),
            t!("flows-palette-range-upsert-help").to_string(),
        ),
        PaletteKind::Weather => (
            t!("flows-palette-weather").to_string(),
            t!("flows-palette-weather-help").to_string(),
        ),
        PaletteKind::Anomaly => (
            t!("flows-palette-anomaly").to_string(),
            t!("flows-palette-anomaly-help").to_string(),
        ),
        PaletteKind::Forecast => (
            t!("flows-palette-forecast").to_string(),
            t!("flows-palette-forecast-help").to_string(),
        ),
        PaletteKind::Debug => (
            t!("flows-palette-debug").to_string(),
            t!("flows-palette-debug-help").to_string(),
        ),
    }
}

/// Adds a node of the kind at the visible centre of the canvas and selects it.
pub(crate) fn add_node_to_canvas(mut cx: EditorCx, kind: PaletteKind) {
    let Some(rect) = geometry::canvas_rect() else {
        return;
    };
    let pan = cx.pan.cloned();
    let zoom = cx.zoom.cloned();
    let center = geometry::to_graph(
        (rect.0 + rect.2 / 2.0, rect.1 + rect.3 / 2.0),
        rect,
        pan,
        zoom,
    );
    let id = state::next_node_id(&cx.graph.peek().clone());
    let new_id = id.clone();
    cx.update_graph(move |graph| {
        let node = state::make_node(&new_id, kind, geometry::cascade_origin(graph, center));
        graph.nodes.push(node);
    });
    cx.selected_node.set(Some(id));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_kinds_lists_every_kind_once() {
        let ordered = ordered_kinds();
        assert_eq!(ordered.len(), PALETTE_KINDS.len());
        for kind in PALETTE_KINDS {
            assert_eq!(
                ordered.iter().filter(|k| **k == kind).count(),
                1,
                "{kind:?}"
            );
        }
    }

    #[test]
    fn ordered_kinds_follow_category_order() {
        let ranks: Vec<usize> = ordered_kinds()
            .into_iter()
            .map(|kind| {
                PALETTE_CATEGORIES
                    .iter()
                    .position(|c| *c == kind_category(kind))
                    .expect("category listed in PALETTE_CATEGORIES")
            })
            .collect();
        assert!(ranks.windows(2).all(|w| w[0] <= w[1]), "{ranks:?}");
    }

    #[test]
    fn every_category_has_at_least_one_kind() {
        for category in PALETTE_CATEGORIES {
            assert!(
                PALETTE_KINDS.iter().any(|k| kind_category(*k) == category),
                "{category:?}"
            );
        }
    }
}
