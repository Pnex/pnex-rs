//! Typed properties (D178) and the validation shared by the backend and
//! the UI (same rules on both sides, wasm32-safe).
//!
//! Errors are machine field tokens (`required`, `max_length:255`, `invalid`,
//! `unknown`), keyed by the property key, never pre-rendered text.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::err_codes::{FIELD_INVALID, FIELD_MAX_LENGTH, FIELD_REQUIRED};

/// Unknown property key in a value document.
pub const FIELD_UNKNOWN: &str = "unknown";
/// Key charset and length: `[a-z][a-z0-9_]{0,63}`.
pub const KEY_MAX: usize = 64;
pub const NAME_MAX: usize = 255;
pub const TEXT_MAX_DEFAULT: usize = 2000;
pub const PROPERTIES_MAX: usize = 100;
pub const ENUM_VALUES_MAX: usize = 200;

pub fn valid_key(key: &str) -> bool {
    key.len() <= KEY_MAX
        && key.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// What a property holds. Temporal kinds (`series`, `events`) designate
/// where the data lives; they never hold a value in the object (D178).
// Serialize only: deserialization goes through `PropertyDef` (manual, via
// `Value`) because an internally tagged enum carrying numbers breaks under
// serde_json `arbitrary_precision`, unified on workspace builds.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PropertyKind {
    Text {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_len: Option<usize>,
    },
    Number {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<f64>,
    },
    Bool,
    /// `YYYY-MM-DD`.
    Date,
    /// RFC 3339.
    DateTime,
    Enum {
        values: Vec<String>,
    },
    /// `{"lat": f64, "lon": f64}`.
    GeoPoint,
    /// A circle or a one-ring polygon (`crate::geo_area`, K29).
    GeoArea,
    /// `http(s)` only (R11).
    Url,
    /// Id (UUID) of an object of `to_type`.
    Ref {
        to_type: String,
    },
    /// A telemetry series (O2 metric). Bound per object by `measures`
    /// links (D181); `metric` is the default metric name of a binding.
    Series {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        metric: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
        /// Declared bounds: a value leaving them is a `series.threshold`
        /// signal of the causal chains (cases.md D904).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<f64>,
    },
    /// An O2 log stream, filtered on the object (`object=<id>` field).
    Events {
        stream: String,
    },
    /// An instant known only up to a precision (cases.md K5):
    /// `{"from": RFC 3339 UTC, "to": RFC 3339 UTC, "precision": …}`.
    FuzzyTime,
    /// A day-granular period (`super::recurrence::Recurrence`): its
    /// occurrences are materialized as time ranges of the object.
    Recurrence,
    /// An amount of money (cases.md K54):
    /// `{"amount": f64, "currency": ISO 4217, "estimated"?: bool}`.
    Money,
}

/// Precisions of a `fuzzy_time` value (cases.md K5).
pub const FUZZY_PRECISIONS: [&str; 8] = [
    "instant", "minute", "hour", "day", "month", "year", "range", "approx",
];

impl PropertyKind {
    pub fn is_temporal(&self) -> bool {
        matches!(self, Self::Series { .. } | Self::Events { .. })
    }

    /// The kinds a list property may hold (D1445).
    pub fn listable(&self) -> bool {
        matches!(
            self,
            Self::Text { .. } | Self::Number { .. } | Self::Date | Self::Enum { .. } | Self::Url
        )
    }

    pub fn wire(&self) -> &'static str {
        match self {
            Self::Text { .. } => "text",
            Self::Number { .. } => "number",
            Self::Bool => "bool",
            Self::Date => "date",
            Self::DateTime => "date_time",
            Self::Enum { .. } => "enum",
            Self::GeoPoint => "geo_point",
            Self::GeoArea => "geo_area",
            Self::Url => "url",
            Self::Ref { .. } => "ref",
            Self::Series { .. } => "series",
            Self::Events { .. } => "events",
            Self::FuzzyTime => "fuzzy_time",
            Self::Recurrence => "recurrence",
            Self::Money => "money",
        }
    }
}

/// A property of an object type (or an attribute of a link type).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PropertyDef {
    pub key: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "super::Names::is_empty")]
    pub names: super::Names,
    /// What the value means: its unit, its scope, who writes it (ontology.md D1220), in English: shown under its
    /// name and given to every AI that reads the object.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// The description by language.
    #[serde(default, skip_serializing_if = "super::Names::is_empty")]
    pub descriptions: super::Names,
    #[serde(flatten)]
    pub kind: PropertyKind,
    #[serde(default)]
    pub required: bool,
    /// Natural key (D302): one live object per org × type × value. Text or
    /// number only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unique: bool,
    /// Unique only: required sibling properties that complete the natural
    /// key, which is then one live object per org × type × all these values
    /// (an identifier's `value` with its `kind`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unique_with: Vec<String>,
    /// Pack that added this property to a type it does not own (D306).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<String>,
    /// Enum only: value → colour of the map, hierarchy and graph
    /// (crm.md D339), one of [`COLORS`].
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub colors: std::collections::BTreeMap<String, String>,
    /// Enum only: value → displayed label by language (ontology.md D370).
    /// The value itself is a stable key, never renamed to translate it.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub labels: std::collections::BTreeMap<String, super::Names>,
    /// Data classification (iam.md D298, crm.md D442): `personal` and
    /// `sensitive` values are hidden from a role without the matching read
    /// permission and removed by an erasure.
    #[serde(default, skip_serializing_if = "Classification::is_internal")]
    pub classification: Classification,
    /// The value reaches a person (an address, a phone number; crm.md D610):
    /// an erasure or an objection keeps a hash of it, flows no longer create
    /// an object carrying it, and other objects holding it are proposed for
    /// erasure.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub contact_point: bool,
    /// Changes of this enum property are recorded and stamped
    /// (crm.md D722, D723).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<PropertyHistory>,
    /// Enum only: the changes of value allowed, and who makes them
    /// (proposals.md D1062). Empty: any change is allowed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transitions: Vec<Transition>,
    /// With `transitions`: value → hours an object may stay there before it is late, as the
    /// pack proposes it; the org changes it in the settings of the process (D1482).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub due_hours: std::collections::BTreeMap<String, u32>,
    /// Text only: the value is stored in this form, whatever is typed or
    /// imported (parts-docs.md D961), so an exact or prefix filter finds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normalize: Option<Normalize>,
    /// Text only: the form is chosen by the value of a sibling enum (an
    /// identifier's `value` by its `kind`); other values are only trimmed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normalize_by: Option<NormalizeBy>,
    /// Where it is in its life (ontology-evolution.md D1447); always written (`lifecycle::keep_stored`).
    #[serde(default)]
    pub lifecycle: super::lifecycle::Lifecycle,
    /// The named constraint it follows (D1446): its kind and normalized form are copied
    /// from it when the pack is read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub constraint: Option<String>,
    /// A list of values of its kind (ontology-evolution.md D1445): text, number, date, enum or url.
    /// The order is kept and a value appears once.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub many: bool,
    /// Text only: this property holds the final text of the sibling text property an AI
    /// writes (proposals.md D1136). The two values form a revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_of: Option<String>,
    /// With `final_of`: the sibling text property holding the e-mail of the person who
    /// wrote the final text; empty, the member who wrote it in PneX.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_by: Option<String>,
    /// Text only: this property holds what the AI was given to write the sibling text
    /// property (proposals.md D1148), replayed when a new version of its skill is judged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_of: Option<String>,
}

/// A stored form chosen by the value of a sibling enum property.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NormalizeBy {
    /// The sibling enum property.
    pub key: String,
    /// Its value → the stored form.
    pub values: std::collections::BTreeMap<String, Normalize>,
}

/// How a text value is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Normalize {
    /// A part or product reference: letters and digits only, upper case
    /// (`ab-12.3/x` → `AB123X`), separators and spaces dropped.
    Reference,
    /// An e-mail address: trimmed, lower case; empty if it is not one
    /// address (`import::valid_email`).
    Email,
    /// A phone number in international form (E.164): `+` then 8 to 15
    /// digits (`+33 (0)6 12-34.56.78`, `0033612345678` → `+33612345678`);
    /// empty for a number without its country code.
    Phone,
    /// The address of an account page: the canonical address of a profile
    /// network a pack declares (`https://www.linkedin.com/in/jane-doe`),
    /// else `https`, without fragment nor trailing `/`; empty if it is not
    /// an `http(s)` address.
    ProfileUrl,
}

impl Normalize {
    /// The stored form, empty when `s` cannot take it.
    pub fn apply(self, s: &str) -> String {
        match self {
            Normalize::Reference => s
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .map(|c| c.to_ascii_uppercase())
                .collect(),
            Normalize::Email => {
                let e = s.trim().to_lowercase();
                match super::import::valid_email(&e) {
                    true => e,
                    false => String::new(),
                }
            }
            Normalize::Phone => {
                // The national trunk prefix written after the country code.
                let t = s.trim().replace("(0)", "");
                let rest = match (t.strip_prefix('+'), t.strip_prefix("00")) {
                    (Some(r), _) | (None, Some(r)) => r,
                    _ => return String::new(),
                };
                if !rest
                    .chars()
                    .all(|c| c.is_ascii_digit() || " .-()/".contains(c))
                {
                    return String::new();
                }
                let digits: String = rest.chars().filter(char::is_ascii_digit).collect();
                match digits.len() {
                    8..=15 if !digits.starts_with('0') => format!("+{digits}"),
                    _ => String::new(),
                }
            }
            Normalize::ProfileUrl => {
                let nets = crate::profile_network::registered();
                if let Ok((_, canonical)) = crate::profile_network::profile_in(nets, s) {
                    return canonical;
                }
                match url::Url::parse(s.trim()) {
                    Ok(mut u) if matches!(u.scheme(), "http" | "https") && u.has_host() => {
                        let _ = u.set_scheme("https");
                        u.set_fragment(None);
                        let mut out = u.to_string();
                        // `https://x.org/a/` and `https://x.org/a` are one page.
                        if u.query().is_none() {
                            while out.ends_with('/') && out.matches('/').count() > 3 {
                                out.pop();
                            }
                        }
                        out
                    }
                    _ => String::new(),
                }
            }
        }
    }
}

/// What a change of an enum property records. Its transitions go to the O2
/// `object_transitions` stream, and the server writes the date properties
/// named here: what a client sends for them is ignored.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct PropertyHistory {
    /// Date property set to today each time the value changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entered_on: Option<String>,
    /// Date property set when the value enters `closed_values`, removed when
    /// it leaves them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_on: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closed_values: Vec<String>,
    /// The values of the way forward, in order: reaching one counts as having
    /// passed those before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub funnel: Vec<String>,
}

/// Longest delay of a state: two years.
pub const DUE_HOURS_MAX: u32 = 2 * 365 * 24;

/// Most transitions one enum property declares.
pub const TRANSITIONS_MAX: usize = 64;
/// Managed roles a transition may ask for, lowest first.
pub const MANAGED_ROLES: [&str; 4] = ["viewer", "member", "admin", "owner"];

/// Who makes a declared transition (business-automation.md D1411).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum Performer {
    /// A person only: a machine is refused.
    Human,
    /// An AI agent, or a person in its place.
    Agent,
    /// A deployed flow, or a person in its place.
    Flow,
}

impl Performer {
    /// Whether `who` may make a transition declared for `self`; `None` is a machine that is
    /// neither an agent nor a flow (an access key, a job of the server).
    #[must_use]
    pub fn accepts(self, who: Option<Performer>) -> bool {
        who == Some(Performer::Human) || who == Some(self)
    }
}

/// A declared change of an enum property's value (proposals.md D1062).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct Transition {
    /// The value left; absent: an initial value, at creation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub to: String,
    /// Who makes the change; absent: anyone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<Performer>,
    /// IAM permission the author must hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<String>,
    /// Lowest managed role of the author: `viewer`, `member`, `admin` or `owner`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Properties that must hold a value once the change is made.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
    /// Approval steps: the change becomes a proposal (D1064) instead of a write.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approval: Vec<super::proposal::ApprovalStep>,
}

impl Transition {
    /// Whether the org chooses who decides it (D1412): an agent or a flow makes it, and the
    /// pack asks for no approval of its own.
    #[must_use]
    pub fn gated(&self) -> bool {
        matches!(self.by, Some(Performer::Agent | Performer::Flow)) && self.approval.is_empty()
    }
}

/// What the declared transitions say of a change from `old` to `new`.
#[derive(Debug, PartialEq)]
pub enum TransitionCheck<'a> {
    /// No transition declared, or no change.
    Free,
    Allowed(&'a Transition),
    /// No declared transition goes there.
    Refused,
}

/// Checks a change of enum property `d` (D1062). A missing old value is a creation: it
/// takes a declared initial value, or any value when none is declared.
pub fn check_transition<'a>(
    d: &'a PropertyDef,
    old: Option<&str>,
    new: Option<&str>,
) -> TransitionCheck<'a> {
    if d.transitions.is_empty() || old == new {
        return TransitionCheck::Free;
    }
    let Some(new) = new else {
        return TransitionCheck::Refused;
    };
    if old.is_none() && d.transitions.iter().all(|t| t.from.is_some()) {
        return TransitionCheck::Free;
    }
    d.transitions
        .iter()
        .find(|t| t.from.as_deref() == old && t.to == new)
        .map_or(TransitionCheck::Refused, TransitionCheck::Allowed)
}

/// The first transition kept to a performer whose property `after` changes the transitions of.
/// All of them count: another way to the same value would be a way around (D1411).
pub fn performer_lifted<'a>(
    before: &'a [PropertyDef],
    after: &[PropertyDef],
) -> Option<(&'a PropertyDef, &'a Transition, Performer)> {
    before.iter().find_map(|d| {
        let (t, by) = d.transitions.iter().find_map(|t| Some((t, t.by?)))?;
        let same = after
            .iter()
            .any(|o| o.key == d.key && o.transitions == d.transitions);
        (!same).then_some((d, t, by))
    })
}

/// Writes the dates of `history` properties: a client's value is ignored, the
/// date already held stays while the value does not change (D723). With
/// `source_dates` the writer copies an outside system: a date it gives wins, since that
/// system knows when the change took place. A date equal to the one held counts as not
/// given: callers merge the stored properties into `props`.
pub fn stamp_history(
    defs: &[PropertyDef],
    before: Option<&serde_json::Map<String, Value>>,
    props: &mut serde_json::Map<String, Value>,
    source_dates: bool,
    today: &str,
) {
    for d in defs {
        let Some(h) = &d.history else { continue };
        let old = before.and_then(|b| b.get(&d.key));
        let new = props.get(&d.key).cloned();
        let held = |key: &str| before.and_then(|b| b.get(key)).cloned();
        let given = |key: &Option<String>| {
            let key = key.as_ref()?;
            let date = props.get(key).filter(|v| !v.is_null()).cloned();
            date.filter(|v| source_dates && held(key) != Some(v.clone()))
        };
        let (entered, closed_on) = (given(&h.entered_on), given(&h.closed_on));
        let mut set = |key: &str, value: Option<Value>| match value {
            Some(v) => {
                props.insert(key.to_string(), v);
            }
            None => {
                props.remove(key);
            }
        };
        if let Some(key) = &h.entered_on {
            let value = match (old == new.as_ref(), &new) {
                (_, Some(_)) if entered.is_some() => entered,
                (true, _) => held(key),
                (false, Some(_)) => Some(Value::String(today.to_string())),
                (false, None) => None,
            };
            set(key, value);
        }
        if let Some(key) = &h.closed_on {
            let closed = |v: Option<&Value>| {
                v.and_then(Value::as_str)
                    .is_some_and(|v| h.closed_values.iter().any(|c| c == v))
            };
            let value = match (closed(old), closed(new.as_ref())) {
                (_, false) => None,
                _ if closed_on.is_some() => closed_on,
                (true, true) => held(key),
                (false, true) => Some(Value::String(today.to_string())),
            };
            set(key, value);
        }
    }
}

/// Closed classification list of a property, a link attribute or a type's
/// title (iam.md D298).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum Classification {
    Public,
    #[default]
    Internal,
    Personal,
    Sensitive,
}

impl PropertyDef {
    /// Whether a flow may start when this property takes a value (business-automation.md
    /// D1413): an enum. A personal value is left out, as the event keeps it for days.
    pub fn is_state(&self) -> bool {
        matches!(self.kind, PropertyKind::Enum { .. }) && self.classification.is_internal()
    }
}

impl Classification {
    pub fn is_internal(&self) -> bool {
        *self == Self::Internal
    }

    /// Personal data: hidden by role, removed by an erasure (D443, D446).
    pub fn is_personal(&self) -> bool {
        matches!(self, Self::Personal | Self::Sensitive)
    }
}

/// Languages a value label may carry.
const LABEL_LANGS_MAX: usize = 8;

/// Closed palette of property colours: design tokens, never raw CSS.
pub const COLORS: &[&str] = &["green", "amber", "red", "blue", "violet", "gray"];

impl PropertyDef {
    /// Colour of `value` for this property, when it has one.
    pub fn color_of(&self, value: &Value) -> Option<&str> {
        value
            .as_str()
            .and_then(|v| self.colors.get(v))
            .map(String::as_str)
    }

    /// Label of enum `value` in `lang` (`fr-FR` or `fr`), when one is set.
    pub fn label_of(&self, value: &str, lang: &str) -> Option<&str> {
        name_in(self.labels.get(value)?, lang)
    }
}

/// The text of `names` for `lang` (`fr-FR`, then `fr`, then English, then
/// any); none when empty or blank.
pub fn name_in<'a>(names: &'a super::Names, lang: &str) -> Option<&'a str> {
    let short = lang.split(['-', '_']).next().unwrap_or(lang);
    names
        .get(lang)
        .or_else(|| names.get(short))
        .or_else(|| names.get("en"))
        .or_else(|| names.values().next())
        .map(String::as_str)
        .filter(|l| !l.trim().is_empty())
}

impl<'de> Deserialize<'de> for PropertyDef {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;

        #[derive(Deserialize)]
        struct Head {
            key: String,
            #[serde(default)]
            name: String,
            #[serde(default)]
            names: super::Names,
            #[serde(default)]
            description: String,
            #[serde(default)]
            descriptions: super::Names,
            /// Absent when the property cites a constraint, which gives it.
            #[serde(default)]
            kind: Option<String>,
            #[serde(default)]
            constraint: Option<String>,
            #[serde(default)]
            many: bool,
            #[serde(default)]
            required: bool,
            #[serde(default)]
            unique: bool,
            #[serde(default)]
            pack: Option<String>,
            #[serde(default)]
            colors: std::collections::BTreeMap<String, String>,
            #[serde(default)]
            labels: std::collections::BTreeMap<String, super::Names>,
            #[serde(default)]
            classification: Classification,
            #[serde(default)]
            contact_point: bool,
            #[serde(default)]
            history: Option<PropertyHistory>,
            #[serde(default)]
            transitions: Vec<Transition>,
            #[serde(default)]
            due_hours: std::collections::BTreeMap<String, u32>,
            #[serde(default)]
            normalize: Option<Normalize>,
            #[serde(default)]
            unique_with: Vec<String>,
            #[serde(default)]
            normalize_by: Option<NormalizeBy>,
            #[serde(default)]
            final_of: Option<String>,
            #[serde(default)]
            final_by: Option<String>,
            #[serde(default)]
            input_of: Option<String>,
            #[serde(default)]
            lifecycle: super::lifecycle::Lifecycle,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Cfg {
            max_len: Option<usize>,
            unit: Option<String>,
            min: Option<f64>,
            max: Option<f64>,
            values: Option<Vec<String>>,
            to_type: Option<String>,
            metric: Option<String>,
            stream: Option<String>,
        }
        let v = Value::deserialize(d)?;
        let h: Head = serde_json::from_value(v.clone()).map_err(D::Error::custom)?;
        let c: Cfg = serde_json::from_value(v).map_err(D::Error::custom)?;
        let missing = |f: &'static str| D::Error::missing_field(f);
        let kind_name = match (h.kind, &h.constraint) {
            (Some(k), _) => k,
            // A placeholder: the pack copies the kind of the constraint over it.
            (None, Some(_)) => "text".to_string(),
            (None, None) => return Err(missing("kind")),
        };
        let kind = match kind_name.as_str() {
            "text" => PropertyKind::Text { max_len: c.max_len },
            "number" => PropertyKind::Number {
                unit: c.unit,
                min: c.min,
                max: c.max,
            },
            "bool" => PropertyKind::Bool,
            "date" => PropertyKind::Date,
            "date_time" => PropertyKind::DateTime,
            "enum" => PropertyKind::Enum {
                values: c.values.ok_or_else(|| missing("values"))?,
            },
            "geo_point" => PropertyKind::GeoPoint,
            "geo_area" => PropertyKind::GeoArea,
            "url" => PropertyKind::Url,
            "ref" => PropertyKind::Ref {
                to_type: c.to_type.ok_or_else(|| missing("to_type"))?,
            },
            "series" => PropertyKind::Series {
                metric: c.metric,
                unit: c.unit,
                min: c.min,
                max: c.max,
            },
            "events" => PropertyKind::Events {
                stream: c.stream.ok_or_else(|| missing("stream"))?,
            },
            "fuzzy_time" => PropertyKind::FuzzyTime,
            "recurrence" => PropertyKind::Recurrence,
            "money" => PropertyKind::Money,
            other => {
                return Err(D::Error::unknown_variant(
                    other,
                    &[
                        "text",
                        "number",
                        "bool",
                        "date",
                        "date_time",
                        "enum",
                        "geo_point",
                        "url",
                        "ref",
                        "series",
                        "events",
                        "fuzzy_time",
                        "recurrence",
                        "money",
                    ],
                ))
            }
        };
        Ok(Self {
            lifecycle: h.lifecycle,
            constraint: h.constraint,
            many: h.many,
            key: h.key,
            name: h.name,
            names: h.names,
            description: h.description,
            descriptions: h.descriptions,
            kind,
            required: h.required,
            unique: h.unique,
            unique_with: h.unique_with,
            pack: h.pack,
            colors: h.colors,
            labels: h.labels,
            classification: h.classification,
            contact_point: h.contact_point,
            history: h.history,
            transitions: h.transitions,
            due_hours: h.due_hours,
            normalize: h.normalize,
            normalize_by: h.normalize_by,
            final_of: h.final_of,
            final_by: h.final_by,
            input_of: h.input_of,
        })
    }
}

/// A `{field: token}` error.
pub type FieldError = (String, String);

fn err(field: impl Into<String>, token: impl Into<String>) -> FieldError {
    (field.into(), token.into())
}

/// Longest description of a type, a property or a link type, in characters.
pub const DESCRIPTION_MAX: usize = 600;

/// Every language of a description fits [`DESCRIPTION_MAX`].
pub fn check_description(
    field: &str,
    text: &str,
    by_language: &super::Names,
) -> Result<(), FieldError> {
    if std::iter::once(text)
        .chain(by_language.values().map(String::as_str))
        .any(|d| d.chars().count() > DESCRIPTION_MAX)
    {
        return Err(err(field, format!("{FIELD_MAX_LENGTH}:{DESCRIPTION_MAX}")));
    }
    Ok(())
}

/// Checks property definitions: keys, names, kinds; `known_type` answers
/// whether a `ref` target type exists. Field paths are `properties.<i>.…`.
pub fn check_defs(
    defs: &[PropertyDef],
    prefix: &str,
    known_type: &dyn Fn(&str) -> bool,
) -> Result<(), FieldError> {
    if defs.len() > PROPERTIES_MAX {
        return Err(err(prefix, format!("{FIELD_MAX_LENGTH}:{PROPERTIES_MAX}")));
    }
    for (i, d) in defs.iter().enumerate() {
        let at = |f: &str| format!("{prefix}.{i}.{f}");
        if !valid_key(&d.key) {
            return Err(err(at("key"), FIELD_INVALID));
        }
        if defs[..i].iter().any(|o| o.key == d.key) {
            return Err(err(at("key"), "duplicate"));
        }
        if d.name.chars().count() > NAME_MAX {
            return Err(err(at("name"), format!("{FIELD_MAX_LENGTH}:{NAME_MAX}")));
        }
        check_description(&at("description"), &d.description, &d.descriptions)?;
        d.lifecycle.check(&at("lifecycle"))?;
        match &d.kind {
            PropertyKind::Enum { values } => {
                if values.is_empty()
                    || values.len() > ENUM_VALUES_MAX
                    || values
                        .iter()
                        .any(|v| v.trim().is_empty() || v.len() > NAME_MAX)
                {
                    return Err(err(at("values"), FIELD_INVALID));
                }
                if d.colors
                    .iter()
                    .any(|(v, c)| !values.contains(v) || !COLORS.contains(&c.as_str()))
                {
                    return Err(err(at("colors"), FIELD_INVALID));
                }
                if d.labels.iter().any(|(v, names)| {
                    !values.contains(v)
                        || names.len() > LABEL_LANGS_MAX
                        || names
                            .iter()
                            .any(|(l, t)| l.len() > 8 || t.chars().count() > NAME_MAX)
                }) {
                    return Err(err(at("labels"), FIELD_INVALID));
                }
            }
            _ if !d.colors.is_empty() => return Err(err(at("colors"), FIELD_INVALID)),
            _ if !d.labels.is_empty() => return Err(err(at("labels"), FIELD_INVALID)),
            PropertyKind::Ref { to_type } if !known_type(to_type) => {
                return Err(err(at("to_type"), FIELD_INVALID));
            }
            PropertyKind::Number {
                min: Some(min),
                max: Some(max),
                ..
            } if min > max => return Err(err(at("min"), FIELD_INVALID)),
            PropertyKind::Text { max_len: Some(0) } => {
                return Err(err(at("max_len"), FIELD_INVALID));
            }
            PropertyKind::Events { stream } if stream.trim().is_empty() => {
                return Err(err(at("stream"), FIELD_REQUIRED));
            }
            _ => {}
        }
        if d.normalize.is_some() && !matches!(d.kind, PropertyKind::Text { .. }) {
            return Err(err(at("normalize"), FIELD_INVALID));
        }
        // A list holds plain values: one with its own date or source is a linked object (D1445).
        if d.many
            && (!d.kind.listable()
                || d.unique
                || d.normalize_by.is_some()
                || !d.transitions.is_empty()
                || d.final_of.is_some()
                || d.input_of.is_some())
        {
            return Err(err(at("many"), FIELD_INVALID));
        }
        if d.kind.is_temporal() && d.required {
            return Err(err(at("required"), FIELD_INVALID));
        }
        if d.unique
            && !matches!(
                d.kind,
                PropertyKind::Text { .. } | PropertyKind::Number { .. }
            )
        {
            return Err(err(at("unique"), FIELD_INVALID));
        }
        let sibling = |k: &String| defs.iter().find(|o| o.key == *k && o.key != d.key);
        if !d.unique_with.is_empty()
            && (!d.unique
                || !d.unique_with.iter().all(|k| {
                    sibling(k).is_some_and(|o| {
                        o.required
                            && matches!(
                                o.kind,
                                PropertyKind::Text { .. }
                                    | PropertyKind::Number { .. }
                                    | PropertyKind::Enum { .. }
                            )
                    })
                }))
        {
            return Err(err(at("unique_with"), FIELD_INVALID));
        }
        if let Some(by) = &d.normalize_by {
            let enum_values = match sibling(&by.key).map(|o| &o.kind) {
                Some(PropertyKind::Enum { values }) => Some(values),
                _ => None,
            };
            if d.normalize.is_some()
                || !matches!(d.kind, PropertyKind::Text { .. })
                || !enum_values.is_some_and(|vs| by.values.keys().all(|v| vs.contains(v)))
            {
                return Err(err(at("normalize_by"), FIELD_INVALID));
            }
        }
        if !d.transitions.is_empty() {
            let PropertyKind::Enum { values } = &d.kind else {
                return Err(err(at("transitions"), FIELD_INVALID));
            };
            let known = |k: &String| defs.iter().any(|o| o.key == *k);
            // Without an initial value, a creation would write any of them (D1411).
            let open_start = d.transitions.iter().any(|t| t.by.is_some())
                && d.transitions.iter().all(|t| t.from.is_some());
            let bad = open_start
                || d.transitions.len() > TRANSITIONS_MAX
                || d.transitions.iter().enumerate().any(|(j, t)| {
                    !values.contains(&t.to)
                        || t.from.as_ref().is_some_and(|f| !values.contains(f) || *f == t.to)
                        // An initial value is written at creation: nothing to approve yet.
                        || (t.from.is_none() && !t.approval.is_empty())
                        || d.transitions[..j].iter().any(|o| o.from == t.from && o.to == t.to)
                        || !t.requires.iter().all(known)
                        || t.role.as_deref().is_some_and(|r| !MANAGED_ROLES.contains(&r))
                        || t.permission.as_deref().is_some_and(|p| !p.contains(':'))
                        || t.approval.iter().any(|a| {
                            a.who.kind == super::proposal::AssigneeKind::Agent
                        })
                        || super::proposal::Routing {
                            approval: t.approval.clone(),
                            ..Default::default()
                        }
                        .check()
                        .is_some()
                });
            if bad {
                return Err(err(at("transitions"), FIELD_INVALID));
            }
        }
        let timed = |v: &String| d.transitions.iter().any(|t| t.to == *v);
        if !d
            .due_hours
            .iter()
            .all(|(v, h)| timed(v) && (1..=DUE_HOURS_MAX).contains(h))
        {
            return Err(err(at("due_hours"), FIELD_INVALID));
        }
        // A pair: two other text properties of the same type (proposals.md D1136).
        let is_text = |key: &String| {
            key != &d.key
                && defs
                    .iter()
                    .any(|o| o.key == *key && matches!(o.kind, PropertyKind::Text { .. }))
        };
        if d.final_of.is_some() || d.final_by.is_some() {
            let text = matches!(d.kind, PropertyKind::Text { .. });
            if !text || !d.final_of.as_ref().is_some_and(is_text) {
                return Err(err(at("final_of"), FIELD_INVALID));
            }
            if d.final_by
                .as_ref()
                .is_some_and(|k| !is_text(k) || Some(k) == d.final_of.as_ref())
            {
                return Err(err(at("final_by"), FIELD_INVALID));
            }
        }
        let text = matches!(d.kind, PropertyKind::Text { .. });
        if d.input_of.as_ref().is_some_and(|k| !text || !is_text(k)) {
            return Err(err(at("input_of"), FIELD_INVALID));
        }
        if let Some(h) = &d.history {
            // Only closed internal values reach the O2 stream: nothing to erase there.
            let PropertyKind::Enum { values } = &d.kind else {
                return Err(err(at("history"), FIELD_INVALID));
            };
            let is_date = |key: &String| {
                defs.iter()
                    .any(|o| o.key == *key && o.kind == PropertyKind::Date)
            };
            if !d.classification.is_internal()
                || !h.entered_on.iter().chain(&h.closed_on).all(is_date)
                || !h
                    .closed_values
                    .iter()
                    .chain(&h.funnel)
                    .all(|v| values.contains(v))
                || h.closed_on.is_some() == h.closed_values.is_empty()
            {
                return Err(err(at("history"), FIELD_INVALID));
            }
        }
    }
    Ok(())
}

pub(super) fn valid_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let num = |r: std::ops::Range<usize>| s.get(r).and_then(|p| p.parse::<u32>().ok());
    matches!((num(0..4), num(5..7), num(8..10)), (Some(_), Some(m), Some(d)) if (1..=12).contains(&m) && (1..=31).contains(&d))
}

/// RFC 3339 shape check (`YYYY-MM-DDTHH:MM:SS[.f](Z|±HH:MM)`); the backend
/// parses it again with chrono.
pub(super) fn valid_date_time(s: &str) -> bool {
    let Some((date, time)) = s.split_once(['T', 't']) else {
        return false;
    };
    let tb = time.as_bytes();
    valid_date(date)
        && tb.len() >= 9
        && tb[2] == b':'
        && tb[5] == b':'
        && (time.ends_with(['Z', 'z']) || time[8..].contains(['+', '-']))
}

/// Text of a key value, as `properties ->> key` reads it.
pub fn key_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Puts the values of `eq`, `ne` and `in` filters into the stored form of
/// their property (`normalize`, or `normalize_by` when an `eq` filter gives
/// the sibling enum), so a filter finds what a write stored. A value that
/// cannot take the form is left as given: it matches nothing.
pub fn normalize_filters(defs: &[PropertyDef], filters: &mut [super::api::PropertyFilter]) {
    use super::api::FilterOp;
    let sibling_eq = |filters: &[super::api::PropertyFilter], key: &str| {
        filters
            .iter()
            .find(|f| f.key == key && f.op == FilterOp::Eq)
            .and_then(|f| f.value.as_str().map(str::to_string))
    };
    let forms: Vec<Option<Normalize>> = filters
        .iter()
        .map(|f| {
            let d = defs.iter().find(|d| d.key == f.key)?;
            d.normalize.or_else(|| {
                let by = d.normalize_by.as_ref()?;
                by.values.get(&sibling_eq(filters, &by.key)?).copied()
            })
        })
        .collect();
    let form = |n: Normalize, v: &mut Value| {
        if let Some(t) = v.as_str().map(|s| n.apply(s)).filter(|t| !t.is_empty()) {
            *v = Value::String(t);
        }
    };
    for (f, n) in filters.iter_mut().zip(forms) {
        let Some(n) = n else { continue };
        match (&f.op, &mut f.value) {
            (FilterOp::Eq | FilterOp::Ne, v) => form(n, v),
            (FilterOp::In, Value::Array(vs)) => vs.iter_mut().for_each(|v| form(n, v)),
            _ => {}
        }
    }
}

/// Most values a list property holds (D1445).
pub const LIST_MAX: usize = 100;

/// A filter on a list property (D1445) asks whether it holds one or all of the
/// values (`contains_any`, `contains_all`), or whether it has values at all;
/// those two operators mean nothing on another property. The values take the
/// stored form, so a number typed in a form finds the number. Refused: (field, token).
pub fn list_filter<'a>(
    mut defs: impl Iterator<Item = &'a PropertyDef>,
    f: &mut super::api::PropertyFilter,
) -> Result<(), (&'static str, &'static str)> {
    use super::api::FilterOp;
    let invalid = crate::err_codes::FIELD_INVALID;
    let on_list = matches!(f.op, FilterOp::ContainsAny | FilterOp::ContainsAll);
    let Some(d) = defs.find(|d| d.key == f.key) else {
        return if on_list {
            Err(("key", invalid))
        } else {
            Ok(())
        };
    };
    match (d.many, on_list) {
        (false, false) => return Ok(()),
        (true, false) if matches!(f.op, FilterOp::Exists | FilterOp::Missing) => return Ok(()),
        (true, true) => {}
        _ => return Err(("op", invalid)),
    }
    let one = PropertyDef {
        many: false,
        ..d.clone()
    };
    let Some(values) = f
        .value
        .as_array_mut()
        .filter(|a| !a.is_empty() && a.len() <= 500)
    else {
        return Err(("value", invalid));
    };
    for v in values.iter_mut() {
        if let (PropertyKind::Number { .. }, Some(n)) = (
            &d.kind,
            v.as_str().and_then(|s| s.trim().parse::<f64>().ok()),
        ) {
            *v = serde_json::json!(n);
        }
        // A value that cannot take the stored form matches nothing.
        if let Ok(stored) = check_value(&one, v) {
            *v = stored;
        }
    }
    Ok(())
}

/// Puts the value of a filter on a money property into its stored form. A
/// bare number has no currency and a text operator no meaning there: refused
/// (field, token), or the filter would match nothing without a word.
pub fn money_filter<'a>(
    defs: impl Iterator<Item = &'a PropertyDef>,
    f: &mut super::api::PropertyFilter,
) -> Result<(), (&'static str, &'static str)> {
    use super::api::FilterOp;
    let mut kinds = defs.filter(|d| d.key == f.key).map(|d| &d.kind).peekable();
    if kinds.peek().is_none() || !kinds.all(|k| matches!(k, PropertyKind::Money)) {
        return Ok(());
    }
    match f.op {
        FilterOp::Exists | FilterOp::Missing => Ok(()),
        FilterOp::Contains | FilterOp::StartsWith | FilterOp::In => {
            Err(("op", crate::err_codes::FIELD_INVALID))
        }
        _ => {
            let m = Money::of_filter(&f.value)
                .ok_or(("value", crate::err_codes::FIELD_CURRENCY_REQUIRED))?;
            f.value = m.to_value();
            Ok(())
        }
    }
}

/// Separates the values of a natural key made of several properties.
const KEY_SEP: char = '\u{1f}';

/// Text of the natural key of the unique property `d` (D302): its value,
/// then the values of its `unique_with` properties; `None` if one is
/// missing. Equal to `natural_key_sql` read from the stored document.
pub fn natural_key(d: &PropertyDef, props: &Map<String, Value>) -> Option<String> {
    std::iter::once(&d.key)
        .chain(&d.unique_with)
        .map(|k| props.get(k).map(key_text))
        .collect::<Option<Vec<_>>>()
        .map(|v| v.join(&KEY_SEP.to_string()))
}

/// SQL reading `natural_key` from `objects.properties`, `None` for a key of
/// one property (`properties ->> key` then). NULL when a part is missing.
pub fn natural_key_sql(d: &PropertyDef) -> Option<String> {
    if d.unique_with.is_empty() {
        return None;
    }
    // Keys pass `valid_key` (letters, digits, `_`): safe inline.
    let parts: Vec<String> = std::iter::once(&d.key)
        .chain(&d.unique_with)
        .map(|k| format!("(properties ->> '{k}')"))
        .collect();
    Some(format!("({})", parts.join(" || chr(31) || ")))
}

pub fn valid_http_url(s: &str) -> bool {
    url::Url::parse(s).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
}

fn check_value(d: &PropertyDef, v: &Value) -> Result<Value, String> {
    let invalid = || FIELD_INVALID.to_string();
    if d.many {
        let items = v.as_array().ok_or_else(invalid)?;
        if items.len() > LIST_MAX {
            return Err(format!("{FIELD_MAX_LENGTH}:{LIST_MAX}"));
        }
        let one = PropertyDef {
            many: false,
            ..d.clone()
        };
        let mut out: Vec<Value> = Vec::with_capacity(items.len());
        for item in items {
            let item = check_value(&one, item)?;
            if out.contains(&item) {
                return Err("duplicate".to_string());
            }
            out.push(item);
        }
        return Ok(Value::Array(out));
    }
    // D1056: a phone number with the country it was entered in,
    // `{number, country}`, is stored in E.164 (an identifier's value too:
    // its kind then checks the form).
    let phone = d.normalize == Some(Normalize::Phone) || d.normalize_by.is_some();
    if let (PropertyKind::Text { .. }, true, Value::Object(o)) = (&d.kind, phone, v) {
        let field = |k: &str| o.get(k).and_then(Value::as_str);
        let (Some(number), Some(country)) = (field("number"), field("country")) else {
            return Err(invalid());
        };
        // The wasm front cannot convert: the server checks the value.
        if cfg!(not(feature = "phone")) {
            return Ok(v.clone());
        }
        return super::import::national_phone(number, country)
            .map(Value::String)
            .ok_or_else(invalid);
    }
    match (&d.kind, v) {
        (PropertyKind::Text { max_len }, Value::String(s)) => {
            let max = max_len.unwrap_or(TEXT_MAX_DEFAULT);
            if s.chars().count() > max {
                return Err(format!("{FIELD_MAX_LENGTH}:{max}"));
            }
            match d.normalize {
                Some(n) => match n.apply(s) {
                    t if t.is_empty() => Err(invalid()),
                    t => Ok(Value::String(t)),
                },
                None => Ok(Value::String(s.trim().to_string())),
            }
        }
        (PropertyKind::Number { min, max, .. }, Value::Number(n)) => {
            let x = n.as_f64().ok_or_else(invalid)?;
            if min.is_some_and(|m| x < m) || max.is_some_and(|m| x > m) {
                return Err(invalid());
            }
            Ok(v.clone())
        }
        (PropertyKind::Bool, Value::Bool(_)) => Ok(v.clone()),
        (PropertyKind::Date, Value::String(s)) if valid_date(s) => Ok(v.clone()),
        (PropertyKind::DateTime, Value::String(s)) if valid_date_time(s) => Ok(v.clone()),
        (PropertyKind::Enum { values }, Value::String(s)) if values.contains(s) => Ok(v.clone()),
        (PropertyKind::GeoPoint, Value::Object(o)) => {
            let lat = o.get("lat").and_then(Value::as_f64).ok_or_else(invalid)?;
            let lon = o.get("lon").and_then(Value::as_f64).ok_or_else(invalid)?;
            if o.len() != 2 || !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
                return Err(invalid());
            }
            Ok(v.clone())
        }
        (PropertyKind::GeoArea, Value::Object(_))
            if crate::geo_area::GeoArea::parse(v).is_some() =>
        {
            Ok(v.clone())
        }
        (PropertyKind::Url, Value::String(s)) if s.len() <= 2048 && valid_http_url(s) => {
            Ok(v.clone())
        }
        (PropertyKind::Ref { .. }, Value::String(s)) if uuid::Uuid::parse_str(s).is_ok() => {
            Ok(v.clone())
        }
        (PropertyKind::FuzzyTime, Value::Object(o)) => check_fuzzy(o).ok_or_else(invalid),
        (PropertyKind::Money, Value::Object(_)) => {
            Money::parse(v).map(|m| m.to_value()).ok_or_else(invalid)
        }
        (PropertyKind::Recurrence, Value::Object(_)) => super::recurrence::Recurrence::parse(v)
            .map(|r| r.to_value())
            .ok_or_else(invalid),
        _ => Err(invalid()),
    }
}

/// A `money` value. No implicit currency conversion anywhere: amounts add
/// up per currency only.
#[derive(Debug, Clone, PartialEq)]
pub struct Money {
    pub amount: f64,
    /// ISO 4217 code, upper case.
    pub currency: String,
    /// Known only as an estimate (a range, an order of magnitude).
    pub estimated: bool,
}

impl Money {
    pub fn parse(v: &Value) -> Option<Self> {
        let o = v.as_object()?;
        let amount = o.get("amount")?.as_f64().filter(|a| a.is_finite())?;
        let currency = o.get("currency")?.as_str()?;
        let estimated = match o.get("estimated") {
            None => false,
            Some(e) => e.as_bool()?,
        };
        let known = 2 + usize::from(o.contains_key("estimated"));
        (o.len() == known
            && currency.len() == 3
            && currency.bytes().all(|b| b.is_ascii_uppercase()))
        .then(|| Self {
            amount,
            currency: currency.to_string(),
            estimated,
        })
    }

    /// The value of a filter: the stored form, or `"500000 EUR"` as typed.
    pub fn of_filter(v: &Value) -> Option<Self> {
        let Some((amount, currency)) = v.as_str().and_then(|s| s.trim().rsplit_once(' ')) else {
            return Self::parse(v);
        };
        let amount: f64 = amount.trim().parse().ok()?;
        Self::parse(&serde_json::json!({"amount": amount, "currency": currency}))
    }

    pub fn to_value(&self) -> Value {
        let mut v = serde_json::json!({"amount": self.amount, "currency": self.currency});
        if self.estimated {
            v["estimated"] = Value::Bool(true);
        }
        v
    }
}

/// `fuzzy_time`: both bounds RFC 3339 in UTC (`Z`, so that they compare to
/// the second as text), `from <= to`, `instant` ⇒ `from == to`.
fn check_fuzzy(o: &Map<String, Value>) -> Option<Value> {
    let bound = |k: &str| {
        o.get(k)
            .and_then(Value::as_str)
            .filter(|s| valid_date_time(s) && s.ends_with(['Z', 'z']))
    };
    let (from, to) = (bound("from")?, bound("to")?);
    let precision = o.get("precision").and_then(Value::as_str)?;
    let second = |s: &str| s.get(..19).map(str::to_string);
    if o.len() != 3 || !FUZZY_PRECISIONS.contains(&precision) || second(from)? > second(to)? {
        return None;
    }
    if precision == "instant" && second(from)? != second(to)? {
        return None;
    }
    Some(Value::Object(o.clone()))
}

/// Bounds of a `fuzzy_time` entered as one start at a precision: `start` is
/// `YYYY-MM-DDTHH:MM` (UTC); the bounds cover the whole minute, hour, day,
/// month or year. `instant` is the start itself. `range` and `approx` take
/// both bounds from the user: `None` here.
pub fn fuzzy_bounds(precision: &str, start: &str) -> Option<(String, String)> {
    let num = |r: std::ops::Range<usize>| start.get(r)?.parse::<u32>().ok();
    let (y, mo, d, h, mi) = (
        num(0..4)?,
        num(5..7)?,
        num(8..10)?,
        num(11..13)?,
        num(14..16)?,
    );
    if !valid_date(start.get(..10)?) || h > 23 || mi > 59 {
        return None;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let month_days = match mo {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    let at = |y: u32, mo: u32, d: u32, h: u32, mi: u32, s: u32| {
        format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
    };
    Some(match precision {
        "instant" => (at(y, mo, d, h, mi, 0), at(y, mo, d, h, mi, 0)),
        "minute" => (at(y, mo, d, h, mi, 0), at(y, mo, d, h, mi, 59)),
        "hour" => (at(y, mo, d, h, 0, 0), at(y, mo, d, h, 59, 59)),
        "day" => (at(y, mo, d, 0, 0, 0), at(y, mo, d, 23, 59, 59)),
        "month" => (at(y, mo, 1, 0, 0, 0), at(y, mo, month_days, 23, 59, 59)),
        "year" => (at(y, 1, 1, 0, 0, 0), at(y, 12, 31, 23, 59, 59)),
        _ => return None,
    })
}

/// Validates a property document against its definitions and returns the
/// normalized document (`null` and empty strings drop the key). A `ref`
/// value is only checked for shape here: the backend checks the target.
pub fn check_values(
    defs: &[PropertyDef],
    values: &Map<String, Value>,
) -> Result<Map<String, Value>, FieldError> {
    let mut out = Map::new();
    for (k, v) in values {
        let Some(d) = defs.iter().find(|d| &d.key == k) else {
            return Err(err(k.clone(), FIELD_UNKNOWN));
        };
        let empty_list = d.many && v.as_array().is_some_and(Vec::is_empty);
        if v.is_null() || empty_list || v.as_str().is_some_and(|s| s.trim().is_empty()) {
            continue;
        }
        if d.kind.is_temporal() {
            return Err(err(k.clone(), FIELD_INVALID));
        }
        out.insert(k.clone(), check_value(d, v).map_err(|t| err(k.clone(), t))?);
    }
    for d in defs {
        let (Some(by), Some(Value::String(s))) = (&d.normalize_by, out.get(&d.key)) else {
            continue;
        };
        let Some(n) = out
            .get(&by.key)
            .and_then(Value::as_str)
            .and_then(|v| by.values.get(v))
        else {
            continue;
        };
        match n.apply(s) {
            t if t.is_empty() => return Err(err(d.key.clone(), FIELD_INVALID)),
            t => {
                out.insert(d.key.clone(), Value::String(t));
            }
        }
    }
    if let Some(d) = defs
        .iter()
        .find(|d| d.required && !out.contains_key(&d.key))
    {
        return Err(err(d.key.clone(), FIELD_REQUIRED));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn def(key: &str, kind: PropertyKind) -> PropertyDef {
        PropertyDef {
            lifecycle: Default::default(),
            constraint: None,
            many: false,
            names: Default::default(),
            description: String::new(),
            descriptions: Default::default(),
            key: key.into(),
            name: String::new(),
            kind,
            required: false,
            unique: false,
            pack: None,
            colors: Default::default(),
            labels: Default::default(),
            classification: Default::default(),
            contact_point: false,
            history: None,
            transitions: Vec::new(),
            due_hours: Default::default(),
            normalize: None,
            unique_with: Vec::new(),
            normalize_by: None,
            final_of: None,
            final_by: None,
            input_of: None,
        }
    }

    #[test]
    fn a_list_holds_values_of_its_kind_once_and_in_order() {
        let mut d = def(
            "codes",
            PropertyKind::Number {
                unit: None,
                min: Some(0.0),
                max: None,
            },
        );
        d.many = true;
        let ok = |v: Value| {
            check_values(
                std::slice::from_ref(&d),
                json!({ "codes": v }).as_object().unwrap(),
            )
        };
        assert_eq!(ok(json!([3, 1])).unwrap()["codes"], json!([3, 1]));
        assert_eq!(ok(json!([3, 3])).unwrap_err().1, "duplicate");
        assert!(ok(json!([-1])).is_err() && ok(json!(3)).is_err());
        assert!(
            !ok(json!([])).unwrap().contains_key("codes"),
            "an empty list is no value"
        );
        let many: Vec<u32> = (0..=LIST_MAX as u32).collect();
        assert_eq!(
            ok(json!(many)).unwrap_err().1,
            format!("{FIELD_MAX_LENGTH}:{LIST_MAX}")
        );
        // Only plain kinds: a value with its own date or source is a linked object (D1445).
        let mut geo = def("at", PropertyKind::GeoPoint);
        geo.many = true;
        assert!(check_defs(&[geo], "properties", &|_| true).is_err());
        d.unique = true;
        assert!(check_defs(&[d], "properties", &|_| true).is_err());
    }

    #[test]
    fn a_list_filter_takes_the_stored_form_and_fits_lists_only() {
        use super::super::api::{FilterOp, PropertyFilter};
        let mut d = def(
            "codes",
            PropertyKind::Number {
                unit: None,
                min: None,
                max: None,
            },
        );
        d.many = true;
        let plain = def("name", PropertyKind::Text { max_len: None });
        let defs = [d, plain];
        let f = |key: &str, op, value| PropertyFilter {
            key: key.into(),
            op,
            value,
        };
        let mut any = f("codes", FilterOp::ContainsAny, json!(["12", "x"]));
        assert_eq!(list_filter(defs.iter(), &mut any), Ok(()));
        assert_eq!(any.value, json!([12.0, "x"]));
        let refused = |mut x: PropertyFilter| list_filter(defs.iter(), &mut x).unwrap_err().0;
        assert_eq!(refused(f("codes", FilterOp::Eq, json!(12))), "op");
        assert_eq!(
            refused(f("name", FilterOp::ContainsAll, json!(["a"]))),
            "op"
        );
        assert_eq!(
            refused(f("codes", FilterOp::ContainsAll, json!([]))),
            "value"
        );
        let mut exists = f("codes", FilterOp::Exists, Value::Null);
        assert_eq!(list_filter(defs.iter(), &mut exists), Ok(()));
    }

    #[test]
    fn a_reference_is_stored_normalized() {
        let mut d = def("reference", PropertyKind::Text { max_len: Some(64) });
        d.normalize = Some(Normalize::Reference);
        let v = |s: &str| {
            check_values(
                std::slice::from_ref(&d),
                json!({ "reference": s }).as_object().unwrap(),
            )
        };
        assert_eq!(v(" ab-12.3/x ").unwrap()["reference"], "AB123X");
        assert_eq!(
            v("--").unwrap_err(),
            ("reference".to_string(), FIELD_INVALID.to_string())
        );
        let mut n = def(
            "n",
            PropertyKind::Number {
                unit: None,
                min: None,
                max: None,
            },
        );
        n.normalize = Some(Normalize::Reference);
        assert!(check_defs(&[n], "properties", &|_| true).is_err());
    }

    #[test]
    fn emails_and_phones_take_one_stored_form() {
        let e = |s| Normalize::Email.apply(s);
        assert_eq!(e("  Ann.Smith@Example.FR "), "ann.smith@example.fr");
        for bad in [
            "ann",
            "@x.fr",
            "ann@",
            "ann@x",
            "a b@x.fr",
            "a@x.fr;b@x.fr",
            "a@.fr",
        ] {
            assert_eq!(e(bad), "", "{bad}");
        }
        let p = |s| Normalize::Phone.apply(s);
        assert_eq!(p("+33 (0)6 12-34.56.78"), "+33612345678");
        assert_eq!(p("0033612345678"), "+33612345678");
        assert_eq!(p("+1 (415) 555-0100"), "+14155550100");
        // Without its country code a number is not one form: refused.
        for bad in ["06 12 34 56 78", "+33 6 12 ab", "+0612345678", "+123", ""] {
            assert_eq!(p(bad), "", "{bad}");
        }
    }

    #[cfg(feature = "phone")]
    #[test]
    fn a_national_phone_takes_the_country_it_was_entered_in() {
        let mut d = def("phone", PropertyKind::Text { max_len: Some(32) });
        d.normalize = Some(Normalize::Phone);
        let fr = json!({"number": "06 12 34 56 78", "country": "FR"});
        assert_eq!(check_value(&d, &fr), Ok(json!("+33612345678")));
        let be = json!({"number": "0470 12 34 56", "country": "BE"});
        assert_eq!(check_value(&d, &be), Ok(json!("+32470123456")));
        for bad in [
            json!({"number": "06 12 34 56 78", "country": "fr"}),
            json!({"number": "06 12", "country": "FR"}),
            json!({"number": "06 12 34 56 78"}),
        ] {
            assert!(check_value(&d, &bad).is_err(), "{bad}");
        }
    }

    fn identifier_defs() -> Vec<PropertyDef> {
        let mut kind = def(
            "kind",
            PropertyKind::Enum {
                values: vec!["email".into(), "phone".into(), "plate".into()],
            },
        );
        kind.required = true;
        let mut value = def("value", PropertyKind::Text { max_len: Some(255) });
        value.required = true;
        value.unique = true;
        value.unique_with = vec!["kind".into()];
        value.normalize_by = Some(NormalizeBy {
            key: "kind".into(),
            values: [
                ("email".to_string(), Normalize::Email),
                ("phone".to_string(), Normalize::Phone),
            ]
            .into(),
        });
        vec![kind, value]
    }

    #[test]
    fn an_identifier_value_is_stored_in_the_form_of_its_kind() {
        let defs = identifier_defs();
        assert!(check_defs(&defs, "properties", &|_| true).is_ok());
        let v = |kind: &str, value: &str| {
            check_values(
                &defs,
                json!({ "kind": kind, "value": value }).as_object().unwrap(),
            )
            .map(|m| m["value"].clone())
        };
        assert_eq!(v("email", " Ann@X.fr").unwrap(), json!("ann@x.fr"));
        assert_eq!(
            v("phone", "+33 6 12 34 56 78").unwrap(),
            json!("+33612345678")
        );
        assert_eq!(v("plate", " AB-123-CD ").unwrap(), json!("AB-123-CD"));
        assert_eq!(
            v("phone", "06 12 34 56 78").unwrap_err(),
            ("value".to_string(), FIELD_INVALID.to_string())
        );
    }

    #[test]
    fn a_profile_address_takes_its_network_form() {
        let p = |s| Normalize::ProfileUrl.apply(s);
        // Without a registered network: only the neutral tidying.
        assert_eq!(
            p(" http://example.org/u/Ann/#top"),
            "https://example.org/u/Ann"
        );
        assert_eq!(
            p("https://example.org/profile?id=12"),
            "https://example.org/profile?id=12"
        );
        assert_eq!(p("https://example.org/"), "https://example.org/");
        assert_eq!(p("ftp://example.org/a"), "");
        assert_eq!(p("not an address"), "");
    }

    #[test]
    fn filters_take_the_stored_form() {
        use crate::ontology::api::{FilterOp, PropertyFilter};
        let f = |key: &str, op: FilterOp, value: Value| PropertyFilter {
            key: key.into(),
            op,
            value,
        };
        let mut filters = vec![
            f("kind", FilterOp::Eq, json!("email")),
            f("value", FilterOp::Eq, json!(" Ann@X.fr")),
        ];
        normalize_filters(&identifier_defs(), &mut filters);
        assert_eq!(filters[1].value, json!("ann@x.fr"));
        // Without the kind, the form is unknown: left as given.
        let mut filters = vec![f("value", FilterOp::In, json!(["Ann@X.fr"]))];
        normalize_filters(&identifier_defs(), &mut filters);
        assert_eq!(filters[0].value, json!(["Ann@X.fr"]));
        let mut d = def("email", PropertyKind::Text { max_len: None });
        d.normalize = Some(Normalize::Email);
        let mut filters = vec![
            f("email", FilterOp::In, json!(["B@X.fr", "not one"])),
            f("email", FilterOp::Contains, json!("X.FR")),
        ];
        normalize_filters(&[d], &mut filters);
        assert_eq!(filters[0].value, json!(["b@x.fr", "not one"]));
        assert_eq!(filters[1].value, json!("X.FR"));
    }

    #[test]
    fn a_key_of_several_properties_joins_them() {
        let defs = identifier_defs();
        let props = json!({ "kind": "email", "value": "a@x.fr" });
        let props = props.as_object().unwrap();
        assert_eq!(
            natural_key(&defs[1], props).as_deref(),
            Some("a@x.fr\u{1f}email")
        );
        assert_eq!(natural_key(&defs[0], props), Some("email".into()));
        assert_eq!(natural_key(&defs[1], &Map::new()), None);
        assert_eq!(
            natural_key_sql(&defs[1]).as_deref(),
            Some("((properties ->> 'value') || chr(31) || (properties ->> 'kind'))")
        );
        assert_eq!(natural_key_sql(&defs[0]), None);
    }

    #[test]
    fn a_key_of_several_properties_needs_required_siblings() {
        let base = identifier_defs();
        let check = |defs: &[PropertyDef]| check_defs(defs, "properties", &|_| true).is_ok();
        let mut d = base.clone();
        d[0].required = false;
        assert!(!check(&d), "optional sibling");
        let mut d = base.clone();
        d[1].unique_with = vec!["nope".into()];
        assert!(!check(&d), "unknown sibling");
        let mut d = base.clone();
        d[1].unique_with = vec!["value".into()];
        assert!(!check(&d), "itself");
        let mut d = base.clone();
        d[1].unique = false;
        assert!(!check(&d), "not unique");
        let mut d = base.clone();
        d[1].normalize_by
            .as_mut()
            .unwrap()
            .values
            .insert("fax".into(), Normalize::Phone);
        assert!(!check(&d), "value outside the enum");
        let mut d = base;
        d[1].normalize = Some(Normalize::Reference);
        assert!(!check(&d), "two normalizations");
    }

    #[test]
    fn transitions_allow_declared_changes_only() {
        let t = |from: Option<&str>, to: &str| Transition {
            from: from.map(String::from),
            to: to.into(),
            by: None,
            permission: None,
            role: None,
            requires: Vec::new(),
            approval: Vec::new(),
        };
        let values = ["requested", "planned", "done"].map(String::from).to_vec();
        let mut status = def("status", PropertyKind::Enum { values });
        assert_eq!(
            check_transition(&status, Some("requested"), Some("done")),
            TransitionCheck::Free
        );
        status.transitions = vec![t(Some("requested"), "planned"), t(Some("planned"), "done")];
        assert_eq!(
            check_transition(&status, Some("requested"), Some("planned")),
            TransitionCheck::Allowed(&status.transitions[0])
        );
        assert_eq!(
            check_transition(&status, Some("requested"), Some("done")),
            TransitionCheck::Refused
        );
        assert_eq!(
            check_transition(&status, Some("done"), None),
            TransitionCheck::Refused
        );
        assert_eq!(
            check_transition(&status, Some("done"), Some("done")),
            TransitionCheck::Free
        );
        // No initial value declared: creation is free; once one is, it is the only way in.
        assert_eq!(
            check_transition(&status, None, Some("done")),
            TransitionCheck::Free
        );
        status.transitions.push(t(None, "requested"));
        assert_eq!(
            check_transition(&status, None, Some("done")),
            TransitionCheck::Refused
        );
        assert!(matches!(
            check_transition(&status, None, Some("requested")),
            TransitionCheck::Allowed(_)
        ));
        for by in [Performer::Human, Performer::Agent, Performer::Flow] {
            assert!(by.accepts(Some(Performer::Human)) && by.accepts(Some(by)));
            assert!(!by.accepts(None));
        }
        assert!(!Performer::Human.accepts(Some(Performer::Agent)));
        assert!(!Performer::Flow.accepts(Some(Performer::Agent)));
        let defs = |tr: Transition| {
            let mut s = status.clone();
            s.transitions = vec![tr];
            vec![s, def("report", PropertyKind::Text { max_len: None })]
        };
        let ok = Transition {
            role: Some("admin".into()),
            permission: Some("maintenance:validate".into()),
            requires: vec!["report".into()],
            ..t(Some("planned"), "done")
        };
        assert!(check_defs(&defs(ok.clone()), "p", &|_| true).is_ok());
        for bad in [
            t(Some("planned"), "unknown"),
            t(Some("done"), "done"),
            Transition {
                role: Some("boss".into()),
                ..ok.clone()
            },
            Transition {
                requires: vec!["nothing".into()],
                ..ok.clone()
            },
            Transition {
                from: None,
                approval: vec![super::super::proposal::ApprovalStep {
                    who: super::super::proposal::Assignee {
                        kind: super::super::proposal::AssigneeKind::Role,
                        reference: "owner".into(),
                    },
                    count: 1,
                }],
                ..ok.clone()
            },
        ] {
            assert!(
                check_defs(&defs(bad.clone()), "p", &|_| true).is_err(),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn stamp_history_is_the_servers_and_follows_the_value() {
        let mut stage = def(
            "stage",
            PropertyKind::Enum {
                values: vec!["new".into(), "won".into(), "lost".into()],
            },
        );
        stage.history = Some(PropertyHistory {
            entered_on: Some("entered".into()),
            closed_on: Some("closed".into()),
            closed_values: vec!["won".into(), "lost".into()],
            funnel: Vec::new(),
        });
        let defs = [stage];
        let map = |v: Value| v.as_object().unwrap().clone();
        let stamp = |before: Option<Value>, props: Value, today: &str| {
            let before = before.map(map);
            let mut props = map(props);
            stamp_history(&defs, before.as_ref(), &mut props, false, today);
            Value::Object(props)
        };
        // Created: a client's date is ignored.
        let a = stamp(
            None,
            json!({"stage": "new", "closed": "2000-01-01"}),
            "2026-01-01",
        );
        assert_eq!(a, json!({"stage": "new", "entered": "2026-01-01"}));
        // Unchanged: the date holds, whatever is sent.
        let b = stamp(
            Some(a.clone()),
            json!({"stage": "new", "entered": "2000-01-01"}),
            "2026-02-01",
        );
        assert_eq!(b, a);
        // Closed, then edited, then reopened.
        let c = stamp(Some(b), json!({"stage": "won"}), "2026-03-01");
        assert_eq!(
            c,
            json!({"stage": "won", "entered": "2026-03-01", "closed": "2026-03-01"})
        );
        let d = stamp(Some(c), json!({"stage": "lost"}), "2026-04-01");
        assert_eq!(
            d,
            json!({"stage": "lost", "entered": "2026-04-01", "closed": "2026-03-01"})
        );
        let e = stamp(Some(d), json!({"stage": "new"}), "2026-05-01");
        assert_eq!(e, json!({"stage": "new", "entered": "2026-05-01"}));
    }

    #[test]
    fn stamp_history_takes_the_dates_of_the_source() {
        let mut stage = def(
            "stage",
            PropertyKind::Enum {
                values: vec!["new".into(), "won".into()],
            },
        );
        stage.history = Some(PropertyHistory {
            entered_on: Some("entered".into()),
            closed_on: Some("closed".into()),
            closed_values: vec!["won".into()],
            funnel: Vec::new(),
        });
        let defs = [stage];
        let map = |v: Value| v.as_object().unwrap().clone();
        let stamp = |before: Value, source: Value| {
            let (before, source) = (map(before), map(source));
            let mut props = before.clone();
            props.extend(source);
            stamp_history(&defs, Some(&before), &mut props, true, "2026-03-01");
            Value::Object(props)
        };
        let won = json!({"stage": "won", "entered": "2025-06-02", "closed": "2025-06-01"});
        assert_eq!(stamp(json!({"stage": "new"}), won.clone()), won);
        // A date stamped at a first import is corrected, the stage unchanged.
        let late = json!({"stage": "won", "entered": "2026-01-01", "closed": "2026-01-01"});
        assert_eq!(stamp(late, won.clone()), won);
        // The source gives no date: the change is dated today, not from the old value.
        assert_eq!(
            stamp(
                json!({"stage": "new", "entered": "2025-01-01"}),
                json!({"stage": "won"})
            ),
            json!({"stage": "won", "entered": "2026-03-01", "closed": "2026-03-01"})
        );
        // Open: no closing date, even when the source sends one.
        assert_eq!(
            stamp(
                won,
                json!({"stage": "new", "entered": "2025-07-01", "closed": "2025-06-01"})
            ),
            json!({"stage": "new", "entered": "2025-07-01"})
        );
    }

    #[test]
    fn a_history_needs_an_internal_enum_and_date_properties() {
        let date = |key: &str| def(key, PropertyKind::Date);
        let mut stage = def(
            "stage",
            PropertyKind::Enum {
                values: vec!["new".into(), "won".into(), "lost".into()],
            },
        );
        let good = PropertyHistory {
            closed_on: Some("closed".into()),
            closed_values: vec!["won".into()],
            ..Default::default()
        };
        stage.history = Some(good.clone());
        let known = |_: &str| true;
        assert!(check_defs(&[stage.clone(), date("closed")], "p", &known).is_ok());
        // The date property does not exist.
        assert!(check_defs(&[stage.clone()], "p", &known).is_err());
        // A value the enum does not have.
        let mut bad = stage.clone();
        bad.history = Some(PropertyHistory {
            funnel: vec!["nope".into()],
            ..good
        });
        assert!(check_defs(&[bad, date("closed")], "p", &known).is_err());
        // A personal enum would put a personal value in the stream.
        let mut personal = stage.clone();
        personal.classification = Classification::Personal;
        assert!(check_defs(&[personal, date("closed")], "p", &known).is_err());
    }

    #[test]
    fn a_final_text_names_two_other_text_properties() {
        let text = |key: &str| def(key, PropertyKind::Text { max_len: None });
        let known = |_: &str| true;
        let fin = |of: &str, by: Option<&str>| PropertyDef {
            final_of: Some(of.into()),
            final_by: by.map(String::from),
            ..text("content")
        };
        let ok = [fin("draft", Some("author")), text("draft"), text("author")];
        assert!(check_defs(&ok, "p", &known).is_ok());
        for bad in [
            vec![fin("nope", None), text("draft")],
            vec![fin("content", None)],
            vec![fin("draft", Some("draft")), text("draft")],
            vec![
                fin("draft", Some("n")),
                text("draft"),
                def("n", PropertyKind::Bool),
            ],
            vec![
                PropertyDef {
                    final_of: Some("draft".into()),
                    ..def("c", PropertyKind::Bool)
                },
                text("draft"),
            ],
        ] {
            assert!(check_defs(&bad, "p", &known).is_err(), "{bad:?}");
        }
        let input = PropertyDef {
            input_of: Some("draft".into()),
            ..text("input")
        };
        assert!(check_defs(&[input.clone(), text("draft")], "p", &known).is_ok());
        assert!(check_defs(&[input], "p", &known).is_err());
    }

    fn pump() -> Vec<PropertyDef> {
        vec![
            PropertyDef {
                required: true,
                ..def("serial", PropertyKind::Text { max_len: Some(8) })
            },
            def(
                "flow",
                PropertyKind::Number {
                    unit: Some("m3/h".into()),
                    min: Some(0.0),
                    max: None,
                },
            ),
            def(
                "state",
                PropertyKind::Enum {
                    values: vec!["run".into(), "stop".into()],
                },
            ),
            def("since", PropertyKind::Date),
            def("seen", PropertyKind::DateTime),
            def("where", PropertyKind::GeoPoint),
            def("doc", PropertyKind::Url),
            def(
                "temperature",
                PropertyKind::Series {
                    metric: None,
                    unit: None,
                    min: None,
                    max: None,
                },
            ),
        ]
    }

    fn check(v: Value) -> Result<Map<String, Value>, FieldError> {
        check_values(&pump(), v.as_object().unwrap())
    }

    #[test]
    fn valid_document_is_normalized() {
        let out = check(json!({
            "serial": " P-12 ", "flow": 3.5, "state": "run", "since": "2026-03-01",
            "seen": "2026-03-01T10:00:00+02:00", "where": {"lat": 45.1, "lon": 5.7},
            "doc": "https://example.com/p12", "since_note": null
        }));
        assert_eq!(out, Err(("since_note".into(), FIELD_UNKNOWN.into())));
        let out = check(json!({"serial": " P-12 ", "flow": 3.5, "doc": ""})).unwrap();
        assert_eq!(out["serial"], json!("P-12"));
        assert!(!out.contains_key("doc"));
    }

    #[test]
    fn invalid_values_answer_tokens() {
        let e = |v: Value| check(v).unwrap_err();
        assert_eq!(e(json!({})), ("serial".into(), FIELD_REQUIRED.into()));
        assert_eq!(e(json!({"serial": "123456789"})).1, "max_length:8");
        assert_eq!(e(json!({"serial": "a", "flow": -1})).1, FIELD_INVALID);
        assert_eq!(e(json!({"serial": "a", "state": "x"})).1, FIELD_INVALID);
        assert_eq!(
            e(json!({"serial": "a", "since": "2026-13-01"})).1,
            FIELD_INVALID
        );
        assert_eq!(
            e(json!({"serial": "a", "seen": "2026-03-01"})).1,
            FIELD_INVALID
        );
        assert_eq!(
            e(json!({"serial": "a", "where": {"lat": 91, "lon": 0}})).1,
            FIELD_INVALID
        );
        assert_eq!(
            e(json!({"serial": "a", "doc": "javascript:alert(1)"})).1,
            FIELD_INVALID
        );
        assert_eq!(e(json!({"serial": "a", "temperature": 3})).1, FIELD_INVALID);
    }

    #[test]
    fn fuzzy_time_values() {
        let d = vec![def("occurred", PropertyKind::FuzzyTime)];
        let c = |v: Value| check_values(&d, json!({ "occurred": v }).as_object().unwrap());
        let ok = json!({"from": "2019-03-01T00:00:00Z", "to": "2019-03-31T23:59:59Z", "precision": "month"});
        assert_eq!(c(ok.clone()).unwrap()["occurred"], ok);
        let bad = [
            json!({"from": "2019-03-31T00:00:00Z", "to": "2019-03-01T00:00:00Z", "precision": "range"}),
            json!({"from": "2019-03-01T00:00:00Z", "to": "2019-03-01T00:00:01Z", "precision": "instant"}),
            json!({"from": "2019-03-01T00:00:00+02:00", "to": "2019-03-02T00:00:00Z", "precision": "day"}),
            json!({"from": "2019-03-01T00:00:00Z", "to": "2019-03-02T00:00:00Z", "precision": "week"}),
            json!({"from": "2019-03-01T00:00:00Z", "to": "2019-03-02T00:00:00Z", "precision": "day", "x": 1}),
            json!("2019-03-01"),
        ];
        for b in bad {
            assert_eq!(c(b.clone()).unwrap_err().1, FIELD_INVALID, "{b}");
        }
        let v = serde_json::to_value(&d[0]).unwrap();
        assert_eq!(serde_json::from_value::<PropertyDef>(v).unwrap(), d[0]);
    }

    #[test]
    fn money_values() {
        let d = vec![def("amount", PropertyKind::Money)];
        let c = |v: Value| check_values(&d, json!({ "amount": v }).as_object().unwrap());
        let ok = json!({"amount": 1250.5, "currency": "EUR"});
        assert_eq!(c(ok.clone()).unwrap()["amount"], ok);
        let est = json!({"amount": 3e6, "currency": "USD", "estimated": true});
        assert_eq!(c(est.clone()).unwrap()["amount"], est);
        // `estimated: false` is the default and is dropped.
        let f = c(json!({"amount": 1, "currency": "EUR", "estimated": false})).unwrap();
        assert_eq!(f["amount"], json!({"amount": 1.0, "currency": "EUR"}));
        let bad = [
            json!({"amount": 1, "currency": "eur"}),
            json!({"amount": 1, "currency": "EURO"}),
            json!({"amount": "1", "currency": "EUR"}),
            json!({"currency": "EUR"}),
            json!({"amount": 1, "currency": "EUR", "x": 1}),
            json!({"amount": 1, "currency": "EUR", "estimated": "yes"}),
            json!(12),
        ];
        for b in bad {
            assert_eq!(c(b.clone()).unwrap_err().1, FIELD_INVALID, "{b}");
        }
        let v = serde_json::to_value(&d[0]).unwrap();
        assert_eq!(serde_json::from_value::<PropertyDef>(v).unwrap(), d[0]);
    }

    #[test]
    fn fuzzy_bounds_cover_the_precision() {
        let b = |p: &str| fuzzy_bounds(p, "2024-02-10T21:35").unwrap();
        assert_eq!(
            b("instant"),
            ("2024-02-10T21:35:00Z".into(), "2024-02-10T21:35:00Z".into())
        );
        assert_eq!(b("hour").1, "2024-02-10T21:59:59Z");
        assert_eq!(
            b("day"),
            ("2024-02-10T00:00:00Z".into(), "2024-02-10T23:59:59Z".into())
        );
        assert_eq!(b("month").1, "2024-02-29T23:59:59Z");
        assert_eq!(
            fuzzy_bounds("month", "2023-02-10T00:00").unwrap().1,
            "2023-02-28T23:59:59Z"
        );
        assert_eq!(
            b("year"),
            ("2024-01-01T00:00:00Z".into(), "2024-12-31T23:59:59Z".into())
        );
        assert_eq!(fuzzy_bounds("range", "2024-02-10T21:35"), None);
        assert_eq!(fuzzy_bounds("day", "2024-13-10T21:35"), None);
        // Derived bounds always pass the validation.
        let d = vec![def("t", PropertyKind::FuzzyTime)];
        for p in ["instant", "minute", "hour", "day", "month", "year"] {
            let (from, to) = b(p);
            let v = json!({"t": {"from": from, "to": to, "precision": p}});
            assert!(check_values(&d, v.as_object().unwrap()).is_ok(), "{p}");
        }
    }

    #[test]
    fn colours_name_enum_values_from_the_palette() {
        let known = |_: &str| true;
        let status = |colors: &[(&str, &str)]| PropertyDef {
            colors: colors
                .iter()
                .map(|(v, c)| (v.to_string(), c.to_string()))
                .collect(),
            ..def(
                "status",
                PropertyKind::Enum {
                    values: vec!["client".into(), "target".into()],
                },
            )
        };
        assert!(check_defs(&[status(&[("client", "green")])], "p", &known).is_ok());
        for bad in [
            status(&[("client", "#00ff00")]),
            status(&[("other", "green")]),
        ] {
            assert_eq!(check_defs(&[bad], "p", &known).unwrap_err().0, "p.0.colors");
        }
        let text = PropertyDef {
            colors: [("a".to_string(), "green".to_string())].into(),
            ..def("t", PropertyKind::Text { max_len: None })
        };
        assert!(check_defs(&[text], "p", &known).is_err());
        assert_eq!(
            status(&[("client", "green")]).color_of(&json!("client")),
            Some("green")
        );
        assert_eq!(
            status(&[("client", "green")]).color_of(&json!("target")),
            None
        );
    }

    #[test]
    fn labels_translate_enum_values_without_renaming_them() {
        let known = |_: &str| true;
        let mut d = def(
            "status",
            PropertyKind::Enum {
                values: vec!["client".into(), "target".into()],
            },
        );
        d.labels.insert(
            "client".into(),
            [
                ("en".to_string(), "Customer".to_string()),
                ("fr".to_string(), "Client".to_string()),
            ]
            .into(),
        );
        assert!(check_defs(&[d.clone()], "p", &known).is_ok());
        assert_eq!(d.label_of("client", "fr-FR"), Some("Client"));
        assert_eq!(d.label_of("client", "de"), Some("Customer"));
        assert_eq!(d.label_of("target", "fr"), None);
        let mut bad = d.clone();
        bad.labels.insert("other".into(), Default::default());
        assert_eq!(check_defs(&[bad], "p", &known).unwrap_err().0, "p.0.labels");
        let back: PropertyDef = serde_json::from_value(serde_json::to_value(&d).unwrap()).unwrap();
        assert_eq!(back, d);
    }

    #[test]
    fn definitions_are_checked() {
        let known = |t: &str| t == "site";
        assert!(check_defs(&pump(), "properties", &known).is_ok());
        let bad = vec![def("Bad", PropertyKind::Bool)];
        assert_eq!(
            check_defs(&bad, "properties", &known).unwrap_err().0,
            "properties.0.key"
        );
        let dup = vec![def("a", PropertyKind::Bool), def("a", PropertyKind::Date)];
        assert_eq!(check_defs(&dup, "p", &known).unwrap_err().1, "duplicate");
        let r = vec![def(
            "site",
            PropertyKind::Ref {
                to_type: "nope".into(),
            },
        )];
        assert_eq!(check_defs(&r, "p", &known).unwrap_err().0, "p.0.to_type");
    }

    #[test]
    fn serde_shape_is_flat() {
        let d = def(
            "flow",
            PropertyKind::Number {
                unit: Some("m3/h".into()),
                min: None,
                max: None,
            },
        );
        let v = serde_json::to_value(&d).unwrap();
        assert_eq!(
            v,
            json!({"key": "flow", "name": "", "kind": "number", "unit": "m3/h", "required": false,
                "lifecycle": {"state": "active"}})
        );
        // A definition stored before D1246 still carries `indexed`: ignored.
        let mut old = v;
        old["indexed"] = json!(true);
        assert_eq!(serde_json::from_value::<PropertyDef>(old).unwrap(), d);
    }
}
