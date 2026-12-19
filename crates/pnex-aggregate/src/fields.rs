//! Reads a few fields of a JSON event without building the rest: an event of 1 kB with
//! three useful fields costs three values, the others are skipped as they are parsed.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

use crate::TimeUnit;

pub enum Cell<'a> {
    Text(Cow<'a, str>),
    Bool(bool),
    Unsigned(u64),
    Signed(i64),
    Float(f64),
}

impl Cell<'_> {
    pub fn number(&self) -> Option<f64> {
        match self {
            Self::Unsigned(n) => Some(*n as f64),
            Self::Signed(n) => Some(*n as f64),
            Self::Float(n) => Some(*n),
            Self::Text(_) | Self::Bool(_) => None,
        }
    }

    pub fn with_text<R>(&self, f: impl FnOnce(&str) -> R) -> R {
        match self {
            Self::Text(t) => f(t),
            Self::Bool(b) => f(if *b { "true" } else { "false" }),
            Self::Unsigned(n) => f(&n.to_string()),
            Self::Signed(n) => f(&n.to_string()),
            Self::Float(n) => f(&n.to_string()),
        }
    }

    /// Unix seconds.
    pub fn time(&self, unit: TimeUnit) -> Option<i64> {
        let per_second = match (unit, self) {
            (TimeUnit::Rfc3339, Self::Text(t)) => {
                return chrono::DateTime::parse_from_rfc3339(t)
                    .ok()
                    .map(|t| t.timestamp())
            }
            (TimeUnit::Rfc3339, _) => return None,
            (TimeUnit::Seconds, _) => 1.0,
            (TimeUnit::Millis, _) => 1e3,
            (TimeUnit::Micros, _) => 1e6,
        };
        self.number().map(|n| (n / per_second).floor() as i64)
    }
}

#[derive(Default)]
struct Node {
    slot: Option<usize>,
    children: Vec<(String, Node)>,
}

/// The fields to read, each with the place of its value in the answer.
#[derive(Default)]
pub struct Fields {
    root: Node,
    slots: BTreeMap<String, usize>,
}

impl Fields {
    pub fn slot(&mut self, path: &str) -> usize {
        if let Some(i) = self.slots.get(path) {
            return *i;
        }
        let i = self.slots.len();
        self.slots.insert(path.to_string(), i);
        let mut node = &mut self.root;
        for part in path.split('.') {
            let at = node.children.iter().position(|(k, _)| k == part);
            let at = at.unwrap_or_else(|| {
                node.children.push((part.to_string(), Node::default()));
                node.children.len() - 1
            });
            node = &mut node.children[at].1;
        }
        node.slot = Some(i);
        i
    }

    /// The slot of a path given to [`Self::slot`].
    pub fn known(&self, path: &str) -> usize {
        self.slots[path]
    }

    /// `None` when the event is no JSON object.
    pub fn read<'a>(&self, event: &'a [u8]) -> Option<Vec<Option<Cell<'a>>>> {
        let mut cells: Vec<Option<Cell<'a>>> = Vec::new();
        cells.resize_with(self.slots.len(), || None);
        if !event.trim_ascii_start().starts_with(b"{") {
            return None;
        }
        let mut de = serde_json::Deserializer::from_slice(event);
        let seed = Seed {
            node: &self.root,
            cells: &mut cells,
        };
        seed.deserialize(&mut de).ok()?;
        de.end().ok()?;
        Some(cells)
    }
}

struct Seed<'n, 'c, 'a> {
    node: &'n Node,
    cells: &'c mut Vec<Option<Cell<'a>>>,
}

impl<'a> Seed<'_, '_, 'a> {
    fn keep(self, cell: Cell<'a>) {
        if let Some(i) = self.node.slot {
            self.cells[i] = Some(cell);
        }
    }
}

impl<'a> DeserializeSeed<'a> for Seed<'_, '_, 'a> {
    type Value = ();
    fn deserialize<D: Deserializer<'a>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_any(self)
    }
}

impl<'a> Visitor<'a> for Seed<'_, '_, 'a> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a JSON value")
    }
    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_bool<E>(self, v: bool) -> Result<(), E> {
        self.keep(Cell::Bool(v));
        Ok(())
    }
    fn visit_u64<E>(self, v: u64) -> Result<(), E> {
        self.keep(Cell::Unsigned(v));
        Ok(())
    }
    fn visit_i64<E>(self, v: i64) -> Result<(), E> {
        self.keep(Cell::Signed(v));
        Ok(())
    }
    fn visit_f64<E>(self, v: f64) -> Result<(), E> {
        self.keep(Cell::Float(v));
        Ok(())
    }
    fn visit_borrowed_str<E>(self, v: &'a str) -> Result<(), E> {
        self.keep(Cell::Text(Cow::Borrowed(v)));
        Ok(())
    }
    fn visit_str<E>(self, v: &str) -> Result<(), E> {
        self.keep(Cell::Text(Cow::Owned(v.to_string())));
        Ok(())
    }
    fn visit_seq<A: SeqAccess<'a>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(())
    }
    fn visit_map<A: MapAccess<'a>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(child) = map.next_key_seed(Key(self.node))? {
            match child {
                Child::Read(node) => map.next_value_seed(Seed {
                    node,
                    cells: &mut *self.cells,
                })?,
                Child::Number => {
                    let text = map.next_value::<String>()?;
                    let unsigned = text.parse().map(Cell::Unsigned).ok();
                    let cell = unsigned
                        .or_else(|| text.parse().map(Cell::Signed).ok())
                        .or_else(|| text.parse().map(Cell::Float).ok());
                    if let (Some(i), Some(cell)) = (self.node.slot, cell) {
                        self.cells[i] = Some(cell);
                    }
                }
                Child::Skip => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(())
    }
}

/// How `serde_json` hands a number over when a crate of the build turns on its
/// `arbitrary_precision`: an object with this one key.
const NUMBER: &str = "$serde_json::private::Number";

enum Child<'n> {
    Read(&'n Node),
    Number,
    Skip,
}

/// The child a key names, without copying the key.
struct Key<'n>(&'n Node);

impl<'a, 'n> DeserializeSeed<'a> for Key<'n> {
    type Value = Child<'n>;
    fn deserialize<D: Deserializer<'a>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_str(self)
    }
}

impl<'n> Visitor<'_> for Key<'n> {
    type Value = Child<'n>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a key")
    }
    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        let found = self.0.children.iter().find(|(k, _)| k == v);
        Ok(match found {
            Some((_, n)) => Child::Read(n),
            None if v == NUMBER => Child::Number,
            None => Child::Skip,
        })
    }
}
