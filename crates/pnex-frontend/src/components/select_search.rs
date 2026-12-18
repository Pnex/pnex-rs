//! Search in the long choice lists (audit 2026-12-12, L12–L17, L22). The
//! `<select>` elements need no code: `js/select_search.js` opens the search box
//! on any of them past a dozen options. A list of checkboxes gets [`ListFilter`].

use dioxus::prelude::*;
use dioxus_i18n::t;

use crate::components::ui::INPUT;

/// Rows a list shows before it asks for a search (same limit in the script).
const LIMIT: usize = 12;

/// Installs the script once and keeps its texts in the reader's language.
#[component]
pub fn SelectSearch() -> Element {
    let texts = serde_json::json!({
        "search": t!("common-search-name").to_string(),
        "none": t!("onto-ref-none").to_string(),
        "more": t!("common-select-more").to_string(),
    })
    .to_string();
    use_effect(use_reactive!(|texts| {
        let _ = document::eval(&format!(
            "window.__pnexSelectTexts = {texts};\n{}",
            include_str!("../../js/select_search.js")
        ));
    }));
    rsx! {}
}

/// Whether `name` holds every word of `query`, case aside.
pub fn name_matches(name: &str, query: &str) -> bool {
    let name = name.to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| name.contains(word))
}

/// Search field over a loaded list of `count` rows; nothing on a short one.
#[component]
pub fn ListFilter(count: usize, value: Signal<String>) -> Element {
    let mut value = value;
    if count <= LIMIT {
        return rsx! {};
    }
    rsx! {
        input {
            class: "{INPUT} mb-2",
            r#type: "search",
            "data-testid": "list-filter",
            aria_label: t!("common-search-name"),
            placeholder: t!("common-search-name"),
            value: "{value}",
            oninput: move |e| value.set(e.value()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::name_matches;

    #[test]
    fn every_word_must_match() {
        assert!(name_matches("Ada Lovelace", "love ADA"));
        assert!(name_matches("Ada Lovelace", " "));
        assert!(!name_matches("Ada Lovelace", "ada byron"));
    }
}
