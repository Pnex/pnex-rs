//! Revisions (proposals.md D1135, D1136): the pair of a text an AI wrote and the text a
//! person validated, corrected or sent in its place. A pack declares the pair on the final
//! property (`final_of`); the engine compares the two texts word by word. Pure, wasm-safe.

use serde::{Deserialize, Serialize};

/// Words kept on each side: past this, the rest of both texts counts as replaced.
pub const WORDS_MAX: usize = 3000;

/// One step of a word diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DiffOp {
    pub op: DiffKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DiffKind {
    Equal,
    Insert,
    Delete,
}

/// A revision of the org: an AI text and its final text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Revision {
    /// `<object id>:<final property>` for a declared pair, `proposal:<id>` for a
    /// corrected proposal: what a learned rule cites.
    pub id: String,
    pub object_id: String,
    pub type_key: String,
    pub ai_key: String,
    pub final_key: String,
    pub ai_text: String,
    pub final_text: String,
    pub diff: Vec<DiffOp>,
    /// 0 = the same text, 1 = nothing in common.
    pub distance: f64,
    /// Member who wrote the final text; `None` when no member matches.
    #[cfg_attr(feature = "openapi", schema(format = Int64))]
    pub author_id: Option<i64>,
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub instruction_id: Option<String>,
    pub instruction_number: Option<i32>,
    pub ai_model: Option<String>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub ai_at: String,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub final_at: String,
}

/// Use of one version of a skill (D1142).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct InstructionVersionStats {
    pub number: i32,
    /// Texts it wrote that a pair holds.
    pub uses: i64,
    /// Of those, the ones with a final text.
    pub revised: i64,
    /// Of those, the ones a person changed.
    pub changed: i64,
    /// `changed / revised`, `None` before any final text.
    pub rate: Option<f64>,
    pub mean_distance: Option<f64>,
}

/// `GET /instructions/{id}/stats`: one row per version that wrote a text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SkillStats {
    pub versions: Vec<InstructionVersionStats>,
}

/// The refs of an `ai_instruction` mark, comma-separated (ai-instructions.md D1175): the
/// one of `instruction_id` when given, else the first.
pub fn pick_instruction_ref(s: &str, instruction_id: Option<&str>) -> Option<(String, i32)> {
    let mut refs = s.split(',').filter_map(parse_skill_ref);
    match instruction_id {
        Some(id) => refs.find(|(r, _)| r == id),
        None => refs.next(),
    }
}

/// `<uuid>@<number>` as a flow writes it next to an AI text.
pub fn parse_skill_ref(s: &str) -> Option<(String, i32)> {
    let (id, n) = s.trim().split_once('@')?;
    uuid::Uuid::parse_str(id).ok()?;
    Some((id.to_string(), n.parse().ok().filter(|n| *n > 0)?))
}

fn words(text: &str) -> Vec<&str> {
    text.split_whitespace().collect()
}

/// Word diff of `old` → `new`: common head and tail first, then a longest common
/// subsequence of the middle, bounded by [`WORDS_MAX`].
pub fn diff(old: &str, new: &str) -> Vec<DiffOp> {
    let (a, b) = (words(old), words(new));
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..]
        .iter()
        .rev()
        .zip(b[head..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (ma, mb) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let (ca, cb) = (ma.len().min(WORDS_MAX), mb.len().min(WORDS_MAX));
    let mut steps: Vec<(DiffKind, &str)> =
        a[..head].iter().map(|w| (DiffKind::Equal, *w)).collect();
    // lcs[i][j]: common length of ma[i..ca] and mb[j..cb].
    let mut lcs = vec![vec![0u32; cb + 1]; ca + 1];
    for i in (0..ca).rev() {
        for j in (0..cb).rev() {
            lcs[i][j] = if ma[i] == mb[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < ca && j < cb {
        if ma[i] == mb[j] {
            steps.push((DiffKind::Equal, ma[i]));
            (i, j) = (i + 1, j + 1);
        } else if lcs[i + 1][j] >= lcs[i][j + 1] {
            steps.push((DiffKind::Delete, ma[i]));
            i += 1;
        } else {
            steps.push((DiffKind::Insert, mb[j]));
            j += 1;
        }
    }
    steps.extend(ma[i..].iter().map(|w| (DiffKind::Delete, *w)));
    steps.extend(mb[j..].iter().map(|w| (DiffKind::Insert, *w)));
    steps.extend(a[a.len() - tail..].iter().map(|w| (DiffKind::Equal, *w)));
    // Runs of one kind become one step.
    let mut out: Vec<DiffOp> = Vec::new();
    for (kind, w) in steps {
        match out.last_mut() {
            Some(last) if last.op == kind => {
                last.text.push(' ');
                last.text.push_str(w);
            }
            _ => out.push(DiffOp {
                op: kind,
                text: w.to_string(),
            }),
        }
    }
    out
}

/// 0 = same words in the same order, 1 = nothing in common: `1 - 2·common / (|a| + |b|)`.
pub fn distance(ops: &[DiffOp]) -> f64 {
    let count = |k: DiffKind| -> usize {
        ops.iter()
            .filter(|o| o.op == k)
            .map(|o| o.text.split(' ').count())
            .sum()
    };
    let (eq, ins, del) = (
        count(DiffKind::Equal),
        count(DiffKind::Insert),
        count(DiffKind::Delete),
    );
    let total = 2 * eq + ins + del;
    if total == 0 {
        return 0.0;
    }
    1.0 - (2 * eq) as f64 / total as f64
}

/// The passages a person changed, for the agent that learns (D1144): inserted and deleted
/// runs with a few words of context, never the whole text.
pub fn changed_passages(ops: &[DiffOp], context_words: usize) -> Vec<String> {
    let mut out = Vec::new();
    for (k, o) in ops.iter().enumerate() {
        if o.op == DiffKind::Equal {
            continue;
        }
        let before = k
            .checked_sub(1)
            .and_then(|p| ops.get(p))
            .filter(|p| p.op == DiffKind::Equal)
            .map(|p| {
                let w: Vec<&str> = p.text.split(' ').collect();
                w[w.len().saturating_sub(context_words)..].join(" ")
            })
            .unwrap_or_default();
        let sign = if o.op == DiffKind::Insert { '+' } else { '-' };
        out.push(format!("…{before} [{sign}{}]", o.text));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diff_keeps_common_words_and_shows_what_changed() {
        let d = diff(
            "Hello Anne, thank you for the meeting.",
            "Hello Anne, many thanks for the meeting today.",
        );
        let ins: Vec<_> = d.iter().filter(|o| o.op == DiffKind::Insert).collect();
        let del: Vec<_> = d.iter().filter(|o| o.op == DiffKind::Delete).collect();
        assert_eq!(del[0].text, "thank you");
        assert_eq!(ins[0].text, "many thanks");
        assert!(d
            .iter()
            .any(|o| o.op == DiffKind::Equal && o.text.contains("Hello Anne,")));
        assert!(ins.iter().any(|o| o.text.contains("today.")));
    }

    #[test]
    fn distance_is_zero_for_the_same_text_and_one_for_nothing_in_common() {
        assert_eq!(distance(&diff("a b c", "a b c")), 0.0);
        assert_eq!(distance(&diff("a b", "c d")), 1.0);
        assert_eq!(distance(&diff("", "")), 0.0);
        let d = distance(&diff("a b c d", "a b c e"));
        assert!(d > 0.0 && d < 0.5, "{d}");
    }

    #[test]
    fn a_long_text_is_bounded() {
        let a = "x ".repeat(WORDS_MAX + 100);
        let b = format!("y {a}");
        let d = diff(&a, &b);
        assert_eq!(d[0].op, DiffKind::Insert);
    }

    #[test]
    fn a_mark_names_each_instruction_version() {
        let (p, k) = (uuid::Uuid::nil().to_string(), uuid::Uuid::max().to_string());
        let mark = format!("{p}@2,{k}@5");
        assert_eq!(pick_instruction_ref(&mark, None), Some((p.clone(), 2)));
        assert_eq!(pick_instruction_ref(&mark, Some(&k)), Some((k, 5)));
        assert_eq!(pick_instruction_ref(&mark, Some("other")), None);
    }

    #[test]
    fn a_skill_reference_is_a_uuid_and_a_version() {
        let id = "6f0e3c8a-1b2d-4c5e-8f90-a1b2c3d4e5f6";
        assert_eq!(parse_skill_ref(&format!("{id}@3")), Some((id.into(), 3)));
        for bad in ["", "x@3", &format!("{id}@0"), &format!("{id}")] {
            assert_eq!(parse_skill_ref(bad), None, "{bad}");
        }
    }

    #[test]
    fn changed_passages_hold_context_not_the_whole_text() {
        let d = diff("one two three four five", "one two three FOUR five");
        let p = changed_passages(&d, 2);
        assert_eq!(
            p,
            vec!["…two three [-four]".to_string(), "… [+FOUR]".to_string()]
        );
    }
}
