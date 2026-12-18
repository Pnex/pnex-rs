//! The filters the dashboard declares (viz.md D1186), next to the charts that read them.

use dioxus::prelude::*;

use super::EditorCx;
use crate::components::named_request::FilterList;

#[component]
pub fn FiltersPanel(cx: EditorCx, can_write: bool) -> Element {
    let mut layout = cx.layout;
    let filters = layout.read().filters.clone();
    rsx! {
        FilterList {
            filters,
            can_write,
            on_change: move |next| layout.with_mut(|l| l.filters = next),
        }
    }
}
