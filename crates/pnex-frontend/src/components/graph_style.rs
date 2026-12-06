//! One identity for every graph (design-system.md D1111): the flow canvas,
//! the steps of a pipeline and the lineage. Node families with their tones,
//! and right-angle links with rounded elbows.

/// Family of a node: picks the tone of its icon tile, never its state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Source,
    Transform,
    Ai,
    Data,
    Action,
    Display,
}

impl Family {
    pub const ALL: [Family; 6] = [
        Family::Source,
        Family::Transform,
        Family::Ai,
        Family::Data,
        Family::Action,
        Family::Display,
    ];

    /// Stable key, stored as the tone of a node group.
    pub fn key(self) -> &'static str {
        match self {
            Family::Source => "source",
            Family::Transform => "transform",
            Family::Ai => "ai",
            Family::Data => "data",
            Family::Action => "action",
            Family::Display => "display",
        }
    }

    pub fn from_key(key: &str) -> Option<Family> {
        Family::ALL.into_iter().find(|f| f.key() == key)
    }

    /// Tile classes (literal: Tailwind scans the source).
    pub fn tile_class(self) -> &'static str {
        match self {
            Family::Source => "bg-family-source-soft text-family-source",
            Family::Transform => "bg-family-transform-soft text-family-transform",
            Family::Ai => "bg-family-ai-soft text-family-ai",
            Family::Data => "bg-family-data-soft text-family-data",
            Family::Action => "bg-family-action-soft text-family-action",
            Family::Display => "bg-family-display-soft text-family-display",
        }
    }

    /// Strong tone, for SVG `fill` / `stroke`.
    pub fn color(self) -> &'static str {
        match self {
            Family::Source => "var(--color-family-source)",
            Family::Transform => "var(--color-family-transform)",
            Family::Ai => "var(--color-family-ai)",
            Family::Data => "var(--color-family-data)",
            Family::Action => "var(--color-family-action)",
            Family::Display => "var(--color-family-display)",
        }
    }

    /// Soft tone, for SVG `fill`.
    pub fn soft(self) -> &'static str {
        match self {
            Family::Source => "var(--color-family-source-soft)",
            Family::Transform => "var(--color-family-transform-soft)",
            Family::Ai => "var(--color-family-ai-soft)",
            Family::Data => "var(--color-family-data-soft)",
            Family::Action => "var(--color-family-action-soft)",
            Family::Display => "var(--color-family-display-soft)",
        }
    }
}

/// Neutral link stroke, whatever the data type (D1111).
pub const LINK_STROKE: &str = "var(--color-gray-400)";
/// Link that carried the last message, and selection.
pub const LINK_ACTIVE: &str = "var(--color-signal-600)";
/// Node card.
pub const NODE_FILL: &str = "var(--color-surface)";
pub const NODE_STROKE: &str = "var(--color-line)";
pub const NODE_RADIUS: f64 = 6.0;
/// Elbow radius of a link.
const ELBOW: f64 = 8.0;
/// Straight run out of a port before a link turns back.
const LEAD: f64 = 16.0;

/// Link that leaves `a` to the right and enters `b` from the left.
pub fn link_h(a: (f64, f64), b: (f64, f64)) -> String {
    rounded(&points_h(a, b))
}

/// Link that leaves `a` downwards and enters `b` from the top.
pub fn link_v(a: (f64, f64), b: (f64, f64)) -> String {
    let flip = |p: (f64, f64)| (p.1, p.0);
    let pts: Vec<(f64, f64)> = points_h(flip(a), flip(b)).into_iter().map(flip).collect();
    rounded(&pts)
}

/// Corner points of a left-to-right link: one elbow column in the gap, or a
/// detour round the back when the target sits behind the source.
fn points_h(a: (f64, f64), b: (f64, f64)) -> Vec<(f64, f64)> {
    if b.0 - a.0 >= 2.0 * LEAD {
        let mx = (a.0 + b.0) / 2.0;
        vec![a, (mx, a.1), (mx, b.1), b]
    } else {
        let my = if (a.1 - b.1).abs() < 1.0 {
            a.1 + 48.0
        } else {
            (a.1 + b.1) / 2.0
        };
        vec![
            a,
            (a.0 + LEAD, a.1),
            (a.0 + LEAD, my),
            (b.0 - LEAD, my),
            (b.0 - LEAD, b.1),
            b,
        ]
    }
}

/// SVG path through `pts`, each inner corner rounded; the radius shrinks on
/// short segments and a straight or empty corner stays sharp.
fn rounded(pts: &[(f64, f64)]) -> String {
    let pts: Vec<(f64, f64)> =
        pts.iter()
            .copied()
            .fold(Vec::new(), |mut acc: Vec<(f64, f64)>, p| {
                if acc
                    .last()
                    .is_none_or(|q| (q.0 - p.0).abs() + (q.1 - p.1).abs() > 0.01)
                {
                    acc.push(p);
                }
                acc
            });
    let Some(&first) = pts.first() else {
        return String::new();
    };
    let mut d = format!("M {} {}", first.0, first.1);
    for i in 1..pts.len() {
        let p = pts[i];
        let Some(&next) = pts.get(i + 1) else {
            d.push_str(&format!(" L {} {}", p.0, p.1));
            break;
        };
        let prev = pts[i - 1];
        let len_in = (p.0 - prev.0).abs() + (p.1 - prev.1).abs();
        let len_out = (next.0 - p.0).abs() + (next.1 - p.1).abs();
        let r = ELBOW.min(len_in / 2.0).min(len_out / 2.0);
        let unit = |from: (f64, f64), to: (f64, f64), len: f64| {
            ((to.0 - from.0) / len, (to.1 - from.1) / len)
        };
        let (ux, uy) = unit(prev, p, len_in);
        let (vx, vy) = unit(p, next, len_out);
        d.push_str(&format!(
            " L {} {} Q {} {} {} {}",
            p.0 - ux * r,
            p.1 - uy * r,
            p.0,
            p.1,
            p.0 + vx * r,
            p.1 + vy * r
        ));
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forward_link_turns_once_in_the_middle_of_the_gap() {
        assert_eq!(
            points_h((0.0, 0.0), (100.0, 40.0)),
            vec![(0.0, 0.0), (50.0, 0.0), (50.0, 40.0), (100.0, 40.0)]
        );
        let d = link_h((0.0, 0.0), (100.0, 40.0));
        assert!(d.starts_with("M 0 0 L 42 0 Q 50 0 50 8"), "{d}");
        assert!(d.ends_with("L 100 40"), "{d}");
        assert!(!d.contains('C'), "no curve: {d}");
    }

    #[test]
    fn a_straight_link_has_no_elbow() {
        let d = link_h((0.0, 10.0), (100.0, 10.0));
        assert_eq!(d, "M 0 10 L 42 10 Q 50 10 58 10 L 100 10");
    }

    #[test]
    fn a_link_to_a_node_behind_goes_round_the_back() {
        let pts = points_h((200.0, 0.0), (0.0, 100.0));
        assert_eq!(pts.len(), 6);
        assert_eq!(pts[1], (216.0, 0.0));
        assert_eq!(pts[4], (-16.0, 100.0));
        // Every segment is horizontal or vertical.
        assert!(pts.windows(2).all(|w| w[0].0 == w[1].0 || w[0].1 == w[1].1));
    }

    #[test]
    fn a_vertical_link_mirrors_the_horizontal_one() {
        let d = link_v((0.0, 0.0), (40.0, 100.0));
        assert!(d.starts_with("M 0 0 L 0 42 Q 0 50 8 50"), "{d}");
        assert!(d.ends_with("L 40 100"), "{d}");
    }

    #[test]
    fn every_family_key_round_trips() {
        for f in Family::ALL {
            assert_eq!(Family::from_key(f.key()), Some(f));
        }
        assert_eq!(Family::from_key("rainbow"), None);
    }
}
