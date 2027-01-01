//! The pipeline engine (pipelines.md D934–D953): runs a pipeline
//! document step by step over named working tables. The transport, the
//! sink and the registry are given by the caller: the server passes the
//! network, the org's tables and `pipeline_items`; the replay tests (D945)
//! pass recorded answers and memory.

pub mod blob;
pub mod board;
pub mod concurrency;
pub mod connector;
pub mod flow_ask;
pub(crate) mod git;
pub mod observe;
pub mod pace;
pub mod raw;
pub mod replay;
pub mod sql;
pub mod store;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::Arc;

use chrono::NaiveDateTime;
use pnex_core::pipeline::doc::{Axis, Case, Document, Enumerate, Fetch, Method, Step};
use pnex_core::pipeline::{periods, template, track};
use serde_json::{json, Map, Value};

/// Rows one enumeration produces at most.
pub const ENUMERATE_MAX: usize = 100_000;
/// Body of a fetch when the step names no cap.
pub const FETCH_DEFAULT_BYTES: u64 = 256 * 1024 * 1024;
/// Rows of a tracked enumeration a run takes when the step says nothing.
pub const PER_RUN_DEFAULT: u32 = 10;

/// Why a step stopped: a machine code and its arguments.
#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub code: &'static str,
    pub args: Value,
}

pub fn fail(code: &'static str, args: Value) -> Failure {
    Failure { code, args }
}

impl From<pnex_pipeline_read::Failure> for Failure {
    fn from(f: pnex_pipeline_read::Failure) -> Self {
        fail(f.code, f.args)
    }
}

/// Whether a source pushed back (429, 503, a dropped connection, or a host
/// still cooling down): the run stops instead of asking it for the next rows.
pub fn throttled(f: &Failure) -> bool {
    match f.code {
        "unreachable" | "throttled" => true,
        "http_status" => matches!(f.args["status"].as_u64(), Some(429 | 503)),
        _ => false,
    }
}

/// A row of a working table: its columns and, for a fetched or unpacked
/// row, the bytes of its file.
#[derive(Debug, Clone, Default)]
pub struct Row {
    pub cols: Map<String, Value>,
    pub file: Option<Arc<blob::Blob>>,
}

impl Row {
    pub fn text(&self, name: &str) -> Option<String> {
        match self.cols.get(name)? {
            Value::String(s) => Some(s.clone()),
            Value::Null => None,
            v => Some(v.to_string()),
        }
    }
}

/// A working table (D935): rows of the network steps, or typed batches of
/// a `read`.
#[derive(Debug, Clone)]
pub enum Table {
    Rows(Vec<Row>),
    Batches(Vec<Arc<blob::Batches>>),
}

impl Table {
    pub fn len(&self) -> usize {
        match self {
            Table::Rows(r) => r.len(),
            Table::Batches(b) => b.iter().map(|b| b.rows as usize).sum(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Where requests go: the network under the egress guard, or recorded
/// answers. `None` is a 404.
#[allow(async_fn_in_trait)]
pub trait Transport {
    async fn get(&self, url: &reqwest::Url, req: &Req) -> Result<Option<blob::Blob>, Failure>;

    async fn post_form(
        &self,
        url: &reqwest::Url,
        referer: Option<&reqwest::Url>,
        fields: &[(String, String)],
        req: &Req,
    ) -> Result<Option<blob::Blob>, Failure>;

    /// Posts a JSON body. By default the answer recorded for the address.
    async fn post_json(
        &self,
        url: &reqwest::Url,
        _body: &Value,
        req: &Req,
    ) -> Result<Option<blob::Blob>, Failure> {
        self.get(url, req).await
    }
}

/// How one request is sent.
#[derive(Debug, Clone, Default)]
pub struct Req {
    /// One call per this many ms on the host (D938).
    pub every_ms: u64,
    pub max_bytes: u64,
    pub headers: Vec<(String, String)>,
    /// A vault key as a query parameter: added when sent, never part of the
    /// address kept or logged.
    pub secret_query: Option<(String, String)>,
    /// Hosts the answer may come from: the document's (D942).
    pub hosts: Vec<String>,
    /// The org's proxy (`proxy` of the fetch), checked by the egress guard.
    pub proxy: Option<reqwest::Url>,
    /// Where a large body is kept (D1297).
    pub raw: Option<raw::Zone>,
}

/// Where a `write` puts its rows: the org's tables, or memory.
#[allow(async_fn_in_trait)]
pub trait Sink {
    /// Appends the batches to the target's table as one transaction; the
    /// rows written. `replace`: the transaction is the whole table from its
    /// commit on. `read`: the org tables the rows come from (lineage, D574). `items`: the
    /// tracked items they hold.
    async fn append(
        &mut self,
        target: &pnex_core::pipeline::doc::TableTarget,
        batches: Vec<Arc<blob::Batches>>,
        read: &std::collections::BTreeSet<String>,
        items: &[String],
    ) -> Result<u64, Failure>;

    /// Whether the rows of `item` are in the table already: a run appended them and was lost
    /// before it marked the item (D1535).
    async fn landed(&mut self, _table: &str, _item: &str) -> Result<bool, Failure> {
        Ok(false)
    }

    /// Rows and column names of the table's current version, if it has one
    /// (the checks `max_drop_pct` and `same_columns`).
    async fn shape(&mut self, _table: &str) -> Result<Option<(i64, Vec<String>)>, Failure> {
        Ok(None)
    }

    /// The repositories the run's git step left out: nothing moved in them (D1379).
    fn unmoved(&self) -> &[String] {
        &[]
    }

    /// Takes the table's turn before a write that reads it, until its `append` or
    /// `end_turn`: two pipelines would both find a key missing. Whether it has rows.
    async fn take_turn(&mut self, table: &str) -> Result<bool, Failure> {
        self.has_table(table).await
    }

    async fn end_turn(&mut self) {}

    /// Whether the org holds this table already.
    async fn has_table(&mut self, table: &str) -> Result<bool, Failure>;

    /// The rows of an org table when they come from elsewhere than the
    /// worker (a replay's fixture); `None`: the worker reads it.
    async fn org_table(&mut self, _table: &str) -> Result<Option<Arc<blob::Batches>>, Failure> {
        Ok(None)
    }

    /// Upserts the org's time ranges by `external_id`; the rows written.
    async fn ranges(
        &mut self,
        target: &pnex_core::pipeline::doc::RangesTarget,
        rows: Vec<Map<String, Value>>,
    ) -> Result<u64, Failure>;

    /// Keeps documents of the org linked to objects; the documents kept.
    async fn media(
        &mut self,
        target: &pnex_core::pipeline::doc::MediaTarget,
        rows: Vec<Map<String, Value>>,
    ) -> Result<u64, Failure>;

    /// Files proposals to validate; the proposals made.
    async fn proposals(
        &mut self,
        target: &pnex_core::pipeline::doc::ProposalsTarget,
        rows: Vec<Map<String, Value>>,
    ) -> Result<u64, Failure>;

    /// Creates and updates the org's objects and links the rows map to
    /// (D941, D1050), against the base the step `step` kept; what was written.
    async fn objects(
        &mut self,
        step: &str,
        target: &pnex_core::pipeline::doc::ObjectsTarget,
        rows: Vec<Map<String, Value>>,
    ) -> Result<u64, Failure>;

    /// Brings the detection rules of the org to the files of a repository (detection-rules.md
    /// D1471); the rules written.
    async fn detections(&mut self, rows: Vec<Map<String, Value>>) -> Result<u64, Failure>;

    /// What the last `objects` or `detections` wrote, by kind, and its first warnings, for
    /// the step's journal (D1050); taken once.
    fn take_counts(&mut self) -> Option<Value> {
        None
    }

    /// Asks the org's AI provider for the extractor's fields in the `text`
    /// column of each row (D841); the rows of the items kept, by
    /// [`item_rows`].
    async fn model(
        &mut self,
        step: &pnex_core::pipeline::doc::Model,
        extractor: &pnex_core::extractor::Extractor,
        rows: Vec<Map<String, Value>>,
    ) -> Result<Vec<Row>, Failure>;

    /// Asks these rows again of the pipeline once the run ends; the rows.
    async fn ask(&mut self, rows: Vec<Map<String, Value>>) -> Result<u64, Failure>;

    /// Reserves the items for this run, in their order; the ones no other
    /// live run holds (D1086).
    async fn reserve(&mut self, keys: Vec<String>) -> Result<Vec<String>, Failure> {
        Ok(keys)
    }

    /// A sink of its own for one more item read at once; `None`: one item
    /// at a time (D1086).
    fn fork(&self) -> Option<Self>
    where
        Self: Sized,
    {
        None
    }

    /// Takes back what a fork kept for the end of the run.
    fn join(&mut self, _fork: Self)
    where
        Self: Sized,
    {
    }

    /// Reads a connector of the org (D352): one row, `name` and its CSV file, or
    /// one per repository. A document that only appends stops a cursor read past
    /// its cap between two values (D1090).
    async fn connector(
        &mut self,
        c: &pnex_core::pipeline::doc::Connector,
        _doc: &Document,
    ) -> Result<Vec<Row>, Failure> {
        Err(fail(
            "step_unsupported",
            json!({ "step": "connector", "as": c.as_ }),
        ))
    }

    /// Plays a navigation for the row `item` (D995): its extracts as
    /// `{name, text}` rows when known now (a replay), `None` once started:
    /// the row waits and the end of the navigation resumes it.
    /// `hosts` are the document's: the off-site hosts a PDF may come from.
    async fn browse(
        &mut self,
        b: &pnex_core::pipeline::doc::Browse,
        hosts: &[String],
        row: &Row,
        item: &str,
    ) -> Result<Option<Vec<Row>>, Failure>;
}

/// The rows of a document's items (D841): the input row's columns but its
/// text, the item's rank, its values and quotes as JSON text, and what was
/// left out of the whole document (`rejected` values, `parts_skipped`).
pub fn item_rows(
    input: &Map<String, Value>,
    text: &str,
    checked: &pnex_core::extractor::Checked,
    parts_skipped: usize,
) -> Vec<Row> {
    checked
        .items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let mut cols: Map<String, Value> = input
                .iter()
                .filter(|(k, _)| k.as_str() != text)
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            cols.insert("item".into(), Value::String(i.to_string()));
            cols.insert(
                "values".into(),
                Value::String(Value::Object(item.values.clone()).to_string()),
            );
            cols.insert(
                "evidence".into(),
                Value::String(Value::Object(item.quotes.clone()).to_string()),
            );
            cols.insert(
                "rejected".into(),
                Value::String(checked.rejected.len().to_string()),
            );
            cols.insert(
                "parts_skipped".into(),
                Value::String(parts_skipped.to_string()),
            );
            Row { cols, file: None }
        })
        .collect()
}

/// The code of the failure that pauses a row on its navigation (D995).
pub const WAITING: &str = "waiting";

/// The `{name, text}` rows of a navigation's extracts.
pub fn extract_rows(extracts: impl IntoIterator<Item = (String, String)>) -> Vec<Row> {
    extracts
        .into_iter()
        .map(|(name, text)| Row {
            cols: Map::from_iter([
                ("name".to_string(), Value::String(name)),
                ("text".to_string(), Value::String(text)),
            ]),
            file: None,
        })
        .collect()
}

/// An empty table of text columns.
fn empty_text(cols: &[String]) -> Arc<blob::Batches> {
    use arrow_schema::{DataType, Field, Schema};
    let fields: Vec<Field> = cols
        .iter()
        .map(|c| Field::new(c, DataType::Utf8, true))
        .collect();
    blob::Batches::of(Arc::new(Schema::new(fields)), Vec::new())
}

/// The rows of a table as JSON records, timestamps in RFC 3339 UTC.
/// The first `max` rows of a working table as text (a probe, D944): a row's
/// file is shown by its first `file_bytes` bytes.
pub fn sample(
    t: &Table,
    max: usize,
    file_bytes: usize,
) -> Result<Vec<std::collections::BTreeMap<String, String>>, Failure> {
    let text = |m: Map<String, Value>| {
        m.into_iter()
            .map(|(k, v)| match v {
                Value::String(s) => (k, s),
                v => (k, v.to_string()),
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let mut out = Vec::new();
    match t {
        Table::Rows(rows) => {
            for r in rows.iter().take(max) {
                let mut m = text(r.cols.clone());
                if let Some(f) = &r.file {
                    m.insert("file".into(), blob::head(f, file_bytes)?.into_owned());
                }
                out.push(m);
            }
        }
        Table::Batches(files) => {
            'files: for f in files {
                for b in f.read()? {
                    let rows = crate::services::datasets::parquet::records(&b?)
                        .map_err(|_| fail("storage", json!({ "what": "batches" })))?;
                    for row in rows {
                        if out.len() == max {
                            break 'files;
                        }
                        if let Value::Object(m) = row {
                            out.push(text(m));
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

/// The rows of a working table as records, as a `write` step reads them.
pub async fn records(table: &Table) -> Result<Vec<Map<String, Value>>, Failure> {
    let batches = match table {
        Table::Batches(b) => b.clone(),
        Table::Rows(r) => {
            let r = r.clone();
            blocking(move || blob::rows_batch(&r)).await?
        }
    };
    blocking(move || records_of(&batches)).await
}

fn records_of(files: &[Arc<blob::Batches>]) -> Result<Vec<Map<String, Value>>, Failure> {
    let mut out = Vec::new();
    for f in files {
        let utc: Vec<bool> = f
            .schema
            .fields()
            .iter()
            .map(|x| matches!(x.data_type(), arrow_schema::DataType::Timestamp(..)))
            .collect();
        for b in f.read()? {
            let rows = crate::services::datasets::parquet::records(&b?)
                .map_err(|_| fail("storage", json!({ "what": "batches" })))?;
            for row in rows {
                let Value::Object(mut row) = row else {
                    continue;
                };
                for (field, ts) in f.schema.fields().iter().zip(&utc) {
                    // `2026-12-10T13:30:00` read back from a UTC column.
                    if let (true, Some(Value::String(t))) = (ts, row.get_mut(field.name())) {
                        if !t.ends_with('Z') && !t.contains('+') {
                            t.push('Z');
                        }
                    }
                }
                out.push(row);
            }
        }
    }
    Ok(out)
}

/// A function a `call` step runs: its language and its code.
pub type Callable = (pnex_core::FunctionLanguage, String);

/// What a run reads besides the network, loaded before it starts.
#[derive(Debug, Clone, Default)]
pub struct Inputs {
    /// `<pack>.<key>` → value of the org's settings the document names.
    pub settings: HashMap<String, String>,
    /// Values of the org's live objects, by `ObjectsAxis::key`.
    pub objects: HashMap<String, Vec<String>>,
    /// Same key → value → the axis' title and other columns, by column.
    pub extra: HashMap<String, HashMap<String, Map<String, Value>>>,
    /// The functions of the document's pack, by name.
    pub functions: HashMap<String, Callable>,
    /// Extractors the document's `model` steps name, by name (D841).
    pub extractors: HashMap<String, pnex_core::extractor::Extractor>,
    pub now: NaiveDateTime,
    /// Vault name → value of the secrets a shipped document names.
    pub secrets: HashMap<String, String>,
    /// `<fetch as>:<url>` → sha256 of the bytes last read (`skip_if_unchanged`).
    pub shas: HashMap<String, String>,
    /// The rows the start of the run gives to its `asked` axis (D996).
    pub asked: Vec<Map<String, Value>>,
    /// What the run did so far, read by its heartbeat (D1077).
    pub live: Option<Arc<std::sync::Mutex<Live>>>,
    /// Items read at once (D1086); 0 or 1: one at a time.
    pub items_at_once: usize,
    /// Where the large bodies of the run are kept (D1297).
    pub raw: Option<raw::Zone>,
}

/// A run in progress: its current item and its counts (D1077).
#[derive(Debug, Default, Clone)]
pub struct Live {
    /// `{label, partition, period}` of the row being read.
    pub current: Option<Value>,
    pub items: u32,
    pub done: u32,
    pub empty: u32,
    pub failed: u32,
    pub rows: u64,
    /// The bytes and the slices it works on.
    pub budget: Option<Arc<raw::Budget>>,
}

/// The settings and objects a document reads.
pub fn wanted(doc: &Document) -> (Vec<String>, Vec<pnex_core::pipeline::doc::ObjectsAxis>) {
    let (mut settings, mut objects) = (doc.requires.clone(), doc.object_hosts.clone());
    for step in &doc.steps {
        match step {
            Step::Enumerate(e) => {
                for a in &e.cross {
                    settings.extend(a.setting.iter().chain(&a.from_setting).cloned());
                    if let Some(o) = &a.objects {
                        settings.extend(o.codes.iter().map(|c| c.setting.clone()));
                        objects.push(o.clone());
                    }
                }
            }
            Step::Fetch(f) => {
                let templates = f.params.values().chain(f.headers.values());
                for t in std::iter::once(&f.url).chain(templates) {
                    settings.extend(
                        template::names(t)
                            .into_iter()
                            .filter_map(|n| n.strip_prefix("setting.").map(str::to_string)),
                    );
                }
            }
            _ => {}
        }
    }
    settings.sort();
    settings.dedup();
    (settings, objects)
}

fn lookup(row: &Row, inputs: &Inputs, name: &str) -> Option<String> {
    // The run's day and instant, UTC: a window relative to the run.
    match name {
        "run_date" => return Some(inputs.now.date().to_string()),
        "run_now" => return Some(inputs.now.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
        _ => {}
    }
    match name.strip_prefix("setting.") {
        // An empty setting is no value: a source that needs it is not asked.
        Some(key) => inputs
            .settings
            .get(key)
            .filter(|v| !v.trim().is_empty())
            .cloned(),
        None => row.text(name),
    }
}

/// A start or end of periods: a template of the row, then the forms of
/// `parse_start_at`.
fn instant(
    raw: &str,
    per: pnex_core::pipeline::doc::Period,
    name: &str,
    row: &Row,
    inputs: &Inputs,
) -> Result<chrono::NaiveDateTime, Failure> {
    let text = template::fill(raw, false, |n| lookup(row, inputs, n))
        .map_err(|n| fail("missing_value", json!({ "name": n })))?;
    // A row's instant is RFC 3339 (`2024-03-05T00:00:00Z`).
    if let Ok(t) = chrono::DateTime::parse_from_rfc3339(&text) {
        return Ok(t.naive_utc());
    }
    periods::parse_start_at(per, &text, inputs.now)
        .ok_or_else(|| fail("invalid_value", json!({ "name": name, "value": text })))
}

/// The values of one axis for one row: (label, columns) per value.
fn axis_values(
    a: &Axis,
    inputs: &Inputs,
    row: &Row,
) -> Result<Vec<(String, Map<String, Value>)>, Failure> {
    if let Some(per) = a.periods {
        let from = a
            .from_setting
            .as_ref()
            .and_then(|k| inputs.settings.get(k))
            .filter(|v| !v.trim().is_empty())
            .or(a.from.as_ref());
        // A source whose start is an empty setting is not read.
        let Some(from) = from else {
            return Ok(Vec::new());
        };
        let start = instant(from, per, &a.as_, row, inputs)?;
        let end = match &a.to {
            Some(t) => instant(t, per, &a.as_, row, inputs)?,
            None => inputs.now,
        };
        return Ok(periods::starts(per, start, end, a.closed_only)
            .into_iter()
            .map(|s| {
                let parts = periods::parts(per, s, &a.as_);
                let label = parts[0].1.clone();
                let cols = parts
                    .into_iter()
                    .map(|(k, v)| (k, Value::String(v)))
                    .collect();
                (label, cols)
            })
            .collect());
    }
    let raw: Vec<String> = if let Some([lo, hi]) = a.range {
        (lo..=hi).map(|n| n.to_string()).collect()
    } else if let Some(k) = &a.setting {
        inputs
            .settings
            .get(k)
            .map(|v| v.split(',').map(str::to_string).collect())
            .unwrap_or_default()
    } else if let Some(o) = &a.objects {
        inputs.objects.get(&o.key()).cloned().unwrap_or_default()
    } else if a.asked.is_some() {
        inputs
            .asked
            .iter()
            .filter_map(|r| r.get(&a.as_).and_then(Value::as_str).map(str::to_string))
            .collect()
    } else {
        a.values.clone()
    };
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for v in raw {
        if a.exclude
            .iter()
            .any(|g| pnex_core::pipeline::glob_match(g, v.trim()))
        {
            continue;
        }
        let v = match &a.split {
            Some(sep) => v.split(sep.as_str()).next().unwrap_or_default().to_string(),
            None => v,
        };
        let v = match a.case {
            Some(Case::Upper) => v.trim().to_uppercase(),
            Some(Case::Lower) => v.trim().to_lowercase(),
            None => v.trim().to_string(),
        };
        if v.is_empty() || !seen.insert(v.clone()) {
            continue;
        }
        let mut cols = Map::new();
        cols.insert(a.as_.clone(), Value::String(v.clone()));
        if let Some(asked) = &a.asked {
            let given = inputs
                .asked
                .iter()
                .find(|r| r.get(&a.as_).and_then(Value::as_str).map(str::trim) == Some(v.as_str()));
            for col in asked {
                let cell = given.and_then(|r| r.get(col)).cloned();
                cols.insert(col.clone(), cell.unwrap_or(Value::Null));
            }
        }
        if let Some(o) = &a.objects {
            let extra = inputs.extra.get(&o.key()).and_then(|e| e.get(&v));
            for col in o.title.iter().chain(&o.columns) {
                let cell = extra.and_then(|e| e.get(col)).cloned();
                cols.insert(col.clone(), cell.unwrap_or(Value::Null));
            }
        }
        // A value no glob of a derived column matches is left out.
        let derived: Option<Vec<(String, Value)>> = a
            .derive
            .iter()
            .map(|(col, rules)| {
                rules
                    .iter()
                    .find(|[glob, _]| pnex_core::pipeline::glob_match(glob, &v))
                    .map(|[_, value]| (col.clone(), Value::String(value.clone())))
            })
            .collect();
        let Some(derived) = derived else { continue };
        cols.extend(derived);
        out.push((v, cols));
    }
    Ok(out)
}

/// The rows of an enumeration with their keys (the labels of the axes
/// joined by `/`): each row of `base` crossed with the axes.
pub fn enumerate(
    e: &Enumerate,
    inputs: &Inputs,
    base: Vec<Row>,
) -> Result<Vec<(String, Row)>, Failure> {
    let mut out: Vec<(String, Row)> = base.into_iter().map(|r| (String::new(), r)).collect();
    for a in &e.cross {
        let mut next = Vec::new();
        for (key, row) in &out {
            for (label, cols) in axis_values(a, inputs, row)? {
                if next.len() >= ENUMERATE_MAX {
                    return Err(fail("too_many_rows", json!({ "max": ENUMERATE_MAX })));
                }
                let mut r = row.clone();
                r.cols.extend(cols);
                let key = if key.is_empty() {
                    label
                } else {
                    format!("{key}/{label}")
                };
                next.push((key, r));
            }
        }
        out = next;
    }
    Ok(out)
}

/// What one step did, for the run history: its rows, the bytes it read, the
/// first address it fetched, or why it stopped.
#[derive(Debug, Clone)]
pub struct StepRecord {
    pub step: &'static str,
    pub rows: u64,
    pub bytes: u64,
    pub url: Option<String>,
    pub failure: Option<Failure>,
    /// A `write: objects` step's counts and first warnings.
    pub counts: Option<Value>,
    /// How long the step took (D1077).
    pub ms: u64,
}

impl StepRecord {
    fn of(step: &Step, result: &Result<Option<Table>, Failure>, written: u64) -> Self {
        let mut r = StepRecord {
            step: step.name(),
            rows: written,
            bytes: 0,
            url: None,
            counts: None,
            failure: None,
            ms: 0,
        };
        match result {
            Ok(Some(t)) => {
                r.rows = t.len() as u64;
                if let Table::Rows(rows) = t {
                    r.bytes = rows
                        .iter()
                        .filter_map(|x| x.file.as_ref())
                        .map(|f| f.len())
                        .sum();
                    if matches!(step, Step::Fetch(_)) {
                        r.url = rows.first().and_then(|x| x.text("url"));
                    }
                }
            }
            Ok(None) => {}
            Err(f) => r.failure = Some(f.clone()),
        }
        r
    }
}

/// One pass of the steps of a document over its working tables.
pub struct Exec<'a, T, S, Q> {
    pub doc: &'a Document,
    pub transport: &'a T,
    pub sink: &'a mut S,
    pub sql: &'a Q,
    pub inputs: &'a Inputs,
    /// Every working table of the pass, kept for the replay tests.
    pub keep: Option<&'a mut HashMap<String, Vec<Table>>>,
    /// One line per step run (an import's run history).
    pub journal: Option<&'a mut Vec<StepRecord>>,
    /// Sha256 of the bytes read by a `skip_if_unchanged` fetch.
    pub fresh_shas: HashMap<String, String>,
    /// Tokens got by a fetch's grant during the pass, by grant address.
    pub tokens: HashMap<String, String>,
    /// Key of the tracked row the pass runs for (a navigation's resume).
    pub item: Option<String>,
    /// The org tables each working table comes from: the inputs of the
    /// tables written from it (D1221).
    pub origins: HashMap<String, std::collections::BTreeSet<String>>,
    /// The `once_per_run` writes of a tracked row, left to the run (D1333);
    /// `None`: written at once.
    held: Option<Vec<Held>>,
}

/// Rows written with those of the run's other tracked rows.
struct Held {
    target: pnex_core::pipeline::doc::TableTarget,
    batches: Vec<Arc<blob::Batches>>,
    read: std::collections::BTreeSet<String>,
}

impl<T: Transport, S: Sink, Q: sql::SqlRunner> Exec<'_, T, S, Q> {
    /// Hosts of the addresses the org's objects hold (`object_hosts`, D975).
    fn object_hosts(&self) -> Vec<String> {
        self.doc
            .object_hosts
            .iter()
            .filter_map(|a| self.inputs.objects.get(&a.key()))
            .flatten()
            .filter_map(|u| {
                Some(
                    reqwest::Url::parse(u)
                        .ok()?
                        .host_str()?
                        .to_ascii_lowercase(),
                )
            })
            .collect()
    }

    fn hosts_allow(&self, url: &reqwest::Url) -> Result<(), Failure> {
        self.host_in(url, true)
    }

    /// `with_objects`: the org's object hosts count too; never for a request
    /// carrying a secret.
    fn host_in(&self, url: &reqwest::Url, with_objects: bool) -> Result<(), Failure> {
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        let declared = self
            .doc
            .hosts
            .iter()
            .any(|h| h.trim().eq_ignore_ascii_case(&host));
        let of_objects = !declared && with_objects && self.object_hosts().contains(&host);
        if !matches!(url.scheme(), "http" | "https") || !(declared || of_objects) {
            return Err(fail("host_not_declared", json!({ "host": host })));
        }
        // An org typed this host: an IP literal skips the guarded resolver (R8).
        if let Some(code) = of_objects
            .then(|| pnex_core::egress::check_url(url))
            .flatten()
        {
            return Err(fail(code, json!({ "host": host })));
        }
        Ok(())
    }

    /// The document's hosts and the org's object hosts (redirects).
    fn all_hosts(&self) -> Vec<String> {
        let mut hosts = self.doc.hosts.clone();
        hosts.extend(self.object_hosts());
        hosts
    }

    /// The rows of the repositories that moved, and those the table holds of the others:
    /// the same table as a read of them all (D1379).
    async fn with_unmoved(
        &mut self,
        t: &pnex_core::pipeline::doc::TableTarget,
        by: &str,
        files: Vec<Arc<blob::Batches>>,
    ) -> Result<Vec<Arc<blob::Batches>>, Failure> {
        let fresh = files.iter().find(|f| f.rows > 0);
        if fresh.is_some_and(|f| f.schema.field_with_name(by).is_err()) {
            return Err(fail("unknown_column", json!({ "column": by })));
        }
        if self.sink.unmoved().is_empty() {
            return Ok(files);
        }
        let names = self.sink.unmoved().iter();
        let names: Vec<String> = names
            .map(|n| format!("'{}'", n.replace('\'', "''")))
            .collect();
        let kept = format!("FROM pnex_kept WHERE \"{by}\" IN ({})", names.join(", "));
        let tables = [("pnex_kept".to_string(), t.name.clone())].into();
        let (sql, inputs) = match fresh {
            Some(f) => {
                let fields = f.schema.fields().iter();
                let cols: Vec<String> = fields.map(|f| format!("\"{}\"", f.name())).collect();
                let cols = cols.join(", ");
                (
                    format!("SELECT {cols} FROM pnex_fresh UNION ALL SELECT {cols} {kept}"),
                    vec![("pnex_fresh".to_string(), files)],
                )
            }
            None => (format!("SELECT * {kept}"), Vec::new()),
        };
        self.sql.run(&sql, inputs, &tables).await
    }

    /// The rows of a keyed write the table does not hold yet, each key once.
    async fn unseen(
        &mut self,
        t: &pnex_core::pipeline::doc::TableTarget,
        files: Vec<Arc<blob::Batches>>,
    ) -> Result<Vec<Arc<blob::Batches>>, Failure> {
        let Some(first) = files.iter().find(|f| f.rows > 0) else {
            return Ok(Vec::new());
        };
        let columns: Vec<String> = first
            .schema
            .fields()
            .iter()
            .map(|f| f.name().clone())
            .collect();
        if let Some(k) = t.key.iter().find(|k| !columns.contains(k)) {
            return Err(fail("unknown_column", json!({ "column": k })));
        }
        let q = |c: &str| format!("\"{c}\"");
        let cols: Vec<String> = columns.iter().map(|c| format!("f.{}", q(c))).collect();
        let keys: Vec<String> = t.key.iter().map(|k| q(k)).collect();
        let mut sql = format!(
            "SELECT {} FROM (SELECT *, row_number() OVER (PARTITION BY {}) AS pnex_rank \
             FROM pnex_fresh) AS f WHERE f.pnex_rank = 1",
            cols.join(", "),
            keys.join(", ")
        );
        let mut tables = std::collections::BTreeMap::new();
        if self.sink.take_turn(&t.name).await? {
            let same: Vec<String> = keys.iter().map(|k| format!("k.{k} = f.{k}")).collect();
            sql.push_str(&format!(
                " AND NOT EXISTS (SELECT 1 FROM pnex_kept AS k WHERE {})",
                same.join(" AND ")
            ));
            tables.insert("pnex_kept".to_string(), t.name.clone());
        }
        self.sql
            .run(&sql, vec![("pnex_fresh".to_string(), files)], &tables)
            .await
    }

    /// D576: the checks of a table write, measured on the rows about to be
    /// written as the worker measures a transform's; one that fails stops
    /// the write with its outcome.
    async fn check(
        &mut self,
        t: &pnex_core::pipeline::doc::TableTarget,
        files: &[Arc<blob::Batches>],
    ) -> Result<(), Failure> {
        use pnex_core::pipelines::{check, duplicates_sql, empty_sql, percent};
        let c = &t.checks;
        if c.is_empty() {
            return Ok(());
        }
        let rows: i64 = files.iter().map(|f| f.rows as i64).sum();
        // No file: no row and no column to look at.
        let columns: Vec<String> = files
            .first()
            .into_iter()
            .flat_map(|f| f.schema.fields().iter().map(|f| f.name().clone()))
            .collect();
        let sql = self.sql;
        let count = |query: String| {
            let staged = vec![("result".to_string(), files.to_vec())];
            async move {
                if rows == 0 {
                    return Ok(0);
                }
                let out = sql
                    .run(&query, staged, &std::collections::BTreeMap::new())
                    .await?;
                let first = blocking(move || records_of(&out)).await?.into_iter().next();
                // Values come back as text; a count that does not read stops the write.
                first
                    .and_then(|r| r.values().next()?.as_str()?.parse::<i64>().ok())
                    .ok_or_else(|| fail("storage", json!({ "what": "checks" })))
            }
        };
        let mut out = Vec::new();
        if let Some(min) = c.min_rows {
            out.push(check("min_rows", None, rows >= min as i64, rows, min));
        }
        if let Some(max) = c.max_rows {
            out.push(check("max_rows", None, rows <= max as i64, rows, max));
        }
        let has = |k: &String| files.is_empty() || columns.contains(k);
        if !c.unique.is_empty() {
            let label = c.unique.join(", ");
            let n = if c.unique.iter().all(has) {
                count(duplicates_sql(&c.unique)).await?
            } else {
                // A column it does not have identifies nothing.
                -1
            };
            out.push(check("unique", Some(label), n == 0, n, 0));
        }
        for (column, limit) in &c.max_empty_pct {
            let pct = match has(column) {
                true => percent(count(empty_sql(column)).await?, rows),
                false => 100,
            };
            let passed = has(column) && pct <= *limit as i64;
            out.push(check(
                "max_empty_pct",
                Some(column.clone()),
                passed,
                pct,
                limit,
            ));
        }
        if c.max_drop_pct.is_some() || c.same_columns {
            let current = self.sink.shape(&t.name).await?;
            if let (Some(limit), Some((before, _))) = (c.max_drop_pct, &current) {
                let drop = percent((before - rows).max(0), *before);
                out.push(check(
                    "max_drop_pct",
                    None,
                    drop <= limit as i64,
                    drop,
                    limit,
                ));
            }
            if let (true, Some((_, before)), Some(_)) = (c.same_columns, &current, files.first()) {
                out.push(check(
                    "same_columns",
                    None,
                    *before == columns,
                    columns.join(", "),
                    before.join(", "),
                ));
            }
        }
        match out.into_iter().find(|r| !r.passed) {
            None => Ok(()),
            Some(r) => Err(fail(
                pnex_core::err_codes::PIPELINE_CHECK_FAILED,
                json!({
                    "output": t.name,
                    "check": r.check,
                    "column": r.column,
                    "value": r.value,
                    "limit": r.limit,
                }),
            )),
        }
    }

    async fn fetch(&mut self, f: &Fetch, input: Vec<Row>) -> Result<Vec<Row>, Failure> {
        let mut out = Vec::new();
        for row in input {
            if !f.parts.is_empty() {
                out.extend(self.fetch_parts(f, &row).await?);
                continue;
            }
            let Some(pages) = &f.pages else {
                out.extend(self.fetch_one(f, &row, None).await?);
                continue;
            };
            // Pages from 1 until one holds no record or the last one allowed.
            for page in pages.from..pages.from + pages.max {
                let Some(next) = self.fetch_one(f, &row, Some(page)).await? else {
                    break;
                };
                let (file, until) = (next.file.clone(), pages.until.clone());
                let records = blocking(move || {
                    let doc: Value = match &file {
                        Some(b) => serde_json::from_slice(
                            &b.bytes(pnex_pipeline_read::READ_MAX_BYTES as u64)?,
                        )
                        .unwrap_or(Value::Null),
                        None => Value::Null,
                    };
                    Ok(doc
                        .pointer(&until)
                        .and_then(Value::as_array)
                        .map_or(0, Vec::len))
                });
                let records = records.await?;
                if records == 0 {
                    break;
                }
                out.push(next);
                // A page of records shorter than asked is the last.
                if pages.size.is_some_and(|n| records < n as usize) {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// The token of a grant, asked once per pass: the org's user and
    /// password go only to the grant's address, on a host of the document.
    async fn token(
        &mut self,
        t: &pnex_core::pipeline::doc::TokenGrant,
        every: u64,
    ) -> Result<String, Failure> {
        if let Some(v) = self.tokens.get(&t.url) {
            return Ok(v.clone());
        }
        let secret = |name: &str| {
            self.inputs
                .secrets
                .get(name)
                .filter(|v| !v.is_empty())
                .cloned()
                .ok_or_else(|| fail("secret_required", json!({ "name": name })))
        };
        let (user, password) = (secret(&t.user)?, secret(&t.password)?);
        let (user_field, password_field) = t.kind.names();
        let url = reqwest::Url::parse(&t.url)
            .map_err(|_| fail("invalid_value", json!({ "name": "token.url" })))?;
        self.host_in(&url, false)?;
        let mut fields: Vec<(String, String)> =
            vec![(user_field.into(), user), (password_field.into(), password)];
        fields.extend(t.fields.iter().map(|(k, v)| (k.clone(), v.clone())));
        let req = Req {
            every_ms: every,
            max_bytes: 64 * 1024,
            ..Default::default()
        };
        // A refusal says nothing of the secrets: only that the key is missing or wrong.
        let refused = || fail("secret_required", json!({ "name": t.user }));
        let body = self
            .transport
            .post_form(&url, None, &fields, &req)
            .await
            .map_err(|_| refused())?
            .ok_or_else(refused)?;
        let doc: Value = serde_json::from_slice(&body.bytes(64 * 1024)?).map_err(|_| refused())?;
        let token = doc
            .get(&t.field)
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
            .ok_or_else(refused)?
            .to_string();
        self.tokens.insert(t.url.clone(), token.clone());
        Ok(token)
    }

    /// One answer for one row (one page of it): `None` when there is none.
    /// The address of a row (its parameters added, its host declared) and
    /// the headers sent.
    fn address(
        &self,
        f: &Fetch,
        row: &Row,
    ) -> Result<(reqwest::Url, Vec<(String, String)>), Failure> {
        let filled = |t: &str, address: bool| {
            template::fill(t, address, |n| lookup(row, self.inputs, n))
                .map_err(|n| fail("missing_value", json!({ "name": n })))
        };
        let raw = filled(&f.url, true)?;
        let mut url = reqwest::Url::parse(&raw)
            .map_err(|_| fail("invalid_value", json!({ "name": "url", "value": raw })))?;
        self.hosts_allow(&url)?;
        for (k, v) in &f.params {
            let v = filled(v, false)?;
            url.query_pairs_mut().append_pair(k, &v);
        }
        let mut headers = Vec::new();
        for (k, v) in &f.headers {
            // A header carries what a source asks of the caller (its contact).
            let value = filled(v, false).map_err(|f| fail("contact_required", f.args))?;
            headers.push((k.clone(), value));
        }
        Ok((url, headers))
    }

    /// The parts of one file, in order: a missing one after the first says the
    /// part before was the last.
    async fn fetch_parts(&mut self, f: &Fetch, row: &Row) -> Result<Option<Row>, Failure> {
        let max = f.max_bytes.unwrap_or(FETCH_DEFAULT_BYTES);
        let (mut first, mut files, mut bytes) = (None, Vec::new(), 0);
        for p in &f.parts {
            let mut with_part = row.clone();
            with_part
                .cols
                .insert("part".into(), Value::String(p.clone()));
            let got = match self.fetch_one(f, &with_part, None).await {
                Err(e) if e.code == "not_found" && first.is_some() => None,
                got => got?,
            };
            let Some(mut got) = got else { break };
            let Some(file) = got.file.take() else { break };
            bytes += file.len();
            if bytes > max {
                return Err(fail("too_large", json!({ "max": max })));
            }
            files.push(file.as_ref().clone());
            first.get_or_insert(got);
        }
        Ok(first.map(|mut r| {
            r.cols.remove("part");
            r.file = Some(Arc::new(blob::Blob::Joined(files)));
            r
        }))
    }

    async fn fetch_one(
        &mut self,
        f: &Fetch,
        row: &Row,
        page: Option<u32>,
    ) -> Result<Option<Row>, Failure> {
        let every = f
            .every
            .as_deref()
            .and_then(pnex_core::pipeline::doc::duration_ms)
            .unwrap_or(0);
        let max = f.max_bytes.unwrap_or(FETCH_DEFAULT_BYTES);
        let filled = |t: &str, address: bool| {
            template::fill(t, address, |n| lookup(row, self.inputs, n))
                .map_err(|n| fail("missing_value", json!({ "name": n })))
        };
        let (mut url, headers) = self.address(f, row)?;
        if let (Some(p), Some(n)) = (&f.pages, page) {
            let value = match p.size {
                // A range of records: `0-149`, `150-299`…
                Some(size) => {
                    let start = (n - p.from) * size;
                    format!("{start}-{}", start + size - 1)
                }
                None => n.to_string(),
            };
            url.query_pairs_mut().append_pair(&p.param, &value);
        }
        let mut req = Req {
            every_ms: every,
            max_bytes: max,
            headers,
            hosts: self.all_hosts(),
            raw: self.inputs.raw.clone(),
            ..Default::default()
        };
        if let Some(raw) = f.proxy.as_ref().and_then(|n| self.inputs.secrets.get(n)) {
            // Never the address in the failure: it may carry credentials.
            let invalid = || fail("proxy_invalid", json!({ "name": f.proxy }));
            let p = reqwest::Url::parse(raw).map_err(|_| invalid())?;
            if !matches!(p.scheme(), "http" | "https") {
                return Err(invalid());
            }
            if let Some(code) = pnex_core::egress::check_url(&p) {
                return Err(fail(code, json!({ "name": f.proxy })));
            }
            req.proxy = Some(p);
        }
        if let Some(sec) = &f.secret {
            self.host_in(&url, false)?;
            let value = match &sec.token {
                Some(t) => self.token(t, every).await?,
                None => self
                    .inputs
                    .secrets
                    .get(&sec.name)
                    .filter(|v| !v.is_empty())
                    .cloned()
                    .ok_or_else(|| fail("secret_required", json!({ "name": sec.name })))?,
            };
            let value = &value;
            match (&sec.param, &sec.header) {
                (Some(p), _) => req.secret_query = Some((p.clone(), value.clone())),
                (None, Some(h)) => {
                    let v = match &sec.scheme {
                        Some(s) => format!("{s} {value}"),
                        None => value.clone(),
                    };
                    req.headers.push((h.clone(), v));
                }
                (None, None) => return Err(fail("secret_required", json!({ "name": sec.name }))),
            }
        }
        // A JSON object, or its text (a column a `sql` step built).
        let json_body = match f.json_from.as_ref().and_then(|c| row.cols.get(c)) {
            Some(Value::String(t)) => Some(
                serde_json::from_str::<Value>(t)
                    .map_err(|_| fail("invalid_value", json!({ "name": "json_from" })))?,
            ),
            other => other.cloned(),
        };
        let body = match (f.method, json_body) {
            (Method::Get, _) => self.transport.get(&url, &req).await?,
            (Method::Post, Some(b)) => self.transport.post_json(&url, &b, &req).await?,
            (Method::Post, None) => {
                let fields: Vec<(String, String)> = f
                    .form_from
                    .as_ref()
                    .and_then(|c| row.cols.get(c))
                    .and_then(Value::as_object)
                    .map(|o| {
                        o.iter()
                            .map(|(k, v)| {
                                let v = v.as_str().map_or_else(|| v.to_string(), str::to_string);
                                (k.clone(), v)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let referer = row.text("url").and_then(|u| reqwest::Url::parse(&u).ok());
                self.transport
                    .post_form(&url, referer.as_ref(), &fields, &req)
                    .await?
            }
        };
        let Some(body) = body else {
            if f.missing_is_empty {
                return Ok(None);
            }
            return Err(fail("not_found", json!({ "url": url.as_str() })));
        };
        if body.len() == 0 {
            return Ok(None);
        }
        let body = Arc::new(body);
        let sha = match &f.checksum_url {
            None => None,
            Some(_) => {
                let b = body.clone();
                Some(blocking(move || b.sha256()).await?)
            }
        };
        if let (Some(t), Some(sha)) = (&f.checksum_url, &sha) {
            let curl = reqwest::Url::parse(&filled(t, true)?)
                .map_err(|_| fail("invalid_value", json!({ "name": "checksum_url" })))?;
            self.hosts_allow(&curl)?;
            // A file published without its checksum is read unchecked.
            let small = Req {
                every_ms: every,
                max_bytes: 4096,
                ..Default::default()
            };
            if let Some(text) = self.transport.get(&curl, &small).await? {
                let text = String::from_utf8_lossy(&text.bytes(4096)?).into_owned();
                let want = text
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if &want != sha {
                    return Err(fail("checksum", json!({ "url": url.as_str() })));
                }
            }
        }
        if f.skip_if_unchanged {
            let b = body.clone();
            let sha = blocking(move || b.fingerprint()).await?;
            let key = format!("{}:{url}", f.as_);
            if self.inputs.shas.get(&key) == Some(&sha) {
                return Ok(None);
            }
            self.fresh_shas.insert(key, sha);
        }
        let mut next = row.clone();
        next.cols
            .insert("url".into(), Value::String(url.to_string()));
        if let Some(n) = page {
            next.cols
                .insert("page".into(), Value::String(n.to_string()));
        }
        next.file = Some(body);
        Ok(Some(next))
    }

    /// An empty table with the columns its step declares: the axes of an
    /// enumeration (text), the columns of a read. `None` for another step.
    fn empty_of(&self, name: &str) -> Option<Arc<blob::Batches>> {
        use arrow_schema::{DataType, Field, Schema};
        let fields: Vec<Field> = match self.doc.steps.iter().find(|s| s.output() == Some(name)) {
            Some(Step::Enumerate(e)) => e
                .cross
                .iter()
                .flat_map(|a| {
                    let extra: Vec<String> = a
                        .objects
                        .iter()
                        .flat_map(|o| o.title.iter().chain(&o.columns).cloned())
                        .collect();
                    std::iter::once(a.as_.clone())
                        .chain(a.derive.keys().cloned())
                        .chain(extra)
                })
                .map(|n| Field::new(n, DataType::Utf8, true))
                .collect(),
            Some(Step::Read(r)) if !pnex_pipeline_read::fields(r).is_empty() => {
                pnex_pipeline_read::fields(r)
            }
            // A navigation that extracted nothing.
            Some(Step::Browse(_)) => ["name", "text"]
                .map(|n| Field::new(n, DataType::Utf8, true))
                .to_vec(),
            _ => return None,
        };
        Some(blob::Batches::of(Arc::new(Schema::new(fields)), Vec::new()))
    }

    /// The files of a table: those of its batches, or its rows as text.
    async fn files(t: &Table) -> Result<Vec<Arc<blob::Batches>>, Failure> {
        match t {
            Table::Batches(b) => Ok(b.clone()),
            Table::Rows(r) => {
                let r = r.clone();
                blocking(move || blob::rows_batch(&r)).await
            }
        }
    }

    fn rows<'t>(tables: &'t HashMap<String, Table>, name: &str) -> Result<&'t [Row], Failure> {
        match tables.get(name) {
            Some(Table::Rows(r)) => Ok(r),
            _ => Err(fail("not_rows", json!({ "table": name }))),
        }
    }

    /// The rows an enumeration or a fetch walks: a query's or a call's
    /// result is read back as rows, its values as text.
    async fn walked(tables: &HashMap<String, Table>, name: &str) -> Result<Vec<Row>, Failure> {
        let files = match tables.get(name) {
            Some(Table::Rows(r)) => return Ok(r.clone()),
            Some(Table::Batches(files)) => files.clone(),
            None => return Err(fail("not_rows", json!({ "table": name }))),
        };
        let name = name.to_string();
        blocking(move || {
            let mut out = Vec::new();
            for f in files {
                for b in f.read()? {
                    let records = crate::services::datasets::parquet::records(&b?)
                        .map_err(|_| fail("unreadable", json!({ "table": name })))?;
                    for r in records {
                        if out.len() >= ENUMERATE_MAX {
                            return Err(fail("too_many_rows", json!({ "max": ENUMERATE_MAX })));
                        }
                        let cols = match r {
                            Value::Object(o) => o,
                            _ => Map::new(),
                        };
                        out.push(Row { cols, file: None });
                    }
                }
            }
            Ok(out)
        })
        .await
    }

    /// One step over the working tables: its table, `None` for a write.
    async fn step(
        &mut self,
        step: &Step,
        tables: &HashMap<String, Table>,
        written: &mut u64,
    ) -> Result<Option<Table>, Failure> {
        let out = match step {
            Step::Enumerate(e) => Table::Rows(
                enumerate(
                    e,
                    self.inputs,
                    match &e.for_each {
                        Some(t) => Self::walked(tables, t).await?,
                        None => vec![Row::default()],
                    },
                )?
                .into_iter()
                .map(|(_, r)| r)
                .collect(),
            ),
            Step::Fetch(f) => {
                let input = match &f.for_each {
                    Some(t) => Self::walked(tables, t).await?,
                    None => vec![Row::default()],
                };
                Table::Rows(self.fetch(f, input).await?)
            }
            Step::Connector(c) => Table::Rows(self.sink.connector(c, self.doc).await?),
            // Never in a run: Arroyo computes it (D1607).
            Step::Stream(_) => {
                return Err(fail(pnex_core::err_codes::PIPELINE_CONTINUOUS, Value::Null))
            }
            Step::Extract(e) => {
                let input = Self::rows(tables, &e.from)?.to_vec();
                Table::Rows(self.sql.extract(e, input).await?)
            }
            Step::Unpack(u) => {
                let input = Self::rows(tables, &u.from)?.to_vec();
                Table::Rows(self.sql.unpack(u, input).await?)
            }
            Step::Read(r) => {
                let mut input = Self::rows(tables, &r.from)?.to_vec();
                // A column's value may name the run's day or instant.
                for row in &mut input {
                    for name in ["run_date", "run_now"] {
                        if let Some(v) = lookup(&Row::default(), self.inputs, name) {
                            row.cols.entry(name).or_insert(Value::String(v));
                        }
                    }
                }
                Table::Batches(self.sql.read(r, input).await?)
            }
            Step::Write(w) => {
                let batches = match tables.get(&w.from) {
                    Some(t) => Self::files(t).await?,
                    None => return Err(fail("not_rows", json!({ "table": w.from }))),
                };
                if let Some(t) = &w.table {
                    let batches = match &t.by {
                        Some(by) => self.with_unmoved(t, by, batches).await?,
                        None if t.key.is_empty() => batches,
                        None => self.unseen(t, batches).await?,
                    };
                    self.check(t, &batches).await?;
                    // shortcut: a document that appends one item to one table in two steps would
                    // lose the second when the run dies between them; name the step if one does.
                    let landed = match &self.item {
                        Some(item) if t.key.is_empty() && t.by.is_none() && !t.replace => {
                            self.sink.landed(&t.name, item).await?
                        }
                        _ => false,
                    };
                    if landed {
                        *written += batches.iter().map(|b| b.rows).sum::<u64>();
                    } else if batches.iter().any(|b| b.rows > 0) {
                        let read = self.origins.get(&w.from).cloned().unwrap_or_default();
                        match self.held.as_mut().filter(|_| t.once_per_run) {
                            Some(held) => {
                                *written += batches.iter().map(|b| b.rows).sum::<u64>();
                                held.push(Held {
                                    target: t.clone(),
                                    batches,
                                    read,
                                });
                            }
                            None => {
                                let items = Vec::from_iter(self.item.clone());
                                *written += self.sink.append(t, batches, &read, &items).await?;
                            }
                        }
                    }
                    self.sink.end_turn().await;
                } else if let Some(t) = &w.time_ranges {
                    let rows = blocking(move || records_of(&batches)).await?;
                    *written += self.sink.ranges(t, rows).await?;
                } else if let Some(m) = &w.media {
                    let rows = blocking(move || records_of(&batches)).await?;
                    *written += self.sink.media(m, rows).await?;
                } else if let Some(p) = &w.proposals {
                    let rows = blocking(move || records_of(&batches)).await?;
                    *written += self.sink.proposals(p, rows).await?;
                } else if w.detections.is_some() {
                    let rows = blocking(move || records_of(&batches)).await?;
                    *written += self.sink.detections(rows).await?;
                } else if w.ask.is_some() {
                    let rows = blocking(move || records_of(&batches)).await?;
                    *written += self.sink.ask(rows).await?;
                } else if let Some(o) = &w.objects {
                    let rows = blocking(move || records_of(&batches)).await?;
                    *written += self.sink.objects(&w.from, o, rows).await?;
                } else {
                    return Err(fail("step_unsupported", json!({ "step": "write" })));
                }
                return Ok(None);
            }
            Step::Sql(q) => {
                // The working tables the query names, as whole words.
                let words: std::collections::HashSet<&str> = q
                    .sql
                    .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .collect();
                let mut staged = Vec::new();
                let mut unknown_empty = false;
                let mut origins = std::collections::BTreeSet::new();
                for (name, t) in tables {
                    if !words.contains(name.as_str()) {
                        continue;
                    }
                    origins.extend(self.origins.get(name).into_iter().flatten().cloned());
                    let files = match t {
                        // An empty table keeps the columns its step declares:
                        // `WHERE NOT EXISTS (SELECT 1 FROM it)` still reads.
                        _ if t.is_empty() => match self.empty_of(name) {
                            Some(f) => vec![f],
                            None => {
                                unknown_empty = true;
                                continue;
                            }
                        },
                        t => Self::files(t).await?,
                    };
                    if files.is_empty() {
                        continue;
                    }
                    staged.push((name.clone(), files));
                }
                // Tables of the org: given by the sink, read by the worker, or
                // missing (empty with the declared columns, else no row).
                let mut org_tables = std::collections::BTreeMap::new();
                for (alias, name) in &q.tables {
                    if let Some(file) = self.sink.org_table(name).await? {
                        staged.push((alias.clone(), vec![file]));
                    } else if self.sink.has_table(name).await? {
                        org_tables.insert(alias.clone(), name.clone());
                        origins.insert(name.clone());
                    } else if let Some(cols) = q.columns.get(alias) {
                        staged.push((alias.clone(), vec![empty_text(cols)]));
                    } else {
                        unknown_empty = true;
                    }
                }
                self.origins.insert(q.as_.clone(), origins);
                // A table with no row and no declared column: the query gives no row.
                Table::Batches(match unknown_empty {
                    true => Vec::new(),
                    false => self.sql.run(&q.sql, staged, &org_tables).await?,
                })
            }
            Step::Call(c) => {
                let code =
                    self.inputs.functions.get(&c.function).ok_or_else(|| {
                        fail("function_unknown", json!({ "function": c.function }))
                    })?;
                let input = match tables.get(&c.from) {
                    None => return Err(fail("unknown_table", json!({ "table": c.from }))),
                    Some(t) if t.is_empty() => Vec::new(),
                    Some(t) => Self::files(t).await?,
                };
                // The pack settings the document reads, as `pack_setting` gives them.
                let settings: serde_json::Map<String, Value> = self
                    .inputs
                    .settings
                    .iter()
                    .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                    .collect();
                Table::Batches(self.sql.call(code, &settings, input).await?)
            }
            Step::Model(m) => {
                let ex = self.inputs.extractors.get(&m.extractor).ok_or_else(|| {
                    fail("extractor_unknown", json!({ "extractor": m.extractor }))
                })?;
                let rows = match tables.get(&m.from) {
                    None => return Err(fail("unknown_table", json!({ "table": m.from }))),
                    Some(Table::Rows(r)) => r.iter().map(|r| r.cols.clone()).collect(),
                    Some(Table::Batches(files)) => {
                        let files = files.clone();
                        blocking(move || records_of(&files)).await?
                    }
                };
                Table::Rows(self.sink.model(m, ex, rows).await?)
            }
            Step::Browse(b) => {
                let (Some(item), Some(Table::Rows(rows))) = (
                    self.item.clone(),
                    b.for_each.as_ref().and_then(|t| tables.get(t)),
                ) else {
                    return Err(fail("browse_position", Value::Null));
                };
                let Some(row) = rows.first() else {
                    return Ok(Some(Table::Rows(Vec::new())));
                };
                match self.sink.browse(b, &self.doc.hosts, row, &item).await? {
                    Some(extracts) => Table::Rows(extracts),
                    None => return Err(fail(WAITING, Value::Null)),
                }
            }
        };
        Ok(Some(out))
    }

    /// Runs the steps from `from` on; the rows written.
    pub async fn pass(
        &mut self,
        from: usize,
        mut tables: HashMap<String, Table>,
    ) -> Result<u64, Failure> {
        let doc = self.doc;
        let mut written = 0;
        for step in &doc.steps[from..] {
            let before = written;
            let began = std::time::Instant::now();
            let result = self.step(step, &tables, &mut written).await;
            let counts = self.sink.take_counts();
            if let Some(j) = self.journal.as_deref_mut() {
                let mut r = StepRecord::of(step, &result, written - before);
                r.counts = counts;
                r.ms = began.elapsed().as_millis() as u64;
                j.push(r);
            }
            let Some(out) = result? else { continue };
            let name = step.output().unwrap_or_default().to_string();
            // A `sql` step sets its own: only its text names what it reads.
            if !matches!(step, Step::Sql(_)) {
                let from = step
                    .inputs()
                    .into_iter()
                    .filter_map(|t| self.origins.get(t));
                let from = from.flatten().cloned().collect();
                self.origins.insert(name.clone(), from);
            }
            if let Some(keep) = self.keep.as_deref_mut() {
                keep.entry(name.clone()).or_default().push(out.clone());
            }
            tables.insert(name, out);
        }
        Ok(written)
    }
}

/// Resumes a row its navigation paused (D995): the steps after `browse`,
/// with the row and the navigation's extracts (`None`: it failed). The new
/// state of the row, its failure, the rows written.
#[allow(clippy::too_many_arguments)]
pub async fn resume<T: Transport, S: Sink, Q: sql::SqlRunner>(
    doc: &Document,
    inputs: &Inputs,
    transport: &T,
    sink: &mut S,
    sql: &Q,
    previous: Option<&track::Item>,
    key: &str,
    row: Map<String, Value>,
    extracts: Option<Vec<Row>>,
) -> (track::Item, Option<Failure>, u64) {
    let now_us = inputs.now.and_utc().timestamp_micros();
    let (Some(Step::Enumerate(e)), Some(Step::Browse(b))) = (doc.steps.first(), doc.steps.get(1))
    else {
        let f = fail("browse_position", Value::Null);
        let item = track::after(
            key,
            previous,
            track::State::Failed,
            false,
            None,
            None,
            now_us,
        );
        return (item, Some(f), 0);
    };
    let settled = e.empty == pnex_core::pipeline::doc::Empty::Settled;
    let Some(extracts) = extracts else {
        let item = track::after(
            key,
            previous,
            track::State::Failed,
            settled,
            e.retry_days,
            e.again_days,
            now_us,
        );
        return (item, Some(fail("browse_failed", Value::Null)), 0);
    };
    let mut exec = Exec {
        doc,
        transport,
        sink,
        sql,
        inputs,
        keep: None,
        journal: None,
        fresh_shas: HashMap::new(),
        tokens: HashMap::new(),
        item: Some(key.to_string()),
        origins: HashMap::new(),
        held: None,
    };
    let tables = HashMap::from([
        (
            e.as_.clone(),
            Table::Rows(vec![Row {
                cols: row,
                file: None,
            }]),
        ),
        (b.as_.clone(), Table::Rows(extracts)),
    ]);
    let (state, failure, rows) = match exec.pass(2, tables).await {
        Ok(0) => (track::State::Empty, None, 0),
        Ok(n) => (track::State::Done, None, n),
        Err(f) => (track::State::Failed, Some(f), 0),
    };
    let item = track::after(
        key,
        previous,
        state,
        settled,
        e.retry_days,
        e.again_days,
        now_us,
    );
    (item, failure, rows)
}

async fn blocking<R: Send + 'static>(
    f: impl FnOnce() -> Result<R, Failure> + Send + 'static,
) -> Result<R, Failure> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| fail("internal", Value::Null))?
}

/// The outcome of a run: the new state of each row taken, and of the run.
#[derive(Debug, Default)]
pub struct RunOutcome {
    /// (item, state, failure) of each row taken.
    pub items: Vec<(track::Item, Option<Failure>, u64)>,
    pub written: u64,
    pub fresh_shas: HashMap<String, String>,
    /// A failure outside any row (an untracked run, a bad enumeration).
    pub failure: Option<Failure>,
    /// Partition and period of each row taken, by key (D1078).
    pub places: HashMap<String, (String, Option<String>)>,
    /// The progress of a tracked enumeration after the run (D1078).
    pub progress: Option<Vec<PartitionProgress>>,
    /// Key, partition and period of each enumerated row: kept `pending`
    /// until asked (D1081).
    pub enumerated: Option<Vec<(String, String, Option<String>)>>,
}

/// The progress of one partition of a tracked enumeration (D1078).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PartitionProgress {
    /// Values of the axes but the periods ones, joined by `/`.
    pub label: String,
    pub axes: Map<String, Value>,
    /// Rank of its first row in the enumeration: the order rows never asked
    /// are taken in.
    pub ord: u32,
    pub total: u32,
    pub done: u32,
    pub empty: u32,
    pub failed: u32,
    pub waiting: u32,
    pub pending: u32,
    /// The last period before which every row is done or settled empty.
    pub complete_through: Option<String>,
    pub last_done: Option<String>,
}

/// The partition (values of the axes that are not periods) and the period
/// of an enumerated row on the progress axis (D1078, D1087). An enumeration
/// of periods only is one partition; without a periods axis, rows have no
/// period.
pub fn place(e: &Enumerate, row: &Row) -> (String, Map<String, Value>, Option<String>) {
    let text = |a: &Axis| {
        row.cols
            .get(&a.as_)
            .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
            .unwrap_or_default()
    };
    let mut axes = Map::new();
    let mut labels = Vec::new();
    // A queue of asked rows is no partition: each row would be one, kept forever.
    for a in e
        .cross
        .iter()
        .filter(|a| a.periods.is_none() && a.asked.is_none())
    {
        labels.push(text(a));
        axes.insert(a.as_.clone(), Value::String(text(a)));
    }
    (labels.join("/"), axes, e.progress_axis().map(text))
}

/// Counts the rows of each partition by state, in enumeration order:
/// `known` holds the states before the run, `taken` those it set.
pub fn progress(
    e: &Enumerate,
    rows: &[(String, Row)],
    known: &HashMap<String, track::Item>,
    taken: &HashMap<&str, &track::Item>,
) -> Vec<PartitionProgress> {
    let mut out: Vec<PartitionProgress> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    // A partition stops being complete at its first unfinished row.
    let mut open: Vec<bool> = Vec::new();
    for (key, row) in rows {
        let (label, axes, period) = place(e, row);
        let i = *index.entry(label.clone()).or_insert_with(|| {
            out.push(PartitionProgress {
                label,
                axes,
                ord: out.len() as u32,
                ..Default::default()
            });
            open.push(true);
            out.len() - 1
        });
        let p = &mut out[i];
        p.total += 1;
        let item = taken.get(key.as_str()).copied().or_else(|| known.get(key));
        let finished = match item {
            None => {
                p.pending += 1;
                false
            }
            Some(it) => match it.state {
                track::State::Done => {
                    p.done += 1;
                    p.last_done.clone_from(&period);
                    true
                }
                track::State::Empty => {
                    p.empty += 1;
                    // Settled: never asked again.
                    it.retry_after_us.is_none()
                }
                track::State::Failed => {
                    p.failed += 1;
                    false
                }
                track::State::Waiting => {
                    p.waiting += 1;
                    false
                }
            },
        };
        if !finished {
            open[i] = false;
        } else if open[i] {
            p.complete_through.clone_from(&period);
        }
    }
    out
}

/// What one tracked item's pass gave, with what it kept for the run.
struct ItemPass {
    key: String,
    cols: Map<String, Value>,
    place: (String, Option<String>),
    result: Result<u64, Failure>,
    fresh_shas: HashMap<String, String>,
    keep: Option<HashMap<String, Vec<Table>>>,
    journal: Option<Vec<StepRecord>>,
    held: Vec<Held>,
}

/// Runs the document's steps for one tracked item on `sink`.
#[allow(clippy::too_many_arguments)]
async fn item_pass<T: Transport, S: Sink, Q: sql::SqlRunner>(
    doc: &Document,
    inputs: &Inputs,
    transport: &T,
    sink: &mut S,
    sql: &Q,
    e: &pnex_core::pipeline::doc::Enumerate,
    key: String,
    row: Row,
    place: (String, Option<String>),
    keep_on: bool,
    journal_on: bool,
) -> ItemPass {
    let mut keep = keep_on.then(HashMap::<String, Vec<Table>>::new);
    let mut journal = journal_on.then(Vec::new);
    if let Some(k) = keep.as_mut() {
        k.entry(e.as_.clone())
            .or_default()
            .push(Table::Rows(vec![row.clone()]));
    }
    let cols = row.cols.clone();
    let mut exec = Exec {
        doc,
        transport,
        sink,
        sql,
        inputs,
        keep: keep.as_mut(),
        journal: journal.as_mut(),
        fresh_shas: HashMap::new(),
        tokens: HashMap::new(),
        item: Some(key.clone()),
        origins: HashMap::new(),
        held: Some(Vec::new()),
    };
    let tables = HashMap::from([(e.as_.clone(), Table::Rows(vec![row]))]);
    let result = exec.pass(1, tables).await;
    let fresh_shas = exec.fresh_shas;
    let held = exec.held.unwrap_or_default();
    ItemPass {
        key,
        cols,
        place,
        result,
        fresh_shas,
        keep,
        journal,
        held,
    }
}

/// Runs a document once. A tracked first step (D937) gives the rows: the
/// run takes those due (`known` holds their states), each through the
/// other steps on its own, so that a failing row never stops the others;
/// only a source pushing back ([`throttled`]) ends the run there.
#[allow(clippy::too_many_arguments)]
pub async fn run<T: Transport, S: Sink, Q: sql::SqlRunner>(
    doc: &Document,
    inputs: &Inputs,
    transport: &T,
    sink: &mut S,
    sql: &Q,
    known: &HashMap<String, track::Item>,
    max_items: Option<usize>,
    mut keep: Option<&mut HashMap<String, Vec<Table>>>,
    mut journal: Option<&mut Vec<StepRecord>>,
) -> RunOutcome {
    let mut outcome = RunOutcome::default();
    let unset = |k: &String| inputs.settings.get(k).is_none_or(|v| v.trim().is_empty());
    if doc.requires.iter().any(unset) {
        return outcome;
    }
    let tracked = match doc.steps.first() {
        Some(Step::Enumerate(e)) if e.track => Some(e),
        _ => None,
    };
    let now_us = inputs.now.and_utc().timestamp_micros();
    let Some(e) = tracked else {
        let mut exec = Exec {
            doc,
            transport,
            sink,
            sql,
            inputs,
            keep,
            journal,
            fresh_shas: HashMap::new(),
            tokens: HashMap::new(),
            item: None,
            origins: HashMap::new(),
            held: None,
        };
        match exec.pass(0, HashMap::new()).await {
            Ok(n) => outcome.written = n,
            Err(f) => outcome.failure = Some(f),
        }
        outcome.fresh_shas = exec.fresh_shas;
        return outcome;
    };
    let rows = match enumerate(e, inputs, vec![Row::default()]) {
        Ok(r) => r,
        Err(f) => {
            outcome.failure = Some(f);
            return outcome;
        }
    };
    let keys: Vec<String> = rows.iter().map(|(k, _)| k.clone()).collect();
    let asked = e.cross.iter().any(|a| a.asked.is_some());
    // Rows asked explicitly (a route, a pipeline_ask node) are all taken unless
    // the document caps them: a silent default cap dropped the rest (D999).
    let default_cap = if asked {
        usize::MAX
    } else {
        PER_RUN_DEFAULT as usize
    };
    let budget = max_items.unwrap_or(e.per_run.map_or(default_cap, |n| n as usize));
    // Rows asked by a start are taken whatever they did before, unless a
    // navigation still runs for them (D996).
    let due: Vec<String> = if asked {
        keys.iter()
            .filter(|k| {
                known
                    .get(*k)
                    .is_none_or(|i| i.state != track::State::Waiting)
            })
            .take(budget)
            .cloned()
            .collect()
    } else {
        track::due(&keys, known, now_us, budget)
            .into_iter()
            .map(str::to_string)
            .collect()
    };
    let by_key: HashMap<&str, &Row> = rows.iter().map(|(k, r)| (k.as_str(), r)).collect();
    let settled = e.empty == pnex_core::pipeline::doc::Empty::Settled;
    let live = |f: &dyn Fn(&mut Live)| {
        if let Some(l) = &inputs.live {
            f(&mut l.lock().unwrap_or_else(|p| p.into_inner()));
        }
    };
    // No other live run reads them (D1086).
    let due = match sink.reserve(due).await {
        Ok(d) => d,
        Err(f) => {
            outcome.failure = Some(f);
            return outcome;
        }
    };
    let (keep_on, journal_on) = (keep.is_some(), journal.is_some());
    let start = |key: &String| {
        let row = by_key[key.as_str()].clone();
        let (partition, axes, period) = place(e, &row);
        let current = json!({ "label": partition, "partition": axes, "period": period });
        live(&|l| l.current = Some(current.clone()));
        (row, (partition, period))
    };
    // Items read at once each write through a sink of their own (D1086).
    let width = inputs.items_at_once.max(1);
    let parallel = width > 1 && sink.fork().is_some();
    let mut passes = Vec::new();
    if parallel {
        use futures_util::StreamExt;
        let shared = &*sink;
        let forked: Vec<(ItemPass, S)> = futures_util::stream::iter(due.into_iter().map(|key| {
            let (row, place) = start(&key);
            let mut fork = shared.fork().expect("a sink that forked once forks again");
            async move {
                let p = item_pass(
                    doc, inputs, transport, &mut fork, sql, e, key, row, place, keep_on, journal_on,
                )
                .await;
                (p, fork)
            }
        }))
        .buffered(width)
        .collect()
        .await;
        for (p, fork) in forked {
            sink.join(fork);
            passes.push(p);
        }
    } else {
        for key in due {
            let (row, place) = start(&key);
            let p = item_pass(
                doc, inputs, transport, sink, sql, e, key, row, place, keep_on, journal_on,
            )
            .await;
            let stop = matches!(&p.result, Err(f) if throttled(f));
            passes.push(p);
            // The rest waits for a later run.
            if stop {
                break;
            }
        }
    }
    // One transaction per table for the rows read in full (D1333).
    let mut tables: std::collections::BTreeMap<String, (Held, Vec<String>)> = Default::default();
    let mut waiting = std::collections::HashSet::new();
    for p in passes.iter_mut().filter(|p| p.result.is_ok()) {
        for h in p.held.drain(..) {
            waiting.insert(p.key.clone());
            match tables.get_mut(&h.target.name) {
                Some((t, items)) => {
                    t.batches.extend(h.batches);
                    t.read.extend(h.read);
                    items.push(p.key.clone());
                }
                None => {
                    tables.insert(h.target.name.clone(), (h, vec![p.key.clone()]));
                }
            }
        }
    }
    for (t, items) in tables.into_values() {
        if let Err(f) = sink.append(&t.target, t.batches, &t.read, &items).await {
            // Left unmarked, they are read again by a later run.
            passes.retain(|p| !waiting.contains(&p.key));
            outcome.failure = Some(f);
            break;
        }
    }
    for p in passes {
        outcome.fresh_shas.extend(p.fresh_shas);
        if let (Some(k), Some(mine)) = (keep.as_deref_mut(), p.keep) {
            for (name, tables) in mine {
                k.entry(name).or_default().extend(tables);
            }
        }
        if let (Some(j), Some(mine)) = (journal.as_deref_mut(), p.journal) {
            j.extend(mine);
        }
        let (state, failure, rows) = match p.result {
            Ok(0) => (track::State::Empty, None, 0),
            Ok(n) => (track::State::Done, None, n),
            // The row is kept for the resume: its navigation runs (D995).
            Err(f) if f.code == WAITING => (
                track::State::Waiting,
                Some(fail(WAITING, json!({ "row": p.cols }))),
                0,
            ),
            // Left unmarked so a source's bad hour never adds to its failure
            // count; the first one is the run's.
            Err(f) if throttled(&f) => {
                outcome.failure.get_or_insert(f);
                continue;
            }
            Err(f) => (track::State::Failed, Some(f), 0),
        };
        outcome.places.insert(p.key.clone(), p.place);
        outcome.written += rows;
        live(&|l| {
            l.items += 1;
            l.rows += rows;
            match state {
                track::State::Done => l.done += 1,
                track::State::Empty => l.empty += 1,
                track::State::Failed => l.failed += 1,
                track::State::Waiting => {}
            }
        });
        let item = track::after(
            &p.key,
            known.get(&p.key),
            state,
            settled,
            e.retry_days,
            e.again_days,
            now_us,
        );
        outcome.items.push((item, failure, rows));
    }
    live(&|l| l.current = None);
    // Rows asked by a start are a selection, not the enumeration's progress.
    if !asked {
        let taken: HashMap<&str, &track::Item> = outcome
            .items
            .iter()
            .map(|(i, _, _)| (i.key.as_str(), i))
            .collect();
        outcome.progress = Some(progress(e, &rows, known, &taken));
        outcome.enumerated = Some(
            rows.iter()
                .map(|(k, r)| {
                    let (partition, _, period) = place(e, r);
                    (k.clone(), partition, period)
                })
                .collect(),
        );
    }
    outcome
}
