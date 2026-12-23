//! Rules (analysis.md D829–D830): a condition on the objects of a type or on a
//! series, evaluated every few minutes, notifying (and optionally proposing an
//! object) when it turns true, and replayed on the past. DTOs and the pure
//! evaluation, wasm-safe.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::ontology::api::{FilterOp, PropertyFilter};
use crate::ontology::schema::Money;

pub const NAME_MAX: usize = 120;
pub const FILTERS_MAX: usize = 20;
/// Longest a series must hold its condition, in minutes.
pub const HOLD_MAX_MINUTES: u32 = 24 * 60;
/// Shortest silence watched, in minutes: the interval between two passes, so a
/// point that ends a silence is always seen by the next pass.
pub const SILENT_MIN_MINUTES: u32 = 5;
pub const SILENT_MAX_MINUTES: u32 = 7 * 24 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum RuleKind {
    /// An object of a type starts matching the filters.
    #[default]
    Objects,
    /// A series stays past a threshold for a while.
    Series,
    /// A series, or a device, gives nothing for a while (live-monitoring.md D1394).
    Silence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum Cmp {
    #[default]
    Gt,
    Gte,
    Lt,
    Lte,
}

impl Cmp {
    pub fn holds(self, v: f64, threshold: f64) -> bool {
        match self {
            Self::Gt => v > threshold,
            Self::Gte => v >= threshold,
            Self::Lt => v < threshold,
            Self::Lte => v <= threshold,
        }
    }
}

/// What a rule does when it fires.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum RuleAction {
    /// A notice per firing.
    #[default]
    Notify,
    /// The daily note of a market session (markets-research.md D814), written
    /// by the org's AI from the session's moves the condition matches, once
    /// per session, instead of a notice per object. Objects rules on
    /// [`SESSION_SUMMARY_TYPE`] only.
    SessionSummary,
}

/// The type a session summary rule watches.
pub const SESSION_SUMMARY_TYPE: &str = "market_event";

/// What a rule watches; only the fields of its kind are read.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RuleCondition {
    #[serde(default)]
    pub kind: RuleKind,
    // ── objects ──
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub type_key: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<PropertyFilter>,
    /// Key of an object set of the org: only its objects (ontology-evolution.md D1441).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_set: Option<String>,
    // ── series, silence ──
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device_id: String,
    /// The measure; empty on a silence rule = any sign of life of the device.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub metric: String,
    #[serde(default)]
    pub cmp: Cmp,
    #[serde(default)]
    pub threshold: f64,
    /// Minutes the series must hold the condition before the rule fires.
    #[serde(default)]
    pub hold_minutes: u32,
    /// Minutes without a point before a silence rule fires.
    #[serde(default)]
    pub silent_minutes: u32,
}

/// D829: the object a rule proposes when it fires, linked to what fired it (the
/// object that started matching, or the series' device).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RuleProposal {
    /// Type of the proposed object.
    pub type_key: String,
    /// Its title; `{value}` becomes the series value. Never the title of what fired:
    /// the proposal shows that object as each reader may see it (masking).
    pub title: String,
    /// Link from the proposed object to what fired.
    pub link_type: String,
    /// Fixed property values of the proposed object (its required ones, at least).
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub values: Map<String, Value>,
}

impl RuleProposal {
    pub fn title_for(&self, value: Option<f64>) -> String {
        let value = value.map(|v| v.to_string()).unwrap_or_default();
        self.title
            .replace("{value}", &value)
            .trim()
            .chars()
            .take(TITLE_MAX)
            .collect()
    }
}

/// Longest title of a proposed object.
pub const TITLE_MAX: usize = 200;
/// Largest `values` of a proposed object, in bytes of JSON.
pub const VALUES_MAX: usize = 8 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RuleInput {
    pub name: String,
    pub condition: RuleCondition,
    /// An object to propose each time the rule fires; absent = notify only.
    #[serde(default)]
    pub propose: Option<RuleProposal>,
    /// A notification channel of the org; absent = in-app.
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    #[serde(default)]
    pub channel_id: Option<String>,
    #[serde(default)]
    pub action: RuleAction,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// The version read, on an update.
    #[serde(default)]
    pub expected_version: Option<i32>,
}

fn yes() -> bool {
    true
}

/// A key of the ontology or of telemetry: letters, digits, `_`, `-`, `.`.
fn key_ok(k: &str) -> bool {
    !k.is_empty()
        && k.len() <= 128
        && k.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
}

impl RuleInput {
    pub fn violation(&self) -> Option<(&'static str, String)> {
        if self.name.trim().is_empty() {
            return Some(("name", "required".into()));
        }
        if self.name.chars().count() > NAME_MAX {
            return Some(("name", format!("max_length:{NAME_MAX}")));
        }
        let c = &self.condition;
        match c.kind {
            RuleKind::Objects => {
                if !key_ok(&c.type_key) {
                    return Some(("condition.type_key", "required".into()));
                }
                if c.filters.len() > FILTERS_MAX || c.filters.iter().any(|f| !key_ok(&f.key)) {
                    return Some(("condition.filters", "invalid".into()));
                }
                if c.object_set.as_deref().is_some_and(|k| !key_ok(k)) {
                    return Some(("condition.object_set", "invalid".into()));
                }
            }
            RuleKind::Series => {
                if !key_ok(&c.device_id) {
                    return Some(("condition.device_id", "required".into()));
                }
                if !key_ok(&c.metric) {
                    return Some(("condition.metric", "required".into()));
                }
                if !c.threshold.is_finite() {
                    return Some(("condition.threshold", "invalid".into()));
                }
                if c.hold_minutes > HOLD_MAX_MINUTES {
                    return Some((
                        "condition.hold_minutes",
                        format!("range:0:{HOLD_MAX_MINUTES}"),
                    ));
                }
            }
            RuleKind::Silence => {
                if !crate::naming::valid_device_label(&c.device_id) {
                    return Some(("condition.device_id", "required".into()));
                }
                if !c.metric.is_empty() && !crate::naming::valid_metric_name(&c.metric) {
                    return Some(("condition.metric", "invalid".into()));
                }
                if !(SILENT_MIN_MINUTES..=SILENT_MAX_MINUTES).contains(&c.silent_minutes) {
                    return Some((
                        "condition.silent_minutes",
                        format!("range:{SILENT_MIN_MINUTES}:{SILENT_MAX_MINUTES}"),
                    ));
                }
            }
        }
        if self.action == RuleAction::SessionSummary
            && (c.kind != RuleKind::Objects || c.type_key != SESSION_SUMMARY_TYPE)
        {
            return Some(("action", "invalid".into()));
        }
        if let Some(p) = &self.propose {
            if !key_ok(&p.type_key) {
                return Some(("propose.type_key", "required".into()));
            }
            if !key_ok(&p.link_type) {
                return Some(("propose.link_type", "required".into()));
            }
            if p.title.trim().is_empty() {
                return Some(("propose.title", "required".into()));
            }
            if p.title.chars().count() > TITLE_MAX {
                return Some(("propose.title", format!("max_length:{TITLE_MAX}")));
            }
            if Value::Object(p.values.clone()).to_string().len() > VALUES_MAX {
                return Some(("propose.values", format!("max_length:{VALUES_MAX}")));
            }
        }
        None
    }
}

/// A rule as read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Rule {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub name: String,
    pub condition: RuleCondition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub propose: Option<RuleProposal>,
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub channel_id: Option<String>,
    #[serde(default)]
    pub action: RuleAction,
    pub enabled: bool,
    /// The condition held at the last pass.
    pub firing: bool,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub last_fired_at: Option<String>,
    pub version: i32,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub updated_at: String,
}

/// One instant a rule fired, or would have.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RuleEvent {
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub at: String,
    /// The object that started matching (objects rules).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
    /// The value that crossed (series rules).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RuleReplay {
    pub events: Vec<RuleEvent>,
    /// False when the history store did not answer for the whole window.
    pub complete: bool,
}

fn as_number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn as_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// One filter on the properties of an object, as the query of D185 reads it:
/// numbers compare as numbers when both sides are, text otherwise.
pub fn filter_matches(f: &PropertyFilter, props: &Map<String, Value>) -> bool {
    let got = props.get(&f.key).filter(|v| !v.is_null());
    let order = |want: fn(std::cmp::Ordering) -> bool| {
        let Some(got) = got else { return false };
        if let Some(a) = Money::parse(got) {
            return Money::of_filter(&f.value)
                .filter(|b| a.currency == b.currency)
                .and_then(|b| a.amount.partial_cmp(&b.amount))
                .is_some_and(want);
        }
        match (as_number(got), as_number(&f.value)) {
            (Some(a), Some(b)) => a.partial_cmp(&b).is_some_and(want),
            _ => want(as_text(got).cmp(&as_text(&f.value))),
        }
    };
    use std::cmp::Ordering::{Equal, Greater, Less};
    match f.op {
        FilterOp::Exists => got.is_some(),
        FilterOp::Missing => got.is_none(),
        FilterOp::Eq => order(|o| o == Equal),
        FilterOp::Ne => !order(|o| o == Equal),
        FilterOp::Lt => order(|o| o == Less),
        FilterOp::Lte => order(|o| o != Greater),
        FilterOp::Gt => order(|o| o == Greater),
        FilterOp::Gte => order(|o| o != Less),
        FilterOp::Contains => got.is_some_and(|g| {
            as_text(g)
                .to_lowercase()
                .contains(&as_text(&f.value).to_lowercase())
        }),
        FilterOp::StartsWith => got.is_some_and(|g| as_text(g).starts_with(&as_text(&f.value))),
        FilterOp::In => got.is_some_and(|g| {
            let g = as_text(g);
            f.value
                .as_array()
                .is_some_and(|vs| vs.iter().any(|v| as_text(v) == g))
        }),
        FilterOp::ContainsAny | FilterOp::ContainsAll => {
            let (Some(held), Some(wanted)) = (got.and_then(Value::as_array), f.value.as_array())
            else {
                return false;
            };
            let holds = |v: &Value| held.iter().any(|h| as_text(h) == as_text(v));
            match f.op {
                FilterOp::ContainsAny => wanted.iter().any(holds),
                _ => !wanted.is_empty() && wanted.iter().all(holds),
            }
        }
    }
}

pub fn all_match(filters: &[PropertyFilter], props: &Map<String, Value>) -> bool {
    filters.iter().all(|f| filter_matches(f, props))
}

/// A change of one object: when, which, its properties before and after (`None`
/// when it did not exist or was archived).
pub struct ObjectChange {
    pub at_us: i64,
    pub object_id: String,
    pub before: Option<Map<String, Value>>,
    pub after: Option<Map<String, Value>>,
}

/// D830: the changes after which an object started matching.
pub fn object_events(changes: &[ObjectChange], filters: &[PropertyFilter]) -> Vec<(i64, String)> {
    let hit = |p: &Option<Map<String, Value>>| p.as_ref().is_some_and(|p| all_match(filters, p));
    changes
        .iter()
        .filter(|c| !hit(&c.before) && hit(&c.after))
        .map(|c| (c.at_us, c.object_id.clone()))
        .collect()
}

/// D830: the instants a series, sorted by time, has held the condition for
/// `hold_us`; once per stretch, again only after it stopped holding.
pub fn series_events(
    points: &[(i64, f64)],
    cmp: Cmp,
    threshold: f64,
    hold_us: i64,
) -> Vec<(i64, f64)> {
    let mut out = Vec::new();
    let (mut since, mut fired) = (None::<i64>, false);
    for &(at, v) in points {
        if cmp.holds(v, threshold) {
            let start = *since.get_or_insert(at);
            if !fired && at - start >= hold_us {
                out.push((at, v));
                fired = true;
            }
        } else {
            since = None;
            fired = false;
        }
    }
    out
}

/// D1394: the instants in `(start, end]` a series had been silent for `silent_us`,
/// once per silence. `spans` are the first and last points of consecutive slots no
/// longer than `silent_us`, oldest first, read from `start - silent_us`.
pub fn silence_events(spans: &[(i64, i64)], start: i64, end: i64, silent_us: i64) -> Vec<i64> {
    let mut last = start - silent_us;
    let mut out = Vec::new();
    for &(first, next) in spans.iter().chain([&(end, end)]) {
        let at = last + silent_us;
        if at > start && at <= first {
            out.push(at);
        }
        last = next;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn props(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn f(key: &str, op: FilterOp, value: Value) -> PropertyFilter {
        PropertyFilter {
            key: key.into(),
            op,
            value,
        }
    }

    #[test]
    fn a_list_holds_one_or_all_of_the_values() {
        let props = json!({ "codes": ["A", "B"] });
        let props = props.as_object().unwrap();
        let f = |op, v: Value| PropertyFilter {
            key: "codes".into(),
            op,
            value: v,
        };
        assert!(filter_matches(
            &f(FilterOp::ContainsAny, json!(["B", "Z"])),
            props
        ));
        assert!(!filter_matches(
            &f(FilterOp::ContainsAll, json!(["B", "Z"])),
            props
        ));
        assert!(filter_matches(
            &f(FilterOp::ContainsAll, json!(["B", "A"])),
            props
        ));
        assert!(!filter_matches(&f(FilterOp::ContainsAll, json!([])), props));
    }

    #[test]
    fn filters_read_numbers_and_text() {
        let p = props(json!({ "amount": "1200", "stage": "won", "name": "Acme Corp" }));
        assert!(filter_matches(&f("amount", FilterOp::Gt, json!(1000)), &p));
        assert!(!filter_matches(&f("amount", FilterOp::Lt, json!(1000)), &p));
        assert!(filter_matches(&f("stage", FilterOp::Eq, json!("won")), &p));
        assert!(filter_matches(
            &f("name", FilterOp::Contains, json!("acme")),
            &p
        ));
        assert!(filter_matches(
            &f("stage", FilterOp::In, json!(["lost", "won"])),
            &p
        ));
        assert!(filter_matches(
            &f("owner", FilterOp::Missing, Value::Null),
            &p
        ));
        assert!(!filter_matches(&f("owner", FilterOp::Gt, json!(1)), &p));
        // "9" < "10" as numbers, not as text.
        assert!(filter_matches(&f("amount", FilterOp::Gt, json!("999")), &p));
    }

    #[test]
    fn money_compares_in_its_currency() {
        let p = props(json!({ "revenue": {"amount": 1200.0, "currency": "EUR"} }));
        let m = |op, v| filter_matches(&f("revenue", op, v), &p);
        assert!(m(FilterOp::Gt, json!("999 EUR")));
        assert!(m(FilterOp::Eq, json!({"amount": 1200, "currency": "EUR"})));
        assert!(!m(FilterOp::Gt, json!("999 USD")));
        assert!(m(FilterOp::Ne, json!("1200 USD")));
        assert!(!m(FilterOp::Gt, json!(999)), "no currency");
    }

    #[test]
    fn an_object_fires_when_it_starts_matching() {
        let fs = [f("stage", FilterOp::Eq, json!("won"))];
        let ch = |at, id: &str, before: Option<Value>, after: Option<Value>| ObjectChange {
            at_us: at,
            object_id: id.into(),
            before: before.map(props),
            after: after.map(props),
        };
        let changes = [
            ch(1, "a", None, Some(json!({ "stage": "open" }))),
            ch(
                2,
                "a",
                Some(json!({ "stage": "open" })),
                Some(json!({ "stage": "won" })),
            ),
            ch(
                3,
                "a",
                Some(json!({ "stage": "won" })),
                Some(json!({ "stage": "won", "x": 1 })),
            ),
            ch(4, "b", None, Some(json!({ "stage": "won" }))),
        ];
        assert_eq!(
            object_events(&changes, &fs),
            vec![(2, "a".to_string()), (4, "b".to_string())]
        );
    }

    #[test]
    fn a_series_fires_once_it_held_long_enough() {
        let pts = [
            (0, 10.0),
            (60, 31.0),
            (120, 32.0),
            (180, 33.0),
            (240, 20.0),
            (300, 35.0),
            (420, 36.0),
        ];
        // Over 30 for 120 s: fires at 180, then again only after it dropped.
        assert_eq!(
            series_events(&pts, Cmp::Gt, 30.0, 120),
            vec![(180, 33.0), (420, 36.0)]
        );
        assert_eq!(
            series_events(&pts, Cmp::Gt, 30.0, 0),
            vec![(60, 31.0), (300, 35.0)]
        );
        assert!(series_events(&pts, Cmp::Lt, 0.0, 0).is_empty());
    }

    #[test]
    fn a_silence_fires_once_until_a_point_returns() {
        // Silent for 10: after 20, after 45, and since 80 up to now.
        let spans = [(12, 20), (40, 45), (58, 64), (70, 80)];
        assert_eq!(silence_events(&spans, 20, 100, 10), vec![30, 55, 90]);
        // Already silent when the window opens: it fired before.
        assert!(silence_events(&[], 20, 100, 10).is_empty());
        assert_eq!(silence_events(&[(15, 15)], 20, 100, 10), vec![25]);
        assert!(silence_events(&[(95, 99)], 98, 100, 10).is_empty());
    }

    #[test]
    fn a_proposed_title_names_what_fired() {
        let p = RuleProposal {
            type_key: "work_order".into(),
            title: "Temperature at {value}".into(),
            link_type: "concerns".into(),
            values: Map::new(),
        };
        assert_eq!(p.title_for(Some(81.5)), "Temperature at 81.5");
        assert_eq!(p.title_for(None), "Temperature at");
        let long = RuleProposal {
            title: "{value}".repeat(60),
            ..p
        };
        assert_eq!(long.title_for(Some(1234.5)).chars().count(), TITLE_MAX);
    }

    #[test]
    fn inputs_are_checked() {
        let ok = RuleInput {
            name: "Big deals".into(),
            condition: RuleCondition {
                type_key: "deal".into(),
                filters: vec![f("amount", FilterOp::Gt, json!(1000))],
                ..Default::default()
            },
            propose: None,
            channel_id: None,
            action: RuleAction::Notify,
            enabled: true,
            expected_version: None,
        };
        assert!(ok.violation().is_none());
        let summary = RuleInput {
            action: RuleAction::SessionSummary,
            ..ok.clone()
        };
        assert_eq!(
            summary.violation().unwrap().0,
            "action",
            "deals are no session"
        );
        let summary = RuleInput {
            condition: RuleCondition {
                type_key: SESSION_SUMMARY_TYPE.into(),
                ..ok.condition.clone()
            },
            ..summary
        };
        assert!(summary.violation().is_none());
        let proposing = RuleInput {
            propose: Some(RuleProposal {
                type_key: "work_order".into(),
                title: " ".into(),
                link_type: "concerns".into(),
                values: Map::new(),
            }),
            ..ok.clone()
        };
        assert_eq!(proposing.violation().unwrap().0, "propose.title");
        let series = RuleInput {
            condition: RuleCondition {
                kind: RuleKind::Series,
                ..Default::default()
            },
            ..ok.clone()
        };
        assert_eq!(series.violation().unwrap().0, "condition.device_id");
        let silence = |device: &str, metric: &str, silent_minutes| {
            let condition = RuleCondition {
                kind: RuleKind::Silence,
                device_id: device.into(),
                metric: metric.into(),
                silent_minutes,
                ..Default::default()
            };
            RuleInput {
                condition,
                ..ok.clone()
            }
            .violation()
            .map(|v| v.0)
        };
        assert_eq!(silence("pump-1", "", 5), None);
        assert_eq!(silence("pump-1", "flow", 10), None);
        assert_eq!(silence("", "flow", 10), Some("condition.device_id"));
        assert_eq!(silence("p'1", "flow", 10), Some("condition.device_id"));
        assert_eq!(silence("p", "a\" b", 10), Some("condition.metric"));
        assert_eq!(silence("p", "flow", 4), Some("condition.silent_minutes"));
        let bad = RuleInput {
            condition: RuleCondition {
                filters: vec![f("a b", FilterOp::Eq, json!(1))],
                ..ok.condition.clone()
            },
            ..ok
        };
        assert_eq!(bad.violation().unwrap().0, "condition.filters");
    }
}
