//! Video understanding contract (vision.md D194–D196): the
//! `vision_caption` and `media_fuse` flow nodes and the internal routes
//! that call the organization's own model for them (D119: no platform
//! LLM). Pure, wasm-safe.

use serde::{Deserialize, Serialize};

/// Longest caption prompt, chars.
pub const CAPTION_PROMPT_MAX: usize = 500;
/// Longest side of an image sent to the model, px.
pub const CAPTION_MAX_SIDE: u32 = 1024;
/// Longest caption kept, chars.
pub const CAPTION_MAX_CHARS: usize = 1000;
/// Items of one fusion window.
pub const FUSE_ITEMS_MAX: usize = 200;
/// Text of one fusion item, chars (longer texts are cut).
pub const FUSE_ITEM_TEXT_MAX: usize = 2000;
/// Model calls per organization and per UTC day across the caption and
/// fusion nodes (§4.5 cap), unless `settings.ai.flow_daily_calls` says
/// otherwise.
pub const FLOW_AI_DAILY_CALLS: u64 = 2000;

/// Default caption prompt.
pub const DEFAULT_CAPTION_PROMPT: &str =
    "Describe factually what is visible: people, objects, actions, readable text. One or two sentences.";

/// Config of the `vision_caption` flow node (D195).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VisionCaptionConfig {
    /// What to ask about the image (empty = [`DEFAULT_CAPTION_PROMPT`]).
    #[serde(default)]
    pub prompt: String,
    /// Org prompt (name or uuid) asked in place of `prompt` (ai-instructions.md D1174).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt_ref: String,
    /// Value of each parameter of `prompt_ref`, like the AI text node.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub params: std::collections::BTreeMap<String, serde_json::Value>,
    /// At most one caption per source in this interval, s.
    #[serde(default = "default_caption_interval")]
    pub min_interval_secs: f64,
    /// Describe the best detection of the message (crop) instead of the
    /// whole frame, when the message carries detections or tracks.
    #[serde(default)]
    pub crop_best: bool,
    /// LLM provider of the org to call (D1070); `None` = the provider of
    /// the node's usage, then the org default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<uuid::Uuid>,
}

fn default_caption_interval() -> f64 {
    10.0
}

impl Default for VisionCaptionConfig {
    fn default() -> Self {
        Self {
            prompt: String::new(),
            prompt_ref: String::new(),
            params: Default::default(),
            min_interval_secs: default_caption_interval(),
            crop_best: false,
            provider_id: None,
        }
    }
}

impl VisionCaptionConfig {
    pub fn effective_prompt(&self) -> &str {
        let p = self.prompt.trim();
        if p.is_empty() {
            DEFAULT_CAPTION_PROMPT
        } else {
            p
        }
    }

    pub fn check(&self) -> Option<(&'static str, String)> {
        if !prompt_ref_ok(&self.prompt, &self.prompt_ref, &self.params) {
            return Some(("llm_text_prompt_ref_invalid", PROMPT_REF_RULE.into()));
        }
        if self.prompt.chars().count() > CAPTION_PROMPT_MAX
            || !self.min_interval_secs.is_finite()
            || !(1.0..=86_400.0).contains(&self.min_interval_secs)
        {
            return Some((
                "vision_caption_invalid",
                format!("prompt up to {CAPTION_PROMPT_MAX} chars, interval 1..86400 s"),
            ));
        }
        None
    }
}

/// Config of the `media_fuse` flow node (D196).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaFuseConfig {
    /// Window length, s: everything received in a window is described
    /// together.
    #[serde(default = "default_fuse_window")]
    pub window_secs: f64,
    /// Language of the description (`fr`, `en`…; empty = the language of
    /// the transcripts).
    #[serde(default)]
    pub language: String,
    /// LLM provider of the org to call (D1070); `None` = the provider of
    /// the node's usage, then the org default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<uuid::Uuid>,
}

fn default_fuse_window() -> f64 {
    30.0
}

impl Default for MediaFuseConfig {
    fn default() -> Self {
        Self {
            window_secs: default_fuse_window(),
            language: String::new(),
            provider_id: None,
        }
    }
}

impl MediaFuseConfig {
    pub fn check(&self) -> Option<(&'static str, String)> {
        let lang_ok = self.language.len() <= 16
            && self
                .language
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !self.window_secs.is_finite() || !(5.0..=3600.0).contains(&self.window_secs) || !lang_ok
        {
            return Some((
                "media_fuse_invalid",
                "window 5..3600 s, language as a short code (fr, en-US)".into(),
            ));
        }
        None
    }
}

/// Longest `llm_text` instruction, chars.
pub const LLM_PROMPT_MAX: usize = 4000;
/// Data sent with one `llm_text` call (serialized JSON), chars.
pub const LLM_DATA_MAX: usize = 60_000;
/// Bounds of the `llm_text` answer length, chars.
pub const LLM_OUTPUT_CHARS: (u32, u32) = (100, 20_000);

/// Config of the `llm_text` flow node (D208): an instruction written by
/// the flow author and the incoming data → a text of the org's LLM.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmTextConfig {
    /// What to write (trusted: the author of the flow).
    #[serde(default)]
    pub prompt: String,
    /// Dotted path of the data inside `msg.payload` (empty = the whole
    /// payload). The data is untrusted and passed as data only.
    #[serde(default)]
    pub data_field: String,
    /// Answer language (`fr`, `en`…; empty = the language of the data).
    #[serde(default)]
    pub language: String,
    /// Longest answer, chars.
    #[serde(default = "default_llm_max_chars")]
    pub max_chars: u32,
    /// LLM provider of the org to call (D1070); `None` = the provider of
    /// the node's usage, then the org default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<uuid::Uuid>,
    /// Skill of the org whose active version guides the text (flow-engine.md D1137):
    /// its name or uuid, empty = none. A person activates each version after its diff.
    #[serde(default)]
    pub skill: String,
    /// Prompt of the org that gives the task in place of `prompt` (ai-instructions.md
    /// D1174): its name or uuid, empty = the `prompt` written in the node.
    #[serde(default)]
    pub prompt_ref: String,
    /// Value of each parameter of `prompt_ref`: `$msg.<path>`, `$today`, `$now` or a
    /// constant, resolved on each message.
    #[serde(default)]
    pub params: std::collections::BTreeMap<String, serde_json::Value>,
}

fn default_llm_max_chars() -> u32 {
    4000
}

impl Default for LlmTextConfig {
    fn default() -> Self {
        Self {
            prompt: String::new(),
            data_field: String::new(),
            language: String::new(),
            max_chars: default_llm_max_chars(),
            provider_id: None,
            skill: String::new(),
            prompt_ref: String::new(),
            params: std::collections::BTreeMap::new(),
        }
    }
}

const PROMPT_REF_RULE: &str =
    "name an org prompt or write the prompt, not both; params only go with an org prompt";

/// Whether a node names an org prompt or writes its own, never both (D1174).
fn prompt_ref_ok(
    prompt: &str,
    prompt_ref: &str,
    params: &std::collections::BTreeMap<String, serde_json::Value>,
) -> bool {
    if prompt_ref.trim().is_empty() {
        return params.is_empty();
    }
    prompt.trim().is_empty()
        && prompt_ref.trim().chars().count() <= crate::ai_instructions::NAME_MAX.max(36)
        && params.len() <= crate::named_query::PARAMS_MAX
        && params.keys().all(|k| crate::named_query::name_ok(k))
}

fn language_ok(l: &str) -> bool {
    l.len() <= 16 && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

impl LlmTextConfig {
    pub fn check(&self) -> Option<(&'static str, String)> {
        let by_ref = !self.prompt_ref.trim().is_empty();
        if !prompt_ref_ok(&self.prompt, &self.prompt_ref, &self.params) {
            return Some(("llm_text_prompt_ref_invalid", PROMPT_REF_RULE.into()));
        }
        let n = self.prompt.trim().chars().count();
        if !by_ref && (n == 0 || n > LLM_PROMPT_MAX) {
            return Some((
                "llm_text_prompt_invalid",
                format!("write an instruction of 1 to {LLM_PROMPT_MAX} characters"),
            ));
        }
        let (lo, hi) = LLM_OUTPUT_CHARS;
        let path_ok = self.data_field.len() <= 128
            && self
                .data_field
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
        if !language_ok(&self.language) || !(lo..=hi).contains(&self.max_chars) || !path_ok {
            return Some((
                "llm_text_options_invalid",
                format!("language as a short code, answer of {lo} to {hi} characters, data path made of letters, digits, _ - ."),
            ));
        }
        if self.skill.trim().chars().count() > crate::ai_instructions::NAME_MAX.max(36) {
            return Some((
                "llm_text_skill_invalid",
                "name the skill by its name or its uuid".to_string(),
            ));
        }
        None
    }
}

/// `POST /internal/flow/ai/text` (D208).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmTextRequest {
    pub org_id: i64,
    pub prompt: String,
    /// Skill named by the node (D1137), empty = none.
    #[serde(default)]
    pub skill: String,
    /// Org prompt named by the node (D1174), empty = `prompt` is the task.
    #[serde(default)]
    pub prompt_ref: String,
    /// Values of the parameters of `prompt_ref`, resolved by the runtime.
    #[serde(default)]
    pub params: serde_json::Map<String, serde_json::Value>,
    /// Untrusted data the instruction works on.
    #[serde(default)]
    pub data: serde_json::Value,
    #[serde(default)]
    pub language: String,
    pub max_chars: u32,
    /// Provider named by the node (D1070); `None` = usage, then default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<uuid::Uuid>,
    /// Flow and node that make the call: labels of the usage event
    /// (D1109), sent by the runtime, never a right.
    #[serde(default)]
    pub flow_id: i64,
    #[serde(default)]
    pub node_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmTextResponse {
    pub text: String,
    pub model: String,
    pub took_ms: u64,
    /// The data was cut to [`LLM_DATA_MAX`] chars before the call.
    #[serde(default)]
    pub data_truncated: bool,
    /// The skill version that guided the text (D1137): the provenance of a revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<SkillUsed>,
    /// The org prompt version that gave the task (D1174).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<SkillUsed>,
}

/// Longest stored input of an AI text (proposals.md D1148), in characters.
pub const LLM_INPUT_MAX: usize = 20_000;

/// What an `llm_text` call was given, kept next to its text so a replay plays it
/// again (D1148). `truncated`: the data was cut to fit [`LLM_INPUT_MAX`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmInput {
    pub prompt: String,
    /// Org prompt of the call and its parameter values: a replay renders a draft of the
    /// prompt with them (D1175).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt_ref: String,
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub params: serde_json::Map<String, serde_json::Value>,
    /// Skill of the call: a replay of a prompt draft keeps its active version (D1175).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub skill: String,
    pub data: String,
    pub language: String,
    pub max_chars: u32,
    #[serde(default)]
    pub truncated: bool,
}

impl LlmInput {
    /// The input of `req` as stored text: JSON of at most [`LLM_INPUT_MAX`] characters.
    pub fn of(req: &LlmTextRequest) -> String {
        let data = match &req.data {
            serde_json::Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let mut input = Self {
            prompt: req.prompt.clone(),
            prompt_ref: req.prompt_ref.clone(),
            params: req.params.clone(),
            skill: req.skill.clone(),
            data,
            language: req.language.clone(),
            max_chars: req.max_chars,
            truncated: false,
        };
        loop {
            let text = serde_json::to_string(&input).unwrap_or_default();
            let n = text.chars().count();
            if n <= LLM_INPUT_MAX || input.data.is_empty() {
                return text;
            }
            // Escapes make JSON longer than the data: cut in proportion, then check again.
            let len = input.data.chars().count();
            let keep = (len * LLM_INPUT_MAX / n).saturating_sub(16).min(len - 1);
            input.data = input.data.chars().take(keep).collect();
            input.truncated = true;
        }
    }
}

/// An instruction (skill or prompt) and the version of it a text was written with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkillUsed {
    pub id: uuid::Uuid,
    pub number: i32,
}

/// `POST /internal/flow/ai/caption` — the backend reads the frame itself
/// (org-prefixed key), never trusts image bytes from the runtime.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptionRequest {
    pub org_id: i64,
    pub frame_key: String,
    /// Empty when `prompt_ref` names an org prompt.
    #[serde(default)]
    pub prompt: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt_ref: String,
    /// Values of the parameters of `prompt_ref`, resolved by the runtime.
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub params: serde_json::Map<String, serde_json::Value>,
    /// `[x, y, w, h]` box to describe, source pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<[f32; 4]>,
    /// Provider named by the node (D1070); `None` = usage, then default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<uuid::Uuid>,
    /// Flow and node that make the call: labels of the usage event
    /// (D1109), sent by the runtime, never a right.
    #[serde(default)]
    pub flow_id: i64,
    #[serde(default)]
    pub node_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptionResponse {
    pub caption: String,
    /// Model name of the org provider.
    pub model: String,
    pub took_ms: u64,
    /// Version of the org prompt that asked the question (D1174).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<SkillUsed>,
}

/// Kind of a fusion input, in decreasing order of trust (§4.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FuseKind {
    /// Detection, tracking or zone event: a fact.
    Detection,
    /// Transcribed speech: reliable for what was said.
    Transcript,
    /// Vision-language caption: indicative only.
    Caption,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FuseItem {
    /// Stable id the sentences cite (segment id, caption id, event id).
    pub id: String,
    pub kind: FuseKind,
    pub ts_ms: i64,
    /// Camera, stream or other source name.
    #[serde(default)]
    pub source: String,
    pub text: String,
}

/// `POST /internal/flow/ai/fuse`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FuseRequest {
    pub org_id: i64,
    pub t0_ms: i64,
    pub t1_ms: i64,
    #[serde(default)]
    pub language: String,
    pub items: Vec<FuseItem>,
    /// Provider named by the node (D1070); `None` = usage, then default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<uuid::Uuid>,
    /// Flow and node that make the call: labels of the usage event
    /// (D1109), sent by the runtime, never a right.
    #[serde(default)]
    pub flow_id: i64,
    #[serde(default)]
    pub node_id: String,
}

/// One generated sentence and the item ids it rests on (D184 provenance).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FuseSentence {
    pub text: String,
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FuseResponse {
    /// Kept sentences: every one cites at least one item of the window.
    pub sentences: Vec<FuseSentence>,
    /// Sentences dropped for citing no valid source.
    pub rejected: usize,
    pub model: String,
    pub took_ms: u64,
}

/// Keeps the sentences whose sources are all items of the window (and at
/// least one); returns them with the number dropped.
pub fn keep_sourced(
    sentences: Vec<FuseSentence>,
    items: &[FuseItem],
) -> (Vec<FuseSentence>, usize) {
    let total = sentences.len();
    let kept: Vec<FuseSentence> = sentences
        .into_iter()
        .filter(|s| {
            !s.text.trim().is_empty()
                && !s.sources.is_empty()
                && s.sources.iter().all(|id| items.iter().any(|i| &i.id == id))
        })
        .collect();
    let rejected = total - kept.len();
    (kept, rejected)
}

/// Cuts `text` to `max` chars.
pub fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_node_writes_its_prompt_or_names_an_org_prompt() {
        let cfg = |prompt: &str, prompt_ref: &str, params: serde_json::Value| LlmTextConfig {
            prompt: prompt.into(),
            prompt_ref: prompt_ref.into(),
            params: serde_json::from_value(params).unwrap(),
            ..LlmTextConfig::default()
        };
        let none = serde_json::json!({});
        let bound = serde_json::json!({"client": "$msg.payload.name"});
        assert_eq!(cfg("Write", "", none.clone()).check(), None);
        assert_eq!(cfg("", "follow-up-mail", bound.clone()).check(), None);
        for bad in [
            cfg("Write", "follow-up-mail", none.clone()),
            cfg("Write", "", bound),
            cfg("", "follow-up-mail", serde_json::json!({"Bad Name": 1})),
            cfg("", "", none),
        ] {
            assert!(bad.check().is_some(), "{bad:?}");
        }
    }

    #[test]
    fn an_input_is_kept_whole_or_cut_to_its_bound() {
        let req = |data: serde_json::Value| LlmTextRequest {
            org_id: 1,
            prompt: "Write the mail".into(),
            prompt_ref: String::new(),
            params: serde_json::Map::new(),
            skill: String::new(),
            data,
            language: "fr".into(),
            max_chars: 1000,
            provider_id: None,
            flow_id: 0,
            node_id: String::new(),
        };
        let small: LlmInput =
            serde_json::from_str(&LlmInput::of(&req(serde_json::json!({"notes": "met"})))).unwrap();
        assert_eq!(
            (small.data.as_str(), small.truncated),
            (r#"{"notes":"met"}"#, false)
        );
        let long = LlmInput::of(&req(serde_json::Value::String("\"é\n".repeat(20_000))));
        assert!(long.chars().count() <= LLM_INPUT_MAX);
        let long: LlmInput = serde_json::from_str(&long).unwrap();
        assert!(long.truncated && long.data.starts_with("\"é\n"));
    }

    use super::*;

    #[test]
    fn llm_text_check() {
        let mut c = LlmTextConfig::default();
        assert_eq!(c.check().unwrap().0, "llm_text_prompt_invalid");
        c.prompt = "Summarize the week".into();
        assert!(c.check().is_none());
        c.data_field = "a b".into();
        assert_eq!(c.check().unwrap().0, "llm_text_options_invalid");
        c.data_field = "items".into();
        c.max_chars = 10;
        assert_eq!(c.check().unwrap().0, "llm_text_options_invalid");
    }

    #[test]
    fn configs_check() {
        assert!(VisionCaptionConfig::default().check().is_none());
        let bad = VisionCaptionConfig {
            min_interval_secs: 0.0,
            ..Default::default()
        };
        assert_eq!(bad.check().unwrap().0, "vision_caption_invalid");
        let mut by_ref = VisionCaptionConfig {
            prompt_ref: "count-people".into(),
            params: [("zone".to_string(), "dock 3".into())].into(),
            ..Default::default()
        };
        assert!(by_ref.check().is_none());
        by_ref.prompt = "What is there?".into();
        assert_eq!(by_ref.check().unwrap().0, "llm_text_prompt_ref_invalid");
        assert_eq!(
            VisionCaptionConfig::default().effective_prompt(),
            DEFAULT_CAPTION_PROMPT
        );
        assert!(MediaFuseConfig::default().check().is_none());
        let bad = MediaFuseConfig {
            language: "fr; drop".into(),
            ..Default::default()
        };
        assert_eq!(bad.check().unwrap().0, "media_fuse_invalid");
    }

    #[test]
    fn unsourced_sentences_are_dropped() {
        let item = |id: &str| FuseItem {
            id: id.into(),
            kind: FuseKind::Detection,
            ts_ms: 0,
            source: String::new(),
            text: "x".into(),
        };
        let s = |text: &str, sources: &[&str]| FuseSentence {
            text: text.into(),
            sources: sources.iter().map(|x| x.to_string()).collect(),
        };
        let (kept, rejected) = keep_sourced(
            vec![
                s("ok", &["a"]),
                s("none", &[]),
                s("ghost", &["a", "zz"]),
                s("", &["a"]),
            ],
            &[item("a"), item("b")],
        );
        assert_eq!(kept.len(), 1);
        assert_eq!(rejected, 3);
    }
}
