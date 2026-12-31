//! A continuous pipeline in its studio (pipelines.md D1607): start, stop, and where it
//! stands.

use std::time::Duration;

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::pipelines::{Pipeline, PipelineStream, PipelineStreamState as State};

use super::code_label;
use super::progress::Fact;
use super::steps::doc_steps;
use crate::api;
use crate::api::error::ApiError;
use crate::api::error_i18n::localize;
use crate::components::ontology::short_time;
use crate::components::ui::{BTN_SECONDARY_SM, PANEL};
use crate::state::access::can;

/// `None` for a pipeline that is not continuous.
pub(super) type StreamRead = Resource<Option<Result<PipelineStream, ApiError>>>;

fn active(s: &PipelineStream) -> bool {
    !matches!(s.state, State::Stopped | State::Failed)
}

/// Where the pipeline stands, read again while it is started and after a save
/// (`saved`). A pipeline that is not continuous asks nothing.
pub(super) fn use_stream(saved: Resource<Result<Pipeline, ApiError>>) -> StreamRead {
    let mut read = use_resource(move || async move {
        let id = match &*saved.read() {
            Some(Ok(p)) if doc_steps(&p.document).iter().any(|s| s.kind == "stream") => {
                p.id.clone()
            }
            _ => return None,
        };
        Some(api::pipelines::stream(&id).await)
    });
    use_future(move || async move {
        loop {
            crate::util::sleep(Duration::from_secs(5)).await;
            if matches!(&*read.peek(), Some(Some(Ok(s))) if active(s)) {
                read.restart();
            }
        }
    });
    read
}

#[component]
pub(super) fn StreamButton(
    id: String,
    stream: StreamRead,
    blocked: bool,
    title: String,
    on_error: EventHandler<Option<String>>,
) -> Element {
    let mut busy = use_signal(|| false);
    let mut stream = stream;
    let started = matches!(&*stream.read(), Some(Some(Ok(s))) if active(s));
    let label = match started {
        true => t!("pipe-stream-stop"),
        false => t!("pipe-stream-start"),
    };
    rsx! {
        button {
            class: BTN_SECONDARY_SM,
            disabled: !can("pipelines:run") || busy() || (blocked && !started),
            title: "{title}",
            "data-testid": "pipe-stream-toggle",
            onclick: move |_| {
                let id = id.clone();
                busy.set(true);
                on_error.call(None);
                spawn(async move {
                    if let Err(e) = api::pipelines::set_stream(&id, !started).await {
                        on_error.call(Some(localize(&e)));
                    }
                    stream.restart();
                    busy.set(false);
                });
            },
            "{label}"
        }
    }
}

#[component]
pub(super) fn StreamCard(s: PipelineStream, saved: Option<i32>) -> Element {
    let (state, tone) = match s.state {
        State::Starting => (t!("pipe-stream-state-starting"), "text-slate"),
        State::Running => (t!("pipe-stream-state-running"), "text-ink"),
        State::Restarting => (t!("pipe-stream-state-restarting"), "text-alarm"),
        State::Failed => (t!("pipe-stream-state-failed"), "text-alarm"),
        State::Stopped => (t!("pipe-stream-state-stopped"), "text-slate"),
    };
    let never = t!("pipe-progress-never").to_string();
    let at = |t: &Option<String>| t.as_deref().map_or(never.clone(), short_time);
    let older = s
        .version
        .filter(|v| active(&s) && saved.is_some_and(|n| n != *v));
    rsx! {
        section { class: "{PANEL} mb-5 space-y-3 p-5", "data-testid": "pipe-stream",
            p { class: "text-base font-semibold",
                {t!("pipe-stream-title")}
                span { class: "ml-2 text-sm font-normal {tone}", role: "status", "{state}" }
            }
            if let Some(code) = &s.code {
                p { class: "text-sm text-alarm [overflow-wrap:anywhere]",
                    {code_label(code, s.args.as_ref())}
                }
            }
            if let Some(v) = older {
                p { class: "text-sm text-slate", {t!("pipe-stream-older", v : v)} }
            }
            dl { class: "flex flex-wrap gap-x-8 gap-y-1",
                Fact {
                    label: t!("pipe-stream-rows").to_string(),
                    value: s.rows.to_string(),
                }
                Fact {
                    label: t!("pipe-stream-last-result").to_string(),
                    value: at(&s.last_result_at),
                }
                Fact {
                    label: t!("pipe-stream-checkpoint").to_string(),
                    value: at(&s.checkpoint_at),
                }
                Fact {
                    label: t!("pipe-stream-restarts").to_string(),
                    value: s.restarts.to_string(),
                }
            }
        }
    }
}
