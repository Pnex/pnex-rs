//! SCADA studio "dashboard" documents — typed model of the layout stored
//! as JSONB (`dashboard_versions.layout`, `flow.rs` school: the same
//! structure validates in the browser before save and on the server as 400).
//!
//! D40/D41 specifics (PRD `docs/architecture/viz.md`):
//! - **Free-hand canvas** — **absolute px** coordinates in a
//!   sized canvas (no grid);
//! - **Lines and anchors** (`Wire`) — **purely visual** links
//!   between widgets (process synoptic: flows, *displayed* PID loops)
//!   : zero execution semantics, the ends are anchored to the
//!   middles of the sides and follow the widget when it moves;
//! - window presets shared with the telemetry read (single
//!   source: the `visualization` service and the front read the same list,
//!   `normalize_measurement_name` school — if validation and query
//!   diverged, the PromQL would look for a rejected window).

use serde::{Deserialize, Serialize};

use crate::named_query::{param_violations, NamedParam, ParamKind};
use crate::naming;

/// Widget types of the V1 SCADA kit — **open** enum: a new type
/// is added here without a migration (the `kind` column stays a string).
/// `thermo_chart` = thermodynamic diagram (p-h, T-s, psychrometric)
/// with a live cycle, data via `WidgetOptions.thermo`.
/// `symbol` = process / flowchart symbol (P&ID library), data via
/// `WidgetOptions.symbol`, optionally animated by one source.
pub const VIZ_WIDGET_TYPES: &[&str] = &[
    "gauge",
    "stat",
    "line",
    "indicator",
    "text",
    "thermo_chart",
    "symbol",
    "switch",
    "slider",
    "button",
    "number",
    "select",
    "stepper",
    "command",
    "color",
    "home_card",
    "range_bars",
    "chart",
    "object_table",
    "object_fields",
    "input",
    "object_form",
    "action_button",
];

/// Widgets that read and write the objects of an application: they exist
/// only on its screens (app-builder.md D510, D511), data in
/// `WidgetOptions.app`.
pub const APP_WIDGET_TYPES: &[&str] = &[
    "object_table",
    "object_fields",
    "input",
    "object_form",
    "action_button",
];

/// Per range / per time slice bars widget (D182).
pub const RANGE_BARS: &str = "range_bars";

/// Widget drawing a chart as code (D1184).
pub const CHART: &str = "chart";

/// Control widget types (D125): each drives one org control
/// (`WidgetOptions.control`, provisioned at save when absent, D131) and may
/// show one optional state source.
pub const CONTROL_WIDGET_TYPES: &[&str] = &[
    "switch", "slider", "button", "number", "select", "stepper", "command", "color",
];

/// Max number of sections of a mobile dashboard (D124).
pub const MOBILE_SECTIONS_MAX: usize = 32;

/// Windows offered per widget (key → seconds). Source of truth
/// shared front/back — `services/visualization.rs::WINDOWS` aligns
/// with it. The short windows (5m/15m/30m) serve the gauges' "latest"
/// (configurable lookback).
pub const VIZ_WINDOW_PRESETS: &[(&str, i64)] = &[
    ("5m", 300),
    ("15m", 900),
    ("30m", 1_800),
    ("1h", 3_600),
    ("6h", 21_600),
    ("24h", 86_400),
    // Object series span sensor replacements (ontology D181).
    ("7d", 604_800),
    ("30d", 2_592_000),
];

/// Valid preset key?
pub fn valid_window(key: &str) -> bool {
    VIZ_WINDOW_PRESETS.iter().any(|(k, _)| *k == key)
}

/// Canvas bounds (px) — large enough for a workshop synoptic,
/// bounded enough that a booby-trapped layout does not freeze the render.
pub const CANVAS_MIN: i64 = 400;
pub const CANVAS_MAX: i64 = 8_000;
/// Minimum widget size (px) — below it, an instrument is
/// unreadable and its anchors become unreachable.
pub const WIDGET_MIN: i64 = 40;
const TITLE_MAX: usize = 200;
const TEXT_MAX: usize = 1_000;

/// Layout validation violation (refused with a 400 `dashboard-invalid` or
/// `widget-invalid`, in `errors.violations`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VizViolation {
    /// Offending widget, when the violation is localized.
    pub widget_id: Option<String>,
    /// Machine code (`unknown_widget_type`, `dangling_wire`...).
    pub code: String,
    /// Canonical English message (fallback when the code is not localized).
    pub message: String,
}

impl VizViolation {
    pub fn new(widget_id: Option<&str>, code: &str, message: impl Into<String>) -> Self {
        Self {
            widget_id: widget_id.map(str::to_owned),
            code: code.to_owned(),
            message: message.into(),
        }
    }
}

/// Canvas dimensions.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CanvasSpec {
    pub width: i64,
    pub height: i64,
    /// Canvas background (`#rrggbb`), light by default.
    #[serde(default)]
    pub background: Option<String>,
}

/// Wire end, attached to the middle of one side of a widget.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WireEndpoint {
    pub widget_id: String,
    /// Attachment side.
    pub side: WireSide,
}

/// Attachment sides (middle of the side).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum WireSide {
    Top,
    Bottom,
    Left,
    Right,
}

/// Wire between two widgets: decorative only, no execution semantics
/// (drawn as an orthogonal elbow).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Wire {
    pub id: String,
    pub from: WireEndpoint,
    pub to: WireEndpoint,
}

/// Reference to a telemetry series by role (`source` is a list: a chart
/// may overlay several, a gauge reads `primary`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SourceRef {
    #[serde(default = "default_role")]
    pub role: String,
    pub metric: String,
    pub device_id: String,
    /// Window preset (`VIZ_WINDOW_PRESETS`): the lookback of the latest
    /// value and the range of the chart.
    pub window: String,
    /// Org shared memory value (flow `memory-write` node) instead of a
    /// telemetry series: `metric`/`device_id`/`window` are then ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<crate::memory::MemoryRef>,
    /// Free label selector (D171): with labels, `device_id` may be empty.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub labels: std::collections::BTreeMap<String, String>,
    /// Type dashboard (ontology D187): a `series` property of the object
    /// shown, resolved to its current sensor at read time; `metric` and
    /// `device_id` are then filled by [`bind_object`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_property: Option<String>,
    /// An aggregate of objects instead of a series (viz.md
    /// D583): `metric`, `device_id` and `window` are then ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub objects: Option<crate::ontology::aggregate::ObjectsSource>,
}

impl SourceRef {
    /// Key of this source in the live-values map.
    pub fn series_key(&self) -> String {
        match &self.memory {
            Some(m) => m.series_key(),
            None => crate::telemetry::series_key(&self.metric, &self.device_id, &self.labels),
        }
    }
}

fn default_role() -> String {
    "primary".to_owned()
}

/// Display options per widget type.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WidgetOptions {
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    /// Displayed decimals (0..=6).
    #[serde(default)]
    pub decimals: Option<u8>,
    /// Colour thresholds (`gauge`/`indicator`), value to colour.
    #[serde(default)]
    pub thresholds: Vec<Threshold>,
    /// Free text of the `text` widget.
    #[serde(default)]
    pub text: Option<String>,
    /// Options of the `thermo_chart` widget (present iff type is thermo_chart).
    #[serde(default)]
    pub thermo: Option<ThermoChartOptions>,
    /// `symbol` widget options (present iff type is symbol).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<SymbolOptions>,
    /// Org control driven by a control widget (only on
    /// [`CONTROL_WIDGET_TYPES`]; absent = the server provisions the widget's
    /// own control at save, D131).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control: Option<crate::ui_control::ControlRef>,
    /// Value domain the widget declares for its own control (D137:
    /// options, bounds, colour mode). Applied by the server when it
    /// provisions the control and kept in sync at each save; ignored for a
    /// linked shared control. `None` = the control keeps its spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_spec: Option<crate::ui_control::ControlSpec>,
    /// Mobile card width: 1 = half, 2 = full row (default 2). Ignored on
    /// desktop dashboards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<u8>,
    /// Value → colour / icon / label rules (D135), first match wins.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub states: Vec<StateRule>,
    /// Card icon (home icon catalog id, D136) when no state rule sets one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// The card greys out when its newest point is older than this many
    /// seconds (D135). `None` = never stale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_after_s: Option<u32>,
    /// Composite home card (present iff type is `home_card`, D138).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<crate::home::HomeCardOptions>,
    /// Mobile: the card shows only while its first source matches this
    /// rule (D139: "leak detected", "window open"). No data = shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_when: Option<StateRule>,
    /// Per range / per time slice bars (present iff type is `range_bars`,
    /// D182).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aggregate: Option<crate::aggregate::AggregateWidgetOptions>,
    /// Key of the chart drawn, `<key>` or `<pack>/<key>` (present iff type is `chart`,
    /// D1184). Empty until it is picked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chart: Option<String>,
    /// Data of a widget of an application screen (D510, D511), present iff
    /// the type is one of [`APP_WIDGET_TYPES`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<crate::apps::AppWidgetOptions>,
}

/// Options of the `symbol` widget — a shape of the front-end symbol
/// catalog (draw.io P&ID + flowchart stencils). The catalog lives in the
/// front end only: the server checks the id *format*, an unknown id renders
/// as a placeholder (open enum, like widget types).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SymbolOptions {
    /// Catalog id (`pid-valves-gate-valve`, `flowchart-decision`…).
    pub shape: String,
    /// Stroke colour `#rrggbb` (default: dark gray).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<String>,
    /// Fill colour `#rrggbb` (default: white). With a source and
    /// thresholds, the threshold colour replaces it live.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<String>,
    /// Clockwise rotation in degrees: 0, 90, 180 or 270.
    #[serde(default)]
    pub rotation: u16,
    /// Horizontal mirror (applied before the rotation).
    #[serde(default)]
    pub flip: bool,
    /// Stretch to the widget box instead of keeping the aspect ratio.
    #[serde(default)]
    pub stretch: bool,
    /// Show the live value of the source under the symbol.
    #[serde(default)]
    pub show_value: bool,
}

/// Max length of a symbol catalog id.
pub const SYMBOL_ID_MAX: usize = 96;

/// Symbol catalog id format: `[a-z0-9-]`, 1..=96 chars.
pub fn valid_symbol_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= SYMBOL_ID_MAX
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Rules of the `symbol` widget: known-format shape id, hex colours, right
/// angle rotation. The source is optional (a static symbol is valid).
fn validate_symbol(widget_id: &str, options: &WidgetOptions) -> Vec<VizViolation> {
    let mut v: Vec<VizViolation> = Vec::new();
    let mut push = |code: &str, message: String| {
        v.push(VizViolation::new(Some(widget_id), code, message));
    };
    let Some(sym) = &options.symbol else {
        push(
            "symbol_options_missing",
            "symbol options are required".into(),
        );
        return v;
    };
    if !valid_symbol_id(&sym.shape) {
        push(
            "symbol_bad_shape",
            format!("invalid symbol id \"{}\"", sym.shape),
        );
    }
    for c in [&sym.stroke, &sym.fill].into_iter().flatten() {
        if !valid_hex_color(c) {
            push("symbol_bad_color", "invalid symbol colour (#rrggbb)".into());
        }
    }
    if ![0, 90, 180, 270].contains(&sym.rotation) {
        push(
            "symbol_bad_rotation",
            "rotation must be 0, 90, 180 or 270".into(),
        );
    }
    v
}

/// Options of the `thermo_chart` widget: thermodynamic diagram (dome and
/// isolines served by `POST /api/v1/thermo/diagram`) and live cycle
/// (points resolved by `POST /api/v1/thermo/cycle-points`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ThermoChartOptions {
    /// `"ph" | "ts" | "psychro"` (mirror of `pnex_coolprop::DiagramKind`).
    pub diagram: String,
    /// Pure fluid, predefined mixture (R410A...), inline spec or org mixture name.
    pub fluid: String,
    /// Displayed isolines (P/T/Q for ph/ts, RH for psychro).
    #[serde(default)]
    pub isolines: Vec<ThermoIsoline>,
    /// Cycle points, each one with two telemetry sources.
    #[serde(default)]
    pub points: Vec<ThermoCyclePoint>,
    /// Psychrometric pressure (default 101 325 Pa).
    #[serde(default)]
    pub pressure: Option<f64>,
    /// Axis label decimals; `null` = automatic (by order of magnitude).
    #[serde(default)]
    pub axis_decimals: Option<u8>,
    /// Display unit of the p-h pressure axis, always absolute (Pa to bar is
    /// a display conversion).
    #[serde(default)]
    pub pressure_unit: ThermoPressureUnit,
}

/// Display unit of the p-h pressure axis (absolute; CoolProp computes in
/// absolute Pa, the conversion is cosmetic).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum ThermoPressureUnit {
    #[default]
    Pa,
    Bar,
}

/// Isoline of the thermo widget (`P`, `T`, `Q` or `RH`, SI values).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ThermoIsoline {
    pub param: String,
    pub values: Vec<f64>,
}

/// A cycle point: a CoolProp input pair and two telemetry sources.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ThermoCyclePoint {
    pub label: String,
    /// CoolProp input pair name (`PT_INPUTS` by default; v1 = pressure,
    /// v2 = temperature).
    #[serde(default = "default_thermo_input_pair")]
    pub input_pair: String,
    /// Telemetry source of v1 (the pressure for `PT_INPUTS`).
    pub v1: ThermoSource,
    /// Telemetry source of v2 (the temperature for `PT_INPUTS`).
    pub v2: ThermoSource,
}

fn default_thermo_input_pair() -> String {
    "PT_INPUTS".into()
}

/// Telemetry source of a cycle point (latest value of the `metric`
/// series of `device_id`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ThermoSource {
    #[serde(default)]
    pub metric: String,
    #[serde(default)]
    pub device_id: String,
    /// Org shared memory value instead of a telemetry series.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<crate::memory::MemoryRef>,
}

impl ThermoSource {
    /// Key of this source in the live-values map.
    pub fn series_key(&self) -> String {
        match &self.memory {
            Some(m) => m.series_key(),
            None => format!("{}|{}", self.metric, self.device_id),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Threshold {
    pub value: f64,
    /// Colour `#rrggbb`.
    pub color: String,
}

/// Max number of state rules of a widget (D135).
pub const STATE_RULES_MAX: usize = 16;
/// Max length of a state rule label (chars).
pub const STATE_LABEL_MAX: usize = 48;
/// Bounds of `stale_after_s` (10 s .. 7 days).
pub const STALE_AFTER_MIN_S: u32 = 10;
pub const STALE_AFTER_MAX_S: u32 = 604_800;

/// Comparison of a state rule against the live value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum StateOp {
    /// Equal (within 1e-9): discrete states, `0` = closed, `1` = open.
    #[default]
    Eq,
    /// Greater than or equal.
    Gte,
    /// Less than or equal.
    Lte,
}

/// One value → appearance rule of a card (D135). Every field but the
/// comparison is optional: a rule may only relabel, only recolour, etc.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StateRule {
    #[serde(default)]
    pub op: StateOp,
    pub value: f64,
    /// `#rrggbb`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Home icon catalog id (D136).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Text shown instead of the number (plain text, never HTML).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

impl StateRule {
    pub fn matches(&self, v: f64) -> bool {
        match self.op {
            StateOp::Eq => (v - self.value).abs() < 1e-9,
            StateOp::Gte => v >= self.value,
            StateOp::Lte => v <= self.value,
        }
    }
}

/// First rule matching `v` (rule order = priority).
pub fn resolve_state(rules: &[StateRule], v: f64) -> Option<&StateRule> {
    rules.iter().find(|r| r.matches(v))
}

/// Mobile visibility of a card (D139) given its newest value.
pub fn card_visible(options: &WidgetOptions, last: Option<f64>) -> bool {
    match (&options.visible_when, last) {
        (Some(rule), Some(v)) => rule.matches(v),
        _ => true,
    }
}

/// Is the newest point (`ts`, epoch seconds like [`crate::TelemetryPoint`])
/// older than the widget's staleness budget at `now` (epoch seconds)?
pub fn is_stale(options: &WidgetOptions, ts: f64, now: f64) -> bool {
    match options.stale_after_s {
        Some(s) => now - ts > f64::from(s),
        None => false,
    }
}

/// Staleness of a series: like [`is_stale`] on its newest point, but a
/// bucketed series (a widget sharing its series with a wider-window one
/// gets aggregated points stamped at the bucket start) is given one bucket
/// width of slack, the spacing of its last two points. Without it, a value
/// widget next to a 24 h chart of the same series looked stale.
pub fn is_series_stale(
    options: &WidgetOptions,
    points: &[crate::TelemetryPoint],
    now: f64,
) -> bool {
    let Some(last) = points.last() else {
        return false;
    };
    let bucket = match points.len() {
        n if n >= 2 => (last.ts - points[n - 2].ts).max(0.0),
        _ => 0.0,
    };
    is_stale(options, last.ts + bucket, now)
}

fn validate_states(options: &WidgetOptions, push: &mut impl FnMut(&str, String)) {
    if options.states.len() > STATE_RULES_MAX {
        push(
            "states_too_many",
            format!("at most {STATE_RULES_MAX} state rules"),
        );
    }
    for r in &options.states {
        if !r.value.is_finite() {
            push("state_bad_value", "state rule value must be finite".into());
        }
        if r.color.as_deref().is_some_and(|c| !valid_hex_color(c)) {
            push("state_bad_color", "invalid state colour (#rrggbb)".into());
        }
        if r.icon.as_deref().is_some_and(|i| !valid_symbol_id(i)) {
            push("state_bad_icon", "invalid state icon id".into());
        }
        if let Some(l) = &r.label {
            if l.chars().count() > STATE_LABEL_MAX || l.chars().any(char::is_control) {
                push("state_bad_label", "state label too long or invalid".into());
            }
        }
    }
    if options.icon.as_deref().is_some_and(|i| !valid_symbol_id(i)) {
        push("bad_icon", "invalid card icon id".into());
    }
    if let Some(s) = options.stale_after_s {
        if !(STALE_AFTER_MIN_S..=STALE_AFTER_MAX_S).contains(&s) {
            push(
                "bad_stale_after",
                format!("stale delay must be within {STALE_AFTER_MIN_S}..={STALE_AFTER_MAX_S} s"),
            );
        }
    }
}

/// A widget placed on the canvas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Widget {
    pub id: String,
    /// One of [`VIZ_WIDGET_TYPES`] (validated string, open set).
    #[serde(rename = "type")]
    pub widget_type: String,
    #[serde(default)]
    pub title: String,
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
    #[serde(default)]
    pub source: Vec<SourceRef>,
    #[serde(default)]
    pub options: WidgetOptions,
}

impl SourceRef {
    /// A source not configured yet (no device, no metric, no memory): a
    /// home card may keep one for a role until the user picks it (D141
    /// templates); it is skipped by the validation and the live fetch.
    pub fn is_unset(&self) -> bool {
        self.memory.is_none()
            && self.objects.is_none()
            && self.object_property.is_none()
            && self.device_id.is_empty()
            && self.labels.is_empty()
            && self.metric.is_empty()
    }
}

impl Widget {
    /// Every control this widget drives: the control of a control widget,
    /// the role controls of a home card (D138).
    pub fn control_ids(&self) -> Vec<uuid::Uuid> {
        let mut ids: Vec<uuid::Uuid> = self.options.control.iter().map(|c| c.control_id).collect();
        if let Some(h) = &self.options.home {
            ids.extend(h.controls.values().map(|c| c.control_id));
        }
        ids
    }

    /// Source of a role (`SourceRef.role`), home cards.
    pub fn source_of(&self, role: &str) -> Option<&SourceRef> {
        self.source.iter().find(|s| s.role == role)
    }
}

/// Dashboard format, chosen at creation and never changed (D123).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum DashboardFormat {
    /// Free-hand canvas in absolute px (D40).
    #[default]
    Desktop,
    /// Stack of cards grouped in sections, no px positioning (D124).
    Mobile,
}

/// A section of a mobile dashboard: ordered widget ids.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MobileSection {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub items: Vec<String>,
    /// Page holding the section (D139); `None` = the first page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    /// Section icon (home icon catalog, D136).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "is_default_style")]
    pub style: SectionStyle,
}

/// How a mobile section renders its cards (D139).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SectionStyle {
    /// Grid of cards (D124).
    #[default]
    Cards,
    /// Row of compact chips (page header summary).
    Chips,
    /// A room: header with aggregates (temperature, lights on, power) and
    /// a "turn everything off" action, then the cards.
    Room,
}

fn is_default_style(s: &SectionStyle) -> bool {
    *s == SectionStyle::Cards
}

/// A page (tab) of a mobile dashboard (D139).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MobilePage {
    /// `[a-z0-9-]{1,32}`.
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

/// Max number of pages of a mobile dashboard.
pub const MOBILE_PAGES_MAX: usize = 12;
const PAGE_TITLE_MAX: usize = 40;

fn valid_page_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

impl DashboardLayout {
    /// Page of a section: its own when it exists, else the first page
    /// (`None` when the dashboard has no page).
    pub fn page_of<'a>(&'a self, section: &MobileSection) -> Option<&'a str> {
        let own = section.page.as_deref();
        self.pages
            .iter()
            .find(|x| Some(x.id.as_str()) == own)
            .or_else(|| self.pages.first())
            .map(|p| p.id.as_str())
    }
}

/// Layout of a dashboard, stored as JSONB in `dashboard_versions`.
/// Telemetry points are never stored (D31).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DashboardLayout {
    /// Existing layouts deserialize as desktop.
    #[serde(default)]
    pub format: DashboardFormat,
    pub canvas: CanvasSpec,
    #[serde(default)]
    pub widgets: Vec<Widget>,
    #[serde(default)]
    pub wires: Vec<Wire>,
    /// Mobile only: widget order and grouping (every widget in exactly one
    /// section).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<MobileSection>,
    /// Mobile only: pages (tabs) of the dashboard, empty = one implicit
    /// page (D139).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<MobilePage>,
    /// Type dashboard (ontology D187): drawn for any object of this type,
    /// picked by the viewer; sources may then read `object_property`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_type: Option<String>,
    /// Filters of the dashboard (D1186): a chart binds a parameter to one by `$<name>`.
    /// A filter without a value leaves the parameter out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<NamedParam>,
}

/// Current sensor of a `series` property: telemetry `device_id` label and
/// metric (ontology D181).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SeriesBinding {
    pub property: String,
    pub device_id: String,
    pub metric: String,
}

/// The layout with every `object_property` source resolved through
/// `bindings` (the object's open `measures` links). A property without a
/// sensor stays unresolved: empty metric and device, read as no data.
pub fn bind_object(layout: &DashboardLayout, bindings: &[SeriesBinding]) -> DashboardLayout {
    let mut out = layout.clone();
    for w in &mut out.widgets {
        for s in &mut w.source {
            s.bind_series(bindings);
        }
    }
    out
}

impl SourceRef {
    /// Whether the source waits for the object a type dashboard shows (D187).
    pub fn reads_object(&self) -> bool {
        self.object_property.is_some()
            || self
                .objects
                .as_ref()
                .and_then(|o| o.query.as_ref())
                .is_some_and(crate::ontology::aggregate::reads_object)
    }

    /// An `object_property` becomes the series of its sensor.
    pub fn bind_series(&mut self, bindings: &[SeriesBinding]) {
        let Some(p) = self.object_property.take() else {
            return;
        };
        let bound = bindings.iter().find(|b| b.property == p);
        self.device_id = bound.map(|b| b.device_id.clone()).unwrap_or_default();
        self.metric = bound.map(|b| b.metric.clone()).unwrap_or_default();
    }
}

/// The layout with `$object` of its aggregates set to the shown object
/// (viz.md D583). Without an object they stay as they are, and
/// the widget reads nothing.
pub fn bind_object_id(layout: &DashboardLayout, id: &str) -> DashboardLayout {
    let mut out = layout.clone();
    if id.is_empty() {
        return out;
    }
    let queries = out
        .widgets
        .iter_mut()
        .flat_map(|w| &mut w.source)
        .filter_map(|s| s.objects.as_mut()?.query.as_mut());
    for q in queries {
        crate::ontology::aggregate::bind_object(q, id);
    }
    out
}

// ─────────────────────────────── Validation ───────────────────────────────

/// Rules of the `thermo_chart` widget: known diagram, fluid required, at
/// most 8 points, each point = 2 valid sources **also present in
/// `widget.source`** (the series-batch aggregates `source`, not `options`).
fn validate_thermo(
    widget_id: &str,
    source: &[SourceRef],
    options: &WidgetOptions,
) -> Vec<VizViolation> {
    let mut v: Vec<VizViolation> = Vec::new();
    let mut push = |code: &str, message: String| {
        v.push(VizViolation::new(Some(widget_id), code, message));
    };
    let Some(t) = &options.thermo else {
        push(
            "thermo_options_missing",
            "thermo options required (diagram, fluid, points)".into(),
        );
        return v;
    };
    if !["ph", "ts", "psychro"].contains(&t.diagram.as_str()) {
        push(
            "thermo_bad_diagram",
            format!("unknown diagram \"{}\" (ph, ts, psychro)", t.diagram),
        );
    }
    if t.fluid.trim().is_empty() {
        push("thermo_fluid_missing", "the fluid is required".into());
    }
    if t.points.len() > 8 {
        push("thermo_too_many_points", "at most 8 cycle points".into());
    }
    for (i, p) in t.points.iter().enumerate() {
        if p.label.trim().is_empty() {
            push(
                "thermo_point_label",
                format!("point {}: label required", i + 1),
            );
        }
        for (slot, s) in [("v1", &p.v1), ("v2", &p.v2)] {
            if let Some(m) = &s.memory {
                if !m.is_valid() {
                    push(
                        "bad_memory_key",
                        format!("point {}: invalid memory key \"{}\"", i + 1, m.key),
                    );
                }
            } else if !naming::valid_metric_name(&s.metric) {
                push(
                    "bad_metric",
                    format!("point {}: invalid metric \"{}\"", i + 1, s.metric),
                );
            }
            if s.memory.is_none() && !naming::valid_device_label(&s.device_id) {
                push(
                    "bad_device",
                    format!("point {}: invalid device \"{}\"", i + 1, s.device_id),
                );
            }
            // The source must be replicated in widget.source (batch).
            let key = s.series_key();
            let present = source.iter().any(|src| src.series_key() == key);
            if !present {
                push(
                    "thermo_source_missing",
                    format!(
                        "point {} ({slot}): add the source {key} to the widget sources",
                        i + 1
                    ),
                );
            }
        }
    }
    v
}

/// Validates the layout structure. Returns **all** violations
/// (the API returns them as 400, the front shows them before save).
pub fn validate_layout(l: &DashboardLayout) -> Vec<VizViolation> {
    let mut v = Vec::new();
    // Type dashboard (D187): object sources need the type they read from.
    let mut sources = l.widgets.iter().flat_map(|w| &w.source);
    let reads_object = sources.any(SourceRef::reads_object);
    match &l.object_type {
        Some(t) if !crate::ontology::schema::valid_key(t) => {
            v.push(VizViolation::new(
                None,
                "bad_object_type",
                "invalid object type",
            ));
        }
        None if reads_object => {
            v.push(VizViolation::new(
                None,
                "object_source_without_type",
                "an object property source needs the dashboard object type",
            ));
        }
        _ => {}
    }
    for why in param_violations(&l.filters) {
        let why = why.replacen("params", "filters", 1);
        v.push(VizViolation::new(None, "bad_filter", why));
    }
    let mut names = std::collections::HashSet::new();
    for f in &l.filters {
        // A person types a filter: no raw JSON.
        if !names.insert(&f.name) || f.kind == ParamKind::Json {
            let why = format!("filters.{} invalid", f.name);
            v.push(VizViolation::new(None, "bad_filter", why));
        }
    }
    let desktop = l.format == DashboardFormat::Desktop;
    // The canvas only exists on desktop: a mobile layout is a card stack.
    if desktop
        && (!(CANVAS_MIN..=CANVAS_MAX).contains(&l.canvas.width)
            || !(CANVAS_MIN..=CANVAS_MAX).contains(&l.canvas.height))
    {
        v.push(VizViolation::new(
            None,
            "canvas_bounds",
            format!(
                "canvas {}×{} out of bounds ({CANVAS_MIN}..={CANVAS_MAX} px)",
                l.canvas.width, l.canvas.height
            ),
        ));
    }
    if let Some(bg) = &l.canvas.background {
        if !valid_hex_color(bg) {
            v.push(VizViolation::new(
                None,
                "canvas_color",
                "invalid background color (expected #rrggbb)",
            ));
        }
    }

    let mut seen = std::collections::HashSet::new();
    for w in &l.widgets {
        if w.id.trim().is_empty() || w.id.len() > 128 {
            v.push(VizViolation::new(
                None,
                "widget_id",
                "widget id missing or too long",
            ));
            continue;
        }
        if !seen.insert(w.id.clone()) {
            v.push(VizViolation::new(
                Some(&w.id),
                "duplicate_widget_id",
                format!("duplicate widget id \"{}\"", w.id),
            ));
        }
        if !VIZ_WIDGET_TYPES.contains(&w.widget_type.as_str()) {
            v.push(VizViolation::new(
                Some(&w.id),
                "unknown_widget_type",
                format!("unknown widget type \"{}\"", w.widget_type),
            ));
        }
        if w.title.len() > TITLE_MAX || w.title.chars().any(char::is_control) {
            v.push(VizViolation::new(
                Some(&w.id),
                "widget_title",
                "title too long or containing control characters",
            ));
        }
        if !desktop {
            if !matches!(w.options.span, None | Some(1) | Some(2)) {
                v.push(VizViolation::new(
                    Some(&w.id),
                    "widget_span",
                    "card span must be 1 (half) or 2 (full row)",
                ));
            }
        } else if w.x < 0 || w.y < 0 || w.w < WIDGET_MIN || w.h < WIDGET_MIN {
            v.push(VizViolation::new(
                Some(&w.id),
                "widget_geometry",
                format!("invalid geometry (x/y >= 0, w/h >= {WIDGET_MIN} px)"),
            ));
        } else if w.x + w.w > l.canvas.width || w.y + w.h > l.canvas.height {
            v.push(VizViolation::new(
                Some(&w.id),
                "widget_overflow",
                "the widget overflows the canvas",
            ));
        }
        validate_widget(&w.id, &w.widget_type, &w.source, &w.options, &mut v);
    }

    if desktop {
        if !l.sections.is_empty() || !l.pages.is_empty() {
            v.push(VizViolation::new(
                None,
                "desktop_sections",
                "sections only exist on mobile dashboards",
            ));
        }
    } else {
        if !l.wires.is_empty() {
            v.push(VizViolation::new(
                None,
                "mobile_wires_forbidden",
                "wires only exist on desktop dashboards",
            ));
        }
        validate_sections(l, &seen, &mut v);
    }

    // Lines: ends anchored to existing widgets, never to
    // itself (an elbow onto itself makes no sense).
    for wire in &l.wires {
        if wire.id.trim().is_empty() || wire.id.len() > 128 {
            v.push(VizViolation::new(
                None,
                "wire_id",
                "wire id missing or too long",
            ));
            continue;
        }
        for end in [&wire.from, &wire.to] {
            if !seen.contains(&end.widget_id) {
                v.push(VizViolation::new(
                    Some(&end.widget_id),
                    "dangling_wire",
                    format!("wire \"{}\" references an unknown widget", wire.id),
                ));
            }
        }
        if wire.from.widget_id == wire.to.widget_id {
            v.push(VizViolation::new(
                Some(&wire.from.widget_id),
                "self_wire",
                "a wire cannot link a widget to itself",
            ));
        }
    }
    v
}

/// Mobile rules (D124): unique non-empty section ids, bounded count and
/// titles, every widget placed in exactly one section, no unknown item.
fn validate_sections(
    l: &DashboardLayout,
    widget_ids: &std::collections::HashSet<String>,
    v: &mut Vec<VizViolation>,
) {
    if l.sections.len() > MOBILE_SECTIONS_MAX {
        v.push(VizViolation::new(
            None,
            "sections_too_many",
            format!("at most {MOBILE_SECTIONS_MAX} sections"),
        ));
    }
    if l.pages.len() > MOBILE_PAGES_MAX {
        v.push(VizViolation::new(
            None,
            "pages_too_many",
            format!("at most {MOBILE_PAGES_MAX} pages"),
        ));
    }
    let mut page_ids = std::collections::HashSet::new();
    for p in &l.pages {
        if !valid_page_id(&p.id) || !page_ids.insert(p.id.as_str()) {
            v.push(VizViolation::new(
                None,
                "page_id",
                "page id invalid or duplicated",
            ));
        }
        if p.title.chars().count() > PAGE_TITLE_MAX || p.title.chars().any(char::is_control) {
            v.push(VizViolation::new(
                None,
                "page_title",
                "page title too long or invalid",
            ));
        }
        if p.icon.as_deref().is_some_and(|i| !valid_symbol_id(i)) {
            v.push(VizViolation::new(None, "page_icon", "invalid page icon id"));
        }
    }
    let mut section_ids = std::collections::HashSet::new();
    let mut placed: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for sec in &l.sections {
        if sec.page.as_deref().is_some_and(|p| !page_ids.contains(p)) {
            v.push(VizViolation::new(
                None,
                "section_unknown_page",
                format!("section \"{}\" references an unknown page", sec.id),
            ));
        }
        if sec.icon.as_deref().is_some_and(|i| !valid_symbol_id(i)) {
            v.push(VizViolation::new(
                None,
                "section_icon",
                "invalid section icon id",
            ));
        }
        if sec.id.trim().is_empty() || sec.id.len() > 128 || !section_ids.insert(sec.id.as_str()) {
            v.push(VizViolation::new(
                None,
                "section_id",
                "section id missing, too long or duplicated",
            ));
        }
        if sec.title.len() > TITLE_MAX || sec.title.chars().any(char::is_control) {
            v.push(VizViolation::new(
                None,
                "section_title",
                "section title too long or carrying control characters",
            ));
        }
        for item in &sec.items {
            if !widget_ids.contains(item) {
                v.push(VizViolation::new(
                    Some(item),
                    "section_unknown_widget",
                    format!("section \"{}\" references an unknown widget", sec.id),
                ));
            }
            *placed.entry(item.as_str()).or_default() += 1;
        }
    }
    for w in &l.widgets {
        match placed.get(w.id.as_str()).copied().unwrap_or(0) {
            1 => {}
            0 => v.push(VizViolation::new(
                Some(&w.id),
                "widget_unplaced",
                "the card is in no section",
            )),
            _ => v.push(VizViolation::new(
                Some(&w.id),
                "widget_placed_twice",
                "the card is in several sections",
            )),
        }
    }
}

/// Validates type + sources + options of a widget (reused by the
/// library: `viz_widget_library.config` is the same shape without
/// position).
pub fn validate_widget(
    widget_id: &str,
    widget_type: &str,
    source: &[SourceRef],
    options: &WidgetOptions,
    v: &mut Vec<VizViolation>,
) {
    let mut extra_violations: Vec<VizViolation> = Vec::new();
    let mut push = |code: &str, message: String| {
        v.push(VizViolation::new(Some(widget_id), code, message));
    };
    if !VIZ_WIDGET_TYPES.contains(&widget_type) {
        push(
            "unknown_widget_type",
            format!("unknown widget type \"{widget_type}\""),
        );
        return;
    }
    // A control widget without a control is valid: the server provisions
    // its own control when the dashboard is saved (D131).
    let is_control = CONTROL_WIDGET_TYPES.contains(&widget_type);
    if widget_type != RANGE_BARS && options.aggregate.is_some() {
        push(
            "aggregate_unexpected",
            "only range bars widgets carry aggregation options".into(),
        );
    }
    if (widget_type == CHART) != options.chart.is_some() {
        push("chart_option", "only a chart widget names a chart".into());
    }
    if widget_type == CHART {
        // Its rows come from the chart.
        if !source.is_empty() {
            push("chart_source", "a chart widget reads no series".into());
        }
        return;
    }
    if APP_WIDGET_TYPES.contains(&widget_type) {
        // What it names is checked against its application (D508).
        if !source.is_empty() {
            push("app_widget_source", "this widget reads no series".into());
        }
        if options.app.is_none() {
            push(
                "app_options_missing",
                "this widget needs its options".into(),
            );
        }
        return;
    }
    // A widget over objects keeps only the titles a pack ships (D584), and
    // range bars the variable a click writes (D726), checked against the
    // application of its screen.
    let only_titles = source.iter().any(|s| s.objects.is_some())
        && options.app.as_ref().is_some_and(|a| {
            let mut rest = a.clone();
            rest.titles = Default::default();
            if widget_type == RANGE_BARS {
                rest.variable = None;
            }
            rest == Default::default()
        });
    if options.app.is_some() && !only_titles {
        push(
            "app_options_unexpected",
            "only widgets of an application screen carry these options".into(),
        );
    }
    if widget_type != crate::home::HOME_WIDGET_TYPE && options.home.is_some() {
        push(
            "home_unexpected",
            "only home cards carry card options".into(),
        );
    }
    if !is_control && (options.control.is_some() || options.control_spec.is_some()) {
        push(
            "control_unexpected",
            "only control widgets drive a control".into(),
        );
    }
    if let (true, Some(spec)) = (is_control, &options.control_spec) {
        if spec.kind.widget_type() != widget_type {
            push(
                "control_spec_kind",
                "the declared control kind must match the widget type".into(),
            );
        } else if let Some((code, message)) = spec.check() {
            push(code, message);
        }
    }
    if is_control {
        // The state source is optional (fallback: last commanded value).
        if source.len() > 1 {
            push(
                "control_state_sources",
                "a control widget shows at most one state source".into(),
            );
        }
        check_sources(widget_type, source, &mut push);
    } else if widget_type == crate::home::HOME_WIDGET_TYPE {
        match &options.home {
            None => push("home_missing", "a home card needs its card options".into()),
            Some(h) => {
                let roles: Vec<&str> = source.iter().map(|s| s.role.as_str()).collect();
                let mut seen = std::collections::BTreeSet::new();
                if roles.iter().any(|r| !seen.insert(*r)) {
                    push("home_source_duplicate", "one source per role".into());
                }
                for (code, message) in crate::home::check_home_card(h, &roles) {
                    push(code, message);
                }
            }
        }
        // Unset role sources wait for the user's pick (templates, D141).
        let set: Vec<SourceRef> = source.iter().filter(|s| !s.is_unset()).cloned().collect();
        check_sources(widget_type, &set, &mut push);
    } else if widget_type == "text" {
        // The text widget does not display a series.
        if !source.is_empty() {
            push("text_with_source", "a text widget carries no source".into());
        }
        match &options.text {
            Some(t) if !t.trim().is_empty() && t.len() <= TEXT_MAX => {}
            _ => push("text_missing", "the widget text is required".into()),
        }
    } else if widget_type == "thermo_chart" {
        extra_violations = validate_thermo(widget_id, source, options);
    } else if widget_type == RANGE_BARS && source.first().is_some_and(|s| s.objects.is_some()) {
        check_sources(widget_type, source, &mut push);
    } else if widget_type == RANGE_BARS {
        // One series, aggregated server side per bucket: no memory value.
        if source.len() != 1 || source.iter().any(|s| s.memory.is_some()) {
            push(
                "range_bars_source",
                "a range bars widget reads exactly one telemetry series".into(),
            );
        }
        check_sources(widget_type, source, &mut push);
        match &options.aggregate {
            None => push(
                "aggregate_missing",
                "range bars options are required".into(),
            ),
            Some(a) => {
                if let Some((code, message)) = a.check() {
                    push(code, message);
                }
            }
        }
    } else if widget_type == "symbol" && source.is_empty() {
        // A symbol without source is a static drawing element.
        extra_violations = validate_symbol(widget_id, options);
    } else {
        if widget_type == "symbol" {
            extra_violations = validate_symbol(widget_id, options);
        }
        // Instruments read at least one series, primary role first.
        if source.is_empty() {
            push(
                "source_missing",
                "a source (metric, device, window) is required".into(),
            );
        }
        check_sources(widget_type, source, &mut push);
    }
    if let (Some(min), Some(max)) = (options.min, options.max) {
        if min >= max {
            push("bad_range", "min must be < max".into());
        }
    }
    let decimals = options.decimals.unwrap_or(0);
    if decimals > 6 {
        push("bad_decimals", "decimals must be <= 6".into());
    }
    for t in &options.thresholds {
        if !valid_hex_color(&t.color) {
            push(
                "bad_threshold_color",
                "invalid threshold color (#rrggbb)".into(),
            );
        }
    }
    if let Some(unit) = &options.unit {
        if unit.len() > 16 || unit.chars().any(char::is_control) {
            push("bad_unit", "unit too long or invalid".into());
        }
    }
    validate_states(options, &mut push);
    if options
        .visible_when
        .as_ref()
        .is_some_and(|r| !r.value.is_finite())
    {
        push(
            "visible_when_value",
            "the visibility value must be finite".into(),
        );
    }
    v.append(&mut extra_violations);
}

/// Widgets that show an aggregate of objects (D584).
pub const OBJECTS_WIDGET_TYPES: &[&str] =
    &["stat", "gauge", "indicator", "line", "symbol", RANGE_BARS];

/// The shape of an aggregate source; the schema is checked by the server at
/// save, on the org's types.
fn check_objects_source<F: FnMut(&str, String)>(
    widget_type: &str,
    o: &crate::ontology::aggregate::ObjectsSource,
    push: &mut F,
) {
    // A chart draws every column: no single figure, no fixed split.
    let chart = widget_type == CHART;
    if !chart && !OBJECTS_WIDGET_TYPES.contains(&widget_type) {
        push(
            "objects_widget",
            "this widget cannot show an aggregate of objects".into(),
        );
        return;
    }
    // One group per value of the property, with fixed figures (D722).
    if o.transitions.is_some() {
        if !(chart || widget_type == RANGE_BARS) || o.object_set.is_some() || o.query.is_some() {
            push(
                "objects_selection",
                "a history is read alone, as bars".into(),
            );
        }
        if !chart && !["reached", "rate", "days"].contains(&o.show.as_str()) {
            push("objects_show", format!("unknown metric \"{}\"", o.show));
        }
        return;
    }
    if o.object_set.is_some() == o.query.is_some() {
        push(
            "objects_selection",
            "an aggregate reads an object set or a query, one of them".into(),
        );
    }
    let request = o.request(o.query.clone().unwrap_or_default());
    if let Err((field, _)) = crate::ontology::aggregate::check(&request) {
        push("objects_invalid", format!("invalid aggregate: {field}"));
    }
    if chart {
        return;
    }
    if !o.metrics.iter().any(|m| m.key == o.show) {
        push("objects_show", format!("unknown metric \"{}\"", o.show));
    }
    let splits = o.group_by.len();
    let split_needed = widget_type == RANGE_BARS || widget_type == "line";
    if split_needed != (splits == 1) && (split_needed || splits != 0) {
        push(
            "objects_split",
            "this widget shows one split, or none for a single value".into(),
        );
    }
    if widget_type == "line" && o.group_by.first().is_some_and(|g| g.bucket.is_none()) {
        push("objects_split", "a line needs a split by date".into());
    }
}

/// Per-source rules shared by instruments, control state sources and
/// annotation readings (D129).
pub(crate) fn check_sources<F: FnMut(&str, String)>(
    widget_type: &str,
    source: &[SourceRef],
    push: &mut F,
) {
    for s in source {
        if let Some(o) = &s.objects {
            check_objects_source(widget_type, o, push);
            continue;
        }
        if let Some(p) = &s.object_property {
            // Resolved at read time: only the key and the window are known.
            let key_ok = !p.is_empty()
                && p.len() <= 64
                && p.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
            if !key_ok {
                push(
                    "bad_object_property",
                    format!("invalid object property \"{p}\""),
                );
            }
            if !valid_window(&s.window) {
                push("bad_window", format!("unknown window \"{}\"", s.window));
            }
            continue;
        }
        if let Some(m) = &s.memory {
            // A memory value is a single live number: no history.
            if !m.is_valid() {
                push(
                    "bad_memory_key",
                    format!("invalid memory key \"{}\"", m.key),
                );
            }
            if widget_type == "line" {
                push(
                    "memory_line_unsupported",
                    "a memory value has no history: use a gauge, stat or indicator".into(),
                );
            }
            continue;
        }
        if !naming::valid_metric_name(&s.metric) {
            push(
                "bad_metric",
                format!("invalid metric name \"{}\"", s.metric),
            );
        }
        if let Some((code, message)) = naming::check_series_selector_labels(&s.labels) {
            push(code, message);
        }
        // A label selector may stand without a device (D171).
        let device_optional = !s.labels.is_empty() && s.device_id.is_empty();
        if !device_optional && !naming::valid_device_label(&s.device_id) {
            push(
                "bad_device",
                format!("invalid device_id \"{}\"", s.device_id),
            );
        }
        if !valid_window(&s.window) {
            push(
                "bad_window",
                format!(
                    "unknown window \"{}\" (presets: {})",
                    s.window,
                    VIZ_WINDOW_PRESETS
                        .iter()
                        .map(|(k, _)| *k)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
        }
    }
}

/// `#rrggbb` strict.
fn valid_hex_color(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(|b| b.is_ascii_hexdigit())
}

// ─────────────────────────────── API DTOs ───────────────────────────────
// `flow.rs` school: the request/response types live in pnex-core
// (compiled on the wasm front side) — the `validate_layout` validation runs
// in the browser before save AND on the server as 400.

/// Dashboard summary (paginated list).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VizDashboardSummary {
    /// Dashboard id (UUID).
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub org_id: i64,
    pub name: String,
    /// Stable name, unique in the org: what a manifest calls it (D1350).
    pub key: String,
    pub description: Option<String>,
    pub current_version_number: i64,
    /// Format of the current version (D123), shown as a list badge.
    #[serde(default)]
    pub format: DashboardFormat,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: String,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub updated_at: String,
}

/// A dashboard with the layout of its current version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VizDashboard {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    /// The application this dashboard is a screen of (app-builder.md D507).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub app_id: Option<String>,
    pub org_id: i64,
    pub name: String,
    /// Stable name, unique in the org: what a manifest calls it (D1350).
    pub key: String,
    pub description: Option<String>,
    pub current_version_number: i64,
    pub layout: DashboardLayout,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: String,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub updated_at: String,
}

/// One entry of the version history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VizDashboardVersion {
    pub version_number: i64,
    /// The version `current_version_number` points to (a restore moves
    /// this pointer, it creates no version).
    pub current: bool,
    #[serde(flatten)]
    pub provenance: crate::provenance::Provenance,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: String,
}

/// One version with its layout (history preview).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VizDashboardVersionDetail {
    pub version_number: i64,
    pub current: bool,
    pub layout: DashboardLayout,
    #[serde(flatten)]
    pub provenance: crate::provenance::Provenance,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateDashboard {
    pub name: String,
    /// Unique in the org, never changes; absent = made from the name (D1350).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub layout: Option<DashboardLayout>,
}

/// Save (PATCH): `expected_version_number` must be the current version
/// (409 otherwise). Saving creates a new version that is live at once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdateDashboard {
    #[serde(default)]
    pub name: Option<String>,
    pub expected_version_number: i64,
    pub layout: DashboardLayout,
}

/// Content of a library template (D41): a widget without a position (x,
/// y, w, h are chosen when it is dropped), the rest is a snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WidgetTemplate {
    /// One of [`VIZ_WIDGET_TYPES`].
    #[serde(rename = "type")]
    pub widget_type: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub source: Vec<SourceRef>,
    #[serde(default)]
    pub options: WidgetOptions,
}

impl WidgetTemplate {
    /// Converts the template into a placed widget (the editor provides id,
    /// position and the type's default size).
    pub fn to_widget(&self, id: String, x: i64, y: i64, w: i64, h: i64) -> Widget {
        Widget {
            id,
            widget_type: self.widget_type.clone(),
            title: self.title.clone(),
            x,
            y,
            w,
            h,
            source: self.source.clone(),
            options: self.options.clone(),
        }
    }

    /// Reverse snapshot: saves a placed widget as a template
    /// (position and size lost by construction).
    pub fn from_widget(w: &Widget) -> Self {
        Self {
            widget_type: w.widget_type.clone(),
            title: w.title.clone(),
            source: w.source.clone(),
            options: w.options.clone(),
        }
    }
}

/// A widget template of the org library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VizWidget {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub org_id: i64,
    pub name: String,
    /// One of [`VIZ_WIDGET_TYPES`].
    pub kind: String,
    pub config: WidgetTemplate,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub created_at: String,
    #[cfg_attr(feature = "openapi", schema(format = DateTime))]
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateVizWidget {
    pub name: String,
    pub kind: String,
    pub config: WidgetTemplate,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdateVizWidget {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub config: Option<WidgetTemplate>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widget(id: &str, widget_type: &str) -> Widget {
        Widget {
            id: id.to_owned(),
            widget_type: widget_type.to_owned(),
            title: "Température".into(),
            x: 0,
            y: 0,
            w: 240,
            h: 160,
            source: vec![SourceRef {
                object_property: None,
                objects: None,
                role: "primary".into(),
                metric: "soil_moisture".into(),
                device_id: "soil-01".into(),
                window: "1h".into(),
                memory: None,
                labels: Default::default(),
            }],
            options: WidgetOptions::default(),
        }
    }

    fn layout(widgets: Vec<Widget>) -> DashboardLayout {
        DashboardLayout {
            canvas: CanvasSpec {
                width: 1600,
                height: 900,
                background: None,
            },
            widgets,
            wires: vec![],
            ..Default::default()
        }
    }

    fn control_widget(id: &str, widget_type: &str) -> Widget {
        let mut w = widget(id, widget_type);
        w.source.clear();
        w.options.control = Some(crate::ui_control::ControlRef {
            control_id: uuid::Uuid::from_u128(9),
        });
        w
    }

    fn mobile(widgets: Vec<Widget>, sections: Vec<MobileSection>) -> DashboardLayout {
        DashboardLayout {
            object_type: None,
            format: DashboardFormat::Mobile,
            // A mobile layout carries no meaningful canvas.
            canvas: CanvasSpec::default(),
            widgets,
            wires: vec![],
            sections,
            pages: vec![],
            filters: vec![],
        }
    }

    fn section(id: &str, items: &[&str]) -> MobileSection {
        MobileSection {
            id: id.into(),
            title: "General".into(),
            items: items.iter().map(|s| (*s).to_owned()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn valid_layout_passes() {
        let mut l = layout(vec![widget("w1", "gauge"), widget("w2", "line")]);
        l.widgets[1].source.push(SourceRef {
            object_property: None,
            objects: None,
            role: "secondary".into(),
            metric: "soil_moisture".into(),
            device_id: "soil-02".into(),
            window: "5m".into(),
            memory: None,
            labels: Default::default(),
        });
        l.wires.push(Wire {
            id: "t1".into(),
            from: WireEndpoint {
                widget_id: "w1".into(),
                side: WireSide::Right,
            },
            to: WireEndpoint {
                widget_id: "w2".into(),
                side: WireSide::Left,
            },
        });
        assert_eq!(validate_layout(&l), vec![]);
    }

    #[test]
    fn a_filter_has_one_name_and_a_default_of_its_type() {
        let with = |filters: serde_json::Value| {
            let mut l = layout(vec![]);
            l.filters = serde_json::from_value(filters).unwrap();
            let found = validate_layout(&l);
            found.into_iter().map(|x| x.message).collect::<Vec<_>>()
        };
        let region = serde_json::json!({ "name": "region", "type": "text" });
        let since = |d: &str| serde_json::json!({ "name": "since", "type": "date", "default": d });
        assert!(with(serde_json::json!([region, since("2026-01-01")])).is_empty());
        assert_eq!(
            with(serde_json::json!([region, region])),
            ["filters.region invalid"]
        );
        assert_eq!(
            with(serde_json::json!([since("soon")])),
            ["filters.since default"]
        );
    }

    #[test]
    fn canvas_out_of_bounds_and_unknown_type() {
        let mut l = layout(vec![widget("w1", "psychrometric")]);
        l.canvas.width = 10;
        let v = validate_layout(&l);
        assert!(v.iter().any(|x| x.code == "canvas_bounds"));
        assert!(v.iter().any(|x| x.code == "unknown_widget_type"));
    }

    #[test]
    fn memory_sources_validate() {
        let mem = |key: &str, field: &str| crate::memory::MemoryRef {
            key: key.into(),
            field: field.into(),
        };
        let mut g = widget("w1", "gauge");
        g.source[0].memory = Some(mem("cycle.p1", "Hmass"));
        g.source[0].metric = String::new();
        g.source[0].device_id = String::new();
        assert_eq!(g.source[0].series_key(), "mem:cycle.p1#Hmass");
        assert_eq!(validate_layout(&layout(vec![g.clone()])), vec![]);

        let mut bad = g.clone();
        bad.source[0].memory = Some(mem("a b", ""));
        let v = validate_layout(&layout(vec![bad]));
        assert!(v.iter().any(|x| x.code == "bad_memory_key"), "{v:?}");

        let mut line = g;
        line.widget_type = "line".into();
        let v = validate_layout(&layout(vec![line]));
        assert!(
            v.iter().any(|x| x.code == "memory_line_unsupported"),
            "{v:?}"
        );
    }

    #[test]
    fn thermo_chart_validates_and_rejects() {
        let mut w = widget("t1", "thermo_chart");
        w.options.thermo = Some(ThermoChartOptions {
            diagram: "ph".into(),
            fluid: "R410A".into(),
            isolines: vec![],
            points: vec![ThermoCyclePoint {
                label: "aspiration".into(),
                input_pair: "PT_INPUTS".into(),
                v1: ThermoSource {
                    metric: "pressure".into(),
                    device_id: "dev-1".into(),
                    memory: None,
                },
                v2: ThermoSource {
                    metric: "temperature".into(),
                    device_id: "dev-1".into(),
                    memory: None,
                },
            }],
            pressure: None,
            axis_decimals: None,
            pressure_unit: ThermoPressureUnit::default(),
        });
        // Point sources missing from widget.source → thermo_source_missing.
        let v = validate_layout(&layout(vec![w.clone()]));
        assert!(v.iter().any(|x| x.code == "thermo_source_missing"), "{v:?}");

        // Sources replicated in widget.source → green (other codes aside).
        w.source = vec![
            SourceRef {
                object_property: None,
                objects: None,
                role: "cycle0.v1".into(),
                metric: "pressure".into(),
                device_id: "dev-1".into(),
                window: "5m".into(),
                memory: None,
                labels: Default::default(),
            },
            SourceRef {
                object_property: None,
                objects: None,
                role: "cycle0.v2".into(),
                metric: "temperature".into(),
                device_id: "dev-1".into(),
                window: "5m".into(),
                memory: None,
                labels: Default::default(),
            },
        ];
        let v = validate_layout(&layout(vec![w.clone()]));
        assert!(!v.iter().any(|x| x.code.starts_with("thermo_")), "{v:?}");

        // Unknown diagram → thermo_bad_diagram.
        if let Some(t) = &mut w.options.thermo {
            t.diagram = "mollier".into();
        }
        let v = validate_layout(&layout(vec![w.clone()]));
        assert!(v.iter().any(|x| x.code == "thermo_bad_diagram"), "{v:?}");
    }

    #[test]
    fn widget_off_canvas_and_missing_source() {
        let mut w = widget("w1", "gauge");
        w.x = 1500; // 1500 + 240 > 1600
        w.source.clear();
        let v = validate_layout(&layout(vec![w]));
        assert!(v.iter().any(|x| x.code == "widget_overflow"));
        assert!(v.iter().any(|x| x.code == "source_missing"));
    }

    #[test]
    fn trait_dangling_and_self_loop() {
        let mut l = layout(vec![widget("w1", "gauge")]);
        l.wires.push(Wire {
            id: "t1".into(),
            from: WireEndpoint {
                widget_id: "w1".into(),
                side: WireSide::Right,
            },
            to: WireEndpoint {
                widget_id: "unknown".into(),
                side: WireSide::Left,
            },
        });
        l.wires.push(Wire {
            id: "t2".into(),
            from: WireEndpoint {
                widget_id: "w1".into(),
                side: WireSide::Top,
            },
            to: WireEndpoint {
                widget_id: "w1".into(),
                side: WireSide::Bottom,
            },
        });
        let v = validate_layout(&l);
        assert!(v.iter().any(|x| x.code == "dangling_wire"));
        assert!(v.iter().any(|x| x.code == "self_wire"));
    }

    #[test]
    fn text_widget_requires_text_without_source() {
        let mut w = widget("t1", "text");
        w.source = vec![];
        w.options.text = None;
        let v = validate_layout(&layout(vec![w]));
        assert!(v.iter().any(|x| x.code == "text_missing"));

        let mut ok = widget("t2", "text");
        ok.source = vec![];
        ok.options.text = Some("Boucle PID n°1".into());
        assert_eq!(validate_layout(&layout(vec![ok])), vec![]);
    }

    #[test]
    fn symbol_widget_rules() {
        let mut w = widget("s1", "symbol");
        w.source = vec![];
        let v = validate_layout(&layout(vec![w.clone()]));
        assert!(v.iter().any(|x| x.code == "symbol_options_missing"));

        w.options.symbol = Some(SymbolOptions {
            shape: "pid-valves-gate-valve".into(),
            ..Default::default()
        });
        assert_eq!(validate_layout(&layout(vec![w.clone()])), vec![]);

        let mut bad = w.clone();
        bad.options.symbol = Some(SymbolOptions {
            shape: "../evil".into(),
            fill: Some("red".into()),
            rotation: 45,
            ..Default::default()
        });
        let v = validate_layout(&layout(vec![bad]));
        for code in [
            "symbol_bad_shape",
            "symbol_bad_color",
            "symbol_bad_rotation",
        ] {
            assert!(v.iter().any(|x| x.code == code), "{code}: {v:?}");
        }

        // With a source, the source is validated like any instrument.
        let mut live = widget("s2", "symbol");
        live.options.symbol = w.options.symbol.clone();
        assert_eq!(validate_layout(&layout(vec![live.clone()])), vec![]);
        live.source[0].metric = "bad metric!".into();
        let v = validate_layout(&layout(vec![live]));
        assert!(v.iter().any(|x| x.code == "bad_metric"));
    }

    #[test]
    fn sources_invalid_window_and_device() {
        let mut w = widget("w1", "stat");
        w.source[0].window = "7j".into();
        w.source[0].device_id = "soil;01".into(); // injection PromQL
        let v = validate_layout(&layout(vec![w]));
        assert!(v.iter().any(|x| x.code == "bad_window"));
        assert!(v.iter().any(|x| x.code == "bad_device"));
    }

    #[test]
    fn label_sources_need_no_device_and_are_checked() {
        let mut w = widget("w1", "stat");
        w.source[0].device_id = String::new();
        w.source[0]
            .labels
            .insert("stream".into(), "france-inter".into());
        assert_eq!(validate_layout(&layout(vec![w.clone()])), vec![]);
        assert!(!w.source[0].is_unset());
        w.source[0].labels.insert("entity".into(), "x\"}".into());
        let v = validate_layout(&layout(vec![w.clone()]));
        assert!(
            v.iter().any(|x| x.code == "series_label_value_invalid"),
            "{v:?}"
        );
        w.source[0].labels.clear();
        let v = validate_layout(&layout(vec![w]));
        assert!(v.iter().any(|x| x.code == "bad_device"));
    }

    #[test]
    fn window_presets_covered() {
        for (key, secs) in VIZ_WINDOW_PRESETS {
            assert!(valid_window(key));
            assert!(*secs > 0);
        }
        assert!(!valid_window("7j"));
    }

    #[test]
    fn roundtrip_serde_layout() {
        let l = layout(vec![widget("w1", "gauge")]);
        let json = serde_json::to_string(&l).unwrap();
        assert!(json.contains("\"type\":\"gauge\""));
        let back: DashboardLayout = serde_json::from_str(&json).unwrap();
        assert_eq!(back, l);
    }

    #[test]
    fn legacy_layout_deserializes_as_desktop() {
        let l: DashboardLayout =
            serde_json::from_str(r#"{"canvas":{"width":1600,"height":900},"widgets":[]}"#).unwrap();
        assert_eq!(l.format, DashboardFormat::Desktop);
        assert!(l.sections.is_empty());
        let json = serde_json::to_value(&l).unwrap();
        assert!(json.get("sections").is_none());
    }

    #[test]
    fn control_widgets_accept_one_state_source_and_an_optional_control() {
        let ok = control_widget("sw", "switch");
        assert!(validate_layout(&layout(vec![ok.clone()])).is_empty());

        let mut with_state = control_widget("sl", "slider");
        with_state.source = widget("x", "stat").source;
        assert!(validate_layout(&layout(vec![with_state.clone()])).is_empty());

        let mut two = with_state.clone();
        two.source.push(two.source[0].clone());
        let v = validate_layout(&layout(vec![two]));
        assert!(v.iter().any(|x| x.code == "control_state_sources"));

        // No control yet: valid, the server provisions it at save (D131).
        let mut unbound = ok.clone();
        unbound.options.control = None;
        assert!(validate_layout(&layout(vec![unbound])).is_empty());

        let mut gauge = widget("g", "gauge");
        gauge.options.control = ok.options.control.clone();
        let v = validate_layout(&layout(vec![gauge]));
        assert!(v.iter().any(|x| x.code == "control_unexpected"));
    }

    #[test]
    fn mobile_layout_rules() {
        let a = control_widget("a", "switch");
        let b = widget("b", "gauge");
        let good = mobile(
            vec![a.clone(), b.clone()],
            vec![section("s1", &["a"]), section("s2", &["b"])],
        );
        assert!(
            validate_layout(&good).is_empty(),
            "{:?}",
            validate_layout(&good)
        );

        let unplaced = mobile(vec![a.clone(), b.clone()], vec![section("s1", &["a"])]);
        assert!(validate_layout(&unplaced)
            .iter()
            .any(|x| x.code == "widget_unplaced"));

        let twice = mobile(
            vec![a.clone()],
            vec![section("s1", &["a"]), section("s2", &["a"])],
        );
        assert!(validate_layout(&twice)
            .iter()
            .any(|x| x.code == "widget_placed_twice"));

        let unknown = mobile(vec![a.clone()], vec![section("s1", &["a", "ghost"])]);
        assert!(validate_layout(&unknown)
            .iter()
            .any(|x| x.code == "section_unknown_widget"));

        let dup = mobile(
            vec![a.clone()],
            vec![section("s", &["a"]), section("s", &[])],
        );
        assert!(validate_layout(&dup).iter().any(|x| x.code == "section_id"));

        let mut wide = a.clone();
        wide.options.span = Some(3);
        let bad_span = mobile(vec![wide], vec![section("s1", &["a"])]);
        assert!(validate_layout(&bad_span)
            .iter()
            .any(|x| x.code == "widget_span"));

        let mut wired = good.clone();
        wired.wires.push(Wire {
            id: "w".into(),
            from: WireEndpoint {
                widget_id: "a".into(),
                side: WireSide::Right,
            },
            to: WireEndpoint {
                widget_id: "b".into(),
                side: WireSide::Left,
            },
        });
        assert!(validate_layout(&wired)
            .iter()
            .any(|x| x.code == "mobile_wires_forbidden"));

        let mut desktop_with_sections = layout(vec![b]);
        desktop_with_sections.sections = vec![section("s1", &["b"])];
        assert!(validate_layout(&desktop_with_sections)
            .iter()
            .any(|x| x.code == "desktop_sections"));
    }

    #[test]
    fn state_rules_first_match_wins() {
        let rules = vec![
            StateRule {
                op: StateOp::Eq,
                value: 0.0,
                label: Some("Closed".into()),
                ..Default::default()
            },
            StateRule {
                op: StateOp::Gte,
                value: 0.5,
                label: Some("Open".into()),
                ..Default::default()
            },
            StateRule {
                op: StateOp::Gte,
                value: 0.0,
                label: Some("Ajar".into()),
                ..Default::default()
            },
        ];
        let label = |v| resolve_state(&rules, v).and_then(|r| r.label.clone());
        assert_eq!(label(0.0).as_deref(), Some("Closed"));
        assert_eq!(label(1.0).as_deref(), Some("Open"));
        assert_eq!(label(0.2).as_deref(), Some("Ajar"));
        assert_eq!(label(-1.0), None);
        let lte = StateRule {
            op: StateOp::Lte,
            value: 10.0,
            ..Default::default()
        };
        assert!(lte.matches(10.0) && !lte.matches(10.1));
    }

    #[test]
    fn stale_follows_the_budget() {
        let mut o = WidgetOptions::default();
        assert!(!is_stale(&o, 0.0, 1e9));
        o.stale_after_s = Some(60);
        assert!(!is_stale(&o, 1_000.0, 1_060.0));
        assert!(is_stale(&o, 1_000.0, 1_061.0));
    }

    #[test]
    fn bucketed_series_get_one_bucket_of_slack() {
        let o = WidgetOptions {
            stale_after_s: Some(600),
            ..Default::default()
        };
        let pt = |ts: f64| crate::TelemetryPoint { ts, value: 1.0 };
        // 24 h series in 720 s buckets: the last bucket started 700 s ago,
        // its newest sample may be fresh.
        let pts = [pt(10_000.0), pt(10_720.0)];
        assert!(!is_series_stale(&o, &pts, 11_420.0));
        assert!(is_series_stale(&o, &pts, 12_041.0));
        // Raw 10 s samples: no real slack.
        let raw = [pt(10_000.0), pt(10_010.0)];
        assert!(is_series_stale(&o, &raw, 10_621.0));
        assert!(!is_series_stale(&o, &[], 1e9));
    }

    #[test]
    fn state_rules_are_validated() {
        let mut w = widget("w1", "stat");
        w.options.states = vec![StateRule {
            value: 1.0,
            color: Some("red".into()),
            icon: Some("Bad Icon".into()),
            label: Some("x".repeat(STATE_LABEL_MAX + 1)),
            ..Default::default()
        }];
        w.options.icon = Some("home-bulb".into());
        w.options.stale_after_s = Some(1);
        let mut v = Vec::new();
        validate_widget(&w.id, &w.widget_type, &w.source, &w.options, &mut v);
        let codes: Vec<&str> = v.iter().map(|x| x.code.as_str()).collect();
        for c in [
            "state_bad_color",
            "state_bad_icon",
            "state_bad_label",
            "bad_stale_after",
        ] {
            assert!(codes.contains(&c), "{c} missing in {codes:?}");
        }
        assert!(!codes.contains(&"bad_icon"));
        w.options.states = (0..=STATE_RULES_MAX)
            .map(|i| StateRule {
                value: i as f64,
                ..Default::default()
            })
            .collect();
        w.options.stale_after_s = Some(300);
        let mut v = Vec::new();
        validate_widget(&w.id, &w.widget_type, &w.source, &w.options, &mut v);
        assert_eq!(
            v.iter().map(|x| x.code.as_str()).collect::<Vec<_>>(),
            vec!["states_too_many"]
        );
    }

    #[test]
    fn state_rules_roundtrip_and_stay_compact() {
        let mut o = WidgetOptions::default();
        let json = serde_json::to_value(&o).unwrap();
        assert!(json.get("states").is_none() && json.get("icon").is_none());
        o.states.push(StateRule {
            op: StateOp::Gte,
            value: 2.0,
            color: Some("#22c55e".into()),
            ..Default::default()
        });
        let back: WidgetOptions =
            serde_json::from_value(serde_json::to_value(&o).unwrap()).unwrap();
        assert_eq!(back, o);
        let legacy: StateRule = serde_json::from_str(r#"{"value": 1}"#).unwrap();
        assert_eq!(legacy.op, StateOp::Eq);
    }

    #[test]
    fn pages_and_section_styles_are_validated() {
        let mut l = mobile(vec![widget("w1", "stat")], vec![section("s1", &["w1"])]);
        l.pages = vec![
            MobilePage {
                id: "home".into(),
                title: "Home".into(),
                icon: Some("home-house".into()),
            },
            MobilePage {
                id: "energy".into(),
                title: "Energy".into(),
                icon: None,
            },
        ];
        l.sections[0].page = Some("energy".into());
        l.sections[0].style = SectionStyle::Room;
        assert!(validate_layout(&l).is_empty(), "{:?}", validate_layout(&l));
        assert_eq!(l.page_of(&l.sections[0]), Some("energy"));
        let json = serde_json::to_value(&l).unwrap();
        assert_eq!(json["sections"][0]["style"], "room");
        let back: DashboardLayout = serde_json::from_value(json).unwrap();
        assert_eq!(back, l);

        let mut bad = l.clone();
        bad.sections[0].page = Some("nope".into());
        bad.pages[1].id = "Bad Id".into();
        let codes: Vec<String> = validate_layout(&bad).into_iter().map(|x| x.code).collect();
        assert!(
            codes.contains(&"section_unknown_page".to_string()),
            "{codes:?}"
        );
        assert!(codes.contains(&"page_id".to_string()), "{codes:?}");

        let mut desktop = layout(vec![widget("w1", "gauge")]);
        desktop.pages = l.pages.clone();
        assert!(validate_layout(&desktop)
            .iter()
            .any(|x| x.code == "desktop_sections"));
    }

    #[test]
    fn visibility_rule_hides_only_on_known_values() {
        let mut o = WidgetOptions::default();
        assert!(card_visible(&o, Some(0.0)));
        o.visible_when = Some(StateRule {
            op: StateOp::Gte,
            value: 1.0,
            ..Default::default()
        });
        assert!(!card_visible(&o, Some(0.0)));
        assert!(card_visible(&o, Some(1.0)));
        assert!(card_visible(&o, None), "no data: shown");
    }

    #[test]
    fn home_card_keeps_unset_role_sources() {
        let mut w = widget("w1", crate::home::HOME_WIDGET_TYPE);
        w.source = vec![SourceRef {
            object_property: None,
            objects: None,
            role: "state".into(),
            metric: String::new(),
            device_id: String::new(),
            window: "1h".into(),
            memory: None,
            labels: Default::default(),
        }];
        assert!(w.source[0].is_unset());
        w.options.home = Some(crate::home::HomeCardOptions::new(
            crate::home::HomeCard::Binary,
        ));
        let mut v = Vec::new();
        validate_widget(&w.id, &w.widget_type, &w.source, &w.options, &mut v);
        assert!(v.is_empty(), "{v:?}");
    }

    #[test]
    fn a_chart_widget_names_its_chart_and_nothing_else() {
        let codes = |kind: &str, chart: Option<&str>| {
            let options = WidgetOptions {
                chart: chart.map(Into::into),
                text: (kind == "text").then(|| "note".into()),
                ..Default::default()
            };
            let mut v = Vec::new();
            validate_widget("w1", kind, &[], &options, &mut v);
            v.into_iter().map(|v| v.code).collect::<Vec<_>>()
        };
        assert!(codes(CHART, Some("markets/moves")).is_empty());
        // Placed, not picked yet.
        assert!(codes(CHART, Some("")).is_empty());
        assert_eq!(codes(CHART, None), ["chart_option"]);
        assert_eq!(codes("text", Some("moves")), ["chart_option"]);
    }
}
