//! Pipelines (pipelines.md D571): the document, its validation and the
//! DTOs of the API. Pure, wasm-safe. The YAML is parsed by the callers.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub const NAME_MAX: usize = 255;
pub const DOCUMENT_MAX_BYTES: usize = 1024 * 1024;
pub const CHECK_COLUMNS_MAX: usize = 32;
/// How long a replaced version of an output stays readable, when its transform says nothing.
pub const RETAIN_DAYS_DEFAULT: u16 = 90;
pub const RETAIN_DAYS_MAX: u16 = 3650;
/// Steps of one build: everything an org could chain together.
pub const BUILD_STEPS_MAX: usize = 200;

/// What a computed result must hold before it is committed (D576).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct Checks {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_rows: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rows: Option<u64>,
    /// Columns that together identify a row.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unique: Vec<String>,
    /// Column → highest share of null or blank values, in percent.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub max_empty_pct: BTreeMap<String, u8>,
    /// Highest fall in rows against the current version, in percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_drop_pct: Option<u8>,
    /// Refuses a result whose columns differ from the current version.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub same_columns: bool,
}

impl Checks {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn violations(&self, at: &str, bad: &mut impl FnMut(String, &str)) {
        if let (Some(min), Some(max)) = (self.min_rows, self.max_rows) {
            if min > max {
                bad(format!("{at}.min_rows"), "invalid");
            }
        }
        if self.unique.len() > CHECK_COLUMNS_MAX {
            bad(
                format!("{at}.unique"),
                &format!("max_items:{CHECK_COLUMNS_MAX}"),
            );
        }
        if self.max_empty_pct.len() > CHECK_COLUMNS_MAX {
            bad(
                format!("{at}.max_empty_pct"),
                &format!("max_items:{CHECK_COLUMNS_MAX}"),
            );
        }
        for (i, c) in self.unique.iter().enumerate() {
            if !valid_name(c) {
                bad(format!("{at}.unique.{i}"), "invalid");
            }
        }
        for (c, pct) in &self.max_empty_pct {
            if !valid_name(c) || *pct > 100 {
                bad(format!("{at}.max_empty_pct.{c}"), "invalid");
            }
        }
        if self.max_drop_pct.is_some_and(|p| p > 100) {
            bad(format!("{at}.max_drop_pct"), "invalid");
        }
    }
}

/// The outcome of one check, kept on the transaction (D576).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CheckResult {
    /// `min_rows`, `max_rows`, `unique`, `max_empty_pct`, `max_drop_pct` or
    /// `same_columns`.
    pub check: String,
    /// The column concerned, when the check has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<String>,
    pub passed: bool,
    /// What was measured, as a number or a list of columns.
    pub value: String,
    /// What was allowed.
    pub limit: String,
}

pub fn check(
    name: &str,
    column: Option<String>,
    passed: bool,
    value: impl std::fmt::Display,
    limit: impl std::fmt::Display,
) -> CheckResult {
    CheckResult {
        check: name.into(),
        column,
        passed,
        value: value.to_string(),
        limit: limit.to_string(),
    }
}

/// The share, rounded up: 1 row in a million is not 0 %.
pub fn percent(part: i64, whole: i64) -> i64 {
    if whole <= 0 {
        return 0;
    }
    (part.saturating_mul(100) + whole - 1) / whole
}

/// Column names come from the document: quoted, and only asked about once found in
/// the schema of the result.
fn quoted(column: &str) -> String {
    format!("\"{}\"", column.replace('"', "\"\""))
}

/// Groups of `columns` held by more than one row of the table `result`.
pub fn duplicates_sql(columns: &[String]) -> String {
    let keys = columns
        .iter()
        .map(|c| quoted(c))
        .collect::<Vec<_>>()
        .join(", ");
    format!("SELECT count(*) FROM (SELECT 1 FROM result GROUP BY {keys} HAVING count(*) > 1) d")
}

/// Rows of the table `result` whose `column` is null or blank.
pub fn empty_sql(column: &str) -> String {
    let c = quoted(column);
    format!(
        "SELECT coalesce(sum(CASE WHEN {c} IS NULL OR btrim(CAST({c} AS VARCHAR)) = '' \
         THEN 1 ELSE 0 END), 0) FROM result"
    )
}

/// A problem of a document: where, and a machine token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineViolation {
    pub path: String,
    pub token: String,
}

fn valid_name(s: &str) -> bool {
    !s.trim().is_empty() && s.chars().count() <= NAME_MAX
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Pipeline {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub name: String,
    pub version: i32,
    /// The document, in YAML.
    pub document: String,
    /// When it runs on its own, with what it depends on (D575): as
    /// [`PipelineSchedule`] takes it.
    pub recurrence: Option<serde_json::Value>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub next_run_at: Option<String>,
    /// The site rule it is, when it is one: an asked row, then a navigation
    /// (PE5.5). The "Web sites" page edits it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<crate::site_recipe::Recipe>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub created_at: String,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub updated_at: String,
}

/// When a pipeline runs on its own. `null` stops it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineSchedule {
    /// A duration from `5m` to `24h` (one run each), or whole days:
    /// `{"start": "2026-01-01", "every": 1, "unit": "week"}`.
    pub recurrence: Option<serde_json::Value>,
}

/// Bounds of a schedule given as a duration; past a day, `Recurrence` says it.
const SCHEDULE_MS: std::ops::RangeInclusive<u64> = 5 * 60_000..=24 * 3_600_000;

/// The milliseconds between two runs of a schedule given as a duration (`15m`).
pub fn schedule_ms(recurrence: &serde_json::Value) -> Option<u64> {
    crate::pipeline::doc::duration_ms(recurrence.as_str()?).filter(|ms| SCHEDULE_MS.contains(ms))
}

/// An absent field is `None`, `null` is `Some(None)`.
fn some_null<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<serde_json::Value>>, D::Error> {
    Option::deserialize(d).map(Some)
}

/// A document to check without saving it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineDraft {
    /// The document, in YAML.
    pub document: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineInput {
    pub name: String,
    /// The document, in YAML.
    pub document: String,
    /// When it runs on its own, as `PUT …/schedule` takes it; absent = never.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recurrence: Option<serde_json::Value>,
}

/// A new version, written over the version that was read.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineUpdate {
    pub document: String,
    pub expected_version: i32,
    /// When it runs on its own, as `PUT …/schedule` takes it: `null` stops
    /// it, absent = unchanged.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some_null"
    )]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<serde_json::Value>))]
    pub recurrence: Option<Option<serde_json::Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineVersion {
    pub version: i32,
    pub document: String,
    #[serde(flatten)]
    pub provenance: crate::provenance::Provenance,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub created_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum PipelineRunState {
    Queued,
    Running,
    Done,
    Failed,
}

/// Continuous pipelines of an org at once: each holds a process of the worker.
pub const STREAMS_MAX: i64 = 3;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum PipelineStreamState {
    /// Waits for a worker, or for its first checkpoint.
    Starting,
    Running,
    /// No checkpoint came in time: started again from the last one.
    Restarting,
    Failed,
    #[default]
    Stopped,
}

/// Where a continuous pipeline stands (D1607).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineStream {
    pub state: PipelineStreamState,
    /// Version it runs, `null` when it was never started.
    pub version: Option<i32>,
    /// Machine code of a failure, or of rows lost while it goes on.
    pub code: Option<String>,
    /// Arguments of `code`.
    pub args: Option<serde_json::Value>,
    /// Rows written since its start.
    pub rows: i64,
    pub restarts: i32,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub started_at: Option<String>,
    /// Last checkpoint finished: the proof that it moves.
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub checkpoint_at: Option<String>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub last_result_at: Option<String>,
}

/// Most rows one start gives to a pipeline's `asked` axis.
pub const RUN_ROWS_MAX: usize = 100;

/// Start of a run: the rows its `asked` axis takes (D996), column → value.
/// Required when the document has such an axis, refused otherwise.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineRunStart {
    #[serde(default)]
    pub rows: Vec<BTreeMap<String, String>>,
}

/// One run of a pipeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineRun {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    /// Version of the pipeline it runs.
    pub version: i32,
    pub state: PipelineRunState,
    pub attempts: i32,
    /// Machine code of a failure.
    pub code: Option<String>,
    /// Arguments of `code`.
    pub args: Option<serde_json::Value>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub created_at: String,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub started_at: Option<String>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub finished_at: Option<String>,
    /// Its steps, in order, with the rows each gave (D944). Read on one run only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<crate::ingest::IngestStepView>,
}

/// What a pipeline document reads and writes, once checked and tested.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineCheck {
    /// Tables of the org its `sql` steps read.
    pub reads: Vec<String>,
    /// Tables of the org it writes.
    pub writes: Vec<String>,
    /// Kind of each step, in order (`fetch`, `sql`, `write`…).
    pub steps: Vec<String>,
    /// Outputs a probe can stop at (D944): the `as` of each step before
    /// the first `browse`, in order.
    #[serde(default)]
    pub probes: Vec<String>,
    /// Test cases played, all held.
    pub tests: usize,
    /// Permissions a member needs to run it.
    pub rights: Vec<String>,
    /// The site rule it is, when it is one (PE5.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<crate::site_recipe::Recipe>,
}

/// Most rows of a probe's sample, and bytes shown of a fetched file.
pub const PROBE_ROWS_MAX: usize = 20;
pub const PROBE_FILE_BYTES: usize = 4096;

/// A probe (D944): a document read up to the step that outputs `step`, on
/// one row, without writes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineProbe {
    pub document: String,
    /// The `as` of the last step read.
    pub step: String,
    /// Rows of the `asked` axis, as for a run; one is read.
    #[serde(default)]
    pub rows: Vec<BTreeMap<String, String>>,
    /// The saved pipeline of the org whose kept base a preview of objects
    /// compares to (D1050); without it, the preview compares to the ontology.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub pipeline_id: Option<String>,
}

/// What a `write: objects` step fed by the probed step would write (D1050):
/// nothing is written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ObjectsPreview {
    pub counts: crate::ontology::import::ImportCounts,
    /// The first rows with a warning (20 at most).
    pub warnings: Vec<crate::ontology::import::RowIssue>,
    /// The first rows refused (20 at most): one refuses the run.
    pub errors: Vec<crate::ontology::import::RowIssue>,
}

/// What one step of a probe did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineProbeStep {
    /// Kind of the step (`fetch`, `sql`…).
    pub step: String,
    pub rows: u64,
    pub bytes: u64,
    /// First address it fetched.
    pub url: Option<String>,
    /// Machine code of its failure.
    pub code: Option<String>,
    pub args: Option<serde_json::Value>,
}

/// The answer of a probe: its steps, and the first rows of the last one as
/// text (`file`: the start of a fetched file).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineProbeResult {
    pub steps: Vec<PipelineProbeStep>,
    pub sample: Vec<BTreeMap<String, String>>,
    /// Present when a `write: objects` step reads the probed step, and the
    /// caller may read the ontology.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub objects: Option<ObjectsPreview>,
}

/// A dataset linked to another by a pipeline run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LineageLink {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub dataset_id: String,
    pub dataset_name: String,
    /// The org's pipeline; absent for a pack's (`pipeline_name` is then
    /// `<pack>/<key>`).
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub pipeline_id: Option<String>,
    pub pipeline_name: String,
}

/// What a dataset reads and what reads it, as written by the runs (D574).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DatasetLineage {
    pub upstream: Vec<LineageLink>,
    pub downstream: Vec<LineageLink>,
    /// An input has a transaction newer than the one the current view read.
    pub stale: bool,
}

/// What a build computes (D575).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum BuildTargetKind {
    Pipeline,
}

impl BuildTargetKind {
    pub fn wire(self) -> &'static str {
        match self {
            Self::Pipeline => "pipeline",
        }
    }
}

/// A pipeline, as the scheduler sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphNode {
    pub kind: BuildTargetKind,
    pub id: String,
    pub name: String,
    /// Whether the server can start it: what it wrote last is read as it is
    /// otherwise.
    pub runnable: bool,
    pub reads: Vec<String>,
    pub writes: Vec<String>,
    /// Names of the org's pipelines it runs after.
    pub after: Vec<String>,
    /// Its name, which `after` names.
    pub key: Option<String>,
}

/// Why no order exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    Cycle {
        through: String,
    },
    /// `after` names a pipeline the org does not have.
    Missing {
        name: String,
        after: String,
    },
    TooLong,
}

fn graph_edges(nodes: &[GraphNode]) -> Vec<Vec<usize>> {
    nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let mut deps: Vec<usize> = nodes
                .iter()
                .enumerate()
                .filter(|(j, m)| {
                    *j != i
                        && (m.writes.iter().any(|w| n.reads.contains(w))
                            || m.key.as_ref().is_some_and(|k| n.after.contains(k)))
                })
                .map(|(j, _)| j)
                .collect();
            deps.sort_unstable();
            deps
        })
        .collect()
}

/// The first dependency cycle of a graph, by the name of a node on it. Refused at
/// save, so that a schedule always has an order.
pub fn find_cycle(nodes: &[GraphNode]) -> Option<String> {
    let edges = graph_edges(nodes);
    // 0 = unseen, 1 = on the path, 2 = done.
    fn visit(i: usize, edges: &[Vec<usize>], mark: &mut [u8]) -> Option<usize> {
        mark[i] = 1;
        for &d in &edges[i] {
            match mark[d] {
                1 => return Some(d),
                0 => {
                    if let Some(found) = visit(d, edges, mark) {
                        return Some(found);
                    }
                }
                _ => {}
            }
        }
        mark[i] = 2;
        None
    }
    let mut mark = vec![0u8; nodes.len()];
    (0..nodes.len())
        .find_map(|i| {
            (mark[i] == 0)
                .then(|| visit(i, &edges, &mut mark))
                .flatten()
        })
        .map(|i| nodes[i].name.clone())
}

/// The target and all it depends on, dependencies first, in a stable order.
pub fn plan(nodes: &[GraphNode], target: usize) -> Result<Vec<BuildStep>, PlanError> {
    if let Some(through) = find_cycle(nodes) {
        return Err(PlanError::Cycle { through });
    }
    let edges = graph_edges(nodes);
    fn visit(i: usize, edges: &[Vec<usize>], seen: &mut [bool], out: &mut Vec<usize>) {
        seen[i] = true;
        for &d in &edges[i] {
            if !seen[d] {
                visit(d, edges, seen, out);
            }
        }
        out.push(i);
    }
    let (mut seen, mut order) = (vec![false; nodes.len()], Vec::new());
    visit(target, &edges, &mut seen, &mut order);
    if order.len() > BUILD_STEPS_MAX {
        return Err(PlanError::TooLong);
    }
    for &i in &order {
        for after in &nodes[i].after {
            if !nodes.iter().any(|n| n.key.as_deref() == Some(after)) {
                return Err(PlanError::Missing {
                    name: nodes[i].name.clone(),
                    after: after.clone(),
                });
            }
        }
    }
    let position = |node: usize| order.iter().position(|o| *o == node);
    Ok(order
        .iter()
        .map(|&i| {
            let n = &nodes[i];
            BuildStep {
                kind: n.kind,
                id: n.id.clone(),
                name: n.name.clone(),
                state: if n.runnable {
                    BuildStepState::Pending
                } else {
                    BuildStepState::Skipped
                },
                after: edges[i].iter().filter_map(|d| position(*d)).collect(),
                run_id: None,
                code: None,
            }
        })
        .collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum BuildStepState {
    Pending,
    Running,
    Done,
    Failed,
    /// An input failed: it keeps its last valid version.
    Blocked,
    /// Not runnable by the server: what it wrote last is read as it is.
    Skipped,
}

/// One pipeline of a build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BuildStep {
    pub kind: BuildTargetKind,
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub name: String,
    pub state: BuildStepState,
    /// Positions in the list of the steps it waits for.
    pub after: Vec<usize>,
    /// Its run, once started.
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub run_id: Option<String>,
    pub code: Option<String>,
}

/// Blocks what depends on a failure, then gives the next step to start. `None`
/// with a step running means wait; `None` without means the build is over. One
/// step at a time: an org runs one pipeline at once anyway.
pub fn next_step(steps: &mut [BuildStep]) -> Option<usize> {
    use BuildStepState::*;
    for i in 0..steps.len() {
        let stopped = steps[i]
            .after
            .iter()
            .any(|d| matches!(steps.get(*d).map(|s| s.state), Some(Failed | Blocked)));
        if steps[i].state == Pending && stopped {
            steps[i].state = Blocked;
        }
    }
    if steps.iter().any(|s| s.state == Running) {
        return None;
    }
    steps.iter().position(|s| s.state == Pending)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum BuildState {
    Running,
    Done,
    Failed,
}

/// A target and what it depends on, computed in order (D575).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Build {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    pub target_kind: BuildTargetKind,
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub target_id: String,
    pub target_name: String,
    /// `schedule` or `manual`.
    pub trigger: String,
    pub state: BuildState,
    /// A request came during this build: another one follows it.
    pub again: bool,
    pub code: Option<String>,
    pub args: Option<serde_json::Value>,
    pub steps: Vec<BuildStep>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub created_at: String,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub finished_at: Option<String>,
}

/// The steps a build of a target would go through.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BuildPlan {
    pub steps: Vec<BuildStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BuildInput {
    pub target_kind: BuildTargetKind,
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub target_id: String,
}

/// `dataset.committed`, or `dataset.synced` once a sync is applied (D578).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DatasetEvent {
    pub event: String,
    pub dataset_id: String,
    pub dataset: String,
    /// Committed version, or `<pipeline id>@<run id>` for a sync.
    pub reference: String,
    pub counts: serde_json::Value,
    /// Ids of the objects a sync changed, `CHANGED_IDS_MAX` at most.
    #[serde(default)]
    pub changed: Vec<String>,
    pub ts_ms: i64,
}

pub const DATASET_COMMITTED: &str = "dataset.committed";
pub const DATASET_SYNCED: &str = "dataset.synced";
pub const CHANGED_IDS_MAX: i64 = 10_000;

/// Configuration of the `dataset_trigger` flow node: one dataset by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatasetTriggerConfig {
    #[serde(default)]
    pub dataset: String,
    /// `committed` (default) or `synced`.
    #[serde(default)]
    pub on: String,
}

impl DatasetTriggerConfig {
    fn wanted(&self) -> &'static str {
        match self.on.as_str() {
            "synced" => DATASET_SYNCED,
            _ => DATASET_COMMITTED,
        }
    }

    pub fn matches(&self, ev: &DatasetEvent) -> bool {
        ev.dataset == self.dataset && ev.event == self.wanted()
    }

    /// Save validation: an unset node is a valid draft.
    pub fn check(&self) -> Option<(&'static str, String)> {
        let on_ok = matches!(self.on.as_str(), "" | "committed" | "synced");
        if !on_ok || (!self.dataset.is_empty() && !valid_name(&self.dataset)) {
            return Some((
                "dataset_trigger_invalid",
                "invalid dataset or event".to_string(),
            ));
        }
        None
    }

    /// Deploy gate and runtime build: the dataset is named.
    pub fn check_deployable(&self) -> Option<(&'static str, String)> {
        if self.dataset.trim().is_empty() {
            return Some(("dataset_trigger_unset", "pick a dataset".to_string()));
        }
        self.check()
    }
}

/// Topics of a `table_consumer` message.
pub const TABLE_ROWS: &str = "table.rows";
pub const TABLE_RESET: &str = "table.reset";
/// `table_consumer` nodes an org may have deployed (D1241).
pub const TABLE_CONSUMERS_MAX: usize = 20;

/// Configuration of the `table_consumer` flow node (D1241).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableConsumerConfig {
    #[serde(default)]
    pub dataset: String,
    /// `now` (default) or `beginning`.
    #[serde(default)]
    pub from: String,
}

impl TableConsumerConfig {
    pub fn from_beginning(&self) -> bool {
        self.from == "beginning"
    }

    /// Save validation: an unset node is a valid draft.
    pub fn check(&self) -> Option<(&'static str, String)> {
        let from_ok = matches!(self.from.as_str(), "" | "now" | "beginning");
        if !from_ok || (!self.dataset.is_empty() && !valid_name(&self.dataset)) {
            return Some((
                "table_consumer_invalid",
                "invalid table or start".to_string(),
            ));
        }
        None
    }

    /// Deploy gate and runtime build: the Table is named.
    pub fn check_deployable(&self) -> Option<(&'static str, String)> {
        if self.dataset.trim().is_empty() {
            return Some(("table_consumer_unset", "pick a table".to_string()));
        }
        self.check()
    }
}

pub const PIPELINE_RUN_FINISHED: &str = "pipeline.run_finished";
pub const PIPELINE_PARTITION_COMPLETED: &str = "pipeline.partition_completed";
pub const PIPELINE_CAUGHT_UP: &str = "pipeline.caught_up";

/// A run ended, a partition became complete, or the source has nothing
/// left to give (D1082).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipelineEvent {
    pub event: String,
    /// An org pipeline's id, or `<pack>/<key>`.
    pub pipeline: String,
    pub payload: serde_json::Value,
    pub ts_ms: i64,
}

/// Configuration of the `pipeline_trigger` flow node: one pipeline by ref.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineTriggerConfig {
    /// An org pipeline's id, or `<pack>/<key>` of a pack's pipeline.
    #[serde(default)]
    pub pipeline: String,
    /// `run_finished`, `partition_completed` or `caught_up`; empty = all three.
    #[serde(default)]
    pub on: String,
}

/// Whether `p` names a pipeline in a flow: `<pack>/<key>`, or the UUID of one of
/// the org.
pub fn is_pipeline_ref(p: &str) -> bool {
    let word = |s: &str| {
        !s.is_empty()
            && s.len() <= 64
            && s.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    };
    uuid::Uuid::parse_str(p).is_ok()
        || p.split_once('/')
            .is_some_and(|(pack, key)| word(pack) && word(key))
}

impl PipelineTriggerConfig {
    pub fn matches(&self, ev: &PipelineEvent) -> bool {
        ev.pipeline == self.pipeline
            && (self.on.is_empty() || ev.event.strip_prefix("pipeline.") == Some(self.on.as_str()))
    }

    /// The pack and key of a pack pipeline's ref.
    pub fn pack_key(&self) -> Option<(&str, &str)> {
        self.pipeline.split_once('/')
    }

    /// Save validation: an unset node is a valid draft.
    pub fn check(&self) -> Option<(&'static str, String)> {
        let on_ok = matches!(
            self.on.as_str(),
            "" | "run_finished" | "partition_completed" | "caught_up"
        );
        if !on_ok || !(self.pipeline.is_empty() || is_pipeline_ref(&self.pipeline)) {
            return Some((
                "pipeline_trigger_invalid",
                "invalid pipeline or event".to_string(),
            ));
        }
        None
    }

    /// Deploy gate and runtime build: the pipeline is named.
    pub fn check_deployable(&self) -> Option<(&'static str, String)> {
        if self.pipeline.trim().is_empty() {
            return Some(("pipeline_trigger_unset", "pick a pipeline".to_string()));
        }
        self.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pipeline_trigger_names_one_pipeline_and_filters_events() {
        let cfg = PipelineTriggerConfig {
            pipeline: "markets/histdata_m1".into(),
            on: "caught_up".into(),
        };
        assert!(cfg.check_deployable().is_none());
        let ev = |event: &str, pipeline: &str| PipelineEvent {
            event: event.into(),
            pipeline: pipeline.into(),
            payload: serde_json::Value::Null,
            ts_ms: 0,
        };
        assert!(cfg.matches(&ev(PIPELINE_CAUGHT_UP, "markets/histdata_m1")));
        assert!(!cfg.matches(&ev(PIPELINE_RUN_FINISHED, "markets/histdata_m1")));
        assert!(!cfg.matches(&ev(PIPELINE_CAUGHT_UP, "markets/other")));
        let all = PipelineTriggerConfig {
            on: String::new(),
            ..cfg.clone()
        };
        assert!(all.matches(&ev(PIPELINE_RUN_FINISHED, "markets/histdata_m1")));
        assert_eq!(
            PipelineTriggerConfig::default()
                .check_deployable()
                .unwrap()
                .0,
            "pipeline_trigger_unset"
        );
        assert!(PipelineTriggerConfig::default().check().is_none());
        for bad in ["Markets/x", "a/b/c", "nope", "x/"] {
            let c = PipelineTriggerConfig {
                pipeline: bad.into(),
                on: String::new(),
            };
            assert_eq!(c.check().unwrap().0, "pipeline_trigger_invalid", "{bad}");
        }
        let c = PipelineTriggerConfig {
            pipeline: uuid::Uuid::nil().to_string(),
            on: "nope".into(),
        };
        assert_eq!(c.check().unwrap().0, "pipeline_trigger_invalid");
    }

    #[test]
    fn a_share_rounds_up_and_survives_nothing() {
        assert_eq!(percent(0, 0), 0);
        assert_eq!(percent(1, 1_000_000), 1);
        assert_eq!(percent(1, 2), 50);
        assert_eq!(percent(3, 3), 100);
    }

    #[test]
    fn a_column_name_cannot_leave_its_quotes() {
        assert_eq!(quoted(r#"a"b"#), r#""a""b""#);
        assert!(duplicates_sql(&["x".into(), r#"y"; DROP"#.into()]).contains(r#""y""; DROP""#));
    }

    fn node(name: &str, reads: &[&str], writes: &[&str], after: &[&str]) -> GraphNode {
        GraphNode {
            kind: BuildTargetKind::Pipeline,
            id: name.into(),
            name: name.into(),
            runnable: true,
            reads: reads.iter().map(|s| s.to_string()).collect(),
            writes: writes.iter().map(|s| s.to_string()).collect(),
            after: after.iter().map(|s| s.to_string()).collect(),
            key: Some(name.into()),
        }
    }

    fn names(steps: &[BuildStep]) -> Vec<&str> {
        steps.iter().map(|s| s.name.as_str()).collect()
    }

    #[test]
    fn a_plan_runs_dependencies_first_and_leaves_the_rest_out() {
        let g = [
            node("target", &["clean", "other"], &[], &[]),
            node("clean", &["raw"], &["clean"], &[]),
            node("raw", &[], &["raw"], &[]),
            node("other", &[], &["other"], &["raw"]),
            node("unrelated", &[], &["u"], &[]),
        ];
        let steps = plan(&g, 0).unwrap();
        assert_eq!(names(&steps), ["raw", "clean", "other", "target"]);
        assert_eq!(steps[3].after, [1, 2]);
    }

    #[test]
    fn a_cycle_is_named_and_refused_even_through_after() {
        let g = [
            node("a", &["b"], &["a"], &[]),
            node("b", &[], &["b"], &["a"]),
        ];
        assert!(find_cycle(&g).is_some());
        assert!(matches!(plan(&g, 0), Err(PlanError::Cycle { .. })));
        assert!(find_cycle(&[node("a", &["raw"], &["b"], &[])]).is_none());
    }

    #[test]
    fn an_unknown_pipeline_in_after_stops_the_plan() {
        let g = [node("a", &[], &[], &["gone"])];
        assert_eq!(
            plan(&g, 0),
            Err(PlanError::Missing {
                name: "a".into(),
                after: "gone".into()
            })
        );
    }

    #[test]
    fn a_failure_blocks_what_follows_and_lets_the_rest_run() {
        let g = [
            node("t", &["a", "b"], &[], &[]),
            node("a", &["c"], &["a"], &[]),
            node("b", &[], &["b"], &[]),
            node("c", &[], &["c"], &[]),
        ];
        let mut steps = plan(&g, 0).unwrap();
        let at = |s: &[BuildStep], n: &str| s.iter().position(|x| x.name == n).unwrap();
        let (c, a, b, t) = (
            at(&steps, "c"),
            at(&steps, "a"),
            at(&steps, "b"),
            at(&steps, "t"),
        );
        assert_eq!(next_step(&mut steps), Some(c));
        steps[c].state = BuildStepState::Running;
        assert_eq!(next_step(&mut steps), None, "one step at a time");
        steps[c].state = BuildStepState::Failed;
        assert_eq!(next_step(&mut steps), Some(b));
        assert_eq!(steps[a].state, BuildStepState::Blocked);
        steps[b].state = BuildStepState::Done;
        assert_eq!(next_step(&mut steps), None);
        assert_eq!(steps[t].state, BuildStepState::Blocked);
    }

    #[test]
    fn a_step_not_runnable_is_skipped_and_does_not_block() {
        let mut waits = node("file", &[], &["f"], &[]);
        waits.runnable = false;
        let g = [node("t", &["f"], &[], &[]), waits];
        let mut steps = plan(&g, 0).unwrap();
        assert_eq!(steps[0].state, BuildStepState::Skipped);
        assert_eq!(next_step(&mut steps), Some(1));
    }

    #[test]
    fn a_trigger_matches_its_dataset_and_event() {
        let ev = |event: &str| DatasetEvent {
            event: event.into(),
            dataset_id: "1".into(),
            dataset: "clean".into(),
            reference: "t".into(),
            counts: serde_json::Value::Null,
            changed: vec![],
            ts_ms: 0,
        };
        let cfg = DatasetTriggerConfig {
            dataset: "clean".into(),
            on: String::new(),
        };
        assert!(cfg.matches(&ev(DATASET_COMMITTED)));
        assert!(!cfg.matches(&ev(DATASET_SYNCED)));
        assert!(DatasetTriggerConfig::default().check().is_none());
        assert_eq!(
            DatasetTriggerConfig::default()
                .check_deployable()
                .unwrap()
                .0,
            "dataset_trigger_unset"
        );
        let bad = DatasetTriggerConfig {
            dataset: "clean".into(),
            on: "other".into(),
        };
        assert_eq!(bad.check().unwrap().0, "dataset_trigger_invalid");
    }

    #[test]
    fn a_table_consumer_names_its_table_and_a_known_start() {
        let cfg = |dataset: &str, from: &str| TableConsumerConfig {
            dataset: dataset.into(),
            from: from.into(),
        };
        assert!(cfg("", "").check().is_none());
        assert_eq!(
            cfg("", "").check_deployable().unwrap().0,
            "table_consumer_unset"
        );
        assert!(cfg("clean", "beginning").check_deployable().is_none());
        assert_eq!(
            cfg("clean", "later").check().unwrap().0,
            "table_consumer_invalid"
        );
    }
}

/// What a pipeline is doing now (pipeline-observation.md §3.15, D1076).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PipelineState {
    /// Its schedule is due; the scheduler starts it at its next pass.
    Due,
    Running,
    /// A host it reads pushed back; it starts again once the pause ends.
    Paused,
    /// A pipeline upstream is due or failed its last run.
    WaitingUpstream,
    /// Its source still has something to give: items to read, a cursor
    /// stopped at its cap, calls of an inbox unread.
    CatchingUp,
    UpToDate,
    Failed,
}

/// How far a run is in the files it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RunWork {
    /// Bytes received from the sources.
    pub collected_bytes: u64,
    /// Bytes the sources announced so far, with those received; `null` when one
    /// of them does not say.
    pub expected_bytes: Option<u64>,
    /// Slices of files given to the workers so far.
    pub slices: u64,
    /// Those that ended.
    pub slices_done: u64,
}

/// The progress of a pipeline (D1076–D1080): enough for a client to decide
/// whether to read its Tables now or wait.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineProgress {
    pub state: PipelineState,
    /// Why it is paused, waiting or failed: a machine code and its
    /// arguments. Absent without `pipelines:read`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<PipelineReason>,
    /// Absent without `pipelines:read`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run: Option<PipelineRunSummary>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub next_run_at: Option<String>,
    /// The row being read, during a run.
    pub current_item: Option<PipelineItemPlace>,
    /// The bytes and slices it is at, during a run that handles files. Absent
    /// without `pipelines:read`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<RunWork>,
    /// The pause of a host the pipeline reads. Absent without `pipelines:read`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause: Option<HostPause>,
    /// What it read of each of its sources (D1078); empty for a pipeline
    /// without a tracked enumeration nor a connector step.
    pub positions: Vec<Position>,
    pub throughput: Throughput,
    pub eta: Eta,
    /// The last commit of each Table it writes that the progress counts.
    pub tables: Vec<TableCommit>,
    /// Runs at once and items one run reads at once: the smallest of the
    /// document, the org's lower value and the org's cap (D1086).
    pub concurrency: crate::pipeline::doc::Concurrency,
}

/// The failed items of a pipeline, grouped by code (D1083).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineErrors {
    /// Failed items in all.
    pub failed: i64,
    /// One group per code, the largest first.
    pub groups: Vec<ErrorGroup>,
}

/// The failed items of one code: their count and the latest ones.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ErrorGroup {
    pub code: String,
    pub count: i64,
    /// The latest failed items of this code, 20 at most.
    pub items: Vec<FailedItem>,
}

/// A failed item (D1083).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FailedItem {
    pub item: String,
    /// Display form of its partition, `null` without one.
    pub partition: Option<String>,
    pub period: Option<String>,
    /// Arguments of the code.
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub args: serde_json::Value,
    /// Failures in a row.
    pub failures: i32,
    /// When a run takes it again; `null`: only a retry does.
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub retry_at: Option<String>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub failed_at: String,
}

/// Which failed items to take again (D1083); both empty: all of them.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ItemsRetry {
    #[serde(default)]
    pub code: Option<String>,
    /// Display form of a partition, as `FailedItem.partition`.
    #[serde(default)]
    pub partition: Option<String>,
}

/// How many failed items the next run takes again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ItemsRetried {
    pub items: i64,
}

/// The sort of a data object in the lineage (D1089).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum LineageKind {
    /// A host or a connector a pipeline reads.
    Source,
    Pipeline,
    Table,
    /// An object type.
    Type,
    Flow,
}

/// Which side of the object a neighbor is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum LineageDirection {
    /// What feeds the object.
    Upstream,
    /// What the object feeds.
    Downstream,
}

/// How data moves along an edge: rows read or written, or an event that
/// starts something (a flow trigger, a pipeline asked by a flow).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum LineageEdge {
    Data,
    Trigger,
}

/// An object of the lineage with its state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LineageNode {
    /// `source:host:<host>`, `source:connector:<uuid>`, `pipeline:<id or pack/key>`,
    /// `table:<uuid>`, `type:<key>` or `flow:<id>`.
    pub node: String,
    pub kind: LineageKind,
    pub name: String,
    /// The edge to the object asked about; `null` for that object itself.
    pub edge: Option<LineageEdge>,
    /// A pipeline's state (§3.15).
    pub pipeline_state: Option<PipelineState>,
    /// A Table older than its `max_age_hours`.
    pub late: Option<bool>,
    /// A flow deployed, then stopped.
    pub stopped: Option<bool>,
    /// A pipeline's edge goes through these Tables: those it reads (a
    /// downstream pipeline) or writes (upstream). Only Tables the caller may read.
    pub via: Vec<String>,
}

/// The neighbors of one sort on one side: those the caller may read, the
/// first page of them, and how many others are hidden.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LineageGroup {
    pub direction: LineageDirection,
    pub kind: LineageKind,
    /// Neighbors the caller may read.
    pub count: i64,
    /// Neighbors the caller may not read: counted, never named.
    pub hidden: i64,
    /// The first neighbors, by name; the rest through `…/neighbors`.
    pub nodes: Vec<LineageNode>,
}

/// The lineage of one object, one level each way (D1089).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ObjectLineage {
    pub center: LineageNode,
    pub groups: Vec<LineageGroup>,
    /// A pipeline's last run, from its run journal.
    pub last_run: Option<PipelineRunLine>,
}

/// What runs of a pack pipeline may use at once (D1086).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PackConcurrency {
    /// What the pipeline's document declares.
    pub document: crate::pipeline::doc::Concurrency,
    /// The lower value the org set, `null` when none.
    pub lowered: Option<crate::pipeline::doc::Concurrency>,
    /// What a run uses: the smallest of the document, the lower value and the org's cap.
    pub effective: crate::pipeline::doc::Concurrency,
}

/// A pipeline of a pack the org installed, as the pack ships it: read-only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PackPipeline {
    /// `<pack>/<key>`.
    #[serde(rename = "ref")]
    pub pipeline_ref: String,
    pub pack: String,
    pub key: String,
    pub name: String,
    /// The YAML document, as written in the pack.
    pub document: String,
    /// Kind of each step, in order (`fetch`, `sql`, `write`…).
    pub steps: Vec<String>,
    /// Its schedule's step (`24h`), `null` without one.
    pub schedule: Option<String>,
    /// The version of the pack the org installed.
    pub pack_version: String,
}

/// Where a pipeline comes from: the org wrote it, or a pack it installed ships it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum PipelineOrigin {
    Org,
    Pack,
}

/// The sort of a position (D1078).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum PositionKind {
    Items,
    Cursor,
    Inbox,
}

/// The first position of a pipeline in one line: items read of the total,
/// the cursor's value, or the calls unread.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BoardPosition {
    pub kind: PositionKind,
    /// Items done or settled empty.
    pub done: Option<i64>,
    pub total: Option<i64>,
    /// Items: the last period of the progress axis every partition read in full.
    pub complete_through: Option<String>,
    pub value: Option<String>,
    pub unread: Option<i64>,
}

/// One pipeline of the list, org or pack (§6.3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineBoardRow {
    /// An org pipeline's id, or `<pack>/<key>`.
    #[serde(rename = "ref")]
    pub pipeline_ref: String,
    pub name: String,
    pub origin: PipelineOrigin,
    pub pack: Option<String>,
    pub state: PipelineState,
    pub reason: Option<PipelineReason>,
    /// How the last 20 runs ended, oldest first.
    pub ticks: Vec<PipelineRunEnd>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub last_run_at: Option<String>,
    /// Rows the last run wrote.
    pub last_rows: Option<i64>,
    pub position: Option<BoardPosition>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub next_run_at: Option<String>,
    /// The Tables it writes.
    pub writes: Vec<String>,
}

/// How many pipelines of the list are in one state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StateCount {
    pub state: PipelineState,
    pub count: i64,
}

/// A page of the pipeline list, with the count of each state over the whole
/// list and the host pauses now (§6.3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineBoard {
    pub count: i64,
    pub next: Option<String>,
    pub previous: Option<String>,
    pub results: Vec<PipelineBoardRow>,
    pub counts: Vec<StateCount>,
    pub pauses: Vec<HostPause>,
}

/// How the coverage groups periods: the step of the progress axis or wider (D1081).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum CoverageStep {
    Hour,
    Day,
    Week,
    Month,
    Quarter,
    Year,
}

/// The items of a tracked enumeration by period and partition (D1081).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineCoverage {
    /// The step of the columns; none without a periods axis.
    pub step: Option<CoverageStep>,
    /// The columns, oldest first: 366 at most.
    pub periods: Vec<String>,
    /// How many partitions there are; `rows` holds 200 at most.
    pub partitions: i64,
    pub rows: Vec<CoverageRow>,
}

/// One partition of the coverage, in pick order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CoverageRow {
    pub partition: String,
    /// The cells that hold items; a period without a cell has none.
    pub cells: Vec<CoverageCell>,
}

/// The items of one partition in one period, by state, and the rows they wrote.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CoverageCell {
    pub period: String,
    pub done: i64,
    pub empty: i64,
    pub failed: i64,
    pub waiting: i64,
    /// Enumerated and never asked.
    pub pending: i64,
    pub rows: i64,
}

/// A machine code and its arguments (`err-<code>` in the UI).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineReason {
    pub code: String,
    #[cfg_attr(feature = "openapi", schema(value_type = Object))]
    pub args: serde_json::Value,
}

/// How a run ended (D1077).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PipelineRunEnd {
    Running,
    Done,
    Empty,
    Throttled,
    Failed,
    Stopped,
    /// Its pod stopped beating: the run was lost with it.
    Lost,
}

/// One run of the journal (D1077).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineRunSummary {
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub started_at: String,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub finished_at: Option<String>,
    pub reason: PipelineRunEnd,
    pub items: i64,
    pub rows: i64,
    pub bytes: i64,
}

/// A line of the run journal, for both kinds of pipelines (D1077).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineRunLine {
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub id: String,
    /// The org pipeline's version, or the installed pack's.
    pub version: String,
    pub reason: PipelineRunEnd,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub started_at: String,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub finished_at: Option<String>,
    /// Items taken, then how each ended.
    pub items: i64,
    pub done: i64,
    pub empty: i64,
    pub failed: i64,
    pub rows: i64,
    pub bytes: i64,
    /// Host → push backs (429, 503, dropped connections).
    pub pushbacks: BTreeMap<String, i64>,
    /// Step → milliseconds.
    pub steps: BTreeMap<String, i64>,
    /// Machine code of a failure, and its arguments.
    pub code: Option<String>,
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    pub args: Option<serde_json::Value>,
}

/// One run of the journal with the steps it played, rows and errors (D1077).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineRunDetail {
    #[serde(flatten)]
    pub line: PipelineRunLine,
    /// Its steps, in order: the rows each gave and the error of the one that failed.
    pub journal: Vec<crate::ingest::IngestStepView>,
}

/// A row of a tracked enumeration: its partition and its period.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PipelineItemPlace {
    /// Axis → value, the periods axis left out.
    pub partition: BTreeMap<String, String>,
    /// The values joined by `/`, for display.
    pub label: String,
    pub period: Option<String>,
}

/// A paced host that pushed back (D1080).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HostPause {
    pub host: String,
    /// Push backs in a row: the pause doubles with each, an hour at most.
    pub pushes: i64,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub until: String,
}

/// The rows of a tracked enumeration by state (D1078).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ItemCounts {
    pub done: i64,
    /// Answered empty (settled or asked again later).
    pub empty: i64,
    pub failed: i64,
    /// A navigation runs for it (D995).
    pub waiting: i64,
    /// Never asked.
    pub pending: i64,
}

/// What a pipeline read of one source, after its sort (D1078).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Position {
    /// A tracked enumeration.
    Items(ItemsPosition),
    /// A `connector` step reading with a cursor column (D794).
    Cursor(CursorPosition),
    /// A `connector` step reading the inbox of a webhook (D795).
    Inbox(InboxPosition),
}

/// The items of a tracked enumeration by state and partition (D1078).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ItemsPosition {
    /// Items of the active partitions.
    pub total: i64,
    pub by_state: ItemCounts,
    /// The periods axis progress is counted on (D1087); `null` without one.
    pub progress_axis: Option<String>,
    /// The last period before which every active partition is complete;
    /// `null` without a progress axis.
    pub complete_through: Option<String>,
    /// When a partition was last added or retired.
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub total_changed_at: Option<String>,
    pub partitions_count: i64,
    /// The first partitions in pick order, 200 at most; the others through
    /// `…/partitions`.
    pub partitions: Vec<PartitionProgress>,
}

/// The cursor of a `connector` step (D794).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CursorPosition {
    pub connector: String,
    /// The cursor column.
    pub column: String,
    /// Its last value read; `null` before the first read.
    pub value: Option<String>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub advanced_at: Option<String>,
    /// The last read stopped at its cap: rows are left to read.
    pub capped: bool,
    /// When the cursor is next read from the start (`full_every`).
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub next_full_read_at: Option<String>,
}

/// The inbox of a webhook a `connector` step reads (D795).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct InboxPosition {
    pub connector: String,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub last_received_at: Option<String>,
    pub unread: i64,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub oldest_unread_at: Option<String>,
}

/// Whether a partition is still enumerated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PartitionState {
    Active,
    /// Its value left the settings: its rows stay, outside the total.
    Retired,
}

/// One partition of a tracked enumeration (D1078, D1079).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PartitionProgress {
    /// Axis → value, the periods axis left out.
    pub partition: BTreeMap<String, String>,
    pub label: String,
    /// The order its rows never asked are taken in.
    pub order: i64,
    pub state: PartitionState,
    pub total: i64,
    pub by_state: ItemCounts,
    /// The last period before which every row is done or settled empty.
    pub complete_through: Option<String>,
    pub eta: Eta,
}

/// Rows read per hour, measured in the run journal (D1079).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Throughput {
    pub h1: Rate,
    pub h24: Rate,
}

/// Counts over a window, per hour.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Rate {
    pub items: f64,
    pub rows: f64,
    pub bytes: f64,
}

/// When the rows left are read, at the rate measured over 24 h (D1079).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Eta {
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub at: Option<String>,
    /// Why `at` is null: `no_measure` (no run read an item in 24 h),
    /// `stalled` (none did in the last hour, nor did the last run),
    /// `complete` (nothing left) or `no_items` (no position counts items).
    pub reason: Option<String>,
}

/// The last commit of a Table a pipeline writes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TableCommit {
    pub table: String,
    #[cfg_attr(feature = "openapi", schema(format = "uuid"))]
    pub transaction_id: Option<String>,
    #[cfg_attr(feature = "openapi", schema(format = "date-time"))]
    pub committed_at: Option<String>,
}
