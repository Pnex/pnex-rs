//! Pure reducers of the dashboard document (`flow_editor/state.rs` school) —
//! **all** layout mutations go through here, never inline in the rsx.
//! Each reducer returns a new document; undo/redo (absent from the flow
//! editor, requested by PRD §5) stacks whole snapshots — a synoptic
//! weighs a few KB, simplicity wins.

use pnex_core::{
    CanvasSpec, DashboardFormat, DashboardLayout, MobilePage, MobileSection, SectionStyle,
    SourceRef, SymbolOptions, ThermoChartOptions, ThermoPressureUnit, Widget, WidgetOptions,
    WidgetTemplate, Wire,
};

use super::geometry::default_size;

/// New widget **placed from a template** — the instance is a
/// **snapshot** (D41): the template copy is final, editing or deleting
/// the model never affects this widget.
pub fn place_widget(
    layout: &mut DashboardLayout,
    template: &WidgetTemplate,
    id: String,
    x: i64,
    y: i64,
) {
    let (w, h) = default_size(&template.widget_type);
    let widget = template.to_widget(id, x, y, w, h);
    layout.widgets.push(widget);
}

/// Blank new widget (palette "+ New" button, outside the library) —
/// source to fill in the inspector.
/// Top-left corner of the first free `w`×`h` area of a desktop canvas
/// (row by row, 20 px grid, 16 px gap to the other widgets); `fallback`
/// when the canvas is full. Additions used to cascade by 24 px and stack
/// on top of each other.
pub fn free_slot(layout: &DashboardLayout, w: i64, h: i64, fallback: (i64, i64)) -> (i64, i64) {
    const MARGIN: i64 = 40;
    const GAP: i64 = 16;
    const STEP: i64 = 20;
    let width = layout.canvas.width.max(w + 2 * MARGIN);
    let height = layout.canvas.height.max(h + 2 * MARGIN);
    let overlaps = |x: i64, y: i64| {
        layout.widgets.iter().any(|o| {
            x < o.x + o.w + GAP && o.x < x + w + GAP && y < o.y + o.h + GAP && o.y < y + h + GAP
        })
    };
    let mut y = MARGIN;
    while y + h + MARGIN <= height {
        let mut x = MARGIN;
        while x + w + MARGIN <= width {
            if !overlaps(x, y) {
                return (x, y);
            }
            x += STEP;
        }
        y += STEP;
    }
    fallback
}

pub fn new_widget(layout: &mut DashboardLayout, id: String, widget_type: &str, x: i64, y: i64) {
    let (w, h) = default_size(widget_type);
    // thermo_chart: no empty "primary" source (sources come from the
    // cycle points, handled by the inspector); thermo options set.
    // text: likewise, no source — server-side validation rejects any
    // source on a text widget (`text_with_source`).
    let (source, thermo) = if widget_type == "thermo_chart" {
        (
            vec![],
            Some(ThermoChartOptions {
                diagram: "ph".into(),
                fluid: "R410A".into(),
                isolines: vec![],
                points: vec![],
                pressure: None,
                axis_decimals: None,
                pressure_unit: ThermoPressureUnit::default(),
            }),
        )
    } else if widget_type == "text"
        || widget_type == pnex_core::CHART
        || pnex_core::CONTROL_WIDGET_TYPES.contains(&widget_type)
        || pnex_core::APP_WIDGET_TYPES.contains(&widget_type)
    {
        // Control cards: the state source is optional (opt-in from the
        // inspector), the control itself is picked there.
        (vec![], None)
    } else {
        // Range bars aggregate over their own window: the source keeps a
        // valid preset only.
        let window = if widget_type == pnex_core::RANGE_BARS {
            "24h"
        } else {
            "1h"
        };
        (
            vec![SourceRef {
                object_property: None,
                objects: None,
                role: "primary".into(),
                metric: String::new(),
                device_id: String::new(),
                window: window.into(),
                memory: None,
                labels: Default::default(),
            }],
            None,
        )
    };
    layout.widgets.push(Widget {
        id,
        widget_type: widget_type.to_owned(),
        title: String::new(),
        x,
        y,
        w,
        h,
        source,
        options: WidgetOptions {
            thermo,
            aggregate: (widget_type == pnex_core::RANGE_BARS).then(Default::default),
            chart: (widget_type == pnex_core::CHART).then(Default::default),
            app: pnex_core::APP_WIDGET_TYPES
                .contains(&widget_type)
                .then(Default::default),
            ..Default::default()
        },
    });
}

/// New home card (D138): required roles at their default domain, one
/// empty source per required source role (picked in the inspector).
pub fn new_home_card(
    layout: &mut DashboardLayout,
    id: String,
    card: pnex_core::home::HomeCard,
    x: i64,
    y: i64,
) {
    let (w, h) = super::geometry::home_card_size(card);
    let source = card
        .source_roles()
        .iter()
        .filter(|r| r.required)
        .map(|r| SourceRef {
            object_property: None,
            objects: None,
            role: r.role.to_string(),
            metric: String::new(),
            device_id: String::new(),
            window: if card == pnex_core::home::HomeCard::Meter {
                "24h".into()
            } else {
                "1h".into()
            },
            memory: None,
            labels: Default::default(),
        })
        .collect();
    layout.widgets.push(Widget {
        id,
        widget_type: pnex_core::home::HOME_WIDGET_TYPE.to_owned(),
        title: String::new(),
        x,
        y,
        w,
        h,
        source,
        options: WidgetOptions {
            home: Some(pnex_core::home::HomeCardOptions::new(card)),
            ..Default::default()
        },
    });
}

/// New `symbol` widget of the catalog shape (static drawing, no source:
/// a live source is opt-in from the inspector). Size follows the aspect.
pub fn new_symbol(layout: &mut DashboardLayout, id: String, shape: &str, x: i64, y: i64) {
    let (w, h) = crate::components::symbols::default_size(shape);
    layout.widgets.push(Widget {
        id,
        widget_type: "symbol".to_owned(),
        title: String::new(),
        x,
        y,
        w,
        h,
        source: vec![],
        options: WidgetOptions {
            symbol: Some(SymbolOptions {
                shape: shape.to_owned(),
                ..Default::default()
            }),
            ..Default::default()
        },
    });
}

/// Moves (snap already applied by the caller on pointer-up).
pub fn move_widget(layout: &mut DashboardLayout, id: &str, x: i64, y: i64) {
    if let Some(w) = layout.widgets.iter_mut().find(|w| w.id == id) {
        w.x = x;
        w.y = y;
    }
}

/// Resizes (the widget stays inside the canvas — bounds checked at
/// validation).
pub fn resize_widget(layout: &mut DashboardLayout, id: &str, w: i64, h: i64) {
    if let Some(w0) = layout.widgets.iter_mut().find(|w| w.id == id) {
        w0.w = w;
        w0.h = h;
    }
}

/// Deletes a widget **and its attached lines** (an anchor without a
/// widget does not exist).
pub fn delete_widget(layout: &mut DashboardLayout, id: &str) {
    layout.widgets.retain(|w| w.id != id);
    for sec in &mut layout.sections {
        sec.items.retain(|i| i != id);
    }
    layout
        .wires
        .retain(|t| t.from.widget_id != id && t.to.widget_id != id);
}

/// Adds a line between two anchors (duplicates are ignored:
/// one line = one edge, `viz_links` school).
pub fn add_wire(layout: &mut DashboardLayout, wire: Wire) {
    let exists = layout.wires.iter().any(|t| {
        (t.from.widget_id == wire.from.widget_id
            && t.from.side == wire.from.side
            && t.to.widget_id == wire.to.widget_id
            && t.to.side == wire.to.side)
            || (t.from.widget_id == wire.to.widget_id
                && t.from.side == wire.to.side
                && t.to.widget_id == wire.from.widget_id
                && t.to.side == wire.from.side)
    });
    if !exists {
        layout.wires.push(wire);
    }
}

pub fn delete_wire(layout: &mut DashboardLayout, id: &str) {
    layout.wires.retain(|t| t.id != id);
}

// ─────────────────────────── Mobile composer (D124) ───────────────────────────

/// Next free section id (`s-N`, max + 1 of the existing ones).
pub fn next_section_id(layout: &DashboardLayout) -> String {
    let n = layout
        .sections
        .iter()
        .filter_map(|s| s.id.strip_prefix("s-"))
        .filter_map(|n| n.parse::<u32>().ok())
        .max()
        .unwrap_or(0);
    format!("s-{}", n + 1)
}

/// Appends a section; returns its id.
pub fn add_section(layout: &mut DashboardLayout, title: &str) -> String {
    add_section_on(layout, title, None)
}

/// Appends a section on `page` (D139; `None` = the first page).
pub fn add_section_on(layout: &mut DashboardLayout, title: &str, page: Option<&str>) -> String {
    let id = next_section_id(layout);
    layout.sections.push(MobileSection {
        id: id.clone(),
        title: title.to_owned(),
        items: vec![],
        page: page
            .filter(|p| layout.pages.first().is_some_and(|f| f.id != *p))
            .map(str::to_owned),
        ..Default::default()
    });
    id
}

/// Next free page id (`p-1`, `p-2`…).
fn next_page_id(layout: &DashboardLayout) -> String {
    let n = layout
        .pages
        .iter()
        .filter_map(|p| p.id.strip_prefix("p-"))
        .filter_map(|n| n.parse::<u32>().ok())
        .max()
        .unwrap_or(0);
    format!("p-{}", n + 1)
}

/// Adds a page (D139) with one empty section; the first call also turns
/// the implicit page into a real one titled `first_title`. Returns the new
/// page id and its section id.
pub fn add_page(layout: &mut DashboardLayout, first_title: &str, title: &str) -> (String, String) {
    if layout.pages.is_empty() {
        let id = next_page_id(layout);
        layout.pages.push(MobilePage {
            id,
            title: first_title.to_owned(),
            icon: Some("home-house".into()),
        });
    }
    let id = next_page_id(layout);
    layout.pages.push(MobilePage {
        id: id.clone(),
        title: title.to_owned(),
        icon: None,
    });
    let section = add_section_on(layout, "", Some(&id));
    (id, section)
}

pub fn rename_page(layout: &mut DashboardLayout, id: &str, title: &str) {
    if let Some(p) = layout.pages.iter_mut().find(|p| p.id == id) {
        p.title = title.to_owned();
    }
}

pub fn set_page_icon(layout: &mut DashboardLayout, id: &str, icon: Option<String>) {
    if let Some(p) = layout.pages.iter_mut().find(|p| p.id == id) {
        p.icon = icon;
    }
}

/// Removes a page; its sections move to the first remaining page. With a
/// single page left, the dashboard goes back to the implicit page.
pub fn delete_page(layout: &mut DashboardLayout, id: &str) {
    let Some(pos) = layout.pages.iter().position(|p| p.id == id) else {
        return;
    };
    layout.pages.remove(pos);
    for sec in &mut layout.sections {
        if sec.page.as_deref() == Some(id) {
            sec.page = None;
        }
    }
    if layout.pages.len() == 1 {
        layout.pages.clear();
        for sec in &mut layout.sections {
            sec.page = None;
        }
    }
    // The first page holds the sections without page.
    if let Some(first) = layout.pages.first().map(|p| p.id.clone()) {
        for sec in &mut layout.sections {
            if sec.page.as_deref() == Some(first.as_str()) {
                sec.page = None;
            }
        }
    }
}

/// Moves a section to `page` (`None` or the first page = no explicit page).
pub fn set_section_page(layout: &mut DashboardLayout, id: &str, page: Option<&str>) {
    let first = layout.pages.first().map(|p| p.id.clone());
    if let Some(sec) = layout.sections.iter_mut().find(|s| s.id == id) {
        sec.page = page
            .filter(|p| Some(p.to_string()) != first)
            .map(str::to_owned);
    }
}

pub fn set_section_style(layout: &mut DashboardLayout, id: &str, style: SectionStyle) {
    if let Some(sec) = layout.sections.iter_mut().find(|s| s.id == id) {
        sec.style = style;
    }
}

pub fn set_section_icon(layout: &mut DashboardLayout, id: &str, icon: Option<String>) {
    if let Some(sec) = layout.sections.iter_mut().find(|s| s.id == id) {
        sec.icon = icon;
    }
}

/// Ready-made mobile dashboards (D141): home cards placed in rooms and
/// pages, sources left to pick ("to configure" until then).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeTemplate {
    Home,
    Energy,
    Security,
    Garden,
}

#[cfg(test)]
impl HomeTemplate {
    pub const ALL: [HomeTemplate; 4] = [
        HomeTemplate::Home,
        HomeTemplate::Energy,
        HomeTemplate::Security,
        HomeTemplate::Garden,
    ];
}

/// One card of a template: kind, title key, binary variant.
type TplCard = (
    pnex_core::home::HomeCard,
    &'static str,
    Option<&'static str>,
);
/// One section: title key, icon, style, cards.
type TplSection = (&'static str, &'static str, SectionStyle, &'static [TplCard]);
/// One page: title key, icon, sections.
type TplPage = (&'static str, &'static str, &'static [TplSection]);

fn template_pages(t: HomeTemplate) -> &'static [TplPage] {
    use pnex_core::home::HomeCard::*;
    use SectionStyle::*;
    match t {
        HomeTemplate::Home => &[
            (
                "tpl-page-home",
                "home-house",
                &[
                    (
                        "",
                        "home-house",
                        Chips,
                        &[
                            (Weather, "tpl-weather", None),
                            (ThermoHygro, "tpl-outside", None),
                        ],
                    ),
                    (
                        "tpl-living-room",
                        "home-sofa",
                        Room,
                        &[
                            (Light, "tpl-ceiling-light", None),
                            (Thermostat, "tpl-heating", None),
                            (Cover, "tpl-shutter", None),
                        ],
                    ),
                    (
                        "tpl-kitchen",
                        "home-kitchen",
                        Room,
                        &[
                            (Light, "tpl-ceiling-light", None),
                            (Appliance, "tpl-dishwasher", None),
                        ],
                    ),
                    (
                        "tpl-bedroom",
                        "home-bed",
                        Room,
                        &[
                            (ThermoHygro, "tpl-room-climate", None),
                            (Light, "tpl-bedside-light", None),
                            (Cover, "tpl-shutter", None),
                        ],
                    ),
                    (
                        "tpl-scenes",
                        "home-scene",
                        Cards,
                        &[
                            (Scene, "tpl-scene-night", None),
                            (Scene, "tpl-scene-away", None),
                        ],
                    ),
                ],
            ),
            (
                "tpl-page-security",
                "home-shield",
                &[
                    (
                        "tpl-alarm",
                        "home-shield",
                        Cards,
                        &[(Alarm, "tpl-alarm", None), (Lock, "tpl-front-door", None)],
                    ),
                    (
                        "tpl-openings",
                        "home-door",
                        Cards,
                        &[
                            (Binary, "tpl-front-door", Some("door")),
                            (Binary, "tpl-window", Some("window")),
                        ],
                    ),
                ],
            ),
        ],
        HomeTemplate::Energy => &[(
            "tpl-page-energy",
            "home-bolt",
            &[
                ("", "home-bolt", Chips, &[(Power, "tpl-house-power", None)]),
                (
                    "tpl-flows",
                    "home-solar",
                    Cards,
                    &[(EnergyFlow, "tpl-energy-flow", None)],
                ),
                (
                    "tpl-meters",
                    "home-meter",
                    Cards,
                    &[
                        (Meter, "tpl-electricity", None),
                        (Meter, "tpl-water", None),
                        (Meter, "tpl-gas", None),
                    ],
                ),
                (
                    "tpl-appliances",
                    "home-washer",
                    Cards,
                    &[
                        (Appliance, "tpl-washer", None),
                        (Power, "tpl-heat-pump", None),
                    ],
                ),
            ],
        )],
        HomeTemplate::Security => &[(
            "tpl-page-security",
            "home-shield",
            &[
                (
                    "",
                    "home-shield",
                    Chips,
                    &[
                        (Binary, "tpl-front-door", Some("door")),
                        (Binary, "tpl-motion", Some("motion")),
                    ],
                ),
                (
                    "tpl-alarm",
                    "home-shield-check",
                    Cards,
                    &[(Alarm, "tpl-alarm", None)],
                ),
                (
                    "tpl-access",
                    "home-key",
                    Cards,
                    &[
                        (Lock, "tpl-front-door", None),
                        (Gate, "tpl-gate", None),
                        (Gate, "tpl-garage", None),
                    ],
                ),
                (
                    "tpl-detectors",
                    "home-smoke",
                    Cards,
                    &[
                        (Binary, "tpl-smoke", Some("smoke")),
                        (Binary, "tpl-leak", Some("leak")),
                        (Binary, "tpl-window", Some("window")),
                    ],
                ),
            ],
        )],
        HomeTemplate::Garden => &[(
            "tpl-page-garden",
            "home-tree",
            &[
                ("", "home-sun", Chips, &[(Weather, "tpl-weather", None)]),
                (
                    "tpl-watering",
                    "home-sprinkler",
                    Cards,
                    &[
                        (Irrigation, "tpl-zone-1", None),
                        (Irrigation, "tpl-zone-2", None),
                    ],
                ),
                (
                    "tpl-pool",
                    "home-pool",
                    Cards,
                    &[
                        (ThermoHygro, "tpl-pool-water", None),
                        (Appliance, "tpl-pool-pump", None),
                        (Light, "tpl-pool-light", None),
                    ],
                ),
            ],
        )],
    }
}

/// Mobile layout of a template; `label` translates the template keys.
pub fn template_layout(t: HomeTemplate, label: impl Fn(&str) -> String) -> DashboardLayout {
    let mut l = DashboardLayout {
        format: DashboardFormat::Mobile,
        ..Default::default()
    };
    let pages = template_pages(t);
    let multi = pages.len() > 1;
    let mut n = 0u32;
    for (page_key, page_icon, sections) in pages {
        let page_id = if multi {
            let id = next_page_id(&l);
            l.pages.push(MobilePage {
                id: id.clone(),
                title: label(page_key),
                icon: Some((*page_icon).to_string()),
            });
            Some(id)
        } else {
            None
        };
        for (title_key, icon, style, cards) in sections.iter() {
            let title = if title_key.is_empty() {
                String::new()
            } else {
                label(title_key)
            };
            let sid = add_section_on(&mut l, &title, page_id.as_deref());
            set_section_icon(&mut l, &sid, Some((*icon).to_string()));
            set_section_style(&mut l, &sid, *style);
            for (card, card_title, variant) in cards.iter() {
                n += 1;
                let id = next_id("w", n);
                new_home_card(&mut l, id.clone(), *card, 0, 0);
                place_in_section(&mut l, &id, Some(&sid));
                set_span(&mut l, &id, card.default_span());
                if let Some(w) = l.widgets.iter_mut().find(|w| w.id == id) {
                    w.title = label(card_title);
                    if let (Some(v), Some(h)) = (variant, w.options.home.as_mut()) {
                        h.variant = Some((*v).to_string());
                    }
                }
            }
        }
    }
    l
}

/// Sections of `page` (`None` = first / implicit page), in order.
pub fn sections_of_page<'a>(
    layout: &'a DashboardLayout,
    page: Option<&str>,
) -> Vec<&'a MobileSection> {
    let page = page.or_else(|| layout.pages.first().map(|p| p.id.as_str()));
    layout
        .sections
        .iter()
        .filter(|s| layout.page_of(s) == page)
        .collect()
}

pub fn rename_section(layout: &mut DashboardLayout, id: &str, title: &str) {
    if let Some(sec) = layout.sections.iter_mut().find(|s| s.id == id) {
        sec.title = title.to_owned();
    }
}

/// Removes a section; its cards join the previous section (the next one
/// for the first). The last section is never removed (a card always has
/// a home).
pub fn delete_section(layout: &mut DashboardLayout, id: &str) {
    if layout.sections.len() < 2 {
        return;
    }
    let Some(pos) = layout.sections.iter().position(|s| s.id == id) else {
        return;
    };
    let removed = layout.sections.remove(pos);
    let target = pos.saturating_sub(1).min(layout.sections.len() - 1);
    if pos == 0 {
        let mut items = removed.items;
        items.append(&mut layout.sections[0].items);
        layout.sections[0].items = items;
    } else {
        layout.sections[target].items.extend(removed.items);
    }
}

/// Moves a section up (`-1`) or down (`+1`).
pub fn shift_section(layout: &mut DashboardLayout, id: &str, delta: i32) {
    let Some(pos) = layout.sections.iter().position(|s| s.id == id) else {
        return;
    };
    let to = pos as i64 + i64::from(delta);
    if to < 0 || to >= layout.sections.len() as i64 {
        return;
    }
    layout.sections.swap(pos, to as usize);
}

/// Puts a card at the end of `section` (the last section when `None` or
/// unknown; a first section is created when there is none).
pub fn place_in_section(layout: &mut DashboardLayout, widget_id: &str, section: Option<&str>) {
    for sec in &mut layout.sections {
        sec.items.retain(|i| i != widget_id);
    }
    if layout.sections.is_empty() {
        add_section(layout, "");
    }
    let pos = section
        .and_then(|id| layout.sections.iter().position(|s| s.id == id))
        .unwrap_or(layout.sections.len() - 1);
    layout.sections[pos].items.push(widget_id.to_owned());
}

/// Moves a card into `section` at `index` (clamped; drag and drop).
pub fn move_card(layout: &mut DashboardLayout, widget_id: &str, section: &str, index: usize) {
    if !layout.sections.iter().any(|s| s.id == section) {
        return;
    }
    for sec in &mut layout.sections {
        sec.items.retain(|i| i != widget_id);
    }
    if let Some(sec) = layout.sections.iter_mut().find(|s| s.id == section) {
        let index = index.min(sec.items.len());
        sec.items.insert(index, widget_id.to_owned());
    }
}

/// Moves a card just before `before_id` (drop on a card; any section).
pub fn move_card_before(layout: &mut DashboardLayout, widget_id: &str, before_id: &str) {
    if widget_id == before_id || card_position(layout, before_id).is_none() {
        return;
    }
    for sec in &mut layout.sections {
        sec.items.retain(|i| i != widget_id);
    }
    if let Some((section, index)) = card_position(layout, before_id) {
        if let Some(sec) = layout.sections.iter_mut().find(|s| s.id == section) {
            sec.items.insert(index, widget_id.to_owned());
        }
    }
}

/// Section id and index of a card.
pub fn card_position(layout: &DashboardLayout, widget_id: &str) -> Option<(String, usize)> {
    layout.sections.iter().find_map(|s| {
        s.items
            .iter()
            .position(|i| i == widget_id)
            .map(|p| (s.id.clone(), p))
    })
}

/// Moves a card one step back (`-1`) or forward (`+1`); past the edge of
/// its section it joins the end of the previous / the start of the next.
pub fn shift_card(layout: &mut DashboardLayout, widget_id: &str, delta: i32) {
    let Some(si) = layout
        .sections
        .iter()
        .position(|s| s.items.iter().any(|i| i == widget_id))
    else {
        return;
    };
    let items = &mut layout.sections[si].items;
    let pos = items.iter().position(|i| i == widget_id).unwrap_or(0);
    let to = pos as i64 + i64::from(delta);
    if to >= 0 && (to as usize) < items.len() {
        items.swap(pos, to as usize);
        return;
    }
    let card = items.remove(pos);
    if to < 0 && si > 0 {
        layout.sections[si - 1].items.push(card);
    } else if to >= 0 && si + 1 < layout.sections.len() {
        layout.sections[si + 1].items.insert(0, card);
    } else {
        // No neighbour section: the card stays where it was.
        layout.sections[si].items.insert(pos, card);
    }
}

/// Card width on mobile: 1 = half, 2 = full row.
pub fn set_span(layout: &mut DashboardLayout, widget_id: &str, span: u8) {
    if let Some(w) = layout.widgets.iter_mut().find(|w| w.id == widget_id) {
        w.options.span = Some(span.clamp(1, 2));
    }
}

/// Empty layout of a new dashboard of `format` (mobile: one section).
pub fn initial_layout(format: DashboardFormat, first_section: &str) -> DashboardLayout {
    let mut layout = DashboardLayout {
        format,
        canvas: CanvasSpec {
            width: 1600,
            height: 900,
            background: None,
        },
        ..Default::default()
    };
    if format == DashboardFormat::Mobile {
        add_section(&mut layout, first_section);
    }
    layout
}

// ───────────────────────────── Undo / Redo ─────────────────────────────

/// Undo/redo stack of whole snapshots (cap 50 — beyond, the oldest is
/// lost; a full layout weighs a few KB).
#[derive(Default, PartialEq)]
pub struct History {
    past: Vec<DashboardLayout>,
    future: Vec<DashboardLayout>,
}

const HISTORY_CAP: usize = 50;

impl History {
    /// To call **before** each mutation (the current document joins
    /// the past). Continuous gestures (drag/resize) only push on
    /// pointer-down, not on every frame.
    pub fn push(&mut self, current: &DashboardLayout) {
        if self.past.len() >= HISTORY_CAP {
            self.past.remove(0);
        }
        self.past.push(current.clone());
        self.future.clear();
    }

    /// Undo → restored document, or None if nothing to undo.
    pub fn undo(&mut self, current: &DashboardLayout) -> Option<DashboardLayout> {
        let previous = self.past.pop()?;
        self.future.push(current.clone());
        Some(previous)
    }

    /// Redo → restored document, or None.
    pub fn redo(&mut self, current: &DashboardLayout) -> Option<DashboardLayout> {
        let next = self.future.pop()?;
        self.past.push(current.clone());
        Some(next)
    }
}

/// New widget/line id — local, sufficient and readable.
pub fn next_id(prefix: &str, counter: u32) -> String {
    format!("{prefix}-{counter:04}")
}

/// Seed of the id counter: max of the numeric suffixes of the persisted
/// ids (`w-…` widgets, `t-…` lines). Otherwise the first addition of a
/// session re-emits `w-0001`, colliding with an id already stored ⇒ dioxus
/// panic "keyed siblings must each have a unique key" at render.
pub fn seed_counter(layout: &DashboardLayout) -> u32 {
    layout
        .widgets
        .iter()
        .map(|w| w.id.as_str())
        .chain(layout.wires.iter().map(|t| t.id.as_str()))
        .filter_map(|id| id.split_once('-'))
        .filter(|(p, _)| *p == "w" || *p == "t")
        .filter_map(|(_, n)| n.parse::<u32>().ok())
        .max()
        .unwrap_or(0)
}

impl History {
    /// An undo button greyed out when the past stack is empty.
    pub fn undo_disabled(&self) -> bool {
        self.past.is_empty()
    }

    /// A redo button greyed out when the future stack is empty.
    pub fn redo_disabled(&self) -> bool {
        self.future.is_empty()
    }
}

/// Widget by id (clone — reducers own their data).
pub fn find_widget(layout: &DashboardLayout, id: &str) -> Option<Widget> {
    layout.widgets.iter().find(|w| w.id == id).cloned()
}

/// D131: copies onto `local` the control ids the server bound to the
/// control widgets that had none (matched by widget id). Every other
/// local edit is kept.
pub fn adopt_bound_controls(local: &DashboardLayout, server: &DashboardLayout) -> DashboardLayout {
    let mut out = local.clone();
    for w in &mut out.widgets {
        // Home cards (D138): adopt the role controls the server bound.
        if let Some(home) = w.options.home.as_mut() {
            if let Some(server_home) = server
                .widgets
                .iter()
                .find(|s| s.id == w.id && s.widget_type == w.widget_type)
                .and_then(|s| s.options.home.as_ref())
            {
                for (role, bound) in &server_home.controls {
                    home.controls
                        .entry(role.clone())
                        .or_insert_with(|| bound.clone());
                }
            }
        }
        if w.options.control.is_some() {
            continue;
        }
        if let Some(bound) = server
            .widgets
            .iter()
            .find(|s| s.id == w.id && s.widget_type == w.widget_type)
            .and_then(|s| s.options.control.clone())
        {
            w.options.control = Some(bound);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use pnex_core::{WireEndpoint, WireSide};

    fn empty_layout() -> DashboardLayout {
        DashboardLayout {
            canvas: CanvasSpec {
                width: 1600,
                height: 900,
                background: None,
            },
            widgets: vec![],
            wires: vec![],
            ..Default::default()
        }
    }

    #[test]
    fn additions_take_the_first_free_area() {
        let mut l = empty_layout();
        let (w, h) = (240, 160);
        let first = free_slot(&l, w, h, (0, 0));
        assert_eq!(first, (40, 40));
        new_widget(&mut l, "w-1".into(), "stat", first.0, first.1);
        let size = (l.widgets[0].w, l.widgets[0].h);
        let second = free_slot(&l, size.0, size.1, (0, 0));
        // Next to the first one, never on top of it.
        assert_eq!(second.1, 40);
        assert!(second.0 >= 40 + size.0 + 16, "{second:?}");
        // A full canvas falls back to the cascade position.
        l.canvas.width = 300;
        l.canvas.height = 250;
        assert_eq!(free_slot(&l, size.0, size.1, (80, 80)), (80, 80));
    }

    #[test]
    fn pose_move_resize_delete() {
        let mut l = empty_layout();
        let template = WidgetTemplate {
            widget_type: "gauge".into(),
            title: "T".into(),
            source: vec![],
            options: WidgetOptions::default(),
        };
        place_widget(&mut l, &template, "w-0001".into(), 40, 60);
        assert_eq!(l.widgets.len(), 1);
        assert_eq!(l.widgets[0].x, 40);
        assert_eq!(l.widgets[0].w, 240, "default size of the gauge type");
        move_widget(&mut l, "w-0001", 100, 120);
        assert_eq!(l.widgets[0].x, 100);
        resize_widget(&mut l, "w-0001", 300, 260);
        assert_eq!(l.widgets[0].w, 300);
        delete_widget(&mut l, "w-0001");
        assert!(l.widgets.is_empty());
    }

    #[test]
    fn deleting_a_widget_removes_its_traces() {
        let mut l = empty_layout();
        new_widget(&mut l, "w-0001".into(), "stat", 0, 0);
        new_widget(&mut l, "w-0002".into(), "stat", 400, 0);
        add_wire(
            &mut l,
            Wire {
                id: "t-0001".into(),
                from: WireEndpoint {
                    widget_id: "w-0001".into(),
                    side: WireSide::Right,
                },
                to: WireEndpoint {
                    widget_id: "w-0002".into(),
                    side: WireSide::Left,
                },
            },
        );
        assert_eq!(l.wires.len(), 1);
        // Duplicate ignored.
        add_wire(
            &mut l,
            Wire {
                id: "t-0002".into(),
                from: WireEndpoint {
                    widget_id: "w-0002".into(),
                    side: WireSide::Left,
                },
                to: WireEndpoint {
                    widget_id: "w-0001".into(),
                    side: WireSide::Right,
                },
            },
        );
        assert_eq!(l.wires.len(), 1);
        delete_widget(&mut l, "w-0001");
        assert!(l.wires.is_empty(), "the attached line disappears");
    }

    #[test]
    fn undo_redo_by_snapshots() {
        let mut l = empty_layout();
        let mut history = History::default();

        history.push(&l);
        new_widget(&mut l, "w-0001".into(), "stat", 0, 0);
        assert_eq!(l.widgets.len(), 1);

        let restored = history.undo(&l).expect("undo");
        l = restored;
        assert_eq!(l.widgets.len(), 0);

        let redone = history.redo(&l).expect("redo");
        l = redone;
        assert_eq!(l.widgets.len(), 1);

        assert!(history.undo(&l).is_some(), "one undo still possible");
        // After this second undo, the past is empty: nothing left to undo.
        assert!(history.undo(&l).is_none());
    }

    #[test]
    fn counter_seeded_from_persisted_ids() {
        let mut l = empty_layout();
        assert_eq!(seed_counter(&l), 0, "empty layout → 0");
        new_widget(&mut l, "w-0003".into(), "stat", 0, 0);
        new_widget(&mut l, "w-0011".into(), "stat", 40, 0);
        add_wire(
            &mut l,
            Wire {
                id: "t-0007".into(),
                from: WireEndpoint {
                    widget_id: "w-0003".into(),
                    side: WireSide::Right,
                },
                to: WireEndpoint {
                    widget_id: "w-0011".into(),
                    side: WireSide::Left,
                },
            },
        );
        assert_eq!(
            seed_counter(&l),
            11,
            "max of the suffixes over both w/t prefixes"
        );
    }

    fn mobile() -> DashboardLayout {
        let mut l = initial_layout(DashboardFormat::Mobile, "General");
        for id in ["w-0001", "w-0002", "w-0003"] {
            new_widget(&mut l, id.into(), "switch", 0, 0);
            place_in_section(&mut l, id, None);
        }
        l
    }

    fn items(l: &DashboardLayout) -> Vec<Vec<&str>> {
        l.sections
            .iter()
            .map(|s| s.items.iter().map(String::as_str).collect())
            .collect()
    }

    #[test]
    fn mobile_cards_move_within_and_across_sections() {
        let mut l = mobile();
        assert_eq!(items(&l), vec![vec!["w-0001", "w-0002", "w-0003"]]);
        let s2 = add_section(&mut l, "Garage");
        assert_eq!(s2, "s-2");
        // Past the end of the first section → start of the next one.
        shift_card(&mut l, "w-0003", 1);
        assert_eq!(items(&l), vec![vec!["w-0001", "w-0002"], vec!["w-0003"]]);
        shift_card(&mut l, "w-0001", 1);
        assert_eq!(items(&l), vec![vec!["w-0002", "w-0001"], vec!["w-0003"]]);
        // Back past the start → end of the previous section.
        shift_card(&mut l, "w-0003", -1);
        assert_eq!(items(&l), vec![vec!["w-0002", "w-0001", "w-0003"], vec![]]);
        // No neighbour: unchanged.
        shift_card(&mut l, "w-0002", -1);
        assert_eq!(items(&l)[0][0], "w-0002");
        // Drop on a card: lands just before it, whatever the direction.
        move_card_before(&mut l, "w-0002", "w-0003");
        assert_eq!(items(&l)[0], vec!["w-0001", "w-0002", "w-0003"]);
        move_card_before(&mut l, "w-0003", "w-0001");
        assert_eq!(items(&l)[0], vec!["w-0003", "w-0001", "w-0002"]);
        move_card_before(&mut l, "w-0003", "w-0002");
        assert_eq!(items(&l)[0], vec!["w-0001", "w-0003", "w-0002"]);
        move_card_before(&mut l, "w-0003", "w-0001");
        move_card_before(&mut l, "w-0002", "w-0001");
        assert_eq!(items(&l)[0], vec!["w-0003", "w-0002", "w-0001"]);
        move_card_before(&mut l, "w-0002", "w-0003");
        move_card_before(&mut l, "w-0001", "w-0003");
        assert_eq!(items(&l)[0], vec!["w-0002", "w-0001", "w-0003"]);
        move_card(&mut l, "w-0001", "s-2", 9);
        assert_eq!(items(&l), vec![vec!["w-0002", "w-0003"], vec!["w-0001"]]);
        assert_eq!(card_position(&l, "w-0001"), Some(("s-2".into(), 0)));
        // Control cards without a control are valid (provisioned at save).
        assert!(pnex_core::validate_layout(&l).is_empty());
    }

    #[test]
    fn save_adopts_the_server_bound_controls_only() {
        let local = mobile();
        let mut server = local.clone();
        let bound = pnex_core::ui_control::ControlRef {
            control_id: uuid::Uuid::from_u128(5),
        };
        for w in &mut server.widgets {
            w.options.control = Some(bound.clone());
        }
        // An edit made while saving survives; the ids are adopted.
        let mut edited = local.clone();
        edited.widgets[0].title = "Edited".into();
        let out = adopt_bound_controls(&edited, &server);
        assert_eq!(out.widgets[0].title, "Edited");
        assert!(out
            .widgets
            .iter()
            .all(|w| w.options.control == Some(bound.clone())));
        // Untouched editor: identical to the saved layout (not dirty).
        assert_eq!(adopt_bound_controls(&local, &server), server);
    }

    #[test]
    fn mobile_sections_delete_keeps_cards_and_widgets_leave_sections() {
        let mut l = mobile();
        add_section(&mut l, "B");
        move_card(&mut l, "w-0002", "s-2", 0);
        // Deleting a section hands its cards to the previous one.
        delete_section(&mut l, "s-2");
        assert_eq!(items(&l), vec![vec!["w-0001", "w-0003", "w-0002"]]);
        // The last section stays.
        delete_section(&mut l, "s-1");
        assert_eq!(l.sections.len(), 1);
        // Deleting the first section hands its cards to the next one, in front.
        add_section(&mut l, "C");
        move_card(&mut l, "w-0001", "s-2", 0);
        delete_section(&mut l, "s-1");
        assert_eq!(items(&l), vec![vec!["w-0003", "w-0002", "w-0001"]]);
        delete_widget(&mut l, "w-0002");
        assert_eq!(items(&l), vec![vec!["w-0003", "w-0001"]]);
        set_span(&mut l, "w-0003", 7);
        assert_eq!(find_widget(&l, "w-0003").unwrap().options.span, Some(2));
        shift_section(&mut l, "s-2", -1);
        assert_eq!(l.sections[0].id, "s-2");
    }

    #[test]
    fn push_with_cap() {
        let mut history = History::default();
        let mut l = empty_layout();
        for _ in 0..60 {
            history.push(&l);
            l.canvas.width += 1;
        }
        assert!(history.past.len() <= 50, "cap respected");
    }

    #[test]
    fn pages_add_move_and_delete() {
        let mut l = mobile();
        let (p2, s2) = add_page(&mut l, "Home", "Energy");
        assert_eq!(l.pages.len(), 2);
        assert_eq!(l.pages[0].title, "Home");
        assert_eq!(
            sections_of_page(&l, None).len(),
            1,
            "old section stays on page 1"
        );
        assert_eq!(sections_of_page(&l, Some(&p2))[0].id, s2);
        set_section_page(&mut l, "s-1", Some(&p2));
        assert_eq!(sections_of_page(&l, Some(&p2)).len(), 2);
        set_section_style(&mut l, "s-1", SectionStyle::Room);
        assert_eq!(l.sections[0].style, SectionStyle::Room);
        delete_page(&mut l, &p2);
        assert!(l.pages.is_empty(), "single page left = implicit page");
        assert!(l.sections.iter().all(|s| s.page.is_none()));
        assert!(l
            .sections
            .iter()
            .all(|s| s.style != SectionStyle::Cards || s.page.is_none()));
    }

    #[test]
    fn every_template_is_a_valid_layout() {
        for t in HomeTemplate::ALL {
            let l = template_layout(t, |k| k.to_string());
            assert!(!l.widgets.is_empty(), "{t:?}");
            let v = pnex_core::validate_layout(&l);
            assert!(v.is_empty(), "{t:?}: {v:?}");
        }
        let home = template_layout(HomeTemplate::Home, |k| k.to_string());
        assert_eq!(home.pages.len(), 2);
    }
}
