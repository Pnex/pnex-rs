//! What the editor of a notebook holds: its cells, each with its last run.

use pnex_core::notebook::document::{Cell, CellRun, NotebookDoc};

/// A cell on screen. `uid` stays when the cell is renamed or moved.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Slot {
    pub uid: u64,
    pub cell: Cell,
    pub run: Option<Run>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Run {
    /// The code the result comes from, see [`basis`].
    pub basis: String,
    pub state: RunState,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum RunState {
    Running,
    Answered(Box<CellRun>),
    /// The request itself was refused: why, in words.
    Refused(String),
}

pub(super) fn code_of(cell: &Cell) -> Option<&str> {
    match cell {
        Cell::Sql { code, .. } | Cell::Starlark { code, .. } => Some(code),
        Cell::Chart { .. } | Cell::Text { .. } => None,
    }
}

/// All the code the result of the cell `i` depends on: a `starlark` cell runs after
/// those above it (D1349).
pub(super) fn basis(slots: &[Slot], i: usize) -> String {
    match &slots[i].cell {
        Cell::Starlark { .. } => slots[..=i]
            .iter()
            .filter_map(|s| match &s.cell {
                Cell::Starlark { code, .. } => Some(code.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        cell => code_of(cell).unwrap_or_default().to_string(),
    }
}

pub(super) fn slots_of(doc: &NotebookDoc) -> Vec<Slot> {
    let cells = doc.spec.cells.iter().cloned().enumerate();
    cells
        .map(|(i, cell)| Slot {
            uid: i as u64,
            cell,
            run: None,
        })
        .collect()
}

/// The slots of `doc`, which keep the results of the cells of the same name and kind.
pub(super) fn with_results(doc: &NotebookDoc, old: &[Slot]) -> Vec<Slot> {
    let mut new = slots_of(doc);
    for slot in &mut new {
        let same = |o: &&Slot| {
            o.cell.name() == slot.cell.name()
                && std::mem::discriminant(&o.cell) == std::mem::discriminant(&slot.cell)
        };
        slot.run = old.iter().find(same).and_then(|o| o.run.clone());
    }
    new
}

/// The first free `cell_<n>`.
pub(super) fn free_name(slots: &[Slot]) -> String {
    (1..)
        .map(|n| format!("cell_{n}"))
        .find(|name| slots.iter().all(|s| s.cell.name() != name))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(uid: u64, name: &str, kind: &str, code: &str) -> Slot {
        let (name, code) = (name.to_string(), code.to_string());
        Slot {
            uid,
            cell: match kind {
                "sql" => Cell::Sql { name, code },
                "starlark" => Cell::Starlark { name, code },
                _ => Cell::Text { name, text: code },
            },
            run: None,
        }
    }

    #[test]
    fn a_result_depends_on_the_starlark_cells_above() {
        let slots = [
            slot(0, "cell_1", "starlark", "a = 1"),
            slot(1, "cell_2", "sql", "SELECT 1"),
            slot(2, "cell_4", "starlark", "show(a)"),
            slot(3, "end", "starlark", "b = 2"),
        ];
        assert_eq!(basis(&slots, 2), "a = 1\nshow(a)");
        assert_eq!(basis(&slots, 1), "SELECT 1");
        assert_eq!(free_name(&slots), "cell_3");
    }
}
