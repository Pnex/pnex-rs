//! The plan a Starlark cell builds (notebooks.md D1315): JSON steps over tables.
//! The sandbox writes it, the server fixes what it may read, the pipeline worker
//! runs it. No row ever travels in it.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// Tables, steps and expressions of one plan, joined plans included.
pub const NODES_MAX: usize = 2_000;
/// Under the nesting `serde_json` reads (128), at 3 levels of JSON for one of ours.
pub const DEPTH_MAX: usize = 30;
/// Results one cell may show.
pub const OUTPUTS_MAX: usize = 10;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub from: Source,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Source {
    Table {
        name: String,
        /// RFC 3339 instant: the version current then, the last one without it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        as_of: Option<String>,
    },
    /// The objects of a type, as the caller sees them.
    Objects(String),
    /// A read-only query, with the rules of a `sql` cell.
    Sql(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    Filter(Expr),
    Select(Vec<Named>),
    /// Adds columns, or replaces those of the same name.
    WithColumns(Vec<Named>),
    Aggregate {
        by: Vec<Named>,
        agg: Vec<Named>,
    },
    Join {
        with: Box<Plan>,
        /// Columns equal on both sides: left name, right name.
        on: Vec<(String, String)>,
        how: JoinHow,
    },
    Sort(Vec<Order>),
    Limit(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JoinHow {
    Inner,
    Left,
    /// Rows of the left side with a match, its columns only.
    Semi,
    /// Rows of the left side without a match, its columns only.
    Anti,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Named {
    pub name: String,
    pub expr: Expr,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Order {
    pub expr: Expr,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub desc: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Lit {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Expr {
    Col(String),
    Lit(Lit),
    Op {
        op: Op,
        args: Vec<Expr>,
    },
    /// A function of the allow list of `sql` (D572).
    Call {
        name: String,
        args: Vec<Expr>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        distinct: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        order_by: Vec<Order>,
    },
    Cast {
        expr: Box<Expr>,
        to: CastTo,
    },
    /// `expr`, a call, over a window of rows.
    Over {
        expr: Box<Expr>,
        partition_by: Vec<Expr>,
        order_by: Vec<Order>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CastTo {
    Text,
    Integer,
    Number,
    Boolean,
    Date,
    Timestamp,
}

impl CastTo {
    pub fn parse(s: &str) -> Option<Self> {
        serde_json::from_value(s.into()).ok()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Not,
    Add,
    Sub,
    Mul,
    /// Always a decimal division: 1 / 2 is 0.5.
    Div,
    Mod,
    Neg,
    IsNull,
    /// The first argument is one of the others.
    In,
}

impl Op {
    /// Written one after the other, they stay one level deep.
    pub fn chains(self) -> bool {
        matches!(self, Self::And | Self::Or | Self::Add | Self::Mul)
    }

    fn takes(self, args: usize) -> bool {
        match self {
            Self::Not | Self::Neg | Self::IsNull => args == 1,
            Self::And | Self::Or | Self::Add | Self::Mul => args >= 2,
            Self::In => args >= 1,
            _ => args == 2,
        }
    }
}

/// One result a cell asks for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Output {
    pub view: View,
    pub plan: Plan,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum View {
    /// The first rows.
    #[cfg_attr(feature = "openapi", schema(title = "Rows"))]
    Rows,
    /// Per column: empty and distinct values, bounds, quantiles, histogram.
    #[cfg_attr(feature = "openapi", schema(title = "Profile"))]
    Profile,
    Plot(Plot),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct Plot {
    pub mark: Mark,
    pub x: String,
    pub y: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    Line,
    Bar,
    Area,
    Scatter,
}

/// What the worker computes for one run of a cell, the server having checked it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub outputs: Vec<Output>,
    /// The version of each table read at an instant.
    #[serde(default)]
    pub versions: Vec<VersionAt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionAt {
    pub name: String,
    pub as_of: String,
    /// Iceberg snapshot of the table.
    pub snapshot: i64,
}

/// One computed [`Output`], in the order the cell asked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Computed {
    /// Of a table or a plot.
    Rows(Rows),
    Profile(Profile),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Rows {
    pub columns: Vec<String>,
    /// `integer`, `number`, `boolean`, `date`, `timestamp` or `text`, by column.
    pub types: Vec<String>,
    /// Values as text.
    pub rows: Vec<Vec<Option<String>>>,
    /// More rows than shown.
    pub truncated: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Profile {
    pub rows: u64,
    pub columns: Vec<ColumnProfile>,
    /// More columns than shown.
    pub truncated: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ColumnProfile {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub nulls: u64,
    /// Estimated. Absent for a column of lists or structures, as the bounds.
    pub distinct: Option<u64>,
    pub min: Option<String>,
    pub max: Option<String>,
    /// Estimated first quartile, median and third quartile of a column of numbers.
    pub quartiles: Option<[f64; 3]>,
    /// Rows of each of the equal steps from `min` to `max`, for a column of numbers.
    pub histogram: Option<Vec<u64>>,
}

/// What a plan names, for the server to fix before the worker reads it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Reads {
    /// Name and instant of each table read outside SQL.
    pub tables: BTreeSet<(String, Option<String>)>,
    pub objects: BTreeSet<String>,
    pub sql: Vec<String>,
}

/// Nodes counted and checked on the way down.
struct Walk<'a> {
    nodes: usize,
    reads: &'a mut Reads,
}

impl Walk<'_> {
    fn enter(&mut self, depth: usize) -> Result<usize, String> {
        self.nodes += 1;
        if self.nodes > NODES_MAX {
            return Err(format!("the plan has more than {NODES_MAX} parts"));
        }
        if depth > DEPTH_MAX {
            return Err(format!("the plan nests more than {DEPTH_MAX} levels"));
        }
        Ok(depth + 1)
    }

    fn plan(&mut self, p: &Plan, depth: usize) -> Result<(), String> {
        // A joined plan is 5 levels of JSON: it counts for two.
        let depth = self.enter(depth)? + 1;
        match &p.from {
            Source::Table { name, as_of } => {
                self.reads.tables.insert((name.clone(), as_of.clone()));
            }
            Source::Objects(t) => {
                self.reads.objects.insert(t.clone());
            }
            Source::Sql(text) => self.reads.sql.push(text.clone()),
        }
        for step in &p.steps {
            self.enter(depth)?;
            match step {
                Step::Filter(e) => self.expr(e, depth)?,
                Step::Select(list) | Step::WithColumns(list) => self.named(list, depth)?,
                Step::Aggregate { by, agg } => {
                    if by.is_empty() && agg.is_empty() {
                        return Err("an aggregate needs a key or a value".into());
                    }
                    self.named(by, depth)?;
                    self.named(agg, depth)?;
                }
                Step::Join { with, on, .. } => {
                    if on.is_empty() {
                        return Err("a join needs a column".into());
                    }
                    self.plan(with, depth)?;
                }
                Step::Sort(by) => self.orders(by, depth)?,
                Step::Limit(_) => {}
            }
        }
        Ok(())
    }

    fn named(&mut self, list: &[Named], depth: usize) -> Result<(), String> {
        list.iter().try_for_each(|n| self.expr(&n.expr, depth))
    }

    fn orders(&mut self, list: &[Order], depth: usize) -> Result<(), String> {
        list.iter().try_for_each(|o| self.expr(&o.expr, depth))
    }

    fn expr(&mut self, e: &Expr, depth: usize) -> Result<(), String> {
        let depth = self.enter(depth)?;
        match e {
            Expr::Col(_) | Expr::Lit(_) => Ok(()),
            Expr::Op { op, args } => {
                if !op.takes(args.len()) {
                    return Err(format!("{op:?} does not take {} values", args.len()));
                }
                args.iter().try_for_each(|a| self.expr(a, depth))
            }
            Expr::Call { args, order_by, .. } => {
                args.iter().try_for_each(|a| self.expr(a, depth))?;
                self.orders(order_by, depth)
            }
            Expr::Cast { expr, .. } => self.expr(expr, depth),
            Expr::Over {
                expr,
                partition_by,
                order_by,
            } => {
                if !matches!(**expr, Expr::Call { .. }) {
                    return Err("only a function runs over a window".into());
                }
                self.expr(expr, depth)?;
                partition_by.iter().try_for_each(|p| self.expr(p, depth))?;
                self.orders(order_by, depth)
            }
        }
    }
}

impl Plan {
    pub fn new(from: Source) -> Self {
        Self {
            from,
            steps: Vec::new(),
        }
    }

    /// What it reads, once its size and its shape are right.
    pub fn check(&self) -> Result<Reads, String> {
        let mut reads = Reads::default();
        let mut walk = Walk {
            nodes: 0,
            reads: &mut reads,
        };
        walk.plan(self, 0)?;
        Ok(reads)
    }
}

impl Expr {
    /// Its size and its shape, as [`Plan::check`].
    pub fn check(&self) -> Result<(), String> {
        Walk {
            nodes: 0,
            reads: &mut Reads::default(),
        }
        .expr(self, 0)
    }

    /// The name of its column when the code gives none: the column it reads, after
    /// the function that reads it.
    pub fn default_name(&self) -> Option<String> {
        match self {
            Self::Col(c) => Some(c.clone()),
            Self::Lit(_) => None,
            Self::Call { name, args, .. } => Some(match args.iter().find_map(Self::default_name) {
                Some(of) => format!("{name}_{of}"),
                None => name.clone(),
            }),
            Self::Op { args, .. } => args.iter().find_map(Self::default_name),
            Self::Cast { expr, .. } | Self::Over { expr, .. } => expr.default_name(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(c: &str) -> Expr {
        Expr::Col(c.into())
    }

    #[test]
    fn a_plan_names_what_it_reads_joined_plans_included() {
        let json = serde_json::json!({
            "from": { "table": { "name": "bars", "as_of": "2026-12-01T00:00:00Z" } },
            "steps": [
                { "filter": { "op": { "op": "gt", "args": [{ "col": "close" }, { "lit": 1.5 }] } } },
                { "join": { "with": { "from": { "objects": "instrument" } },
                            "on": [["ticker", "title"]], "how": "left" } },
                { "join": { "with": { "from": { "sql": "SELECT 1 AS x" } },
                            "on": [["x", "x"]], "how": "semi" } },
                { "limit": 5 }
            ]
        });
        let plan: Plan = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(serde_json::to_value(&plan).unwrap(), json);
        let reads = plan.check().unwrap();
        let at = Some("2026-12-01T00:00:00Z".to_string());
        assert_eq!(reads.tables, BTreeSet::from([("bars".into(), at)]));
        assert_eq!(reads.objects, BTreeSet::from(["instrument".into()]));
        assert_eq!(reads.sql, ["SELECT 1 AS x"]);
    }

    #[test]
    fn shapes_the_worker_cannot_run_are_refused() {
        let with = |step: Step| Plan {
            from: Source::Objects("a".into()),
            steps: vec![step],
        };
        let op = |op, args| Expr::Op { op, args };
        let mut deep = col("a");
        for _ in 0..=DEPTH_MAX {
            deep = op(Op::Not, vec![deep]);
        }
        for step in [
            Step::Filter(op(Op::Eq, vec![col("a")])),
            Step::Filter(deep),
            Step::Filter(Expr::Over {
                expr: Box::new(col("a")),
                partition_by: vec![],
                order_by: vec![],
            }),
            Step::Filter(op(Op::And, vec![col("a"); NODES_MAX])),
            Step::Aggregate {
                by: vec![],
                agg: vec![],
            },
            Step::Join {
                with: Box::new(Plan::new(Source::Objects("b".into()))),
                on: vec![],
                how: JoinHow::Inner,
            },
        ] {
            assert!(with(step.clone()).check().is_err(), "accepted: {step:?}");
        }
        let unknown = r#"{"from":{"objects":"a"},"steps":[{"write":"x"}]}"#;
        assert!(serde_json::from_str::<Plan>(unknown).is_err());
    }

    /// The deepest accepted plan still reads back from JSON.
    #[test]
    fn the_depth_limit_stays_under_the_one_of_json() {
        let mut e = col("a");
        for _ in 0..DEPTH_MAX - 2 {
            e = Expr::Call {
                name: "abs".into(),
                args: vec![e],
                distinct: false,
                order_by: vec![],
            };
        }
        let out = vec![Output {
            view: View::Rows,
            plan: Plan {
                from: Source::Objects("a".into()),
                steps: vec![Step::Select(vec![Named {
                    name: "x".into(),
                    expr: e,
                }])],
            },
        }];
        out[0].plan.check().unwrap();
        let text = serde_json::to_string(&out).unwrap();
        assert_eq!(serde_json::from_str::<Vec<Output>>(&text).unwrap(), out);
    }
}
