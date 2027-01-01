//! Pure (DOM-free) caret/edit operations for the function code editor:
//! Tab/Shift+Tab indent-dedent, smart Enter and whole-buffer reindent
//! ("Format"). Consumed by `CodeEditor` (code_highlight.rs); unit-tested
//! here — the DOM layer stays thin.
//!
//! All offsets in this module are **byte offsets into `code`**. The DOM
//! layer converts from/to the textarea's UTF-16 selection offsets once per
//! operation (see `utf16_to_byte` / `byte_to_utf16`).

use pnex_core::FunctionLanguage;

/// Language of an editor buffer: the function languages, C++ for the custom
/// firmware IDE (firmware.md D93), and the files of an agent image (agents.md D702).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeLang {
    Js,
    Starlark,
    Luau,
    Cpp,
    Docker,
    Python,
    Yaml,
    Shell,
    Sql,
    /// No colour: a file whose language is unknown.
    Plain,
}

impl CodeLang {
    /// Language of a file, from its name.
    pub fn of_path(path: &str) -> Self {
        let name = path.rsplit('/').next().unwrap_or(path);
        if name.eq_ignore_ascii_case("dockerfile") {
            return CodeLang::Docker;
        }
        match name.rsplit_once('.').map(|(_, ext)| ext) {
            Some("py") => CodeLang::Python,
            Some("yml" | "yaml" | "toml") => CodeLang::Yaml,
            Some("sh" | "bash") => CodeLang::Shell,
            Some("js" | "mjs" | "ts" | "json") => CodeLang::Js,
            Some("lua" | "luau") => CodeLang::Luau,
            Some("sql") => CodeLang::Sql,
            Some("c" | "cpp" | "h" | "hpp") => CodeLang::Cpp,
            _ => CodeLang::Plain,
        }
    }

    /// Blocks opened by `:` and closed by the indentation.
    fn colon_blocks(self) -> bool {
        matches!(self, CodeLang::Starlark | CodeLang::Python)
    }
}

impl From<FunctionLanguage> for CodeLang {
    fn from(lang: FunctionLanguage) -> Self {
        match lang {
            FunctionLanguage::Js => CodeLang::Js,
            FunctionLanguage::Starlark => CodeLang::Starlark,
            FunctionLanguage::Luau => CodeLang::Luau,
        }
    }
}

/// Indentation unit per language — mirrors the skeletons (JS and Luau 2, Starlark 4,
/// C++ 4 like the PneX sketches).
pub fn indent_unit(lang: impl Into<CodeLang>) -> &'static str {
    match lang.into() {
        CodeLang::Js
        | CodeLang::Luau
        | CodeLang::Yaml
        | CodeLang::Shell
        | CodeLang::Sql
        | CodeLang::Plain => "  ",
        CodeLang::Starlark | CodeLang::Cpp | CodeLang::Docker | CodeLang::Python => "    ",
    }
}

/// Result of a caret edit: new buffer + new selection (byte offsets).
#[derive(Debug, PartialEq, Eq)]
pub struct CaretEdit {
    pub value: String,
    pub caret: u32,
    /// Selection end when the edit should leave a selection (indent/dedent
    /// of a multi-line selection keeps it selected). None = caret only.
    pub sel_end: Option<u32>,
}

/// JS selection offsets are UTF-16 code units; Rust needs byte offsets.
pub fn utf16_to_byte(code: &str, pos16: u32) -> u32 {
    let mut units = 0u32;
    for (offset, ch) in code.char_indices() {
        if units + (ch.len_utf16() as u32) > pos16 {
            return offset as u32;
        }
        units += ch.len_utf16() as u32;
    }
    code.len() as u32
}

/// Inverse of [`utf16_to_byte`].
pub fn byte_to_utf16(code: &str, pos: u32) -> u32 {
    let pos = (pos as usize).min(code.len());
    let mut units = 0u32;
    for (offset, ch) in code.char_indices() {
        if offset >= pos {
            break;
        }
        units += ch.len_utf16() as u32;
    }
    units
}

// ─────────────────────── Shared line scanner ───────────────────────

/// Quote the line starts inside (`' '` = none); tracks multi-line strings
/// across lines. Triple-quoted strings are best-effort (single-quote rule).
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ScanState {
    quote: char,
}

/// One-line scan result (code part only — strings blanked, comments cut).
pub(crate) struct Scanned {
    /// Net bracket delta of the code part, Luau blocks (`then` … `end`) included.
    net: i32,
    /// Last significant code character (for the `:` trigger).
    last: Option<char>,
    /// State at end of line.
    end: ScanState,
}

/// String/comment-aware scan of one line.
pub(crate) fn scan_line(line: &str, lang: impl Into<CodeLang>, state: ScanState) -> Scanned {
    let lang = lang.into();
    let mut st = state;
    let mut net = 0i32;
    let mut blocks = 0i32;
    let mut last = None::<char>;
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if st.quote != ' ' {
            if c == '\\' {
                i += 2;
                continue;
            }
            if c == st.quote {
                st.quote = ' ';
            }
            i += 1;
            continue;
        }
        match c {
            '"' | '\'' | '`' => {
                st.quote = c;
                i += 1;
            }
            '/' if matches!(lang, CodeLang::Js | CodeLang::Cpp)
                && chars.get(i + 1) == Some(&'/') =>
            {
                break
            }
            '-' if lang == CodeLang::Luau && chars.get(i + 1) == Some(&'-') => break,
            '#' if !matches!(
                lang,
                CodeLang::Js | CodeLang::Cpp | CodeLang::Luau | CodeLang::Plain
            ) =>
            {
                break
            }
            c if lang == CodeLang::Luau && (c.is_ascii_alphabetic() || c == '_') => {
                let word: String = chars[i..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
                    .collect();
                blocks += match word.as_str() {
                    "function" | "then" | "do" | "repeat" => 1,
                    "end" | "until" | "elseif" => -1,
                    _ => 0,
                };
                last = word.chars().last();
                i += word.len();
            }
            '(' | '[' | '{' => {
                net += 1;
                last = Some(c);
                i += 1;
            }
            ')' | ']' | '}' => {
                net -= 1;
                last = Some(c);
                i += 1;
            }
            c if !c.is_whitespace() => {
                last = Some(c);
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    // `f(function()` … `end)` opens one level, not two.
    let net = match net.signum() == blocks.signum() {
        true => blocks,
        false => net + blocks,
    };
    Scanned { net, last, end: st }
}

// ───────────────────────── Completion ─────────────────────────

/// A name the editor can complete.
#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub name: String,
    /// How the language writes it, outside quotes.
    pub text: String,
    /// What it is, shown beside it.
    pub detail: String,
}

/// Choices shown at most.
const CHOICES_MAX: usize = 8;

/// The word typed before `caret` (its start) and the names that hold it, those that
/// begin with it first. Nothing under two characters, nor once a name is complete.
pub fn choices(words: &[Word], code: &str, caret: usize, lang: CodeLang) -> (usize, Vec<Word>) {
    let before = code.get(..caret).unwrap_or_default();
    let part = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
    let start = before.trim_end_matches(part).len();
    // `alias.column`: in Starlark a dot calls a method instead.
    let after_dot = before[start..].rfind('.').map(|i| start + i + 1);
    let starts = [Some(start), after_dot.filter(|_| lang == CodeLang::Sql)];
    for start in starts.into_iter().flatten() {
        let typed = before[start..].to_lowercase();
        if typed.chars().count() < 2 {
            continue;
        }
        let names = words.iter().map(|w| (w.name.to_lowercase(), w));
        let mut found: Vec<_> = names.filter(|(n, _)| n.contains(&typed)).collect();
        if found.iter().any(|(n, _)| *n == typed) {
            break;
        }
        if !found.is_empty() {
            found.sort_by_key(|(n, _)| !n.starts_with(&typed));
            let found = found.into_iter().take(CHOICES_MAX);
            return (start, found.map(|(_, w)| w.clone()).collect());
        }
    }
    (caret, Vec::new())
}

/// Writes `word` over `start..caret`. After an opening quote, only its name, and the
/// closing quote when it is missing.
pub fn complete(code: &str, start: usize, caret: usize, word: &Word) -> CaretEdit {
    let (before, after) = (&code[..start], &code[caret..]);
    let quote = before.chars().last().filter(|c| matches!(c, '"' | '\''));
    let text = match quote {
        None => word.text.clone(),
        Some(q) if after.starts_with(q) => word.name.clone(),
        Some(q) => format!("{}{q}", word.name),
    };
    CaretEdit {
        value: format!("{before}{text}{after}"),
        caret: (start + text.len()) as u32,
        sel_end: None,
    }
}

// ───────────────────────── Tab / Shift+Tab ─────────────────────────

/// Tab (indent) / Shift+Tab (dedent). Single caret → insert/remove one
/// indent unit at the caret. Selection → indent/dedent every touched line
/// and keep the selection. Always returns an edit (Tab must never move
/// focus out of the editor); a dedent with nothing to remove is a no-op.
pub fn tab_indent(
    code: &str,
    sel_start: u32,
    sel_end: u32,
    lang: impl Into<CodeLang>,
    outdent: bool,
) -> CaretEdit {
    let lang = lang.into();
    let (start, end) = if sel_start <= sel_end {
        (sel_start as usize, sel_end as usize)
    } else {
        (sel_end as usize, sel_start as usize)
    };
    let start = start.min(code.len());
    let end = end.max(start).min(code.len());
    let unit = indent_unit(lang);

    // Single caret (no selection): insert / remove one unit at the caret.
    if start == end {
        let line_start = code[..start].rfind('\n').map(|p| p + 1).unwrap_or(0);
        if outdent {
            let ws: usize = code[line_start..start.max(line_start)]
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .map(|c| c.len_utf8())
                .sum();
            let remove = ws.min(unit.len());
            if remove == 0 {
                // Nothing to remove — no-op (Tab must never move focus).
                return CaretEdit {
                    value: code.to_string(),
                    caret: sel_start,
                    sel_end: None,
                };
            }
            let mut value = String::with_capacity(code.len());
            value.push_str(&code[..line_start]);
            value.push_str(&code[line_start + remove..]);
            return CaretEdit {
                value,
                caret: (start - remove).max(line_start) as u32,
                sel_end: None,
            };
        }
        let mut value = String::with_capacity(code.len() + unit.len());
        value.push_str(&code[..start]);
        value.push_str(unit);
        value.push_str(&code[start..]);
        return CaretEdit {
            value,
            caret: (start + unit.len()) as u32,
            sel_end: None,
        };
    }

    // Selection touching one or more lines: indent/dedent each touched line.
    let first_line = code[..start].matches('\n').count();
    let mut last_line = code[..end].matches('\n').count();
    // A selection ending exactly at a column-0 line start leaves that line
    // untouched (same rule as a trailing newline at the end of the buffer).
    if end > start && line_start_of(code, last_line) == end {
        last_line = last_line.saturating_sub(1).max(first_line);
    }

    let mut out = String::with_capacity(code.len() + unit.len());
    let mut pos = 0usize;
    let mut caret = start;
    let mut sel_end_pos = end;
    for (idx, line) in code.split('\n').enumerate() {
        let orig_start = pos;
        if idx > 0 {
            out.push('\n');
            pos += 1;
        }
        if idx < first_line || idx > last_line {
            out.push_str(line);
            pos += line.len();
            continue;
        }
        if outdent {
            let remove: usize = line
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .map(|c| c.len_utf8())
                .sum::<usize>()
                .min(unit.len());
            out.push_str(&line[remove..]);
            pos += line.len() - remove;
            // Selection corners after the removed whitespace shift back.
            if caret > orig_start {
                caret = (caret - remove).max(orig_start);
            }
            if sel_end_pos > orig_start {
                sel_end_pos = (sel_end_pos - remove).max(orig_start);
            }
        } else {
            if line.trim().is_empty() {
                out.push_str(line);
                pos += line.len();
            } else {
                out.push_str(unit);
                out.push_str(line);
                pos += unit.len() + line.len();
                if caret > orig_start || (caret == orig_start && line.is_empty()) {
                    caret += unit.len();
                }
                if sel_end_pos > orig_start {
                    sel_end_pos += unit.len();
                }
                let _ = orig_start;
            }
        }
    }
    CaretEdit {
        value: out,
        caret: caret as u32,
        sel_end: Some(sel_end_pos as u32),
    }
}

/// Byte offset of the start of `line_index` (0-based).
fn line_start_of(code: &str, line_index: usize) -> usize {
    let mut pos = 0usize;
    for _ in 0..line_index {
        match code[pos..].find('\n') {
            Some(nl) => pos += nl + 1,
            None => break,
        }
    }
    pos
}

// ───────────────────────── Smart Enter ─────────────────────────

/// Enter key: keep the current line's indentation, add one unit when the
/// code before the caret ends with a block opener (`:` for Starlark,
/// `{`/`(`/`[` for both languages — string/comment aware). When the same
/// line continues after the caret with a matching closer (or a Starlark
/// dedent keyword), the classic split applies: the closer moves to its own
/// line at the parent indent. `None` = nothing special (plain newline).
pub fn enter_smart(code: &str, caret: u32, lang: impl Into<CodeLang>) -> CaretEdit {
    let lang = lang.into();
    let caret = (caret as usize).min(code.len());
    let line_start = code[..caret].rfind('\n').map(|p| p + 1).unwrap_or(0);
    let line_end = code[caret..]
        .find('\n')
        .map(|p| caret + p)
        .unwrap_or(code.len());

    // Indent of the line the caret sits on.
    let base_len = code[line_start..]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .map(|c| c.len_utf8())
        .sum::<usize>();
    let base = &code[line_start..line_start + base_len];

    // Code before the caret (minus trailing spaces) via the scanner state.
    let before = &code[line_start..caret];
    let scanned = scan_line(before, lang, ScanState { quote: ' ' });
    let opener = match scanned.last {
        Some(':') if lang.colon_blocks() || lang == CodeLang::Yaml => true,
        Some('{') | Some('(') | Some('[') => true,
        // `else` closes a block and opens one: its net is zero.
        _ => lang == CodeLang::Luau && (scanned.net > 0 || before.trim() == "else"),
    };

    let deeper = if opener {
        format!("{base}{}", indent_unit(lang))
    } else {
        base.to_string()
    };

    // Remainder after the caret on the same line.
    let after = &code[caret..line_end];
    let after_trim = after.trim_start();
    let closes = after_trim.starts_with(')')
        || after_trim.starts_with(']')
        || after_trim.starts_with('}')
        || (lang.colon_blocks()
            && (after_trim.starts_with("else ")
                || after_trim.starts_with("else:")
                || after_trim.starts_with("elif ")
                || after_trim.starts_with("elif")));

    // In split mode the prefix line's trailing whitespace is dropped
    // (editors never keep the stray space before the closer).
    let prefix_end = if closes {
        line_start + code[line_start..caret].trim_end().len()
    } else {
        caret
    };
    let mut value = String::with_capacity(code.len() + deeper.len() * 2 + 2);
    value.push_str(&code[..prefix_end]);
    value.push('\n');
    value.push_str(&deeper);
    let new_caret = value.len();
    if closes {
        // Split: remainder moves to its own line (at the deeper indent), the
        // closer/`else` continues on the next line at the base indent.
        value.push_str(after_trim);
        if !code[line_end..].is_empty() {
            value.push('\n');
        }
        value.push_str(base);
        value.push_str(&code[line_end..]);
    } else {
        value.push_str(&code[line_end..]);
    }
    CaretEdit {
        value,
        caret: new_caret as u32,
        sel_end: None,
    }
}

// ───────────────────────── Whole-buffer reindent ─────────────────────────

/// "Format": reindent the whole buffer. Bracket depth (string/comment
/// aware) for both languages plus the Starlark colon rule; `else`/`elif`
/// and lines starting with a closer dedent first. Blank lines are emptied;
/// content lines keep their bytes (only leading whitespace is rewritten).
pub fn reindent(code: &str, lang: impl Into<CodeLang>) -> String {
    let lang = lang.into();
    let unit_len = indent_unit(lang).len();
    let mut extra: i32 = 0;
    let mut state = ScanState { quote: ' ' };
    let mut out: Vec<String> = Vec::new();
    for line in code.split('\n') {
        // Lines starting inside a multi-line string are left untouched.
        if state.quote != ' ' {
            let scanned = scan_line(line, lang, state);
            state = scanned.end;
            out.push(line.to_string());
            continue;
        }
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            out.push(String::new());
            continue;
        }
        // Dedent triggers for this line's own indent.
        let starts_closer =
            trimmed.starts_with(')') || trimmed.starts_with(']') || trimmed.starts_with('}');
        let starts_end = lang == CodeLang::Luau
            && ["end", "else", "elseif", "until"].contains(
                &trimmed
                    .split(|c: char| !c.is_ascii_alphanumeric())
                    .next()
                    .unwrap_or_default(),
            );
        let starts_else = lang.colon_blocks()
            && (trimmed.starts_with("else ")
                || trimmed.starts_with("else:")
                || trimmed.starts_with("elif"));
        let mut line_extra = extra;
        if starts_closer || starts_else || starts_end {
            line_extra -= 1;
        }
        let indent_units = line_extra.max(0) as usize;
        let mut rendered = String::with_capacity(line.len() + indent_units * unit_len);
        for _ in 0..indent_units {
            rendered.push_str(indent_unit(lang));
        }
        rendered.push_str(trimmed);
        out.push(rendered);

        // Update the depth for the following lines: build on `line_extra`
        // (the dedent applied for this line) so `else:` keeps the block it
        // belongs to at the right depth.
        let scanned = scan_line(line, lang, state);
        // `else`'s dedent is not in `net` (zero-sum line) → build on the
        // dedented level; closers ARE in `net` → build on the raw level.
        extra = if starts_else { line_extra } else { extra } + scanned.net;
        if lang.colon_blocks() && scanned.last == Some(':') {
            extra += 1;
        }
        state = scanned.end;
    }
    out.join("\n")
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_roundtrip() {
        let code = "let s = \"Température °C\";\nlet x = 1;";
        for pos in [0u32, 8, 12, 26, 30] {
            let b = byte_to_utf16(code, pos);
            assert_eq!(utf16_to_byte(code, b), pos.min(code.len() as u32));
        }
    }

    #[test]
    fn tab_single_caret_inserts_at_caret() {
        // Tab at end of a body line inserts one unit at the caret.
        let st = "if a:\n    return 1\n";
        let e = tab_indent(st, 18, 18, FunctionLanguage::Starlark, false);
        assert_eq!(e.value, "if a:\n    return 1    \n");
        assert_eq!(e.caret, 22);
    }

    #[test]
    fn shift_tab_dedent_and_noop() {
        let e = tab_indent("    return 1", 8, 8, FunctionLanguage::Starlark, true);
        assert_eq!(e.value, "return 1");
        assert_eq!(e.caret, 4);
        // Nothing to remove: no-op edit (Tab must never move focus).
        let e = tab_indent("return 1", 3, 3, FunctionLanguage::Starlark, true);
        assert_eq!(e.value, "return 1");
        assert_eq!(e.caret, 3);
    }

    #[test]
    fn tab_multi_line_selection() {
        let st = "if a:\nreturn 1\nreturn 2\n";
        let e = tab_indent(st, 6, 23, FunctionLanguage::Starlark, false);
        assert_eq!(e.value, "if a:\n    return 1\n    return 2\n");
        assert_eq!(e.sel_end, Some(31));
        let e = tab_indent(
            &e.value,
            e.caret,
            e.sel_end.unwrap(),
            FunctionLanguage::Starlark,
            true,
        );
        assert_eq!(e.value, st);
    }

    #[test]
    fn enter_after_colon_and_brace() {
        let st = "if a:";
        let e = enter_smart(st, 5, FunctionLanguage::Starlark);
        assert_eq!(e.value, "if a:\n    ");
        assert_eq!(e.caret, 10);
    }

    #[test]
    fn enter_after_opening_brace_js() {
        let js = "function f() {";
        let e = enter_smart(js, 14, FunctionLanguage::Js);
        assert_eq!(e.value, "function f() {\n  ");
        assert_eq!(e.caret, 17);
    }

    #[test]
    fn enter_keeps_indent_without_trigger() {
        let st = "    x = 1";
        let e = enter_smart(st, 9, FunctionLanguage::Starlark);
        assert_eq!(e.value, "    x = 1\n    ");
    }

    #[test]
    fn enter_colon_inside_string_is_not_a_trigger() {
        let st = "    s = \"abc:\"";
        let e = enter_smart(st, st.len() as u32, FunctionLanguage::Starlark);
        assert_eq!(e.value, "    s = \"abc:\"\n    ");
    }

    #[test]
    fn enter_split_before_closing_brace() {
        // Caret right after `{ ` with a matching closer ahead: the classic
        // split — deeper body line, closer on its own line at base indent.
        let js = "function f() { }";
        let caret = 15u32; // after the space, before `}`
        let e = enter_smart(js, caret, FunctionLanguage::Js);
        assert_eq!(e.value, "function f() {\n  }");
        assert_eq!(e.caret, 17);
    }

    #[test]
    fn reindent_starlark_fixture() {
        let messy = "# t is an input\ndef handle(inputs, msg):\nx = inputs[\"t\"]\nif x:\nx = x + 1\nelse:\nx = 0\nreturn {\"v\": x}\n";
        let formatted = reindent(messy, FunctionLanguage::Starlark);
        let expected = "# t is an input\ndef handle(inputs, msg):\n    x = inputs[\"t\"]\n    if x:\n        x = x + 1\n    else:\n        x = 0\n        return {\"v\": x}\n";
        assert_eq!(formatted, expected);
        // Idempotent.
        assert_eq!(reindent(&formatted, FunctionLanguage::Starlark), formatted);
    }

    #[test]
    fn luau_blocks_indent_and_close() {
        let messy = "function handle(inputs, msg)\nlocal t = {\na = #msg, -- then\n}\nif inputs.t then\nf(function()\nx = \"do\"\nend)\nelseif y then\ny = 1\nelse\nfor _, v in t do g(v) end\nend\nreturn t\nend";
        let expected = "function handle(inputs, msg)\n  local t = {\n    a = #msg, -- then\n  }\n  if inputs.t then\n    f(function()\n      x = \"do\"\n    end)\n  elseif y then\n    y = 1\n  else\n    for _, v in t do g(v) end\n  end\n  return t\nend";
        let formatted = reindent(messy, FunctionLanguage::Luau);
        assert_eq!(formatted, expected);
        assert_eq!(reindent(&formatted, FunctionLanguage::Luau), formatted);
        let enter = |code: &str| enter_smart(code, code.len() as u32, CodeLang::Luau).value;
        assert_eq!(enter("if x then"), "if x then\n  ");
        assert_eq!(enter("  else"), "  else\n    ");
        assert_eq!(enter("if x then y() end"), "if x then y() end\n");
    }

    #[test]
    fn cpp_indent_and_comments() {
        assert_eq!(indent_unit(CodeLang::Cpp), "    ");
        // `#include` is not a comment in C++, `//` is.
        let formatted = reindent(
            "#include <Pnex.h>\nvoid setup() {\nif (x) { // {\ny();\n}\n}",
            CodeLang::Cpp,
        );
        assert_eq!(
            formatted,
            "#include <Pnex.h>\nvoid setup() {\n    if (x) { // {\n        y();\n    }\n}"
        );
        let e = enter_smart("void loop() {}", 13, CodeLang::Cpp);
        assert_eq!(e.value, "void loop() {\n    }");
    }

    #[test]
    fn reindent_js_fixture_and_idempotence() {
        let messy = "function handle(inputs, msg) {\nconst a = inputs[\"x\"];\nif (a) {\nreturn a;\n}\nreturn {\nout: a,\n};\n}";
        let formatted = reindent(messy, FunctionLanguage::Js);
        let expected = "function handle(inputs, msg) {\n  const a = inputs[\"x\"];\n  if (a) {\n    return a;\n  }\n  return {\n    out: a,\n  };\n}";
        assert_eq!(formatted, expected);
        assert_eq!(reindent(&formatted, FunctionLanguage::Js), formatted);
        // Strings are byte-preserved.
        assert!(formatted.contains("inputs[\"x\"]"));
    }

    #[test]
    fn a_name_completes_as_its_language_writes_it() {
        let word = |name: &str, text: &str| Word {
            name: name.into(),
            text: text.into(),
            detail: String::new(),
        };
        let sql = [
            word("cold.rooms", "\"cold.rooms\""),
            word("room", "\"room\""),
        ];
        let names = |code: &str, lang| {
            let (start, found) = choices(&sql, code, code.len(), lang);
            let found: Vec<_> = found.into_iter().map(|w| w.name).collect();
            (start, found.join(" "))
        };
        // Begins with it first, then holds it.
        assert_eq!(
            names("FROM ro", CodeLang::Sql),
            (5, "room cold.rooms".into())
        );
        assert_eq!(
            names("FROM cold.r", CodeLang::Sql),
            (5, "cold.rooms".into())
        );
        assert_eq!(names("SELECT r.roo", CodeLang::Sql).0, 9);
        assert_eq!(names("t.roo", CodeLang::Starlark).1, "");
        assert_eq!(names("SELECT r", CodeLang::Sql).1, "", "one character");
        assert_eq!(names("SELECT room", CodeLang::Sql).1, "", "complete");
        assert_eq!(names("é ro", CodeLang::Sql).0, 3);

        let done = |code: &str, start, caret| complete(code, start, caret, &sql[0]).value;
        assert_eq!(done("FROM co x", 5, 7), "FROM \"cold.rooms\" x");
        assert_eq!(done("table(\"co\")", 7, 9), "table(\"cold.rooms\")");
        assert_eq!(done("table(\"co", 7, 9), "table(\"cold.rooms\"");
    }
}
