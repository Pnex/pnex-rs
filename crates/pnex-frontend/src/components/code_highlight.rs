//! Minimalist syntax highlighting (zero dep) for the functions code
//! editor: hand-rolled tokenizer + "overlay" editor — a
//! coloured `<pre>` under a textarea with transparent text (classic trick),
//! scroll synced by transform. Text rendered as text nodes (never
//! `dangerously_set_inner_html` — the code is user content).

use crate::components::code_editing::{self, CodeLang};
use dioxus::prelude::*;

/// DOM handle of the editor's textarea — `web_sys` type on wasm, unit on
/// native (unit tests run natively; the handle is only used in-browser).
#[cfg(target_arch = "wasm32")]
pub type AreaHandle = web_sys::HtmlTextAreaElement;
#[cfg(not(target_arch = "wasm32"))]
pub type AreaHandle = ();

/// Token class — `&'static str` string literal (tailwind class).
pub type TokClass = &'static str;

/// Coloured token (text + tailwind class; empty class = default text).
#[derive(Clone)]
pub struct Tok {
    pub class: TokClass,
    pub text: String,
}

const KW_JS: &[&str] = &[
    "function", "return", "const", "let", "var", "if", "else", "for", "while", "await", "async",
    "new", "typeof", "in", "of", "break", "continue",
];
const LIT_JS: &[&str] = &["true", "false", "null", "undefined"];
const KW_STARLARK: &[&str] = &[
    "def", "return", "if", "else", "elif", "for", "while", "in", "not", "and", "or", "pass",
    "break", "continue", "lambda",
];
const LIT_STARLARK: &[&str] = &["None", "True", "False"];
const KW_LUAU: &[&str] = &[
    "function", "local", "return", "if", "then", "else", "elseif", "end", "for", "while", "do",
    "repeat", "until", "in", "and", "or", "not", "break", "continue",
];
const LIT_LUAU: &[&str] = &["nil", "true", "false"];
const KW_CPP: &[&str] = &[
    "if",
    "else",
    "for",
    "while",
    "do",
    "return",
    "break",
    "continue",
    "switch",
    "case",
    "default",
    "void",
    "int",
    "float",
    "double",
    "bool",
    "char",
    "long",
    "short",
    "unsigned",
    "signed",
    "const",
    "static",
    "volatile",
    "struct",
    "class",
    "enum",
    "typedef",
    "auto",
    "uint8_t",
    "uint16_t",
    "uint32_t",
    "uint64_t",
    "int8_t",
    "int16_t",
    "int32_t",
    "int64_t",
    "size_t",
    "String",
    "sizeof",
    "new",
    "delete",
    "namespace",
    "using",
    "template",
    "public",
    "private",
    "protected",
    "virtual",
    "inline",
    "extern",
];
const LIT_CPP: &[&str] = &[
    "true",
    "false",
    "nullptr",
    "NULL",
    "HIGH",
    "LOW",
    "INPUT",
    "OUTPUT",
    "INPUT_PULLUP",
];

const KW_DOCKER: &[&str] = &[
    "FROM",
    "RUN",
    "CMD",
    "LABEL",
    "EXPOSE",
    "ENV",
    "ADD",
    "COPY",
    "ENTRYPOINT",
    "VOLUME",
    "USER",
    "WORKDIR",
    "ARG",
    "ONBUILD",
    "STOPSIGNAL",
    "HEALTHCHECK",
    "SHELL",
    "AS",
];
const KW_PYTHON: &[&str] = &[
    "def", "return", "if", "else", "elif", "for", "while", "in", "not", "and", "or", "pass",
    "break", "continue", "lambda", "import", "from", "as", "class", "try", "except", "finally",
    "raise", "with", "yield", "async", "await", "is", "global", "nonlocal", "del", "assert",
];
const KW_SHELL: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "while", "do", "done", "case", "esac", "in",
    "function", "return", "exit", "export", "set", "local",
];
const KW_SQL: &[&str] = &[
    "select",
    "from",
    "where",
    "group",
    "by",
    "order",
    "having",
    "limit",
    "offset",
    "join",
    "left",
    "right",
    "full",
    "inner",
    "outer",
    "cross",
    "on",
    "using",
    "as",
    "with",
    "union",
    "all",
    "distinct",
    "and",
    "or",
    "not",
    "in",
    "is",
    "like",
    "ilike",
    "between",
    "case",
    "when",
    "then",
    "else",
    "end",
    "over",
    "partition",
    "asc",
    "desc",
    "exists",
    "cast",
    "filter",
    "interval",
];
const LIT_SQL: &[&str] = &["true", "false", "null"];
const LIT_YAML: &[&str] = &["true", "false", "null", "yes", "no"];

fn keywords(lang: CodeLang) -> &'static [&'static str] {
    match lang {
        CodeLang::Js => KW_JS,
        CodeLang::Starlark => KW_STARLARK,
        CodeLang::Luau => KW_LUAU,
        CodeLang::Cpp => KW_CPP,
        CodeLang::Docker => KW_DOCKER,
        CodeLang::Python => KW_PYTHON,
        CodeLang::Shell => KW_SHELL,
        CodeLang::Sql => KW_SQL,
        CodeLang::Yaml | CodeLang::Plain => &[],
    }
}

fn literals(lang: CodeLang) -> &'static [&'static str] {
    match lang {
        CodeLang::Js => LIT_JS,
        CodeLang::Starlark | CodeLang::Python => LIT_STARLARK,
        CodeLang::Luau => LIT_LUAU,
        CodeLang::Cpp => LIT_CPP,
        CodeLang::Yaml => LIT_YAML,
        CodeLang::Sql => LIT_SQL,
        CodeLang::Docker | CodeLang::Shell | CodeLang::Plain => &[],
    }
}

/// Canonical comment prefix of the language (JS: `//` only — `#` is
/// a syntax error; Starlark: `#` only — `//` is integer
/// division).
fn comment_prefix(lang: CodeLang) -> &'static str {
    match lang {
        CodeLang::Js | CodeLang::Cpp => "//",
        CodeLang::Sql | CodeLang::Luau => "--",
        _ => "#",
    }
}

/// Tokenises the whole code (per line, newlines as raw tokens).
pub fn highlight(code: &str, lang: impl Into<CodeLang>) -> Vec<Tok> {
    let lang = lang.into();
    let mut out: Vec<Tok> = Vec::new();
    for (i, line) in code.split('\n').enumerate() {
        if i > 0 {
            out.push(Tok {
                class: "",
                text: "\n".into(),
            });
        }
        highlight_line(line, lang, &mut out);
    }
    out
}

fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_ascii_alphabetic()
}

fn is_ident(c: char) -> bool {
    c == '_' || c.is_ascii_alphanumeric()
}

/// Tokenises a line: strings, numbers, identifiers (keyword / literal /
/// function call), comments. Pragmatic: unclosed quotes = end of line.
fn highlight_line(line: &str, lang: CodeLang, out: &mut Vec<Tok>) {
    if lang == CodeLang::Plain {
        push_plain(out, line);
        return;
    }
    // YAML key: what precedes `:`, after the indentation and a list dash.
    if lang == CodeLang::Yaml {
        let start = line.len() - line.trim_start_matches([' ', '-']).len();
        let len = line[start..]
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || b"_-./".contains(b))
            .count();
        if len > 0 && line[start + len..].starts_with(':') {
            push_plain(out, &line[..start]);
            out.push(Tok {
                class: "text-sky-700 font-semibold",
                text: line[start..start + len].to_string(),
            });
            highlight_code(&line[start + len..], lang, out);
            return;
        }
    }
    // C++ preprocessor line: `#directive` highlighted, `<header>` as a
    // string, the rest tokenized normally.
    if lang == CodeLang::Cpp {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix('#') {
            let indent = &line[..line.len() - trimmed.len()];
            if !indent.is_empty() {
                push_plain(out, indent);
            }
            let word_len = rest.len() - rest.trim_start().len()
                + rest
                    .trim_start()
                    .chars()
                    .take_while(|c| c.is_ascii_alphabetic() || *c == '_')
                    .count();
            out.push(Tok {
                class: "text-pink-600 font-semibold",
                text: format!("#{}", &rest[..word_len]),
            });
            let mut tail = &rest[word_len..];
            let spaces = tail.len() - tail.trim_start().len();
            if spaces > 0 {
                push_plain(out, &tail[..spaces]);
                tail = &tail[spaces..];
            }
            if tail.starts_with('<') {
                let end = tail.find('>').map(|p| p + 1).unwrap_or(tail.len());
                out.push(Tok {
                    class: "text-emerald-600",
                    text: tail[..end].to_string(),
                });
                tail = &tail[end..];
            }
            highlight_code(tail, lang, out);
            return;
        }
    }
    highlight_code(line, lang, out);
}

/// Tokenise a line fragment (no preprocessor handling).
fn highlight_code(line: &str, lang: CodeLang, out: &mut Vec<Tok>) {
    let comment = comment_prefix(lang);
    let kws = keywords(lang);
    let lits = literals(lang);
    let bytes = line.as_bytes();
    // Compared as bytes: `i` may stand inside an accented letter. Outside the
    // programming languages, `#` opens a comment only after a space (`url#anchor`).
    let spaced = matches!(lang, CodeLang::Docker | CodeLang::Yaml | CodeLang::Shell);
    let at_comment = |i: usize| {
        bytes[i..].starts_with(comment.as_bytes())
            && (!spaced || i == 0 || bytes[i - 1].is_ascii_whitespace())
    };
    let mut i = 0usize;
    while i < bytes.len() {
        let c = bytes[i] as char;
        // Comment: from the prefix to the end of the line.
        if at_comment(i) {
            emit_comment(&line[i..], comment, out);
            return;
        }
        // String (' or ").
        if c == '"' || c == '\'' {
            let quote = c;
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] as char != quote {
                i += 1;
            }
            if i < bytes.len() {
                i += 1; // closing quote
            }
            out.push(Tok {
                class: "text-emerald-600",
                text: line[start..i].to_string(),
            });
            continue;
        }
        // Number (simple decimal: digits, dot, exponent).
        if c.is_ascii_digit() {
            let start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_digit()
                    || bytes[i] == b'.'
                    || bytes[i] == b'_'
                    || ((bytes[i] == b'e' || bytes[i] == b'E')
                        && i + 1 < bytes.len()
                        && (bytes[i + 1].is_ascii_digit()
                            || bytes[i + 1] == b'+'
                            || bytes[i + 1] == b'-')))
            {
                i += 1;
                if i > start
                    && (bytes[i.saturating_sub(1)] == b'e' || bytes[i.saturating_sub(1)] == b'E')
                    && i < bytes.len()
                    && (bytes[i] == b'+' || bytes[i] == b'-')
                {
                    i += 1;
                }
            }
            out.push(Tok {
                class: "text-amber-600",
                text: line[start..i].to_string(),
            });
            continue;
        }
        // Identifier / keyword / literal / call.
        if is_ident_start(c) {
            let start = i;
            while i < bytes.len() && is_ident(bytes[i] as char) {
                i += 1;
            }
            let word = &line[start..i];
            let lower = word.to_ascii_lowercase();
            let known = if lang == CodeLang::Sql {
                lower.as_str()
            } else {
                word
            };
            // Function call: ident followed (after spaces) by `(`.
            let call = line[i..].trim_start().starts_with('(');
            let class = if kws.contains(&known) {
                "text-purple-600 font-semibold"
            } else if lits.contains(&known) {
                "text-orange-600 font-semibold"
            } else if call {
                "text-signal-600"
            } else {
                ""
            };
            out.push(Tok {
                class,
                text: word.to_string(),
            });
            continue;
        }
        // Everything else: character by character (punctuation, spaces).
        let start = i;
        i += 1;
        while i < bytes.len() {
            let b = bytes[i] as char;
            if b == '"' || b == '\'' || b.is_ascii_digit() || is_ident_start(b) || at_comment(i) {
                break;
            }
            i += 1;
        }
        out.push(Tok {
            class: "",
            text: line[start..i].to_string(),
        });
    }
}

/// Comment: grey prefix and body.
fn emit_comment(text: &str, prefix: &str, out: &mut Vec<Tok>) {
    let body = text.strip_prefix(prefix).unwrap_or(text);
    out.push(Tok {
        class: "text-gray-500",
        text: prefix.to_string(),
    });
    out.push(Tok {
        class: "text-gray-500",
        text: body.to_string(),
    });
}

// ───────────────────────── Notification templates ─────────────────────────

/// Tokenize a notification template: `{{ … }}` blocks stand out (braces
/// included), plain text carries no class. An unterminated `{{` stays
/// plain so a typo does not repaint the rest of the text.
pub fn highlight_template(text: &str) -> Vec<Tok> {
    const VAR_CLASS: TokClass = "text-sky-700 font-semibold";
    let mut out: Vec<Tok> = Vec::new();
    let mut rest = text;
    loop {
        let Some(start) = rest.find("{{") else {
            push_plain(&mut out, rest);
            break;
        };
        let (before, after) = rest.split_at(start);
        push_plain(&mut out, before);
        match after.find("}}") {
            // `end` points at the opener of `}}`; keep the closing braces
            // in the block token (split_at is byte-safe on ASCII delims).
            Some(end) => {
                let (block, tail) = after.split_at(end + 2);
                out.push(Tok {
                    class: VAR_CLASS,
                    text: block.to_string(),
                });
                rest = tail;
            }
            None => {
                push_plain(&mut out, after);
                break;
            }
        }
    }
    out
}

/// Class of one line of a tool's output (compiler, image build, agent run).
pub fn log_line_class(line: &str) -> TokClass {
    let l = line.to_ascii_lowercase();
    if ["error", "failed", "fatal", "traceback", "panicked"]
        .iter()
        .any(|w| l.contains(w))
    {
        "text-red-700"
    } else if l.contains("warning") {
        "text-amber-700"
    } else if l.contains("success") {
        "text-green-800"
    } else {
        ""
    }
}

/// Plain-text token, skipped when empty (fewer DOM nodes).
fn push_plain(out: &mut Vec<Tok>, text: &str) {
    if !text.is_empty() {
        out.push(Tok {
            class: "",
            text: text.to_string(),
        });
    }
}

// ─────────────────────────── Editor component ───────────────────────────

/// Renders a token: empty class = raw text node (fewer DOM nodes),
/// else a coloured `<span>`.
fn tok_text(tok: Tok) -> Element {
    if tok.class.is_empty() {
        rsx! {
            {tok.text}
        }
    } else {
        rsx! {
            span { class: tok.class, {tok.text} }
        }
    }
}

/// Severity of a [`LineMark`] (gutter color + row background).
#[derive(Clone, Copy, PartialEq)]
pub enum MarkSeverity {
    Error,
    Warning,
}

/// A marked source line (1-based) — diagnostics overlay of the editor.
#[derive(Clone, Copy, PartialEq)]
pub struct LineMark {
    pub line: u32,
    pub severity: MarkSeverity,
}

/// Per-line highlighting for the marked editor: tokens of each line, in
/// order. The renderer joins the lines with newline text nodes — concatenating
/// everything reproduces the source byte-for-byte (same contract as
/// `highlight`).
pub fn highlight_lines(code: &str, lang: impl Into<CodeLang>) -> Vec<Vec<Tok>> {
    let lang = lang.into();
    code.split('\n').map(|line| highlight(line, lang)).collect()
}

/// Notification template editor: `{{ … }}` blocks stand out — same overlay
/// technique as `CodeEditor` (transparent field above a colored pre, same
/// metrics, synced scroll). `multiline` = textarea (`height_class` carries
/// the height, e.g. `h-28`); otherwise a single-line field for the subject.
#[component]
pub fn TemplateEditor(
    value: String,
    oninput: EventHandler<String>,
    multiline: bool,
    placeholder: String,
    id: Option<String>,
    height_class: Option<String>,
) -> Element {
    // Field scroll → pre transform (vertical for the textarea, horizontal
    // for the single-line field when the text overflows).
    let mut scroll_y = use_signal(|| 0f64);
    let mut scroll_x = use_signal(|| 0f64);

    let tokens = highlight_template(&value);
    let shift = format!(
        "transform: translate(-{}px, -{}px);",
        scroll_x(),
        scroll_y()
    );
    let height_class = height_class.unwrap_or_default();

    let field_metrics = "px-3 py-2 text-sm font-mono leading-5";

    if multiline {
        rsx! {
            div { class: "relative {height_class} w-full rounded-lg border border-gray-300 overflow-hidden bg-white focus-within:border-signal-500",
                pre {
                    class: "absolute inset-0 {field_metrics} whitespace-pre-wrap break-words overflow-hidden pointer-events-none m-0",
                    "aria-hidden": "true",
                    style: "{shift}",
                    for tok in tokens {
                        {tok_text(tok)}
                    }
                    // Mirror of the trailing newline (keeps heights aligned).
                    "\n"
                }
                textarea {
                    id,
                    class: "absolute inset-0 w-full h-full {field_metrics} bg-transparent text-transparent selection:bg-signal/25 selection:text-transparent caret-gray-900 resize-none outline-none",
                    value: "{value}",
                    placeholder: "{placeholder}",
                    spellcheck: false,
                    wrap: "soft",
                    oninput: move |event| oninput.call(event.value()),
                    onscroll: move |event| {
                        scroll_y.set(event.data().scroll_top());
                    },
                }
            }
        }
    } else {
        rsx! {
            div { class: "relative w-full rounded-lg border border-gray-300 overflow-hidden bg-white focus-within:border-signal-500",
                pre {
                    class: "absolute inset-0 {field_metrics} whitespace-pre overflow-hidden pointer-events-none m-0",
                    "aria-hidden": "true",
                    style: "{shift}",
                    for tok in tokens {
                        {tok_text(tok)}
                    }
                }
                input {
                    id,
                    class: "relative w-full {field_metrics} bg-transparent text-transparent selection:bg-signal/25 selection:text-transparent caret-gray-900 outline-none",
                    value: "{value}",
                    placeholder: "{placeholder}",
                    spellcheck: false,
                    oninput: move |event| oninput.call(event.value()),
                    onscroll: move |event| {
                        scroll_x.set(event.data().scroll_left());
                    },
                }
            }
        }
    }
}

// ──────────────────────────── JSON documents ────────────────────────────

/// Tokenize a JSON document: object keys (a string directly followed by
/// `:`) sky-blue, string values emerald, numbers amber, `true`/`false`/
/// `null` orange, punctuation plain. Pragmatic school of the JS tokenizer:
/// an unterminated string swallows the rest of the line. Newlines are raw
/// tokens — concatenating every token reproduces the source byte-for-byte
/// (the colored overlay must stay aligned with the textarea).
pub fn highlight_json(code: &str) -> Vec<Tok> {
    let mut out: Vec<Tok> = Vec::new();
    for (i, line) in code.split('\n').enumerate() {
        if i > 0 {
            out.push(Tok {
                class: "",
                text: "\n".into(),
            });
        }
        json_line(line, &mut out);
    }
    out
}

fn json_line(line: &str, out: &mut Vec<Tok>) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let c = bytes[i] as char;
        // String — object key when the next non-space char is `:`.
        if c == '"' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] as char != '"' {
                i += 1;
            }
            if i < bytes.len() {
                i += 1; // closing quote
            }
            let class = if line[i..].trim_start().starts_with(':') {
                "text-sky-700 font-semibold"
            } else {
                "text-emerald-600"
            };
            out.push(Tok {
                class,
                text: line[start..i].to_string(),
            });
            continue;
        }
        // Number (leading minus included; exponent chars swept loosely —
        // this is coloring, not a validator).
        if c.is_ascii_digit() || (c == '-' && bytes.get(i + 1).is_some_and(|b| b.is_ascii_digit()))
        {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_digit()
                    || matches!(bytes[i], b'.' | b'-' | b'+' | b'e' | b'E'))
            {
                i += 1;
            }
            out.push(Tok {
                class: "text-amber-600",
                text: line[start..i].to_string(),
            });
            continue;
        }
        // Literals.
        let lit = ["true", "false", "null"]
            .iter()
            .find(|l| line[i..].starts_with(*l));
        if let Some(lit) = lit {
            out.push(Tok {
                class: "text-orange-600 font-semibold",
                text: (*lit).to_string(),
            });
            i += lit.len();
            continue;
        }
        // Plain punctuation / whitespace, one char.
        // `c` is a byte: an accented letter outside a string takes several.
        let letter = line[i..].chars().next().unwrap_or(c);
        push_plain(&mut *out, &letter.to_string());
        i += letter.len_utf8();
    }
}

/// JSON document editor — the `TemplateEditor` overlay technique applied to
/// [`highlight_json`]: a colored pre under a transparent textarea, same
/// metrics, scroll synced. `height_class` carries the height (e.g. `h-28`).
#[component]
pub fn JsonEditor(
    value: String,
    oninput: EventHandler<String>,
    readonly: bool,
    placeholder: String,
    height_class: Option<String>,
) -> Element {
    let mut scroll_y = use_signal(|| 0f64);
    let tokens = highlight_json(&value);
    let shift = format!("transform: translateY(-{}px);", scroll_y());
    let height_class = height_class.unwrap_or_else(|| "h-28".to_string());
    let field_metrics = "px-3 py-2 text-sm font-mono leading-5";

    rsx! {
        div { class: "relative {height_class} w-full rounded-lg border border-gray-300 overflow-hidden bg-white focus-within:border-signal-500",
            pre {
                class: "absolute inset-0 {field_metrics} whitespace-pre-wrap break-words overflow-hidden pointer-events-none m-0",
                "aria-hidden": "true",
                style: "{shift}",
                for tok in tokens {
                    {tok_text(tok)}
                }
                // Mirror of the trailing newline (keeps heights aligned).
                "\n"
            }
            textarea {
                class: "absolute inset-0 w-full h-full {field_metrics} bg-transparent text-transparent selection:bg-signal/25 selection:text-transparent caret-gray-900 resize-none outline-none disabled:bg-gray-50/60",
                value: "{value}",
                placeholder: "{placeholder}",
                spellcheck: false,
                wrap: "soft",
                disabled: readonly,
                oninput: move |event| oninput.call(event.value()),
                onscroll: move |event| {
                    scroll_y.set(event.data().scroll_top());
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pnex_core::FunctionLanguage;

    fn text_of(toks: &[Tok]) -> String {
        toks.iter().map(|t| t.text.as_str()).collect()
    }

    #[test]
    fn roundtrip_full_text() {
        let code = "# a comment\ndef handle(inputs, msg):\n    return inputs[\"a\"]\n";
        assert_eq!(text_of(&highlight(code, FunctionLanguage::Starlark)), code);
        let js = "function handle(inputs, msg) {\n  return msg.payload; // commentaire\n}\n";
        assert_eq!(text_of(&highlight(js, FunctionLanguage::Js)), js);
    }

    #[test]
    fn image_files_are_coloured_and_kept_byte_for_byte() {
        let has = |code: &str, path: &str, text: &str, class: &str| {
            let toks = highlight(code, CodeLang::of_path(path));
            assert_eq!(text_of(&toks), code);
            assert!(
                toks.iter()
                    .any(|t| t.text == text && t.class.contains(class)),
                "{path}: {text} is not {class}"
            );
        };
        let docker = "# base\nFROM python:3.13 AS dev\nRUN curl https://x/y#z  # note\n";
        has(docker, "Dockerfile", "FROM", "purple");
        has(docker, "docker/Dockerfile", "AS", "purple");
        has(docker, "Dockerfile", " note", "gray");
        has("from a import b\n", "opt/dev.py", "import", "purple");
        has("- name: Été\n  on: true\n", "ci.yml", "name", "sky");
        has("for f in *; do echo $f; done", "run.sh", "done", "purple");
        // Accented text outside a string: no slice in the middle of a letter.
        for path in ["a.py", "a.js", "a.yaml", "a.sh", "Dockerfile", "notes.txt"] {
            let text = "é = Été # à # é\n/ é\n#é";
            assert_eq!(text_of(&highlight(text, CodeLang::of_path(path))), text);
        }
    }

    #[test]
    fn json_roundtrip_integral() {
        let doc = "{\n  \"test\": true,\n  \"value\": 1.5,\n  \"note\": null,\n  \"list\": [1, \"a\", false]\n}\n";
        assert_eq!(text_of(&highlight_json(doc)), doc);
    }

    #[test]
    fn json_key_vs_value_classes() {
        let toks = highlight_json("{\"a\": \"b\", \"n\": -12e3, \"t\": true}");
        let class_of = |text: &str| {
            toks.iter()
                .find(|t| t.text == text)
                .map(|t| t.class)
                .unwrap_or("")
        };
        // Keys (followed by `:`) stand out from string values; numbers and
        // literals carry their own classes; punctuation stays plain.
        assert_eq!(class_of("\"a\""), "text-sky-700 font-semibold");
        assert_eq!(class_of("\"b\""), "text-emerald-600");
        assert_eq!(class_of("-12e3"), "text-amber-600");
        assert_eq!(class_of("true"), "text-orange-600 font-semibold");
        assert_eq!(class_of(":"), "");
        // An unterminated string stays swallowed-to-end-of-line but keeps
        // the round-trip intact.
        let toks = highlight_json("{\"a\": \"open");
        assert_eq!(
            toks.iter().map(|t| t.text.as_str()).collect::<String>(),
            "{\"a\": \"open"
        );
        assert_eq!(text_of(&highlight_json("é: 1")), "é: 1");
    }

    #[test]
    fn comment_prefix_per_language() {
        // In Starlark, `//` is NOT a comment (integer division):
        // the line stays tokenised as code, not swallowed as a comment.
        let toks = highlight("x = a // b\n", FunctionLanguage::Starlark);
        let joined = toks.iter().map(|t| t.text.as_str()).collect::<String>();
        assert_eq!(joined, "x = a // b\n");
        assert!(
            toks.iter().all(|t| t.class != "text-gray-500"),
            "no comment token expected"
        );
        // In JS, `//` swallows the end of line as a comment.
        let toks = highlight("let x = 1 // init\n", FunctionLanguage::Js);
        assert!(toks.iter().any(|t| t.class == "text-gray-500"));
    }

    #[test]
    fn basic_classes() {
        let toks = highlight(
            "function handle(inputs, msg) { return 42; }",
            FunctionLanguage::Js,
        );
        assert!(toks
            .iter()
            .any(|t| t.class.contains("purple") && t.text == "function"));
        assert!(toks
            .iter()
            .any(|t| t.class.contains("purple") && t.text == "return"));
        assert!(toks
            .iter()
            .any(|t| t.class.contains("signal") && t.text == "handle"));
        assert!(toks
            .iter()
            .any(|t| t.class.contains("amber") && t.text == "42"));
    }

    #[test]
    fn cpp_preprocessor_and_keywords() {
        let code = "#include <Pnex.h>\n  #define N 3 // n\nvoid loop() { return; }";
        let toks = highlight(code, CodeLang::Cpp);
        assert_eq!(text_of(&toks), code);
        assert!(toks
            .iter()
            .any(|t| t.text == "#include" && t.class.contains("pink")));
        assert!(toks
            .iter()
            .any(|t| t.text == "<Pnex.h>" && t.class.contains("emerald")));
        assert!(toks.iter().any(|t| t.text == "#define"));
        assert!(toks
            .iter()
            .any(|t| t.text == "void" && t.class.contains("purple")));
        assert!(toks
            .iter()
            .any(|t| t.text.starts_with("//") || t.class.contains("gray")));
    }

    #[test]
    fn template_blocks_roundtrip_and_stand_out() {
        let t = "[{{ device }}] seuil {{ value }} dépassé\n";
        assert_eq!(text_of(&highlight_template(t)), t);
        let toks = highlight_template(t);
        assert!(toks
            .iter()
            .any(|x| x.class.contains("sky") && x.text == "{{ device }}"));
        assert!(toks
            .iter()
            .any(|x| x.class.contains("sky") && x.text == "{{ value }}"));
    }

    #[test]
    fn log_lines_stand_out_by_severity() {
        assert!(log_line_class("main.cpp:3: error: 'x' was not declared").contains("red"));
        assert!(log_line_class("main.cpp:9: warning: unused variable").contains("amber"));
        assert!(log_line_class("===== [SUCCESS] Took 12.1 seconds =====").contains("green"));
        assert!(log_line_class("Compiling .pio/build/main.cpp.o").is_empty());
    }

    #[test]
    fn template_unterminated_stays_plain() {
        let toks = highlight_template("body {{ broken");
        assert!(toks.iter().all(|x| x.class.is_empty()));
        // A closer without opener stays plain too.
        let toks = highlight_template("plain }} text");
        assert!(toks.iter().all(|x| x.class.is_empty()));
    }

    #[test]
    fn template_multiline_block_roundtrip() {
        let t = "line1 {{\nvar }} line2";
        assert_eq!(text_of(&highlight_template(t)), t);
        assert!(highlight_template(t)
            .iter()
            .any(|x| x.class.contains("sky")));
    }
}

// ─────────────────────── Function editor v2 ───────────────────────

/// Advanced function code editor: line-number gutter, per-line
/// diagnostic marks (background + coloured number), auto indentation
/// (Tab/Shift+Tab/Enter via `code_editing`), on-demand insertion
/// (snippets, quick-fix). Same overlay technique as `CodeEditor` (coloured
/// pre under a transparent textarea, identical metrics) — the code stack
/// is shifted right of the gutter. The frame scrolls, never the textarea: a scrollbar
/// inside it would narrow its lines, which would then wrap before the coloured ones.
#[component]
pub fn FunctionCodeEditor(
    value: String,
    language: CodeLang,
    readonly: bool,
    oninput: EventHandler<String>,
    /// Marked lines (1-based): colored gutter number + row background.
    #[props(default)]
    marks: Vec<LineMark>,
    /// Imperative insert-at-caret bridge: `(generation, text)` — each new
    /// generation splices `text` at the current caret.
    #[props(default)]
    insert_request: Signal<Option<(u64, String)>>,
    /// Textarea element reference (onmounted capture) for the parent's
    /// caret logic.
    #[props(default)]
    area: Option<Signal<Option<AreaHandle>>>,
    /// Accessible name of the text area.
    #[props(default)]
    label: Option<String>,
    /// As high as its code, instead of filling its parent.
    #[props(default)]
    grow: bool,
    /// Names offered while one is typed.
    #[props(default)]
    words: Vec<code_editing::Word>,
) -> Element {
    // Its own when the parent has none: a default signal would be a new one, empty, at
    // each render of the parent.
    let own_area = use_signal(|| None);
    let mut area = area.unwrap_or(own_area);
    // Caret to restore after the controlled rerender (dioxus re-assigning
    // the `value` attribute moves the caret to the end — restore post-DOM).
    let mut pending_caret: Signal<Option<(u32, Option<u32>)>> = use_signal(|| None);

    // Caret of the word being typed, and the choice Enter takes.
    let mut typing: Signal<Option<(usize, usize)>> = use_signal(|| None);
    let list_id = use_hook(|| {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        format!("words-{n}")
    });
    let (from, choices) = match typing() {
        Some((caret, _)) if !readonly => {
            let (from, found) = code_editing::choices(&words, &value, caret, language);
            let typed = value.get(from..caret).unwrap_or_default().to_lowercase();
            // A keyword is what was meant: Enter goes to the next line.
            let keyword = keywords(language).contains(&typed.as_str());
            (from, if keyword { Vec::new() } else { found })
        }
        _ => (0, Vec::new()),
    };
    let chosen = typing().map_or(0, |(_, n)| n);
    let before = value.get(..from).unwrap_or_default().to_string();

    let lines = highlight_lines(&value, language);
    let marked: std::collections::HashMap<u32, MarkSeverity> =
        marks.iter().map(|m| (m.line, m.severity)).collect();
    let frame = if grow {
        "bg-white"
    } else {
        "h-full min-h-0 overflow-x-hidden overflow-y-auto bg-white"
    };

    // Clones for the effect closures (`value` stays available for the rsx).
    let value_fx = value.clone();

    // Caret restoration after the controlled rerender: dioxus re-assigns
    // the `value` attribute (caret → end); restore ours once, post-DOM.
    use_effect(move || {
        let Some((caret, sel_end)) = pending_caret() else {
            return;
        };
        pending_caret.set(None);
        let Some(el) = area() else { return };
        let c16 = code_editing::byte_to_utf16(&value_fx, caret);
        let e16 = sel_end.map(|e| code_editing::byte_to_utf16(&value_fx, e));
        dom::set_selection(&el, c16, e16.unwrap_or(c16));
    });

    // Imperative insert-at-caret: each new `(gen, text)` splices at the
    // current caret and queues the caret restore after the spliced text.
    let value_fx2 = value.clone();
    let value_list = value.clone();
    use_effect(move || {
        let Some((gen, text)) = insert_request() else {
            return;
        };
        let _ = gen;
        let Some(el) = area() else {
            return;
        };
        let old = dom::value_of(&el);
        let (s16, _) = dom::selection(&el);
        let caret = code_editing::utf16_to_byte(&old, s16);
        let mut next = String::with_capacity(old.len() + text.len());
        next.push_str(&old[..caret as usize]);
        next.push_str(&text);
        next.push_str(&old[caret as usize..]);
        pending_caret.set(Some((caret + text.len() as u32, None)));
        oninput.call(next);
        let _ = &value_fx2;
    });

    let open = !choices.is_empty();
    let controls = open.then(|| list_id.clone());
    let active = open.then(|| format!("{list_id}-{chosen}"));
    let take = use_callback(move |word: code_editing::Word| {
        let Some((caret, _)) = typing() else { return };
        let edit = code_editing::complete(&value_list, from, caret, &word);
        typing.set(None);
        pending_caret.set(Some((edit.caret, None)));
        oninput.call(edit.value);
    });
    let on_key = {
        let (value, choices) = (value.clone(), choices.clone());
        move |event: Event<KeyboardData>| {
            let key = event.key();
            if let Some((caret, n)) = typing().filter(|_| !choices.is_empty()) {
                let held = event.modifiers().ctrl() || event.modifiers().meta();
                let last = choices.len() - 1;
                match key {
                    Key::Named(NamedKey::ArrowDown) => {
                        event.prevent_default();
                        typing.set(Some((caret, if n == last { 0 } else { n + 1 })));
                        return;
                    }
                    Key::Named(NamedKey::ArrowUp) => {
                        event.prevent_default();
                        typing.set(Some((caret, n.checked_sub(1).unwrap_or(last))));
                        return;
                    }
                    Key::Named(NamedKey::Enter | NamedKey::Tab) if !held => {
                        event.prevent_default();
                        take.call(choices[n].clone());
                        return;
                    }
                    Key::Named(NamedKey::Escape) => {
                        event.prevent_default();
                        event.stop_propagation();
                        typing.set(None);
                        return;
                    }
                    // Typing goes on; any other key leaves the word.
                    Key::Character(_) | Key::Named(NamedKey::Backspace | NamedKey::Shift) => {}
                    _ => typing.set(None),
                }
            }
            // DOM selection offsets are UTF-16 units → byte
            // offsets for the pure engine (and back for restore).
            let to_byte = |p: Option<u32>| code_editing::utf16_to_byte(&value, p.unwrap_or(0));
            let (sel_start, sel_end) = area.read().as_ref().map(dom::selection).unwrap_or((0, 0));
            let (sel_start, sel_end) = (to_byte(Some(sel_start)), to_byte(Some(sel_end)));
            let edit = match key {
                Key::Named(NamedKey::Tab) => Some(code_editing::tab_indent(
                    &value,
                    sel_start,
                    sel_end,
                    language,
                    event.modifiers().shift(),
                )),
                // With Ctrl or Cmd, Enter belongs to the page (run).
                Key::Named(NamedKey::Enter)
                    if !readonly && !event.modifiers().ctrl() && !event.modifiers().meta() =>
                {
                    Some(code_editing::enter_smart(&value, sel_start, language))
                }
                _ => None,
            };
            let Some(edit) = edit else { return };
            event.prevent_default();
            pending_caret.set(Some((edit.caret, edit.sel_end)));
            oninput.call(edit.value);
        }
    };
    rsx! {
        div { class: frame,
            div { class: "relative flex min-h-full flex-col",
                div { class: "absolute inset-y-0 left-0 w-10 border-r border-gray-100 bg-gray-50" }
                // Code stack (colored pre + transparent textarea), shifted right
                // of the gutter.
                div { class: "relative ml-10 min-h-14 flex-1",
                    pre {
                        class: "relative px-3 py-2 text-sm font-mono leading-5 whitespace-pre-wrap break-words pointer-events-none m-0",
                        "aria-hidden": "true",
                        // The number hangs on its line: a wrapped line keeps the next ones aligned.
                        for (idx, line_toks) in lines.iter().enumerate() {
                            div {
                                key: "{idx}",
                                class: match marked.get(&((idx + 1) as u32)) {
                                    Some(MarkSeverity::Error) => "relative min-h-5 bg-red-50",
                                    Some(MarkSeverity::Warning) => "relative min-h-5 bg-amber-50",
                                    None => "relative min-h-5",
                                },
                                span {
                                    class: match marked.get(&((idx + 1) as u32)) {
                                        Some(MarkSeverity::Error) => {
                                            "absolute -left-[3.25rem] w-9 text-right text-red-600 font-semibold"
                                        }
                                        Some(MarkSeverity::Warning) => {
                                            "absolute -left-[3.25rem] w-9 text-right text-amber-600 font-semibold"
                                        }
                                        None => "absolute -left-[3.25rem] w-9 text-right text-gray-500",
                                    },
                                    "{idx + 1}"
                                }
                                for tok in line_toks {
                                    {tok_text(tok.clone())}
                                }
                            }
                        }
                    }
                    textarea {
                        class: "absolute inset-0 w-full h-full px-3 py-2 text-sm font-mono leading-5 bg-transparent text-transparent selection:bg-signal/25 selection:text-transparent caret-gray-900 resize-none overflow-hidden outline-none disabled:bg-gray-50/60",
                        aria_label: label,
                        value: "{value}",
                        spellcheck: false,
                        disabled: readonly,
                        wrap: "soft",
                        aria_autocomplete: if words.is_empty() { "none" } else { "list" },
                        aria_controls: controls,
                        aria_activedescendant: active,
                        oninput: {
                            let completes = !words.is_empty();
                            move |event: Event<FormData>| {
                                let text = event.value();
                                if completes {
                                    let caret = area.peek().as_ref().map(|a| dom::selection(a).0);
                                    let caret = caret
                                        .map(|c| code_editing::utf16_to_byte(&text, c) as usize);
                                    typing.set(caret.map(|c| (c, 0)));
                                }
                                oninput.call(text);
                            }
                        },
                        onclick: move |_| typing.set(None),
                        onblur: move |_| typing.set(None),
                        onmounted: move |evt| async move {
                            if let Some(a) = dom::capture(evt) {
                                area.set(Some(a));
                            }
                        },
                        onkeydown: on_key,
                    }
                    if !choices.is_empty() {
                        ChoiceList {
                            id: list_id.clone(),
                            before: before.clone(),
                            choices: choices.clone(),
                            chosen,
                            on_pick: take,
                        }
                    }
                }
            }
        }
    }
}

/// The names that fit the word being typed. `before`, the text up to it, is laid out
/// unseen: the list hangs where the word starts.
#[component]
fn ChoiceList(
    id: String,
    before: String,
    choices: Vec<code_editing::Word>,
    chosen: usize,
    on_pick: EventHandler<code_editing::Word>,
) -> Element {
    rsx! {
        div { class: "invisible absolute inset-x-0 top-0 z-20 px-3 py-2 text-sm font-mono leading-5 whitespace-pre-wrap break-words",
            "{before}"
            span { class: "relative",
                ul {
                    id: "{id}",
                    role: "listbox",
                    class: "visible absolute left-0 top-5 max-h-64 w-max max-w-[16rem] overflow-auto rounded-md border border-line bg-surface py-1 shadow-lg",
                    for (i, w) in choices.into_iter().enumerate() {
                        li {
                            key: "{w.name}-{w.detail}",
                            id: "{id}-{i}",
                            role: "option",
                            aria_selected: i == chosen,
                            class:
                            if i == chosen {
                                "flex cursor-pointer items-baseline gap-3 bg-gray-100 px-3 py-1 text-ink"
                            } else {
                                "flex cursor-pointer items-baseline gap-3 px-3 py-1 text-ink hover:bg-gray-50"
                            },
                            // Before the text area loses the focus.
                            onmousedown: {
                                let w = w.clone();
                                move |e: MouseEvent| {
                                    e.prevent_default();
                                    on_pick.call(w.clone());
                                }
                            },
                            span { class: "truncate", "{w.name}" }
                            span { class: "ml-auto shrink-0 font-sans text-xs text-slate",
                                "{w.detail}"
                            }
                        }
                    }
                }
            }
        }
    }
}

// ─────────────────────── DOM caret helpers ───────────────────────

/// DOM caret ops for the editor. Real `web_sys` calls on wasm; inert stubs
/// on native (unit tests run natively — the browser is the only consumer).
#[cfg(target_arch = "wasm32")]
mod dom {
    use web_sys::wasm_bindgen::JsCast;

    pub fn capture(
        evt: dioxus::prelude::Event<dioxus::prelude::MountedData>,
    ) -> Option<web_sys::HtmlTextAreaElement> {
        let el = evt.data().downcast::<web_sys::Element>()?.clone();
        el.dyn_into::<web_sys::HtmlTextAreaElement>().ok()
    }

    /// (selection_start, selection_end) in UTF-16 units.
    pub fn selection(el: &web_sys::HtmlTextAreaElement) -> (u32, u32) {
        (
            el.selection_start().ok().flatten().unwrap_or(0),
            el.selection_end().ok().flatten().unwrap_or(0),
        )
    }

    pub fn set_selection(el: &web_sys::HtmlTextAreaElement, start: u32, end: u32) {
        let _ = el.set_selection_range(start, end);
    }

    pub fn value_of(el: &web_sys::HtmlTextAreaElement) -> String {
        el.value()
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod dom {
    use super::AreaHandle;

    pub fn capture(_: dioxus::prelude::Event<dioxus::prelude::MountedData>) -> Option<AreaHandle> {
        None
    }

    pub fn selection(_: &AreaHandle) -> (u32, u32) {
        (0, 0)
    }

    pub fn set_selection(_: &AreaHandle, _start: u32, _end: u32) {}

    pub fn value_of(_: &AreaHandle) -> String {
        String::new()
    }
}
