//! Typed property inputs and read-only values (D178). Inputs edit one key
//! of a shared property document; validation stays the shared
//! `pnex_core::ontology::schema::check_values` (same rules as the server).

use dioxus::prelude::*;
use dioxus_i18n::prelude::i18n;
use dioxus_i18n::t;
use pnex_core::ontology::schema::Normalize;
use pnex_core::ontology::{PropertyDef, PropertyKind};
use serde_json::{json, Map, Value};

const INPUT: &str = crate::components::ui::INPUT;

/// Label of a property: its name, else the translated system key (`onto-attr-<key>`), else its
/// key.
pub fn prop_label(d: &PropertyDef) -> String {
    if d.name.trim().is_empty() {
        i18n()
            .try_translate(&format!("onto-attr-{}", d.key))
            .unwrap_or_else(|_| d.key.clone())
    } else {
        super::tr(&d.name, &d.names)
    }
}

/// What a property means (ontology.md D1220), in the language of the reader; empty when
/// nobody wrote it.
pub fn prop_meaning(d: &PropertyDef) -> String {
    super::tr(&d.description, &d.descriptions)
}

fn set(mut doc: Signal<Map<String, Value>>, key: &str, v: Value) {
    let key = key.to_string();
    doc.with_mut(|m| {
        if v.is_null() {
            m.remove(&key);
        } else {
            m.insert(key, v);
        }
    });
}

fn text_of(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// An amount as people write it: spaces between the thousands, a comma or a point before
/// the decimals. `Ok(None)` = empty; `Err` = not an amount, which is never "no amount".
pub fn parse_amount(raw: &str) -> Result<Option<f64>, ()> {
    // `is_whitespace` covers U+00A0 and U+202F, the thousands separators of French text.
    let text: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if text.is_empty() {
        return Ok(None);
    }
    match text.replace(',', ".").parse::<f64>() {
        Ok(x) if x.is_finite() => Ok(Some(x)),
        _ => Err(()),
    }
}

/// What a number field shows: the text typed while it still means `current`, else `current`
/// (`5`, not `5.0`: the next digit goes after it).
fn number_shown(typed: &str, current: Option<&Value>) -> String {
    if typed.trim().parse::<f64>().ok() == current.and_then(Value::as_f64) {
        return typed.to_string();
    }
    let text = text_of(current);
    match text.strip_suffix(".0") {
        Some(whole) => whole.to_string(),
        None => text,
    }
}

/// A number typed as text: written back digit by digit, `5` would become `5.0`.
#[component]
fn NumberField(
    current: Option<Value>,
    #[props(default)] placeholder: Option<String>,
    on_text: EventHandler<String>,
) -> Element {
    let mut typed = use_signal(String::new);
    let value = number_shown(&typed.read(), current.as_ref());
    rsx! {
        input {
            r#type: "number",
            step: "any",
            class: INPUT,
            placeholder,
            value,
            oninput: move |e| {
                typed.set(e.value());
                on_text.call(e.value());
            },
        }
    }
}

/// One editable property.
#[component]
pub fn PropertyInput(
    def: PropertyDef,
    doc: Signal<Map<String, Value>>,
    #[props(default)] error: Option<String>,
) -> Element {
    let key = def.key.clone();
    let current = doc.read().get(&key).cloned();
    let label = prop_label(&def);
    let unit = match &def.kind {
        PropertyKind::Number { unit: Some(u), .. } => format!(" ({u})"),
        _ => String::new(),
    };
    let required = if def.required { " *" } else { "" };
    let meaning = prop_meaning(&def);
    // An amount that does not read stays in the document as typed: the check refuses it.
    let unread = !def.many
        && matches!(def.kind, PropertyKind::Money)
        && matches!(current, Some(Value::String(_)));
    let error = error.or_else(|| unread.then(|| t!("err-invalid").to_string()));
    rsx! {
        div { class: "min-w-0 wrap-anywhere", "data-prop": "{key}",
            label { class: "block text-xs font-medium text-gray-500 mb-1", "{label}{unit}{required}" }
            PropertyField { def: def.clone(), doc, current }
            if !meaning.is_empty() {
                p { class: "mt-1 text-xs text-gray-500", "{meaning}" }
            }
            if let Some(e) = error {
                p { class: "mt-1 text-xs text-red-600", "{e}" }
            }
        }
    }
}

#[component]
fn PropertyField(
    def: PropertyDef,
    doc: Signal<Map<String, Value>>,
    current: Option<Value>,
) -> Element {
    let key = def.key.clone();
    if def.many {
        return rsx! {
            ListField { def, doc, current }
        };
    }
    match def.kind.clone() {
        PropertyKind::Bool => {
            let checked = current.as_ref().and_then(Value::as_bool).unwrap_or(false);
            rsx! {
                input {
                    r#type: "checkbox",
                    class: "h-4 w-4",
                    checked,
                    onchange: move |e| set(doc, &key, Value::Bool(e.checked())),
                }
            }
        }
        PropertyKind::Number { .. } => rsx! {
            NumberField {
                current,
                on_text: move |text: String| {
                    let v = text
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .map(|n| json!(n))
                        .unwrap_or(Value::Null);
                    set(doc, &key, v);
                },
            }
        },
        PropertyKind::Enum { values } => {
            let value = text_of(current.as_ref());
            rsx! {
                select {
                    class: INPUT,
                    value: "{value}",
                    onchange: move |e| set(doc, &key, Value::String(e.value())),
                    option { value: "", "—" }
                    for v in values {
                        option { key: "{v}", value: "{v}", selected: v == value,
                            {super::value_label(&def, &v)}
                        }
                    }
                }
            }
        }
        PropertyKind::Ref { to_type } => {
            let value = text_of(current.as_ref());
            rsx! {
                super::ref_search::ObjectField {
                    label: prop_label(&def),
                    types: pnex_core::ontology::TypeSet::Only(vec![to_type]),
                    value,
                    on_change: move |id| set(doc, &key, Value::String(id)),
                }
            }
        }
        PropertyKind::GeoPoint => {
            let lat = current.as_ref().and_then(|v| v.get("lat")).cloned();
            let lon = current.as_ref().and_then(|v| v.get("lon")).cloned();
            let k2 = key.clone();
            rsx! {
                div { class: "flex gap-2",
                    NumberField {
                        current: lat,
                        placeholder: t!("onto-lat").to_string(),
                        on_text: move |text: String| geo_set(doc, &key, "lat", &text),
                    }
                    NumberField {
                        current: lon,
                        placeholder: t!("onto-lon").to_string(),
                        on_text: move |text: String| geo_set(doc, &k2, "lon", &text),
                    }
                }
            }
        }
        PropertyKind::GeoArea => rsx! {
            GeoAreaField { name: key.clone(), doc, current }
        },
        PropertyKind::Series { unit, .. } => {
            let unit = unit.unwrap_or_default();
            rsx! {
                p { class: "text-xs text-gray-500", {t!("onto-series-bound", unit : unit)} }
            }
        }
        PropertyKind::Events { stream } => rsx! {
            p { class: "text-xs text-gray-500", {t!("onto-events-bound", stream : stream)} }
        },
        PropertyKind::FuzzyTime => rsx! {
            FuzzyField { name: key.clone(), doc, current }
        },
        PropertyKind::Recurrence => rsx! {
            RecurrenceField { name: key.clone(), doc, current }
        },
        PropertyKind::Money => rsx! {
            MoneyField { name: key.clone(), doc, current }
        },
        PropertyKind::Text { .. } if def.normalize == Some(Normalize::Phone) => rsx! {
            PhoneField { name: key.clone(), doc, current }
        },
        kind => {
            let input_type = match kind {
                PropertyKind::Date => "date",
                PropertyKind::DateTime => "datetime-local",
                PropertyKind::Url => "url",
                _ => "text",
            };
            let is_dt = input_type == "datetime-local";
            let mut value = text_of(current.as_ref());
            if is_dt {
                value = super::utc_minute(&value);
            }
            rsx! {
                input {
                    r#type: input_type,
                    class: INPUT,
                    value,
                    oninput: move |e| {
                        let raw = e.value();
                        // datetime-local has no zone: the value is read as UTC.
                        let v = if is_dt && raw.len() == 16 { format!("{raw}:00Z") } else { raw };
                        set(doc, &key, Value::String(v));
                    },
                }
            }
        }
    }
}

/// The list `current` with `v` added at its end, or taken out when it holds it (D1445).
fn toggled(current: Option<&Value>, v: Value) -> Value {
    let mut items = current
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    match items.iter().position(|x| *x == v) {
        Some(i) => {
            items.remove(i);
        }
        None => items.push(v),
    }
    Value::Array(items)
}

/// A list property (D1445): ticks for an enum, else its values in order, each removable,
/// and a field that adds one.
#[component]
fn ListField(def: PropertyDef, doc: Signal<Map<String, Value>>, current: Option<Value>) -> Element {
    let key = def.key.clone();
    let mut draft = use_signal(String::new);
    let items = current
        .as_ref()
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if let PropertyKind::Enum { values } = def.kind.clone() {
        return rsx! {
            div { class: "flex flex-wrap gap-x-4 gap-y-1",
                for v in values {
                    label {
                        key: "{v}",
                        class: "inline-flex items-center gap-1.5 text-sm",
                        input {
                            r#type: "checkbox",
                            class: "h-4 w-4",
                            checked: items.contains(&Value::String(v.clone())),
                            onchange: {
                                let (key, v, current) = (key.clone(), v.clone(), current.clone());
                                move |_| set(doc, &key, toggled(current.as_ref(), Value::String(v.clone())))
                            },
                        }
                        {super::value_label(&def, &v)}
                    }
                }
            }
        };
    }
    let input_type = match def.kind {
        PropertyKind::Number { .. } => "number",
        PropertyKind::Date => "date",
        PropertyKind::Url => "url",
        _ => "text",
    };
    let number = input_type == "number";
    let add = {
        let (key, current) = (key.clone(), current.clone());
        move || {
            let raw = draft.read().trim().to_string();
            let v = match number {
                true => match raw.parse::<f64>() {
                    Ok(n) => json!(n),
                    Err(_) => return,
                },
                false if raw.is_empty() => return,
                false => Value::String(raw),
            };
            let held = current
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(|a| a.contains(&v));
            if !held {
                set(doc, &key, toggled(current.as_ref(), v));
            }
            draft.set(String::new());
        }
    };
    let mut add_key = add.clone();
    let mut add_click = add;
    let one = PropertyDef {
        many: false,
        ..def.clone()
    };
    rsx! {
        div { class: "space-y-1.5",
            if !items.is_empty() {
                ul { class: "flex flex-wrap gap-1.5",
                    for (i, v) in items.iter().cloned().enumerate() {
                        li {
                            key: "{i}",
                            class: "inline-flex max-w-full items-center gap-1 rounded-md border border-gray-300 px-2 py-0.5 text-sm",
                            PropertyValue { def: one.clone(), value: Some(v.clone()) }
                            button {
                                r#type: "button",
                                class: "text-gray-500 hover:text-red-600",
                                "aria-label": t!("onto-list-remove"),
                                onclick: {
                                    let (key, current) = (key.clone(), current.clone());
                                    move |_| set(doc, &key, toggled(current.as_ref(), v.clone()))
                                },
                                "×"
                            }
                        }
                    }
                }
            }
            div { class: "flex gap-2",
                input {
                    r#type: input_type,
                    step: "any",
                    class: INPUT,
                    value: "{draft}",
                    placeholder: t!("onto-list-add-hint"),
                    oninput: move |e| draft.set(e.value()),
                    onkeydown: move |e| {
                        if e.key() == Key::Named(NamedKey::Enter) {
                            e.prevent_default();
                            add_key();
                        }
                    },
                }
                button {
                    r#type: "button",
                    class: crate::components::ui::BTN_SECONDARY_SM,
                    onclick: move |_| add_click(),
                    {t!("onto-list-add")}
                }
            }
        }
    }
}

/// The area value of a circle form, `Null` until it is complete and valid.
fn circle_of(lat: &str, lon: &str, radius: &str) -> Value {
    let n = |s: &str| s.trim().parse::<f64>().ok();
    match (n(lat), n(lon), n(radius)) {
        (Some(lat), Some(lon), Some(r)) => {
            let v = json!({"center": {"lon": lon, "lat": lat}, "radius_m": r});
            if pnex_core::geo_area::GeoArea::parse(&v).is_some() {
                v
            } else {
                Value::Null
            }
        }
        _ => Value::Null,
    }
}

/// Polygon pasted as GeoJSON (a Polygon, or a Feature wrapping one),
/// `None` when it is not a valid area.
fn polygon_of(raw: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(raw.trim()).ok()?;
    let geometry = if v.get("type").and_then(Value::as_str) == Some("Feature") {
        v.get("geometry")?.clone()
    } else {
        v
    };
    let poly = json!({"type": "Polygon", "coordinates": geometry.get("coordinates")?});
    pnex_core::geo_area::GeoArea::parse(&poly).map(|_| poly)
}

/// `geo_area` entry (K29): a circle (centre and radius in metres) or a
/// polygon pasted as GeoJSON.
#[component]
fn GeoAreaField(name: String, doc: Signal<Map<String, Value>>, current: Option<Value>) -> Element {
    let c = current.clone().unwrap_or_default();
    let polygon = c.get("type").is_some();
    let num = |v: Option<&Value>| v.map(|n| n.to_string()).unwrap_or_default();
    let mut mode = use_signal(move || if polygon { "polygon" } else { "circle" }.to_string());
    let mut lat = use_signal(|| num(c.pointer("/center/lat")));
    let mut lon = use_signal(|| num(c.pointer("/center/lon")));
    let mut radius = use_signal(|| num(c.get("radius_m")));
    let pasted = if polygon {
        c.to_string()
    } else {
        String::new()
    };
    let mut raw = use_signal(move || pasted);
    let invalid = mode() == "polygon" && !raw().trim().is_empty() && polygon_of(&raw()).is_none();
    let (n1, n2, n3, n4) = (name.clone(), name.clone(), name.clone(), name.clone());
    rsx! {
        div { class: "flex flex-col gap-2",
            select {
                class: "{INPUT} sm:w-40",
                "data-testid": "geo-area-mode",
                onchange: move |e| mode.set(e.value()),
                option { value: "circle", selected: mode() == "circle", {t!("onto-area-circle")} }
                option { value: "polygon", selected: mode() == "polygon", {t!("onto-area-polygon")} }
            }
            if mode() == "circle" {
                div { class: "flex flex-wrap gap-2",
                    input {
                        r#type: "number",
                        step: "any",
                        class: INPUT,
                        placeholder: t!("onto-lat"),
                        value: lat(),
                        oninput: move |e| {
                            lat.set(e.value());
                            set(doc, &n1, circle_of(&lat(), &lon(), &radius()));
                        },
                    }
                    input {
                        r#type: "number",
                        step: "any",
                        class: INPUT,
                        placeholder: t!("onto-lon"),
                        value: lon(),
                        oninput: move |e| {
                            lon.set(e.value());
                            set(doc, &n2, circle_of(&lat(), &lon(), &radius()));
                        },
                    }
                    input {
                        r#type: "number",
                        step: "any",
                        min: "1",
                        class: INPUT,
                        placeholder: t!("onto-area-radius"),
                        value: radius(),
                        oninput: move |e| {
                            radius.set(e.value());
                            set(doc, &n3, circle_of(&lat(), &lon(), &radius()));
                        },
                    }
                }
            } else {
                textarea {
                    class: "{INPUT} font-mono text-xs",
                    rows: 4,
                    placeholder: t!("onto-area-geojson"),
                    value: raw(),
                    oninput: move |e| {
                        raw.set(e.value());
                        set(doc, &n4, polygon_of(&e.value()).unwrap_or(Value::Null));
                    },
                }
                if invalid {
                    p { class: "text-xs text-alarm", {t!("onto-area-invalid")} }
                }
            }
        }
    }
}

/// `money` entry: amount, ISO 4217 currency (EUR by default), estimated.
#[component]
fn MoneyField(name: String, doc: Signal<Map<String, Value>>, current: Option<Value>) -> Element {
    let m = current
        .as_ref()
        .and_then(pnex_core::ontology::schema::Money::parse);
    let mut amount = use_signal(|| match &m {
        Some(m) => m.amount.to_string(),
        None => text_of(current.as_ref()),
    });
    let mut currency = use_signal(|| m.as_ref().map_or("EUR".to_string(), |m| m.currency.clone()));
    let mut estimated = use_signal(|| m.as_ref().is_some_and(|m| m.estimated));
    let apply = move |a: String, c: String, e: bool| {
        let v = match parse_amount(&a) {
            Ok(Some(x)) => pnex_core::ontology::schema::Money {
                amount: x,
                currency: c.trim().to_uppercase(),
                estimated: e,
            }
            .to_value(),
            Ok(None) => Value::Null,
            Err(()) => Value::String(a),
        };
        set(doc, &name, v);
    };
    let (a1, a2, a3) = (apply.clone(), apply.clone(), apply);
    rsx! {
        div { class: "flex flex-wrap items-center gap-2",
            input {
                r#type: "text",
                inputmode: "decimal",
                class: "{INPUT} sm:w-40",
                "data-testid": "money-amount",
                "aria-label": t!("onto-money-amount"),
                value: "{amount}",
                oninput: move |e| {
                    amount.set(e.value());
                    a1(e.value(), currency(), estimated());
                },
            }
            input {
                r#type: "text",
                maxlength: 3,
                class: "{INPUT} w-20 font-mono",
                "data-testid": "money-currency",
                "aria-label": t!("onto-money-currency"),
                value: "{currency}",
                oninput: move |e| {
                    currency.set(e.value().to_uppercase());
                    a2(amount(), e.value(), estimated());
                },
            }
            label { class: "flex items-center gap-1 text-xs text-gray-600",
                input {
                    r#type: "checkbox",
                    checked: estimated(),
                    onchange: move |e| {
                        estimated.set(e.checked());
                        a3(amount(), currency(), e.checked());
                    },
                }
                {t!("onto-money-estimated")}
            }
        }
    }
}

/// ISO 3166-1 alpha-2 codes, the countries a phone number is entered in.
const COUNTRIES: &[&str] = &[
    "AD", "AE", "AF", "AG", "AI", "AL", "AM", "AO", "AQ", "AR", "AS", "AT", "AU", "AW", "AX", "AZ",
    "BA", "BB", "BD", "BE", "BF", "BG", "BH", "BI", "BJ", "BL", "BM", "BN", "BO", "BQ", "BR", "BS",
    "BT", "BV", "BW", "BY", "BZ", "CA", "CC", "CD", "CF", "CG", "CH", "CI", "CK", "CL", "CM", "CN",
    "CO", "CR", "CU", "CV", "CW", "CX", "CY", "CZ", "DE", "DJ", "DK", "DM", "DO", "DZ", "EC", "EE",
    "EG", "EH", "ER", "ES", "ET", "FI", "FJ", "FK", "FM", "FO", "FR", "GA", "GB", "GD", "GE", "GF",
    "GG", "GH", "GI", "GL", "GM", "GN", "GP", "GQ", "GR", "GS", "GT", "GU", "GW", "GY", "HK", "HM",
    "HN", "HR", "HT", "HU", "ID", "IE", "IL", "IM", "IN", "IO", "IQ", "IR", "IS", "IT", "JE", "JM",
    "JO", "JP", "KE", "KG", "KH", "KI", "KM", "KN", "KP", "KR", "KW", "KY", "KZ", "LA", "LB", "LC",
    "LI", "LK", "LR", "LS", "LT", "LU", "LV", "LY", "MA", "MC", "MD", "ME", "MF", "MG", "MH", "MK",
    "ML", "MM", "MN", "MO", "MP", "MQ", "MR", "MS", "MT", "MU", "MV", "MW", "MX", "MY", "MZ", "NA",
    "NC", "NE", "NF", "NG", "NI", "NL", "NO", "NP", "NR", "NU", "NZ", "OM", "PA", "PE", "PF", "PG",
    "PH", "PK", "PL", "PM", "PN", "PR", "PS", "PT", "PW", "PY", "QA", "RE", "RO", "RS", "RU", "RW",
    "SA", "SB", "SC", "SD", "SE", "SG", "SH", "SI", "SJ", "SK", "SL", "SM", "SN", "SO", "SR", "SS",
    "ST", "SV", "SX", "SY", "SZ", "TC", "TD", "TF", "TG", "TH", "TJ", "TK", "TL", "TM", "TN", "TO",
    "TR", "TT", "TV", "TW", "TZ", "UA", "UG", "UM", "US", "UY", "UZ", "VA", "VC", "VE", "VG", "VI",
    "VN", "VU", "WF", "WS", "YE", "YT", "ZA", "ZM", "ZW",
];

/// Name of a country in the UI language; its code off a browser.
fn country_name(code: &str) -> String {
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;
        let named = || -> Option<String> {
            let intl = js_sys::Reflect::get(&js_sys::global(), &"Intl".into()).ok()?;
            let ctor = js_sys::Reflect::get(&intl, &"DisplayNames".into()).ok()?;
            let opts = js_sys::Object::new();
            js_sys::Reflect::set(&opts, &"type".into(), &"region".into()).ok()?;
            let langs = js_sys::Array::of1(&crate::i18n::current_tag().into());
            let names = js_sys::Reflect::construct(
                ctor.dyn_ref::<js_sys::Function>()?,
                &js_sys::Array::of2(&langs, &opts),
            )
            .ok()?;
            let of: js_sys::Function = js_sys::Reflect::get(&names, &"of".into())
                .ok()?
                .dyn_into()
                .ok()?;
            of.call1(&names, &code.into()).ok()?.as_string()
        };
        named().unwrap_or_else(|| code.to_string())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        code.to_string()
    }
}

/// Phone entry (ontology-identity.md D1056): a number in international form is stored
/// as typed; a national one goes with the country picked here, and the
/// server stores it in E.164.
#[component]
fn PhoneField(name: String, doc: Signal<Map<String, Value>>, current: Option<Value>) -> Element {
    let (number0, country0) = match &current {
        Some(Value::Object(o)) => (
            o.get("number")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            o.get("country").and_then(Value::as_str).map(str::to_string),
        ),
        v => (text_of(v.as_ref()), None),
    };
    // The region of the UI language (fr-FR → FR) until one is picked.
    let region = crate::i18n::current_tag()
        .rsplit('-')
        .next()
        .unwrap_or("FR")
        .to_string();
    let mut number = use_signal(|| number0);
    let mut country = use_signal(|| country0.unwrap_or(region));
    let apply = move |n: String, c: String| {
        let t = n.trim();
        let v = if t.is_empty() {
            Value::Null
        } else if t.starts_with('+') || t.starts_with("00") {
            Value::String(t.to_string())
        } else {
            json!({ "number": t, "country": c })
        };
        set(doc, &name, v);
    };
    let a2 = apply.clone();
    rsx! {
        div { class: "flex flex-wrap items-center gap-2",
            select {
                class: "{INPUT} sm:w-56",
                "data-testid": "phone-country",
                "aria-label": t!("onto-phone-country"),
                onchange: move |e| {
                    country.set(e.value());
                    a2(number(), e.value());
                },
                for c in COUNTRIES {
                    option { key: "{c}", value: "{c}", selected: *c == country(),
                        "{country_name(c)} ({c})"
                    }
                }
            }
            input {
                r#type: "tel",
                class: "{INPUT} sm:flex-1",
                "data-testid": "phone-number",
                "aria-label": t!("onto-phone-number"),
                value: "{number}",
                oninput: move |e| {
                    number.set(e.value());
                    apply(e.value(), country());
                },
            }
        }
    }
}

/// `fuzzy_time` entry: a precision, then one start (the bounds cover the
/// precision) or, for a range or an approximation, two bounds. UTC.
#[component]
fn FuzzyField(name: String, doc: Signal<Map<String, Value>>, current: Option<Value>) -> Element {
    let get = |k: &str| {
        current
            .as_ref()
            .and_then(|v| v.get(k))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let init_p = Some(get("precision")).filter(|p| !p.is_empty());
    let mut precision = use_signal(move || init_p.unwrap_or_else(|| "day".to_string()));
    let mut start = use_signal(|| get("from").get(..16).unwrap_or_default().to_string());
    let mut end = use_signal(|| get("to").get(..16).unwrap_or_default().to_string());
    let two = matches!(precision().as_str(), "range" | "approx");
    let apply = move |p: String, a: String, b: String| {
        let bounds = match p.as_str() {
            "range" | "approx" if a.len() == 16 && b.len() == 16 => {
                Some((format!("{a}:00Z"), format!("{b}:00Z")))
            }
            _ => pnex_core::ontology::schema::fuzzy_bounds(&p, &a),
        };
        let v = match bounds {
            Some((from, to)) => json!({"from": from, "to": to, "precision": p}),
            None => Value::Null,
        };
        set(doc, &name, v);
    };
    let (a1, a2, a3) = (apply.clone(), apply.clone(), apply);
    rsx! {
        div { class: "flex flex-wrap gap-2",
            select {
                class: "{INPUT} sm:w-40",
                "data-testid": "fuzzy-precision",
                onchange: move |e| {
                    precision.set(e.value());
                    a1(e.value(), start(), end());
                },
                for p in pnex_core::ontology::schema::FUZZY_PRECISIONS {
                    option {
                        key: "{p}",
                        value: "{p}",
                        selected: p == precision(),
                        {super::precision_label(p)}
                    }
                }
            }
            input {
                r#type: "datetime-local",
                class: "{INPUT} sm:w-56",
                "data-testid": "fuzzy-from",
                value: "{start}",
                oninput: move |e| {
                    start.set(e.value());
                    a2(precision(), e.value(), end());
                },
            }
            if two {
                input {
                    r#type: "datetime-local",
                    class: "{INPUT} sm:w-56",
                    "data-testid": "fuzzy-to",
                    value: "{end}",
                    oninput: move |e| {
                        end.set(e.value());
                        a3(precision(), start(), e.value());
                    },
                }
            }
        }
    }
}

fn geo_set(mut doc: Signal<Map<String, Value>>, key: &str, axis: &str, raw: &str) {
    let n = raw.trim().parse::<f64>().ok();
    let key = key.to_string();
    let axis = axis.to_string();
    doc.with_mut(|m| {
        let mut point = m
            .get(&key)
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        match n {
            Some(n) => {
                point.insert(axis, json!(n));
            }
            None => {
                point.remove(&axis);
            }
        }
        if point.is_empty() {
            m.remove(&key);
        } else {
            m.insert(key, Value::Object(point));
        }
    });
}

/// Read-only rendering of a value. URLs are links only when http(s) (R11).
#[component]
pub fn PropertyValue(
    def: PropertyDef,
    value: Option<Value>,
    #[props(default)] ref_title: Option<String>,
) -> Element {
    let Some(v) = value else {
        return rsx! {
            span { class: "text-gray-500", "—" }
        };
    };
    if let (true, Value::Array(items)) = (def.many, &v) {
        let one = PropertyDef {
            many: false,
            ..def.clone()
        };
        return rsx! {
            span { class: "inline-flex flex-wrap gap-x-1",
                for (i, item) in items.iter().cloned().enumerate() {
                    span { key: "{i}",
                        PropertyValue { def: one.clone(), value: Some(item) }
                        if i + 1 < items.len() {
                            ","
                        }
                    }
                }
            }
        };
    }
    match (&def.kind, &v) {
        (PropertyKind::Url, Value::String(s)) if pnex_core::ontology::schema::valid_http_url(s) => {
            rsx! {
                a {
                    class: "text-signal-600 hover:underline break-all",
                    href: "{s}",
                    target: "_blank",
                    rel: "noopener noreferrer",
                    "{s}"
                }
            }
        }
        (PropertyKind::Bool, Value::Bool(b)) => {
            let text = if *b { t!("onto-yes") } else { t!("onto-no") };
            rsx! {
                span { "{text}" }
            }
        }
        (PropertyKind::GeoPoint, Value::Object(o)) => {
            let lat = o.get("lat").map(|v| v.to_string()).unwrap_or_default();
            let lon = o.get("lon").map(|v| v.to_string()).unwrap_or_default();
            rsx! {
                span { class: "font-mono", "{lat}, {lon}" }
            }
        }
        (PropertyKind::GeoArea, Value::Object(o)) => {
            let text = match o.get("radius_m") {
                Some(r) => t!("onto-area-circle-value", radius : r.to_string()).to_string(),
                None => t!("onto-area-polygon").to_string(),
            };
            rsx! {
                span { "{text}" }
            }
        }
        (PropertyKind::Number { unit, .. }, Value::Number(n)) => {
            let unit = unit.clone().unwrap_or_default();
            rsx! {
                span { class: "font-mono", "{n} {unit}" }
            }
        }
        (PropertyKind::Money, Value::Object(_)) => {
            let text = super::money_label(&v);
            rsx! {
                span { class: "font-mono", "{text}" }
            }
        }
        (PropertyKind::Recurrence, Value::Object(_)) => {
            let text = recurrence_label(&v);
            rsx! {
                span { "{text}" }
            }
        }
        (PropertyKind::FuzzyTime, Value::Object(_)) => {
            let text = super::fuzzy_label(&v);
            rsx! {
                span { class: "font-mono", "{text}" }
            }
        }
        (PropertyKind::Enum { .. }, Value::String(s)) => {
            let text = super::value_label(&def, s);
            rsx! {
                span { "{text}" }
            }
        }
        (PropertyKind::DateTime, Value::String(s)) => {
            let text = super::short_time(s);
            rsx! {
                span { class: "font-mono", "{text}" }
            }
        }
        (PropertyKind::Ref { .. }, Value::String(id)) => {
            let title = ref_title.unwrap_or_else(|| id.clone());
            let id = id.clone();
            rsx! {
                Link {
                    class: "text-signal-600 hover:underline",
                    to: crate::app::Route::OntologyObject {
                        id,
                    },
                    "{title}"
                }
            }
        }
        (_, Value::String(s)) => rsx! {
            span { class: "break-words", "{s}" }
        },
        _ => {
            let s = v.to_string();
            rsx! {
                span { "{s}" }
            }
        }
    }
}

const RECURRENCE_UNITS: [&str; 4] = ["day", "week", "month", "year"];
/// Dates shown under a recurrence being edited.
const RECURRENCE_PREVIEW: usize = 5;

/// "Every 3 months from 2026-01-15 (floating)".
pub fn recurrence_label(v: &Value) -> String {
    use pnex_core::ontology::recurrence::Recurrence;
    let Some(r) = Recurrence::parse(v) else {
        return v.to_string();
    };
    let unit = serde_json::to_value(r.unit)
        .ok()
        .and_then(|u| u.as_str().map(String::from))
        .unwrap_or_default();
    let mut s = t!(
        "onto-rec-summary", every : r.every, unit : unit, start : r.start.to_string()
    )
    .to_string();
    if let Some(u) = r.until {
        s.push_str(&t!("onto-rec-summary-until", until : u.to_string()));
    }
    if r.floating {
        s.push_str(&t!("onto-rec-summary-floating"));
    }
    s
}

/// The value of the recurrence form, `None` while incomplete or invalid.
fn build_recurrence(
    start: &str,
    every: &str,
    unit: &str,
    until: &str,
    floating: bool,
    days: &str,
    lead: &str,
) -> Option<pnex_core::ontology::recurrence::Recurrence> {
    let mut v = json!({"start": start, "unit": unit});
    if let Ok(n) = every.trim().parse::<u32>() {
        v["every"] = json!(n);
    }
    if let Ok(n) = days.trim().parse::<u32>() {
        v["days"] = json!(n);
    }
    if !until.is_empty() {
        v["until"] = json!(until);
    }
    if floating {
        v["floating"] = json!(true);
    }
    if let Ok(n) = lead.trim().parse::<u32>() {
        v["lead_days"] = json!(n);
    }
    pnex_core::ontology::recurrence::Recurrence::parse(&v)
}

/// `recurrence` entry: start, period, optional end, fixed or floating,
/// with a preview of the next dates computed by the shared core.
#[component]
fn RecurrenceField(
    name: String,
    doc: Signal<Map<String, Value>>,
    current: Option<Value>,
) -> Element {
    let get = |k: &str| current.as_ref().and_then(|v| v.get(k)).cloned();
    let s = |v: Option<Value>| {
        v.map(|v| {
            v.as_str()
                .map(String::from)
                .unwrap_or_else(|| v.to_string())
        })
    };
    let mut start = use_signal(|| s(get("start")).unwrap_or_default());
    let mut every = use_signal(|| s(get("every")).unwrap_or_else(|| "1".into()));
    let mut unit = use_signal(|| s(get("unit")).unwrap_or_else(|| "month".into()));
    let mut until = use_signal(|| s(get("until")).unwrap_or_default());
    let mut floating = use_signal(|| get("floating").and_then(|v| v.as_bool()).unwrap_or(false));
    let mut days = use_signal(|| s(get("days")).unwrap_or_else(|| "1".into()));
    let mut lead = use_signal(|| s(get("lead_days")).unwrap_or_default());
    let value = build_recurrence(
        &start(),
        &every(),
        &unit(),
        &until(),
        floating(),
        &days(),
        &lead(),
    );
    let next: Vec<String> = value
        .as_ref()
        .map(|r| {
            let today = chrono::Utc::now().date_naive();
            // Same as the server: an overdue first date of a floating plan stays.
            let today = if r.floating {
                r.start.min(today)
            } else {
                today
            };
            let far = today + chrono::Days::new(3660);
            r.dates(today, far, RECURRENCE_PREVIEW)
                .iter()
                .map(|d| d.to_string())
                .collect()
        })
        .unwrap_or_default();
    let next = next.join(" · ");
    // Signals read here: the document follows every edit.
    use_effect(move || {
        let r = build_recurrence(
            &start(),
            &every(),
            &unit(),
            &until(),
            floating(),
            &days(),
            &lead(),
        );
        set(doc, &name, r.map_or(Value::Null, |r| r.to_value()));
    });
    rsx! {
        div { class: "space-y-2",
            div { class: "flex flex-wrap items-center gap-2",
                span { class: "text-sm", {t!("onto-rec-every")} }
                input {
                    r#type: "number",
                    min: "1",
                    class: "{INPUT} sm:w-20",
                    "data-testid": "rec-every",
                    value: "{every}",
                    oninput: move |e| every.set(e.value()),
                }
                select {
                    class: "{INPUT} sm:w-32",
                    "data-testid": "rec-unit",
                    onchange: move |e| unit.set(e.value()),
                    for u in RECURRENCE_UNITS {
                        option { key: "{u}", value: "{u}", selected: u == unit(),
                            {t!("onto-rec-unit", unit : u)}
                        }
                    }
                }
                span { class: "text-sm", {t!("onto-rec-from")} }
                input {
                    r#type: "date",
                    class: "{INPUT} sm:w-40",
                    "data-testid": "rec-start",
                    value: "{start}",
                    oninput: move |e| start.set(e.value()),
                }
            }
            div { class: "flex flex-wrap items-center gap-2",
                span { class: "text-sm", {t!("onto-rec-until")} }
                input {
                    r#type: "date",
                    class: "{INPUT} sm:w-40",
                    value: "{until}",
                    oninput: move |e| until.set(e.value()),
                }
                span { class: "text-sm", {t!("onto-rec-days")} }
                input {
                    r#type: "number",
                    min: "1",
                    class: "{INPUT} sm:w-20",
                    value: "{days}",
                    oninput: move |e| days.set(e.value()),
                }
                span { class: "text-sm", {t!("onto-rec-lead")} }
                input {
                    r#type: "number",
                    min: "0",
                    class: "{INPUT} sm:w-20",
                    "data-testid": "rec-lead",
                    value: "{lead}",
                    oninput: move |e| lead.set(e.value()),
                }
            }
            label { class: "flex items-start gap-2 text-sm",
                input {
                    r#type: "checkbox",
                    "data-testid": "rec-floating",
                    checked: floating(),
                    onchange: move |e| floating.set(e.checked()),
                }
                span {
                    {t!("onto-rec-floating")}
                    span { class: "block text-xs text-gray-500", {t!("onto-rec-floating-help")} }
                }
            }
            if !next.is_empty() {
                p { class: "text-xs text-gray-500", "data-testid": "rec-next",
                    {t!("onto-rec-next", dates : next.clone())}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_amount_reads_as_people_write_it() {
        assert_eq!(parse_amount("12 000"), Ok(Some(12000.0)));
        assert_eq!(parse_amount("1\u{a0}234,50"), Ok(Some(1234.5)));
        assert_eq!(parse_amount("1\u{202f}234.50 "), Ok(Some(1234.5)));
        assert_eq!(parse_amount("-3,2"), Ok(Some(-3.2)));
        assert_eq!(parse_amount(" "), Ok(None));
    }

    #[test]
    fn a_bad_amount_is_not_an_empty_one() {
        for raw in ["abc", "12 k", "1,234.50", "NaN", "inf"] {
            assert_eq!(parse_amount(raw), Err(()), "{raw}");
        }
    }

    #[test]
    fn a_number_keeps_the_text_typed() {
        let v = json!(5.0);
        assert_eq!(number_shown("5", Some(&v)), "5");
        assert_eq!(number_shown("5.0", Some(&v)), "5.0");
        assert_eq!(number_shown("", Some(&v)), "5");
        // Changed elsewhere: the value wins over the text.
        assert_eq!(number_shown("7", Some(&json!(1.05))), "1.05");
        assert_eq!(number_shown("7", None), "");
        assert_eq!(number_shown("", None), "");
    }
}
