//! Voice identification UI (media.md §3.12): the profile of a Person
//! (consent → clips → generate → test, revoke), shown in the drawer of
//! `/voice-id` and in the "Voice" tab of the object page, and the test box. A match is shown as a proposal, the
//! human decides.

use dioxus::prelude::*;
use dioxus_i18n::t;
use pnex_core::media_ingest::AsrModel;
use pnex_core::voice_id::{
    VoiceProfileInput, VoiceProfileStatus, VoiceProfileView, VoiceSampleStatus, VoiceTestResult,
    VoiceVerdict, CLIP_MAX_SECS, CONSENT_PROOF_MAX, CONSENT_SCOPE_MAX, MIN_WINDOWS,
};

use crate::api;
use crate::components::confirm::ConfirmDialog;
use crate::components::gerbe::Gerbe;
use crate::components::icons;
use crate::components::transport::MediaPlayer;
use crate::components::ui::{
    State, StateMark, BTN_DANGER, BTN_PRIMARY_SM, BTN_SECONDARY_SM, FIELD_HELP, FIELD_LABEL, INPUT,
};
use crate::state::toasts;
use crate::util;

const AUDIO_ACCEPT: &str = "audio/*,.wav,.mp3,.ogg,.opus,.flac,.m4a";

/// Valid speaker embedding models of the org.
pub async fn embedding_models() -> Vec<AsrModel> {
    api::media_streams::models()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|m| {
            m.task == pnex_core::media_ingest::AsrTask::SpeakerEmbedding
                && m.check.status == pnex_core::vision::ModelCheckStatus::Valid
        })
        .collect()
}

/// State of a profile, as every list and panel shows it.
#[component]
pub fn VoiceStatusMark(status: VoiceProfileStatus) -> Element {
    let (state, label) = match status {
        VoiceProfileStatus::Ready => (State::Ok, t!("voice-status-ready")),
        VoiceProfileStatus::Failed => (State::Alarm, t!("voice-status-failed")),
        VoiceProfileStatus::Draft => (State::Warn, t!("voice-status-draft")),
    };
    rsx! {
        StateMark { state, label }
    }
}

/// What the profile needs now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Use,
    FirstClip,
    MoreSpeech,
    /// Enough speech, but the passages do not sound like one voice.
    OneVoice,
    Generate,
}

/// Speech passages of the clips, counted by the server when a clip is added.
pub fn passages(p: &VoiceProfileView) -> usize {
    p.samples
        .iter()
        .map(|s| s.windows.unwrap_or(0) as usize)
        .sum()
}

fn next(p: &VoiceProfileView) -> Next {
    match p.status {
        VoiceProfileStatus::Ready => Next::Use,
        _ if p.samples.is_empty() => Next::FirstClip,
        _ if passages(p) < MIN_WINDOWS => Next::MoreSpeech,
        VoiceProfileStatus::Failed => Next::OneVoice,
        VoiceProfileStatus::Draft => Next::Generate,
    }
}

/// The next step of a profile, in words.
pub fn next_label(p: &VoiceProfileView) -> String {
    match next(p) {
        Next::Use => t!("voice-next-use"),
        Next::FirstClip => t!("voice-next-first-clip"),
        Next::MoreSpeech => t!("voice-next-more-speech"),
        Next::OneVoice => t!("voice-next-one-voice"),
        Next::Generate => t!("voice-next-generate"),
    }
    .to_string()
}

fn sample_label(status: &str, reason: Option<&str>) -> String {
    match (status, reason) {
        ("used", _) => t!("voice-sample-used").to_string(),
        ("rejected", Some("other_voice")) => t!("voice-sample-other-voice").to_string(),
        ("rejected", Some("unreadable")) => t!("voice-sample-unreadable").to_string(),
        ("rejected", _) => t!("voice-sample-no-speech").to_string(),
        _ => t!("voice-sample-pending").to_string(),
    }
}

fn secs(ms: Option<u32>) -> String {
    ms.map(|v| format!("{:.0} s", v as f64 / 1000.0))
        .unwrap_or_else(|| "—".into())
}

fn pct(v: Option<f32>) -> String {
    v.map(|s| format!("{:.0} %", s * 100.0))
        .unwrap_or_else(|| "—".into())
}

/// The voice profile of a Person: enrolment form without one, else its steps.
#[component]
pub fn VoiceProfilePanel(
    object_id: String,
    /// The profile was created, changed or removed.
    #[props(default)]
    on_changed: EventHandler<()>,
) -> Element {
    let mut reload = use_signal(|| 0u32);
    let oid = object_id.clone();
    let profile = use_resource(move || {
        let id = oid.clone();
        async move {
            let _ = reload();
            api::voice_id::by_object(&id).await
        }
    });
    let can_admin = crate::state::access::can("voice-id:write");
    let on_change = move |_| {
        reload.with_mut(|r| *r += 1);
        on_changed.call(());
    };
    let state = profile.read().clone();
    match &state {
        None => rsx! {
            p { class: "text-sm text-slate", {t!("common-loading")} }
        },
        Some(Err(e)) => {
            let msg = api::error_i18n::localize(e);
            rsx! {
                p { class: "text-sm text-alarm", "{msg}" }
            }
        }
        Some(Ok(None)) => rsx! {
            div { class: "space-y-3",
                p { class: "max-w-prose text-sm text-slate", {t!("voice-intro")} }
                if can_admin {
                    EnrolForm { object_id: object_id.clone(), on_created: on_change }
                } else {
                    p { class: "text-sm text-slate", {t!("voice-none")} }
                }
            }
        },
        Some(Ok(Some(p))) => rsx! {
            ProfileCard { profile: p.clone(), can_admin, on_change }
        },
    }
}

/// Consent form: a profile only exists with a recorded consent (K19).
#[component]
fn EnrolForm(object_id: String, on_created: Callback<()>) -> Element {
    let models = use_resource(embedding_models);
    let mut model_id = use_signal(String::new);
    let mut consent_at = use_signal(String::new);
    let mut scope = use_signal(String::new);
    let mut proof = use_signal(String::new);
    let mut confirmed = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let list = models.read().clone().unwrap_or_default();
    // Nothing picked yet = the first model (no signal write during render).
    let chosen = match model_id() {
        m if m.is_empty() => list.first().map(|m| m.id.clone()).unwrap_or_default(),
        m => m,
    };
    let valid = confirmed()
        && !chosen.is_empty()
        && !consent_at().is_empty()
        && !scope().trim().is_empty()
        && !proof().trim().is_empty();
    let picked = chosen.clone();
    let submit = move |_| {
        let input = VoiceProfileInput {
            object_id: object_id.clone(),
            model_id: picked.clone(),
            consent_at: consent_at(),
            consent_scope: scope(),
            consent_proof: proof(),
            consent_confirmed: confirmed(),
        };
        busy.set(true);
        spawn(async move {
            let res = api::voice_id::create(&input).await;
            busy.set(false);
            match res {
                Ok(_) => on_created.call(()),
                Err(e) => toasts::error(e),
            }
        });
    };
    if models.read().is_some() && list.is_empty() {
        return rsx! {
            p { class: "text-sm text-amber-700", {t!("err-voice-id-no-model")} }
        };
    }
    rsx! {
        div { class: "grid grid-cols-1 sm:grid-cols-2 gap-3",
            div {
                label { r#for: "voice-model", class: FIELD_LABEL, {t!("voice-model")} }
                select {
                    id: "voice-model",
                    class: INPUT,
                    onchange: move |e| model_id.set(e.value()),
                    for m in list.iter() {
                        option { value: "{m.id}", selected: chosen == m.id, "{m.name}" }
                    }
                }
            }
            div {
                label { r#for: "voice-consent-at", class: FIELD_LABEL, {t!("voice-consent-at")} }
                input {
                    id: "voice-consent-at",
                    class: INPUT,
                    r#type: "date",
                    value: "{consent_at}",
                    oninput: move |e| consent_at.set(e.value()),
                }
            }
            div { class: "sm:col-span-2",
                label { r#for: "voice-consent-scope", class: FIELD_LABEL, {t!("voice-consent-scope")} }
                input {
                    id: "voice-consent-scope",
                    class: INPUT,
                    r#type: "text",
                    maxlength: "{CONSENT_SCOPE_MAX}",
                    value: "{scope}",
                    oninput: move |e| scope.set(e.value()),
                }
                p { class: FIELD_HELP, {t!("voice-consent-scope-help")} }
            }
            div { class: "sm:col-span-2",
                label { r#for: "voice-consent-proof", class: FIELD_LABEL, {t!("voice-consent-proof")} }
                input {
                    id: "voice-consent-proof",
                    class: INPUT,
                    r#type: "text",
                    maxlength: "{CONSENT_PROOF_MAX}",
                    value: "{proof}",
                    oninput: move |e| proof.set(e.value()),
                }
                p { class: FIELD_HELP, {t!("voice-consent-proof-help")} }
            }
            label { class: "sm:col-span-2 flex items-start gap-2 text-sm text-ink",
                input {
                    r#type: "checkbox",
                    checked: confirmed(),
                    onchange: move |e| confirmed.set(e.checked()),
                }
                span { {t!("voice-consent-confirm")} }
            }
        }
        button {
            class: BTN_PRIMARY_SM,
            disabled: !valid || busy(),
            onclick: submit,
            {t!("voice-create")}
        }
    }
}

#[component]
fn ProfileCard(profile: VoiceProfileView, can_admin: bool, on_change: Callback<()>) -> Element {
    let mut busy = use_signal(|| false);
    let mut revoking = use_signal(|| false);
    let ready = profile.status == VoiceProfileStatus::Ready;
    let step = next(&profile);
    let found = passages(&profile);
    let enough = found >= MIN_WINDOWS;
    let percent = (found * 100 / MIN_WINDOWS).min(100);
    let models = use_resource(embedding_models);
    let model_list = models.read().clone().unwrap_or_default();
    let current_model = profile.model_id.clone().unwrap_or_default();
    let (pid, revision) = (profile.id.clone(), profile.revision.clone());
    // Another model sends the profile back to draft (vectors never mix).
    let change_model = move |e: Event<FormData>| {
        let (id, revision) = (pid.clone(), revision.clone());
        let model = e.value();
        spawn(async move {
            if let Err(err) = api::voice_id::set_model(&id, &revision, &model).await {
                toasts::error(err);
            }
            on_change.call(());
        });
    };
    let pid = profile.id.clone();
    let generate = move |_| {
        let id = pid.clone();
        busy.set(true);
        spawn(async move {
            let res = api::voice_id::generate(&id).await;
            busy.set(false);
            match res {
                Ok(_) => toasts::success(t!("voice-generated").to_string()),
                Err(e) => toasts::error(e),
            }
            on_change.call(());
        });
    };
    let threshold = pct(profile.threshold);
    let spread = match (profile.intra_mean, profile.intra_std) {
        (Some(m), Some(s)) => format!("{:.0} % ± {:.0}", m * 100.0, s * 100.0),
        _ => "—".into(),
    };
    let consent_day = profile.consent_at.get(..10).unwrap_or_default().to_string();
    let model = profile.model_name.clone().unwrap_or_else(|| "—".into());
    let windows = profile.windows_used;
    rsx! {
        div { class: "space-y-6",
            Step { title: t!("voice-step-consent").to_string(), done: true,
                p { class: "text-ink wrap-anywhere", "{profile.consent_scope}" }
                p { class: "text-slate wrap-anywhere",
                    {
                        t!(
                            "voice-consent-given", date : consent_day, by : profile.consent_recorded_by
                            .clone(), proof : profile.consent_proof.clone()
                        )
                    }
                }
            }
            Step { title: t!("voice-samples").to_string(), done: enough,
                div { class: "flex flex-wrap justify-between gap-x-3",
                    span { class: "text-ink", {t!("voice-passages-found", count : found)} }
                    span { class: "text-slate", {t!("voice-passages-needed", count : MIN_WINDOWS)} }
                }
                // The line above says the same in words.
                div {
                    class: "h-1.5 overflow-hidden rounded-full bg-gray-200",
                    aria_hidden: "true",
                    div {
                        class:
                        if enough {
                            "h-full rounded-full bg-ok"
                        } else {
                            "h-full rounded-full bg-warn"
                        },
                        style: "width: {percent}%",
                    }
                }
                if profile.status == VoiceProfileStatus::Failed {
                    div {
                        class: "rounded-md bg-red-50 p-3 text-alarm",
                        role: "alert",
                        p { class: "font-semibold", {t!("voice-last-failed")} }
                        p { class: "mt-1 text-ink",
                            if step == Next::OneVoice {
                                {t!("voice-fix-one-voice")}
                            } else {
                                {t!("voice-fix-more-speech", person : profile.person.clone())}
                            }
                        }
                    }
                }
                p { class: "text-slate", {t!("voice-samples-help")} }
                if !profile.samples.is_empty() {
                    ul { class: "divide-y divide-line rounded-lg border border-line",
                        for s in profile.samples.clone() {
                            SampleRow {
                                key: "{s.id}",
                                profile_id: profile.id.clone(),
                                sample: s,
                                can_admin,
                                on_change,
                            }
                        }
                    }
                }
                if can_admin {
                    ClipPicker { profile_id: profile.id.clone(), on_change }
                }
            }
            Step { title: t!("voice-step-profile").to_string(), done: ready,
                if ready {
                    dl { class: "grid grid-cols-[auto_1fr] gap-x-6 gap-y-1",
                        dt { class: "text-slate", {t!("voice-spread")} }
                        dd { class: "text-ink", "{spread}" }
                        dt { class: "text-slate", {t!("voice-threshold")} }
                        dd { class: "text-ink", "{threshold}" }
                        dt { class: "text-slate", {t!("voice-windows")} }
                        dd { class: "text-ink", "{windows}" }
                    }
                } else if enough {
                    p { class: "text-slate", {t!("voice-ready-to-generate")} }
                } else {
                    p { class: "text-slate", {t!("voice-needs-speech")} }
                }
                if can_admin && !model_list.is_empty() {
                    label { class: "block text-slate",
                        {t!("voice-model")}
                        select { class: "{INPUT} mt-1", onchange: change_model,
                            for m in model_list.iter() {
                                option {
                                    value: "{m.id}",
                                    selected: current_model == m.id,
                                    "{m.name}"
                                }
                            }
                        }
                    }
                } else {
                    p { class: "text-slate",
                        {t!("voice-model")}
                        ": {model}"
                    }
                }
                if can_admin && enough {
                    button {
                        class: if ready { BTN_SECONDARY_SM } else { BTN_PRIMARY_SM },
                        r#type: "button",
                        "data-testid": "voice-generate",
                        disabled: busy(),
                        onclick: generate,
                        if busy() {
                            Gerbe { size: 18, inherit: true }
                            {t!("voice-generating")}
                        } else if ready {
                            {t!("voice-generate-again")}
                        } else {
                            {t!("voice-generate")}
                        }
                    }
                }
            }
            Step { title: t!("voice-test-title").to_string(), done: false,
                if ready {
                    p { class: "text-slate", {t!("voice-test-verify-help")} }
                    VoiceTestBox {
                        object_id: Some(profile.object_id.clone()),
                        model_id: None,
                    }
                } else {
                    p { class: "text-slate", {t!("voice-test-later")} }
                }
            }
            if can_admin {
                div { class: "flex justify-end border-t border-line pt-4",
                    button {
                        class: BTN_DANGER,
                        r#type: "button",
                        onclick: move |_| revoking.set(true),
                        {t!("voice-revoke")}
                    }
                }
            }
            if revoking() {
                ConfirmDialog {
                    title: t!("voice-revoke").to_string(),
                    message: t!("voice-revoke-confirm", person : profile.person.clone()).to_string(),
                    confirm_label: t!("voice-revoke").to_string(),
                    on_confirm: move |_| {
                        let id = profile.id.clone();
                        spawn(async move {
                            match api::voice_id::revoke(&id).await {
                                Ok(_) => toasts::success(t!("voice-revoked").to_string()),
                                Err(e) => toasts::error(e),
                            }
                            revoking.set(false);
                            on_change.call(());
                        });
                    },
                    on_cancel: move |_| revoking.set(false),
                }
            }
        }
    }
}

/// One step of the enrolment: checked once done.
#[component]
fn Step(title: String, done: bool, children: Element) -> Element {
    rsx! {
        section { class: "flex gap-3",
            if done {
                span { class: "flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-ok text-white",
                    icons::Check { class: "h-3.5 w-3.5" }
                }
            } else {
                span {
                    class: "h-6 w-6 shrink-0 rounded-full border-2 border-line-strong",
                    aria_hidden: "true",
                }
            }
            div { class: "min-w-0 flex-1 space-y-3 text-sm",
                h3 { class: "text-sm font-semibold leading-6 text-ink",
                    "{title}"
                    if done {
                        span { class: "sr-only", {t!("voice-step-done")} }
                    }
                }
                {children}
            }
        }
    }
}

/// A recording waiting to be enrolled, with its local preview URL.
#[derive(Clone, PartialEq)]
struct PendingClip {
    name: String,
    content_type: String,
    bytes: Vec<u8>,
    url: String,
}

const PLAYER_ID: &str = "voice-clip-player";

/// Playback position of the preview player, in whole seconds.
async fn player_position() -> u32 {
    let js = format!("return document.getElementById('{PLAYER_ID}')?.currentTime ?? 0");
    dioxus::document::eval(&js)
        .await
        .ok()
        .and_then(|v| v.as_f64())
        .map_or(0, |t| t.max(0.0) as u32)
}

/// `m:ss` of a position in seconds.
fn clock(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Picks a recording, plays it, and enrols only the span chosen in the
/// player (at most `CLIP_MAX_SECS`): the server decodes and keeps that span.
#[component]
fn ClipPicker(profile_id: String, on_change: Callback<()>) -> Element {
    let mut pending = use_signal(|| None::<PendingClip>);
    let mut start = use_signal(|| 0u32);
    let mut end = use_signal(|| CLIP_MAX_SECS);
    let mut busy = use_signal(|| false);
    let mut clear = move || {
        if let Some(p) = pending.take() {
            util::release_image_url(&p.url);
        }
    };
    let pick = move |evt: Event<FormData>| async move {
        let Some(file) = evt.files().first().cloned() else {
            return;
        };
        busy.set(true);
        let read = file.read_bytes().await;
        busy.set(false);
        let Ok(bytes) = read else {
            return;
        };
        let content_type = file.content_type().unwrap_or_default();
        let Some(url) = util::image_url_from_bytes(&bytes, &content_type) else {
            return;
        };
        clear();
        start.set(0);
        end.set(CLIP_MAX_SECS);
        pending.set(Some(PendingClip {
            name: file.name(),
            content_type,
            bytes: bytes.to_vec(),
            url,
        }));
    };
    // The URL only: cloning the clip's bytes on every render is wasted.
    let preview = pending.read().as_ref().map(|p| p.url.clone());
    let length = end().saturating_sub(start());
    let span_ok = (1..=CLIP_MAX_SECS).contains(&length);
    let add = move |_| {
        let Some(p) = pending.peek().clone() else {
            return;
        };
        let (id, from, secs) = (profile_id.clone(), start(), end().saturating_sub(start()));
        busy.set(true);
        spawn(async move {
            let res =
                api::voice_id::add_sample(&id, &p.name, &p.content_type, p.bytes, from, secs).await;
            busy.set(false);
            match res {
                Ok(_) => {
                    clear();
                    on_change.call(());
                }
                Err(e) => toasts::error(e),
            }
        });
    };
    rsx! {
        div { class: "space-y-3",
            div {
                label { r#for: "voice-clip", class: FIELD_LABEL, {t!("voice-add-sample")} }
                input {
                    id: "voice-clip",
                    class: INPUT,
                    r#type: "file",
                    accept: AUDIO_ACCEPT,
                    disabled: busy(),
                    onchange: pick,
                }
            }
            if busy() && pending.read().is_none() {
                p { class: "flex items-center gap-2 text-sm text-slate",
                    Gerbe { size: 18, inherit: true }
                    {t!("voice-reading")}
                }
            }
            if let Some(url) = preview {
                MediaPlayer { id: PLAYER_ID, src: url, video: false }
                p { class: FIELD_HELP, {t!("voice-span-help", max : CLIP_MAX_SECS)} }
                div { class: "flex flex-wrap items-center gap-3 text-sm",
                    button {
                        class: BTN_SECONDARY_SM,
                        onclick: move |_| async move {
                            let t = player_position().await;
                            start.set(t);
                            if end() <= t || end() - t > CLIP_MAX_SECS {
                                end.set(t + CLIP_MAX_SECS);
                            }
                        },
                        {t!("voice-span-start")}
                    }
                    button {
                        class: BTN_SECONDARY_SM,
                        onclick: move |_| async move {
                            let t = player_position().await;
                            end.set(t);
                        },
                        {t!("voice-span-end")}
                    }
                    span { class: if span_ok { "text-ink" } else { "text-red-600" },
                        {t!("voice-span", from : clock(start()), to : clock(end()), secs : length)}
                    }
                }
                div { class: "flex flex-wrap gap-2",
                    button {
                        class: BTN_PRIMARY_SM,
                        "data-testid": "voice-span-add",
                        disabled: busy() || !span_ok,
                        onclick: add,
                        if busy() {
                            {t!("voice-span-adding")}
                        } else {
                            {t!("voice-span-add")}
                        }
                    }
                    button {
                        class: BTN_SECONDARY_SM,
                        disabled: busy(),
                        onclick: move |_| clear(),
                        {t!("voice-span-cancel")}
                    }
                }
            }
        }
    }
}

#[component]
fn SampleRow(
    profile_id: String,
    sample: pnex_core::voice_id::VoiceSampleView,
    can_admin: bool,
    on_change: Callback<()>,
) -> Element {
    let label = sample_label(sample.status.wire(), sample.reason.as_deref());
    let refused = sample.status == VoiceSampleStatus::Rejected;
    let duration = secs(sample.duration_ms);
    let speech = secs(sample.speech_ms);
    let sid = sample.id.clone();
    let mut url = use_signal(|| None::<String>);
    let mut loading = use_signal(|| false);
    use_drop(move || {
        if let Some(u) = url.peek().as_deref() {
            util::release_image_url(u);
        }
    });
    let asset = sample.media_asset_id.clone();
    let listen = move |_| {
        let asset = asset.clone();
        loading.set(true);
        spawn(async move {
            match api::media::content_bytes(&asset).await {
                Ok(bytes) => url.set(util::image_url_from_bytes(&bytes, "audio/wav")),
                Err(e) => toasts::error(e),
            }
            loading.set(false);
        });
    };
    let remove = move |_| {
        let (pid, sid) = (profile_id.clone(), sid.clone());
        spawn(async move {
            if let Err(e) = api::voice_id::remove_sample(&pid, &sid).await {
                toasts::error(e);
            }
            on_change.call(());
        });
    };
    rsx! {
        li { class: "space-y-2 p-3 text-sm",
            div { class: "flex items-center gap-2",
                div { class: "min-w-0 flex-1",
                    p { class: "font-medium text-ink wrap-anywhere", "{sample.name}" }
                    p { class: "flex flex-wrap gap-x-3 text-slate",
                        span { {t!("voice-sample-stats", duration : duration, speech : speech)} }
                        if sample.score.is_some() {
                            span { {t!("voice-sample-score", score : pct(sample.score))} }
                        }
                        span { class:
                            if refused {
                                "font-medium text-alarm"
                            } else {
                                "font-medium text-ink"
                            },
                            "{label}"
                        }
                    }
                }
                if url.read().is_none() {
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        disabled: loading(),
                        onclick: listen,
                        {t!("voice-sample-listen")}
                    }
                }
                if can_admin {
                    button {
                        class: BTN_SECONDARY_SM,
                        r#type: "button",
                        onclick: remove,
                        {t!("voice-sample-remove")}
                    }
                }
            }
            if let Some(src) = url() {
                MediaPlayer { id: "voice-sample-{sample.id}", src, video: false }
            }
        }
    }
}

/// Test of a clip: verification of one person (`object_id`) or
/// identification among the ready profiles of `model_id`.
#[component]
pub fn VoiceTestBox(object_id: Option<String>, model_id: Option<String>) -> Element {
    let mut file = use_signal(|| None::<(String, String, Vec<u8>)>);
    let mut busy = use_signal(|| false);
    let mut result = use_signal(|| None::<VoiceTestResult>);
    let can_write = crate::state::access::can("voice-id:test");
    let run = move |_| {
        let Some((name, ct, bytes)) = file.peek().clone() else {
            return;
        };
        let (oid, mid) = (object_id.clone(), model_id.clone());
        busy.set(true);
        result.set(None);
        spawn(async move {
            let res = api::voice_id::test(oid.as_deref(), mid.as_deref(), &name, &ct, bytes).await;
            busy.set(false);
            match res {
                Ok(r) => result.set(Some(r)),
                Err(e) => toasts::error(e),
            }
        });
    };
    rsx! {
        div { class: "flex flex-wrap items-end gap-3",
            div { class: "grow",
                label { r#for: "voice-test-file", class: FIELD_LABEL, {t!("voice-test-file")} }
                input {
                    id: "voice-test-file",
                    class: INPUT,
                    r#type: "file",
                    accept: AUDIO_ACCEPT,
                    onchange: move |evt| async move {
                        if let Some(f) = evt.files().first().cloned() {
                            // Reading a large file takes seconds: show it.
                            busy.set(true);
                            file.set(None);
                            let read = f.read_bytes().await;
                            busy.set(false);
                            if let Ok(bytes) = read {
                                file.set(
                                    Some((
                                        f.name(),
                                        f.content_type().unwrap_or_default(),
                                        bytes.to_vec(),
                                    )),
                                );
                            }
                        }
                    },
                }
            }
            button {
                class: BTN_PRIMARY_SM,
                "data-testid": "voice-test-run",
                disabled: !can_write || busy() || file.read().is_none(),
                onclick: run,
                if busy() {
                    Gerbe { size: 18, inherit: true }
                }
                {t!("voice-test-run")}
            }
        }
        if let Some(r) = result() {
            TestResult { result: r }
        }
    }
}

#[component]
fn TestResult(result: VoiceTestResult) -> Element {
    let (tone, verdict) = match (result.verdict, result.best.as_ref()) {
        (VoiceVerdict::Match, Some(b)) => (
            "text-green-700",
            t!("voice-verdict-match", person : b.person.clone()).to_string(),
        ),
        (VoiceVerdict::Ambiguous, _) => {
            ("text-amber-700", t!("voice-verdict-ambiguous").to_string())
        }
        _ => ("text-ink", t!("voice-verdict-none").to_string()),
    };
    let audio = secs(Some(result.audio_ms));
    let speech = secs(Some(result.speech_ms));
    rsx! {
        div {
            class: "space-y-3 border-t border-line pt-3",
            "data-testid": "voice-test-result",
            div {
                p { class: "text-base font-semibold {tone}", "{verdict}" }
                p { class: "text-sm text-slate", {t!("voice-test-proposal")} }
            }
            p { class: "text-sm text-slate",
                {
                    t!(
                        "voice-test-summary", audio : audio, speech : speech, windows : result
                        .windows
                    )
                }
            }
            if result.truncated {
                p { class: "text-sm text-warn-text", {t!("voice-test-truncated")} }
            }
            ul { class: "space-y-3 text-sm",
                for c in result.candidates.iter() {
                    li { key: "{c.profile_id}", class: "space-y-1.5",
                        div { class: "flex justify-between gap-3",
                            span { class: "min-w-0 font-medium text-ink wrap-anywhere",
                                "{c.person}"
                            }
                            span { class: "shrink-0 text-slate",
                                {
                                    t!(
                                        "voice-candidate-score", score : pct(Some(c.score)), threshold : pct(Some(c
                                        .threshold))
                                    )
                                }
                            }
                        }
                        // Same figures as the line above; the tick is the threshold.
                        div {
                            class: "relative h-1.5 rounded-full bg-gray-200",
                            aria_hidden: "true",
                            div {
                                class:
                                if c.accepted {
                                    "h-full rounded-full bg-ok"
                                } else {
                                    "h-full rounded-full bg-idle"
                                },
                                style: "width: {bar(c.score)}%",
                            }
                            span {
                                class: "absolute -top-1 h-3.5 w-0.5 bg-ink",
                                style: "left: {bar(c.threshold)}%",
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Width of a score bar, in percent: a similarity can be negative.
fn bar(score: f32) -> f32 {
    (score * 100.0).clamp(0.0, 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(status: &str, windows: &[u32]) -> VoiceProfileView {
        let samples: Vec<_> = windows
            .iter()
            .map(|w| {
                serde_json::json!({
                    "id": "s", "media_asset_id": "m", "name": "clip", "windows": w,
                    "status": "pending", "created_at": "2026-12-18T10:00:00Z",
                })
            })
            .collect();
        serde_json::from_value(serde_json::json!({
            "id": "p", "object_id": "o", "person": "Ann Lee", "status": status,
            "windows_used": 0, "consent_at": "2026-12-18T00:00:00Z", "consent_scope": "meetings",
            "consent_proof": "form", "consent_recorded_by": "admin", "samples": samples,
            "created_at": "2026-12-18T10:00:00Z", "updated_at": "2026-12-18T10:00:00Z",
        }))
        .unwrap()
    }

    #[test]
    fn a_profile_says_what_it_needs_next() {
        assert_eq!(next(&profile("draft", &[])), Next::FirstClip);
        assert_eq!(next(&profile("draft", &[1, 1])), Next::MoreSpeech);
        assert_eq!(next(&profile("failed", &[1])), Next::MoreSpeech);
        assert_eq!(next(&profile("draft", &[2, 1])), Next::Generate);
        assert_eq!(next(&profile("failed", &[4])), Next::OneVoice);
        assert_eq!(next(&profile("ready", &[4])), Next::Use);
    }
}
