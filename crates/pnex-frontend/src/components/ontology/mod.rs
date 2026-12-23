//! Shared pieces of the ontology UI (ontology.md D186): labels of types
//! and link types, typed property inputs and values, the local graph view
//! and the "object page" link shown on the specialised pages.

pub mod action_dialog;
pub mod add_to_case;
pub mod batch_action;
pub mod filter_row;
pub mod gallery;
pub mod graph_view;
pub mod hierarchy;
pub mod lifecycle;
pub mod object_key;
pub mod object_link;
pub mod open_case;
pub mod page_from_template;
pub mod property_input;
pub mod ref_search;
pub mod set_picker;
pub mod type_plan;

use dioxus::prelude::*;
use dioxus_i18n::prelude::i18n;
use dioxus_i18n::t;
use pnex_core::ontology::api::ObjectTypeView;
use pnex_core::ontology::{LinkTypeDef, ObjectTypeDef};

use crate::components::icons;

/// `name` in the UI language when a translation exists (packs, O43).
pub fn tr(name: &str, names: &pnex_core::ontology::Names) -> String {
    pnex_core::ontology::localized(name, names, &crate::i18n::current_tag()).to_string()
}

/// Display name of a type: its own name, or the translated system key.
pub fn type_label(def: &ObjectTypeDef) -> String {
    if !def.name.trim().is_empty() {
        return tr(&def.name, &def.names);
    }
    key_label(&def.key)
}

/// Display name of a type key alone (`onto-type-<key>`, else the key).
pub fn key_label(key: &str) -> String {
    i18n()
        .try_translate(&format!("onto-type-{key}"))
        .unwrap_or_else(|_| key.to_string())
}

/// Label of a type key among the known types.
pub fn type_label_of(types: &[ObjectTypeView], key: &str) -> String {
    types
        .iter()
        .find(|t| t.def.key == key)
        .map(|t| type_label(&t.def))
        .unwrap_or_else(|| key_label(key))
}

/// Link label read from the source (`inverse` = read from the target).
pub fn link_label(def: Option<&LinkTypeDef>, key: &str, inverse: bool) -> String {
    let own = def.map(|d| {
        if inverse {
            (&d.inverse_name, &d.inverse_names)
        } else {
            (&d.name, &d.names)
        }
    });
    match own.filter(|(n, _)| !n.trim().is_empty()) {
        Some((n, names)) => tr(n, names),
        None => {
            let k = if inverse {
                format!("onto-link-{key}-inverse")
            } else {
                format!("onto-link-{key}")
            };
            i18n().try_translate(&k).unwrap_or_else(|_| key.to_string())
        }
    }
}

/// Translated precision of a `fuzzy_time` (`fuzzy-precision-<p>`).
pub fn precision_label(p: &str) -> String {
    i18n()
        .try_translate(&format!("fuzzy-precision-{p}"))
        .unwrap_or_else(|_| p.to_string())
}

/// A `fuzzy_time` value read at its precision: `2019-03` for a month,
/// `≈ a → b` for an approximation (UTC).
/// "1 250,50 EUR (estimé)", in the UI language.  english-guard: allow (French example)
pub fn money_label(v: &serde_json::Value) -> String {
    let Some(m) = pnex_core::ontology::schema::Money::parse(v) else {
        return v.to_string();
    };
    let amount = pnex_core::ontology::money::full_amount(
        m.amount,
        crate::i18n::current_tag().starts_with("fr"),
    );
    if m.estimated {
        format!(
            "{amount} {} {}",
            m.currency,
            t!("onto-money-estimated-mark")
        )
    } else {
        format!("{amount} {}", m.currency)
    }
}

pub fn fuzzy_label(v: &serde_json::Value) -> String {
    let get = |k: &str| {
        v.get(k)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
    };
    let (from, to, p) = (get("from"), get("to"), get("precision"));
    let cut = |s: &str, n: usize| s.get(..n).unwrap_or(s).replace('T', " ");
    match p {
        "year" => cut(from, 4),
        "month" => cut(from, 7),
        "day" => cut(from, 10),
        "hour" => format!("{} h", cut(from, 13)),
        "minute" | "instant" => cut(from, 16),
        "approx" => format!("≈ {} → {}", cut(from, 16), cut(to, 16)),
        _ => format!("{} → {}", cut(from, 16), cut(to, 16)),
    }
}

/// The drawing of a type's `icon` (a few names of the icon set), for the UI and the case
/// graph; an unknown name draws the cube.
pub fn icon_paths(icon: &str) -> &'static [&'static str] {
    match icon {
        "map-pin" => icons::MAP_PIN_PATHS,
        "workflow" => icons::WORKFLOW_PATHS,
        "database" => icons::DATABASE_PATHS,
        "cog" | "wrench" => icons::WRENCH_PATHS,
        "droplet" | "thermometer" => icons::THERMOMETER_PATHS,
        "cpu" => icons::CPU_PATHS,
        "building" => icons::BUILDING_PATHS,
        "user" => icons::USER_PATHS,
        "folder" => icons::FOLDER_PATHS,
        "image" => icons::IMAGE_PATHS,
        "layers" => icons::LAYERS_PATHS,
        "book" => icons::BOOK_OPEN_PATHS,
        "tag" => icons::TAG_PATHS,
        "radio" => icons::RADIO_PATHS,
        "camera" => icons::CAMERA_PATHS,
        "server" => icons::SERVER_PATHS,
        "globe" => icons::GLOBE_PATHS,
        "flag" => icons::FLAG_PATHS,
        "landmark" => icons::LANDMARK_PATHS,
        "newspaper" => icons::NEWSPAPER_PATHS,
        "file-text" => icons::FILE_TEXT_PATHS,
        "file" => icons::FILE_PATHS,
        "chart" => icons::CHART_LINE_PATHS,
        "package" | "box" => icons::PACKAGE_PATHS,
        "sparkles" => icons::SPARKLES_PATHS,
        "shield-alert" => icons::SHIELD_ALERT_PATHS,
        "play" => icons::PLAY_PATHS,
        "list" => icons::LIST_PATHS,
        "calendar" => icons::CALENDAR_PATHS,
        "activity" => icons::ACTIVITY_PATHS,
        _ => icons::CUBE_PATHS,
    }
}

/// Icon of a type from its `icon` name.
#[component]
pub fn TypeIcon(icon: String, class: Option<String>) -> Element {
    rsx! {
        svg {
            class: class.unwrap_or_else(|| "h-4 w-4".into()),
            xmlns: "http://www.w3.org/2000/svg",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            "stroke-width": "2",
            "stroke-linecap": "round",
            "stroke-linejoin": "round",
            for d in icon_paths(&icon) {
                path { d: *d }
            }
        }
    }
}

/// Icon names offered by the type editor.
pub const ICON_NAMES: &[&str] = &[
    "cube",
    "map-pin",
    "building",
    "workflow",
    "cog",
    "droplet",
    "cpu",
    "user",
    "folder",
    "image",
    "layers",
    "tag",
    "radio",
    "camera",
    "server",
    "globe",
    "book",
    "flag",
    "landmark",
    "newspaper",
    "file-text",
    "file",
    "chart",
    "package",
    "box",
    "sparkles",
    "shield-alert",
    "play",
    "list",
    "calendar",
    "activity",
    "database",
];

/// Icon of a system type key.
pub fn system_icon(key: &str) -> &'static str {
    match key {
        "device" => "cpu",
        "map_pin" => "map-pin",
        "media_asset" => "image",
        "dashboard" => "layers",
        "tour" => "camera",
        "flow" => "workflow",
        "doc" => "book",
        "folder" => "folder",
        "dataset" => "database",
        _ => "cube",
    }
}

pub fn icon_of(def: &ObjectTypeDef) -> String {
    if def.icon.is_empty() {
        system_icon(&def.key).to_string()
    } else {
        def.icon.clone()
    }
}

/// `YYYY-MM-DDTHH:MM` in UTC, as a datetime-local input takes it; an offset is converted,
/// never just cut off.
pub fn utc_minute(rfc3339: &str) -> String {
    match chrono::DateTime::parse_from_rfc3339(rfc3339) {
        Ok(t) => t
            .with_timezone(&chrono::Utc)
            .format("%Y-%m-%dT%H:%M")
            .to_string(),
        Err(_) => rfc3339.get(..16).unwrap_or_default().to_string(),
    }
}

/// Short date-time for tables (`YYYY-MM-DD HH:MM`, UTC).
pub fn short_time(rfc3339: &str) -> String {
    utc_minute(rfc3339).replace('T', " ")
}

/// Dot classes of a property colour token (D339); unknown → gray.
pub fn mark_class(color: &str) -> &'static str {
    match color {
        "green" => "bg-green-500",
        "amber" => "bg-amber-500",
        "red" => "bg-red-500",
        "blue" => "bg-signal-500",
        "violet" => "bg-violet-500",
        _ => "bg-gray-400",
    }
}

/// CSS colour of a property colour token, for SVG strokes (same palette as
/// [`mark_class`] and map.js).
pub fn tone_hex(color: &str) -> &'static str {
    match color {
        "green" => "var(--color-ok, #2b7a4b)",
        "amber" => "var(--color-warn, #c77700)",
        "red" => "var(--color-alarm, #b42318)",
        "blue" => "var(--color-signal, #0e7c9c)",
        "violet" => "var(--color-cat-3, #7b5a94)",
        _ => "var(--color-idle, #8793a0)",
    }
}

/// Display name of a property key, from the first type that has it.
pub fn property_name(types: &[ObjectTypeView], key: &str) -> String {
    types
        .iter()
        .flat_map(|t| t.def.properties.iter())
        .find(|p| p.key == key)
        .map(|p| tr(&p.name, &p.names))
        .unwrap_or_else(|| key.to_string())
}

/// Display form of an enum value: its key is user data (`non_conforme`),
/// shown as words (`Non conforme`); the stored value is unchanged.
pub fn enum_label(value: &str) -> String {
    let words = value.replace(['_', '-'], " ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Display form of an enum value of `def`: its label in the UI language
/// (D370), else the value as words.
pub fn value_label(def: &pnex_core::ontology::PropertyDef, value: &str) -> String {
    def.label_of(value, &crate::i18n::current_tag())
        .map(str::to_string)
        .unwrap_or_else(|| enum_label(value))
}

/// The attributes of a link in words, for a line under the other end: a labelled value says
/// enough alone, a number or a date needs its name. Where a fact comes from is left to the
/// Links tab.
pub fn link_facts(
    def: Option<&LinkTypeDef>,
    attributes: &serde_json::Map<String, serde_json::Value>,
) -> Vec<String> {
    use pnex_core::ontology::PropertyKind;
    let Some(def) = def else {
        return Vec::new();
    };
    def.attributes
        .iter()
        .filter(|p| p.key != "source" && p.key != "retrieved_on")
        .filter_map(|p| {
            let v = attributes.get(&p.key).filter(|v| !v.is_null())?;
            let name = tr(&p.name, &p.names);
            Some(match (&p.kind, v) {
                (PropertyKind::Enum { .. }, serde_json::Value::String(s)) => value_label(p, s),
                (PropertyKind::Money, _) => format!("{name} {}", money_label(v)),
                (_, serde_json::Value::String(s))
                    if matches!(p.kind, PropertyKind::Date | PropertyKind::DateTime) =>
                {
                    format!("{name} {s}")
                }
                (_, serde_json::Value::String(s)) => s.clone(),
                (_, serde_json::Value::Bool(true)) => name,
                (_, serde_json::Value::Bool(false)) => return None,
                _ => format!("{name} {v}"),
            })
        })
        .collect()
}

/// Display form of a mark's value: its label, else the value as words.
pub fn mark_label(value: &str, labels: &pnex_core::ontology::Names) -> String {
    if labels.is_empty() {
        return enum_label(value);
    }
    tr(&enum_label(value), labels)
}

/// Field errors of a `field-invalid` body.
pub fn field_errors(
    e: &crate::api::error::ApiError,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    e.fields().cloned()
}

/// Object picker of a type dashboard (D187): the objects of `type_key`;
/// the first one is selected when nothing is.
#[component]
pub fn ObjectPicker(type_key: String, selected: Signal<String>) -> Element {
    let mut selected = selected;
    let tk = type_key.clone();
    let first = use_resource(move || {
        let q = pnex_core::ontology::api::OntologyQuery {
            type_key: Some(tk.clone()),
            limit: Some(1),
            ..Default::default()
        };
        async move {
            let rows = crate::api::ontology::query(&q).await.ok()?.rows;
            rows.into_iter().next().map(|r| r.object.id)
        }
    });
    use_effect(move || {
        if let Some(Some(id)) = first.read().as_ref() {
            if selected.peek().is_empty() {
                selected.set(id.clone());
            }
        }
    });
    let label = key_label(&type_key);
    rsx! {
        div { class: "flex items-center gap-2 text-sm text-gray-700",
            span { "{label}" }
            ref_search::ObjectMenu {
                label: label.clone(),
                types: pnex_core::ontology::TypeSet::Only(vec![type_key]),
                value: selected(),
                testid: "dashboard-object-picker",
                on_pick: move |o: pnex_core::ontology::api::ObjectView| selected.set(o.id),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_label_turns_keys_into_words() {
        assert_eq!(enum_label("non_conforme"), "Non conforme");
        assert_eq!(enum_label("3x8"), "3x8");
        assert_eq!(enum_label("élevé-critique"), "Élevé critique");
        assert_eq!(enum_label(""), "");
    }

    /// Every icon a shipped pack declares is offered and drawn, none falls
    /// back to the cube unseen (cases.md requirement 21).
    #[test]
    fn every_pack_icon_is_drawn() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../pnex-backend/packs");
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
                continue;
            }
            for line in std::fs::read_to_string(&path).unwrap().lines() {
                if let Some(icon) = line.trim().strip_prefix("icon:") {
                    let icon = icon.trim();
                    assert!(
                        ICON_NAMES.contains(&icon),
                        "pack icon `{icon}` ({path:?}) falls back to the cube"
                    );
                }
            }
        }
        let src = include_str!("mod.rs");
        for name in ICON_NAMES.iter().filter(|n| **n != "cube") {
            let arm = [format!("\"{name}\" =>"), format!("\"{name}\" |")];
            assert!(
                arm.iter().any(|a| src.contains(a.as_str())),
                "`{name}` has no drawing in TypeIcon"
            );
        }
    }

    #[test]
    fn short_time_drops_seconds_and_zone() {
        assert_eq!(short_time("2026-10-18T06:00:00Z"), "2026-10-18 06:00");
    }

    #[test]
    fn a_time_with_an_offset_reads_in_utc() {
        assert_eq!(utc_minute("2026-10-18T14:00:00+02:00"), "2026-10-18T12:00");
        assert_eq!(utc_minute("2026-10-18T23:30:00-05:00"), "2026-10-19T04:30");
        assert_eq!(utc_minute("2026-10-18T14:00:00.5Z"), "2026-10-18T14:00");
        // Not a full date-time: cut as it is.
        assert_eq!(utc_minute("2026-10-18T14:00"), "2026-10-18T14:00");
        assert_eq!(utc_minute(""), "");
    }
}
