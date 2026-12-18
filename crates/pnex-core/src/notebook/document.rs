//! The document of a notebook (notebooks.md D1346): `kind: Notebook`, its cells in
//! order in `spec.cells`. YAML or JSON, the second being read as the first.

use serde::{Deserialize, Serialize};

use super::plan::{Computed, View};
use crate::manifest::{Manifest, API_VERSION};
use crate::named_query::name_ok;

pub const KIND: &str = "Notebook";
pub const DOCUMENT_MAX_BYTES: usize = 512 * 1024;
pub const CELLS_MAX: usize = 200;

pub type NotebookDoc = Manifest<NotebookSpec>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotebookSpec {
    /// The name shown.
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub cells: Vec<Cell>,
}

/// One cell, under a name unique in its notebook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Cell {
    /// One read-only query.
    Sql { name: String, code: String },
    /// Builds plans; sees the `starlark` cells above it.
    Starlark { name: String, code: String },
    /// A saved chart, by its key (`<key>` or `<pack>/<key>`).
    Chart { name: String, chart: String },
    /// Markdown.
    Text { name: String, text: String },
}

impl Cell {
    pub fn name(&self) -> &str {
        match self {
            Self::Sql { name, .. }
            | Self::Starlark { name, .. }
            | Self::Chart { name, .. }
            | Self::Text { name, .. } => name,
        }
    }
}

/// What is wrong at `path` of the document: `token` is a machine word.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotebookViolation {
    pub path: String,
    pub token: String,
    /// Line of a document that does not read, from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
}

impl NotebookViolation {
    pub fn new(path: impl Into<String>, token: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            token: token.into(),
            line: None,
        }
    }
}

pub fn parse(text: &str) -> Result<NotebookDoc, Vec<NotebookViolation>> {
    if text.len() > DOCUMENT_MAX_BYTES {
        let token = format!("max_bytes:{DOCUMENT_MAX_BYTES}");
        return Err(vec![NotebookViolation::new("document", token)]);
    }
    let options = serde_saphyr::options! { strict_booleans: true };
    let doc: NotebookDoc = serde_saphyr::from_str_with_options(text, options).map_err(|e| {
        vec![NotebookViolation {
            line: e.location().map(|l| l.line()),
            ..NotebookViolation::new("document", "yaml")
        }]
    })?;
    let v = violations(&doc);
    if v.is_empty() {
        Ok(doc)
    } else {
        Err(v)
    }
}

/// What breaks a rule in a document, as (path, token).
pub fn violations(doc: &NotebookDoc) -> Vec<NotebookViolation> {
    let mut out: Vec<NotebookViolation> = doc
        .envelope_violations(KIND)
        .into_iter()
        .map(|(path, token)| NotebookViolation::new(path, token))
        .collect();
    if doc.spec.name.trim().is_empty() {
        out.push(NotebookViolation::new("spec.name", "required"));
    } else if doc.spec.name.chars().count() > 255 {
        out.push(NotebookViolation::new("spec.name", "max_length:255"));
    }
    if doc.spec.cells.len() > CELLS_MAX {
        let token = format!("max_items:{CELLS_MAX}");
        out.push(NotebookViolation::new("spec.cells", token));
    }
    let mut seen = std::collections::HashSet::new();
    for (i, cell) in doc.spec.cells.iter().enumerate() {
        let path = format!("spec.cells[{i}].name");
        if !name_ok(cell.name()) {
            out.push(NotebookViolation::new(path, "invalid"));
        } else if !seen.insert(cell.name()) {
            out.push(NotebookViolation::new(path, "duplicate"));
        }
        if matches!(cell, Cell::Chart { chart, .. } if chart.trim().is_empty()) {
            let path = format!("spec.cells[{i}].chart");
            out.push(NotebookViolation::new(path, "required"));
        }
    }
    out
}

fn written(doc: &NotebookDoc) -> impl Serialize + '_ {
    #[derive(Serialize)]
    struct Named<'a> {
        name: &'a str,
    }
    #[derive(Serialize)]
    struct Written<'a> {
        #[serde(rename = "apiVersion")]
        api_version: &'a str,
        kind: &'a str,
        metadata: Named<'a>,
        spec: &'a NotebookSpec,
    }
    Written {
        api_version: API_VERSION,
        kind: KIND,
        metadata: Named {
            name: &doc.metadata.name,
        },
        spec: &doc.spec,
    }
}

/// The document as PNeX writes it: code in block scalars. Comments outside the code
/// are not part of a [`NotebookDoc`].
pub fn to_yaml(doc: &NotebookDoc) -> Result<String, String> {
    serde_saphyr::to_string(&written(doc)).map_err(|e| e.to_string())
}

/// The same document in JSON.
pub fn to_json(doc: &NotebookDoc) -> Result<String, String> {
    serde_json::to_string_pretty(&written(doc)).map_err(|e| e.to_string())
}

/// A document without cells, under a key made from its name.
pub fn blank(name: &str) -> NotebookDoc {
    let words = crate::fold::fold_words(name).join("_");
    let key: String = words
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .skip_while(|c| !c.is_ascii_lowercase())
        .take(64)
        .collect();
    NotebookDoc {
        api_version: API_VERSION.into(),
        kind: KIND.into(),
        metadata: crate::manifest::Metadata {
            name: if key.is_empty() {
                "notebook".into()
            } else {
                key
            },
        },
        spec: NotebookSpec {
            name: name.trim().into(),
            description: String::new(),
            cells: Vec::new(),
        },
    }
}

/// Puts `cell` in the place of the cell `name`, or adds it. `position`, from 0, moves
/// it; without one a new cell goes last.
pub fn put_cell(doc: &mut NotebookDoc, name: &str, cell: Cell, position: Option<usize>) {
    let cells = &mut doc.spec.cells;
    let here = cells.iter().position(|c| c.name() == name);
    if let Some(i) = here {
        cells.remove(i);
    }
    let at = position.or(here).unwrap_or(cells.len()).min(cells.len());
    cells.insert(at, cell);
}

/// A notebook of the org, with the document of its current version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Notebook {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    /// `metadata.name`.
    pub key: String,
    pub name: String,
    pub description: String,
    pub current_version_number: i32,
    /// The text, as it was written.
    pub document: String,
    /// The cells of `document`, in order.
    pub cells: Vec<Cell>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub updated_at: String,
}

/// A notebook in a list: without its document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NotebookRow {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub key: String,
    pub name: String,
    pub description: String,
    pub current_version_number: i32,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CreateNotebook {
    /// The document, in YAML or JSON; its `metadata.name` is the key of the notebook.
    pub document: String,
}

/// The next version, written over the one that was read.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct UpdateNotebook {
    pub expected_version_number: i32,
    pub document: String,
}

/// One cell, in the next version of its notebook.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct PutCell {
    pub expected_version_number: i32,
    /// Another `name` than the one of the path renames the cell.
    pub cell: Cell,
    /// Place in the notebook, from 0. Absent: its own, or the last one when it is new.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NotebookVersion {
    pub version_number: i32,
    pub document: String,
    /// Who wrote this version, and its review (ontology.md D1066).
    pub provenance: crate::provenance::Provenance,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub created_at: String,
}

/// Runs one cell of a document, saved or not.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RunCell {
    pub document: String,
    /// Name of a `sql` or `starlark` cell.
    pub cell: String,
}

/// What the code of a cell did at once, and the query that computes its results.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CellRun {
    /// Lines written with `print`.
    pub prints: Vec<String>,
    /// The error that stopped the code: nothing is computed then.
    pub error: Option<CellError>,
    /// Absent when the cell asked for no result.
    pub query: Option<crate::analysis::AnalysisQuery>,
}

/// An error of the code, placed in its cell: it may be one before the cell run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CellError {
    pub cell: String,
    /// From 1.
    pub line: Option<u32>,
    pub col: Option<u32>,
    pub message: String,
}

/// One result of a cell: how to show it, and its values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CellOutput {
    pub view: View,
    pub result: Computed,
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = r##"
apiVersion: pnex.io/v1
kind: Notebook
metadata: { name: cold_rooms }
spec:
  name: Cold rooms
  cells:
    - name: intro
      type: text
      text: "# Cold rooms"
    - name: hot
      type: starlark
      code: |
        t = table("temps")
        show(t.filter(col("temp") > 30))
    - { name: raw, type: sql, code: "SELECT 1: no" }
    - { name: trend, type: chart, chart: markets/candles }
"##;

    #[test]
    fn yaml_and_json_are_one_document() {
        let doc = parse(DOC).unwrap();
        let yaml = to_yaml(&doc).unwrap();
        assert!(yaml.contains("code: |\n"), "{yaml}");
        assert_eq!(parse(&yaml).unwrap(), doc);

        assert_eq!(parse(&to_json(&doc).unwrap()).unwrap(), doc);

        for (name, key) in [("Été 2026 : frigos", "ete_2026_frigos"), ("42", "notebook")] {
            let doc = blank(name);
            assert_eq!(doc.metadata.name, key);
            assert_eq!(violations(&doc), []);
        }
    }

    #[test]
    fn each_wrong_part_is_named() {
        let said = |text: &str| {
            let v = parse(text).unwrap_err();
            let pairs = v.iter().map(|v| format!("{} {}", v.path, v.token));
            pairs.collect::<Vec<_>>()
        };
        let wrong = DOC
            .replace("pnex.io/v1", "v1")
            .replace("name: raw", "name: hot")
            .replace("name: intro", "name: Intro")
            .replace("markets/candles", "\"\"");
        assert_eq!(
            said(&wrong),
            [
                "apiVersion expected:pnex.io/v1",
                "spec.cells[0].name invalid",
                "spec.cells[2].name duplicate",
                "spec.cells[3].chart required",
            ]
        );
        // A result in the document, a field of another type, an unknown type.
        for (from, to) in [
            ("type: text", "type: text\n      rows: []"),
            ("type: starlark", "type: text"),
            ("type: sql", "type: python"),
            ("kind: Notebook", "kind: Notebook\nstatus: {}"),
        ] {
            assert_eq!(said(&DOC.replace(from, to)), ["document yaml"], "{to}");
        }
        let broken = parse(&format!("{DOC}  nope: [")).unwrap_err();
        assert!(broken[0].line.is_some(), "{broken:?}");
    }

    #[test]
    fn a_cell_is_added_changed_moved_and_renamed() {
        let mut doc = parse(DOC).unwrap();
        let text = |name: &str| Cell::Text {
            name: name.into(),
            text: String::new(),
        };
        let names = |doc: &NotebookDoc| {
            let cells = doc.spec.cells.iter().map(|c| c.name().to_string());
            cells.collect::<Vec<_>>().join(" ")
        };
        put_cell(&mut doc, "end", text("end"), None);
        assert_eq!(names(&doc), "intro hot raw trend end");
        put_cell(&mut doc, "hot", text("warm"), None);
        assert_eq!(names(&doc), "intro warm raw trend end");
        put_cell(&mut doc, "end", text("end"), Some(0));
        assert_eq!(names(&doc), "end intro warm raw trend");
        put_cell(&mut doc, "end", text("end"), Some(99));
        assert_eq!(names(&doc), "intro warm raw trend end");
    }
}
