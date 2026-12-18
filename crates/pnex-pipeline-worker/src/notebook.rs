//! The plans of a notebook cell (notebooks.md D1315), run as a query of its author:
//! same queue, same tables fixed by the server, same limits. The plan is data: each
//! step becomes a step of DataFusion, no text is ever parsed but its `sql` sources.

use std::collections::HashMap;

use datafusion::arrow::array::{cast::AsArray, Array, RecordBatch};
use datafusion::arrow::compute::{can_cast_types, cast as cast_array};
use datafusion::arrow::datatypes::{DataType, Float64Type, Int64Type, TimeUnit};
use datafusion::common::tree_node::{Transformed, TreeNode};
use datafusion::common::{Column, ScalarValue};
use datafusion::error::{DataFusionError, Result as DfResult};
use datafusion::execution::{FunctionRegistry, SessionState};
use datafusion::functions_aggregate::expr_fn::approx_percentile_cont;
use datafusion::logical_expr::expr::{AggregateFunction, WindowFunction, WindowFunctionDefinition};
use datafusion::logical_expr::utils::find_aggregate_exprs;
use datafusion::logical_expr::{self as le, lit, SortExpr, WindowFrame};
use datafusion::prelude::{DataFrame, JoinType, SessionContext};
use pnex_core::err_codes;
use pnex_core::notebook::plan::{
    CastTo, ColumnProfile, Computed, Expr, Job, JoinHow, Lit, Named, Op, Order, Plan, Profile,
    Source, Step, View, OUTPUTS_MAX,
};
use serde_json::{json, Value};

use super::analysis::{
    bounded, first_rows, objects_input, query_failure, type_of, Queued, QUERY_TIMEOUT,
};
use super::{cut, engine, Failure, Worker};

/// Columns one profile describes.
const PROFILE_COLUMNS_MAX: usize = 100;
const HISTOGRAM_STEPS: i64 = 20;

/// What each source of the plans reads, ready before any plan is built.
#[derive(Default)]
struct Sources(HashMap<String, DataFrame>);

impl Sources {
    fn key(s: &Source) -> String {
        serde_json::to_string(s).unwrap_or_default()
    }
}

fn plan_invalid(reason: impl std::fmt::Display) -> Failure {
    Failure::new(
        err_codes::NOTEBOOK_PLAN_INVALID,
        json!({ "reason": cut(&reason.to_string()) }),
    )
}

/// A failure of the engine is about the plan, where a query would blame its SQL.
fn failure(e: DataFusionError) -> Failure {
    let f = query_failure(e);
    match f.code {
        err_codes::ANALYSIS_SQL_INVALID => Failure::new(err_codes::NOTEBOOK_PLAN_INVALID, f.args),
        _ => f,
    }
}

impl Worker {
    /// `{"outputs": [Computed]}`, in the order the cell asked.
    pub(crate) async fn cell_results(&self, q: &Queued, job: &Value) -> Result<Value, Failure> {
        let job: Job = serde_json::from_value(job.clone()).map_err(plan_invalid)?;
        if job.outputs.len() > OUTPUTS_MAX {
            return Err(plan_invalid("too many results"));
        }
        for o in &job.outputs {
            o.plan.check().map_err(plan_invalid)?;
        }
        let ctx = self
            .session(q.org_id, &[], engine::Joins::Hash)
            .await
            .map_err(Failure::storage)?;
        let run = async {
            let mut sources = Sources::default();
            for o in &job.outputs {
                self.load(&ctx, q, &job, &o.plan, &mut sources).await?;
            }
            let state = ctx.state();
            let mut out = Vec::with_capacity(job.outputs.len());
            for (i, o) in job.outputs.iter().enumerate() {
                let computed = compute(&state, &sources, &o.plan, &o.view).await;
                out.push(computed.map_err(|e| {
                    let mut f = failure(e);
                    if let Some(args) = f.args.as_object_mut() {
                        args.insert("output".into(), json!(i));
                    }
                    f
                })?);
            }
            bounded(json!({ "outputs": out }))
        };
        tokio::time::timeout(QUERY_TIMEOUT, run)
            .await
            .unwrap_or_else(|_| Err(Failure::new(err_codes::ANALYSIS_TIMEOUT, Value::Null)))
    }

    /// Opens the sources of a plan and of those it joins, each once: two results of a
    /// cell read the same version of a table.
    async fn load(
        &self,
        ctx: &SessionContext,
        q: &Queued,
        job: &Job,
        plan: &Plan,
        sources: &mut Sources,
    ) -> Result<(), Failure> {
        let mut waiting = vec![plan];
        while let Some(plan) = waiting.pop() {
            waiting.extend(plan.steps.iter().filter_map(|s| match s {
                Step::Join { with, .. } => Some(&**with),
                _ => None,
            }));
            let key = Sources::key(&plan.from);
            if sources.0.contains_key(&key) {
                continue;
            }
            let read = match &plan.from {
                Source::Table { name, as_of } => {
                    let version = match as_of {
                        None => None,
                        Some(at) => Some(
                            job.versions
                                .iter()
                                .find(|v| v.name == *name && v.as_of == *at)
                                .ok_or_else(|| plan_invalid(format!("no version of {name}")))?
                                .snapshot,
                        ),
                    };
                    let input = self.table_input(q, name, version).await?;
                    self.read(ctx, &input).await.map_err(Failure::storage)?
                }
                Source::Objects(t) => {
                    let input = objects_input(q, t)?;
                    self.read(ctx, &input).await.map_err(Failure::storage)?
                }
                Source::Sql(text) => {
                    self.register_named(ctx, q, text).await?;
                    ctx.sql_with_options(text, engine::read_only())
                        .await
                        .map_err(query_failure)?
                }
            };
            sources.0.insert(key, plain(read).map_err(failure)?);
        }
        Ok(())
    }
}

async fn compute(
    state: &SessionState,
    sources: &Sources,
    plan: &Plan,
    view: &View,
) -> DfResult<Computed> {
    let frame = build(state, sources, plan)?;
    Ok(match view {
        View::Rows | View::Plot(_) => Computed::Rows(first_rows(frame).await?),
        View::Profile => Computed::Profile(profile(frame).await?),
    })
}

// ── Plan to frame ──

/// A column by its exact name: never parsed, so a dot or a capital is part of it.
fn column(name: &str) -> le::Expr {
    le::Expr::Column(Column::from_name(name))
}

fn refused<T>(message: impl Into<String>) -> DfResult<T> {
    Err(DataFusionError::Plan(message.into()))
}

/// The frame with bare column names: the two sides of a join never share a qualifier.
fn plain(frame: DataFrame) -> DfResult<DataFrame> {
    let columns: Vec<le::Expr> = frame
        .schema()
        .iter()
        .map(|(q, f)| le::Expr::Column(Column::new(q.cloned(), f.name())).alias(f.name()))
        .collect();
    frame.select(columns)
}

fn names(frame: &DataFrame) -> Vec<String> {
    let fields = frame.schema().fields().iter();
    fields.map(|f| f.name().clone()).collect()
}

fn build(state: &SessionState, sources: &Sources, plan: &Plan) -> DfResult<DataFrame> {
    let source = sources.0.get(&Sources::key(&plan.from));
    let Some(mut frame) = source.cloned() else {
        return refused("a source of the plan is missing");
    };
    for step in &plan.steps {
        frame = match step {
            Step::Filter(e) => frame.filter(expr(state, e)?)?,
            Step::Select(list) => frame.select(all_named(state, list)?)?,
            Step::WithColumns(list) => {
                let new = |n: &String| list.iter().any(|c| c.name == *n);
                let kept = names(&frame).into_iter().filter(|n| !new(n));
                let mut columns: Vec<le::Expr> = kept.map(|n| column(&n)).collect();
                columns.extend(all_named(state, list)?);
                frame.select(columns)?
            }
            Step::Aggregate { by, agg } => aggregate(state, frame, by, agg)?,
            Step::Join { with, on, how } => join(frame, build(state, sources, with)?, on, *how)?,
            Step::Sort(by) => frame.sort(orders(state, by)?)?,
            Step::Limit(n) => frame.limit(0, Some(*n as usize))?,
        };
    }
    Ok(frame)
}

fn all_named(state: &SessionState, list: &[Named]) -> DfResult<Vec<le::Expr>> {
    let one = |n: &Named| Ok(expr(state, &n.expr)?.alias(&n.name));
    list.iter().map(one).collect()
}

/// The engine aggregates calls alone: `sum(a) / sum(b)` is two of them, then a column.
fn aggregate(
    state: &SessionState,
    frame: DataFrame,
    by: &[Named],
    agg: &[Named],
) -> DfResult<DataFrame> {
    let values = all_named(state, agg)?;
    let calls = find_aggregate_exprs(&values);
    let name = |i: usize| format!("__pnex_agg_{i}");
    let named = calls
        .iter()
        .enumerate()
        .map(|(i, c)| c.clone().alias(name(i)));
    let frame = frame.aggregate(all_named(state, by)?, named.collect())?;
    let mut columns: Vec<le::Expr> = by.iter().map(|n| column(&n.name)).collect();
    for v in values {
        let of_calls = v.transform_down(|e| {
            Ok(match calls.iter().position(|c| *c == e) {
                Some(i) => Transformed::yes(column(&name(i))),
                None => Transformed::no(e),
            })
        })?;
        columns.push(of_calls.data);
    }
    frame.select(columns)
}

/// Keeps every column of the left, and those of the right but its keys: `_right` is
/// added to a name both sides have.
fn join(
    left: DataFrame,
    right: DataFrame,
    on: &[(String, String)],
    how: JoinHow,
) -> DfResult<DataFrame> {
    let mine = names(&left);
    let key = |i: usize| format!("__pnex_key_{i}");
    let mut theirs: Vec<le::Expr> = Vec::new();
    for (i, (_, r)) in on.iter().enumerate() {
        theirs.push(column(r).alias(key(i)));
    }
    let mut columns: Vec<String> = mine.clone();
    let kind = match how {
        JoinHow::Inner => JoinType::Inner,
        JoinHow::Left => JoinType::Left,
        JoinHow::Semi => JoinType::LeftSemi,
        JoinHow::Anti => JoinType::LeftAnti,
    };
    if matches!(how, JoinHow::Inner | JoinHow::Left) {
        for n in names(&right) {
            if on.iter().any(|(_, r)| *r == n) {
                continue;
            }
            let shown = match mine.contains(&n) {
                true => format!("{n}_right"),
                false => n.clone(),
            };
            theirs.push(column(&n).alias(&shown));
            columns.push(shown);
        }
    }
    let right = right.select(theirs)?;
    let same = (0..on.len()).map(|i| column(&on[i].0).eq(column(&key(i))));
    left.join_on(right, kind, same)?
        .select(columns.iter().map(|c| column(c)).collect::<Vec<_>>())
}

fn orders(state: &SessionState, by: &[Order]) -> DfResult<Vec<SortExpr>> {
    by.iter()
        // Empty values last, either way.
        .map(|o| Ok(expr(state, &o.expr)?.sort(!o.desc, false)))
        .collect()
}

fn expr(state: &SessionState, e: &Expr) -> DfResult<le::Expr> {
    Ok(match e {
        Expr::Col(name) => column(name),
        Expr::Lit(l) => match l {
            Lit::Null => le::Expr::Literal(ScalarValue::Null, None),
            Lit::Bool(b) => lit(*b),
            Lit::Int(i) => lit(*i),
            Lit::Float(f) => lit(*f),
            Lit::Text(t) => lit(t.clone()),
        },
        Expr::Cast { expr: of, to } => le::cast(
            expr(state, of)?,
            match to {
                CastTo::Text => DataType::Utf8,
                CastTo::Integer => DataType::Int64,
                CastTo::Number => DataType::Float64,
                CastTo::Boolean => DataType::Boolean,
                CastTo::Date => DataType::Date32,
                CastTo::Timestamp => DataType::Timestamp(TimeUnit::Microsecond, None),
            },
        ),
        Expr::Op { op, args } => {
            let args = args.iter().map(|a| expr(state, a));
            operation(*op, args.collect::<DfResult<_>>()?)?
        }
        Expr::Call {
            name,
            args,
            distinct,
            order_by,
        } => {
            let args = arguments(state, args)?;
            if let Ok(f) = state.udf(name) {
                if *distinct || !order_by.is_empty() {
                    return refused(format!("{name} takes neither distinct nor order_by"));
                }
                f.call(args)
            } else if let Ok(f) = state.udaf(name) {
                let args = counted(name, args);
                let mut order_by = orders(state, order_by)?;
                // Its values are always ordered: by themselves when the code says nothing.
                if f.name() == "approx_percentile_cont" && order_by.is_empty() {
                    order_by.extend(args.first().map(|a| a.clone().sort(true, false)));
                }
                le::Expr::AggregateFunction(AggregateFunction::new_udf(
                    f, args, *distinct, None, order_by, None,
                ))
            } else if state.udwf(name).is_ok() {
                return refused(format!("{name} needs .over(…)"));
            } else {
                return refused(format!("unknown function {name}"));
            }
        }
        Expr::Over {
            expr: of,
            partition_by,
            order_by,
        } => {
            let Expr::Call {
                name,
                args,
                distinct,
                ..
            } = &**of
            else {
                return refused("only a function runs over a window");
            };
            let fun = match (state.udwf(name), state.udaf(name)) {
                (Ok(f), _) => WindowFunctionDefinition::WindowUDF(f),
                (_, Ok(f)) => WindowFunctionDefinition::AggregateUDF(f),
                _ => return refused(format!("{name} does not run over a window")),
            };
            let mut window = WindowFunction::new(fun, counted(name, arguments(state, args)?));
            window.params.partition_by = arguments(state, partition_by)?;
            window.params.order_by = orders(state, order_by)?;
            // As in SQL: up to the current row once there is an order, else all the rows.
            let ordered = !order_by.is_empty();
            window.params.window_frame = WindowFrame::new(ordered.then_some(false));
            window.params.distinct = *distinct;
            le::Expr::WindowFunction(Box::new(window))
        }
    })
}

fn arguments(state: &SessionState, args: &[Expr]) -> DfResult<Vec<le::Expr>> {
    args.iter().map(|a| expr(state, a)).collect()
}

/// `count()` counts the rows.
fn counted(name: &str, args: Vec<le::Expr>) -> Vec<le::Expr> {
    match name == "count" && args.is_empty() {
        true => vec![lit(1i64)],
        false => args,
    }
}

fn operation(op: Op, args: Vec<le::Expr>) -> DfResult<le::Expr> {
    let mut args = args.into_iter();
    let Some(a) = args.next() else {
        return refused("an operation without a value");
    };
    Ok(match op {
        Op::Not => !a,
        Op::Neg => -a,
        Op::IsNull => a.is_null(),
        Op::In => a.in_list(args.collect(), false),
        Op::And => args.fold(a, |l, r| l.and(r)),
        Op::Or => args.fold(a, |l, r| l.or(r)),
        Op::Add => args.fold(a, |l, r| l + r),
        Op::Mul => args.fold(a, |l, r| l * r),
        _ => {
            let Some(b) = args.next() else {
                return refused("an operation without its second value");
            };
            match op {
                Op::Eq => a.eq(b),
                Op::Ne => a.not_eq(b),
                Op::Lt => a.lt(b),
                Op::Le => a.lt_eq(b),
                Op::Gt => a.gt(b),
                Op::Ge => a.gt_eq(b),
                Op::Sub => a - b,
                Op::Div => le::cast(a, DataType::Float64) / b,
                _ => a % b,
            }
        }
    })
}

// ── Profile ──

/// One row of aggregates, read by position.
struct Measures(RecordBatch);

impl Measures {
    async fn of(frame: &DataFrame, values: Vec<le::Expr>) -> DfResult<Self> {
        let named = values
            .into_iter()
            .enumerate()
            .map(|(i, v)| v.alias(format!("m{i}")))
            .collect();
        let batches = frame.clone().aggregate(vec![], named)?.collect().await?;
        match batches.into_iter().find(|b| b.num_rows() == 1) {
            Some(b) => Ok(Self(b)),
            None => refused("the profile has no row"),
        }
    }

    fn count(&self, i: usize) -> u64 {
        let c = cast_array(self.0.column(i), &DataType::Int64);
        c.map_or(0, |c| c.as_primitive::<Int64Type>().value(0).max(0) as u64)
    }

    fn number(&self, i: usize) -> Option<f64> {
        let c = cast_array(self.0.column(i), &DataType::Float64).ok()?;
        let c = c.as_primitive::<Float64Type>();
        (!c.is_null(0))
            .then(|| c.value(0))
            .filter(|f| f.is_finite())
    }

    fn text(&self, i: usize) -> Option<String> {
        let c = cast_array(self.0.column(i), &DataType::Utf8).ok()?;
        let c = c.as_string::<i32>();
        (!c.is_null(0)).then(|| c.value(0).to_string())
    }
}

/// Two reads of the frame: the bounds of each column, then its histogram.
async fn profile(frame: DataFrame) -> DfResult<Profile> {
    use datafusion::functions_aggregate::expr_fn::{approx_distinct, count, max, min};
    let state = frame.schema().as_arrow().clone();
    let all = state.fields();
    let fields: Vec<_> = all.iter().take(PROFILE_COLUMNS_MAX).collect();
    let as_number = |name: &str| le::cast(column(name), DataType::Float64);

    let mut values = vec![count(lit(1i64))];
    // Where the measures of each column start; `None` past its count for a nested one.
    let mut at = Vec::new();
    for f in &fields {
        let (c, kind) = (column(f.name()), f.data_type());
        at.push(values.len());
        values.push(count(c.clone()));
        if can_cast_types(kind, &DataType::Utf8) && !kind.is_nested() {
            values.push(approx_distinct(le::cast(c.clone(), DataType::Utf8)));
            values.push(min(c.clone()));
            values.push(max(c));
            if kind.is_numeric() {
                for q in [0.25, 0.5, 0.75] {
                    let sorted = as_number(f.name()).sort(true, false);
                    values.push(approx_percentile_cont(sorted, lit(q), None));
                }
            }
        }
    }
    let m = Measures::of(&frame, values).await?;
    let rows = m.count(0);
    let mut columns = Vec::with_capacity(fields.len());
    let mut steps = Vec::new();
    for (f, at) in fields.iter().zip(at) {
        let kind = f.data_type();
        let mut p = ColumnProfile {
            name: f.name().clone(),
            kind: type_of(kind).to_string(),
            nulls: rows.saturating_sub(m.count(at)),
            ..Default::default()
        };
        if can_cast_types(kind, &DataType::Utf8) && !kind.is_nested() {
            p.distinct = Some(m.count(at + 1));
            p.min = m.text(at + 2);
            p.max = m.text(at + 3);
        }
        if kind.is_numeric() {
            p.quartiles = match (m.number(at + 4), m.number(at + 5), m.number(at + 6)) {
                (Some(a), Some(b), Some(c)) => Some([a, b, c]),
                _ => None,
            };
            if let (Some(lo), Some(hi)) = (m.number(at + 2), m.number(at + 3)) {
                // One value only fills the first step.
                let width = if hi > lo {
                    (hi - lo) / HISTOGRAM_STEPS as f64
                } else {
                    1.0
                };
                let x = as_number(f.name());
                for i in 0..HISTOGRAM_STEPS {
                    let from = x.clone().gt_eq(lit(lo + width * i as f64));
                    let to = match i == HISTOGRAM_STEPS - 1 {
                        true => x.clone().lt_eq(lit(hi)),
                        false => x.clone().lt(lit(lo + width * (i + 1) as f64)),
                    };
                    steps.push(count(le::when(from.and(to), lit(1i64)).end()?));
                }
                p.histogram = Some(Vec::new());
            }
        }
        columns.push(p);
    }
    if !steps.is_empty() {
        let m = Measures::of(&frame, steps).await?;
        let mut i = 0;
        for h in columns.iter_mut().filter_map(|c| c.histogram.as_mut()) {
            *h = (0..HISTOGRAM_STEPS as usize)
                .map(|s| m.count(i + s))
                .collect();
            i += HISTOGRAM_STEPS as usize;
        }
    }
    Ok(Profile {
        rows,
        columns,
        truncated: all.len() > PROFILE_COLUMNS_MAX,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use datafusion::arrow::array::{ArrayRef, Float64Array, Int64Array, StringArray};
    use datafusion::arrow::datatypes::{Field, Schema};
    use pnex_core::notebook::plan::Rows;
    use pnex_core::notebook::starlark_api::{eval_cells, CellCode};

    /// Runs the code of a cell as the sandbox, the server and the worker would, over
    /// two small tables.
    async fn cell(code: &str) -> DfResult<Vec<Computed>> {
        let limits = engine::Limits {
            memory_bytes: 64 * 1024 * 1024,
            partitions: 2,
            spill_dir: std::env::temp_dir(),
            spill_max_bytes: 1024 * 1024 * 1024,
        };
        let ctx = engine::session(&limits, engine::Joins::Hash).unwrap();
        let table = |columns: Vec<(&str, ArrayRef)>| {
            let fields: Vec<Field> = columns
                .iter()
                .map(|(n, a)| Field::new(*n, a.data_type().clone(), true))
                .collect();
            let arrays = columns.into_iter().map(|(_, a)| a).collect();
            let batch = RecordBatch::try_new(Arc::new(Schema::new(fields)), arrays).unwrap();
            plain(ctx.read_batch(batch).unwrap()).unwrap()
        };
        let reads = table(vec![
            (
                "Device.Id",
                Arc::new(StringArray::from(vec!["a", "a", "b", "c"])),
            ),
            ("ts", Arc::new(Int64Array::from(vec![1, 2, 1, 1]))),
            (
                "temp",
                Arc::new(Float64Array::from(vec![
                    Some(10.0),
                    Some(40.0),
                    Some(31.0),
                    None,
                ])),
            ),
        ]);
        let devices = table(vec![
            ("id", Arc::new(StringArray::from(vec!["a", "b"]))),
            ("ts", Arc::new(Int64Array::from(vec![7, 8]))),
            (
                "room",
                Arc::new(StringArray::from(vec!["Kitchen", "Cellar"])),
            ),
        ]);
        let mut sources = Sources::default();
        for (name, frame) in [("reads", reads), ("devices", devices)] {
            let s = Source::Table {
                name: name.into(),
                as_of: None,
            };
            sources.0.insert(Sources::key(&s), frame);
        }
        let code = format!("r = table(\"reads\")\nd = table(\"devices\")\n{code}");
        let cells = [CellCode {
            name: "c".into(),
            code,
        }];
        let eval = eval_cells(&cells, 5_000);
        assert_eq!(eval.error, None);
        let mut out = Vec::new();
        for o in &eval.outputs {
            o.plan.check().unwrap();
            out.push(compute(&ctx.state(), &sources, &o.plan, &o.view).await?);
        }
        Ok(out)
    }

    async fn rows(code: &str) -> Rows {
        match cell(code).await.unwrap().remove(0) {
            Computed::Rows(r) => r,
            other => panic!("{other:?}"),
        }
    }

    fn text(r: &Rows) -> Vec<String> {
        let cell = |v: &Option<String>| v.clone().unwrap_or("-".into());
        let line = |l: &Vec<Option<String>>| l.iter().map(cell).collect::<Vec<_>>().join("|");
        r.rows.iter().map(line).collect()
    }

    #[tokio::test]
    async fn filters_groups_and_sorts() {
        let r = rows(
            "show(r.filter(col(\"temp\") > 9, ~col(\"temp\").is_null())\n\
             \x20 .group_by(\"Device.Id\")\n\
             \x20 .agg(mean(\"temp\").alias(\"average\"), count(),\n\
             \x20      (sum(\"temp\") / count(\"temp\") + 1).alias(\"more\"))\n\
             \x20 .sort(col(\"average\").desc()).limit(5))",
        )
        .await;
        assert_eq!(r.columns, ["Device.Id", "average", "count", "more"]);
        assert_eq!(r.types, ["text", "number", "integer", "number"]);
        assert_eq!(text(&r), ["b|31.0|1|32.0", "a|25.0|2|26.0"]);
        assert!(!r.truncated);
    }

    #[tokio::test]
    async fn joins_keep_both_sides_apart() {
        let on = "on=[(\"Device.Id\", \"id\")]";
        let sorted = ".sort(\"Device.Id\", \"ts\")";
        let r = rows(&format!("show(r.join(d, {on}){sorted})")).await;
        assert_eq!(r.columns, ["Device.Id", "ts", "temp", "ts_right", "room"]);
        assert_eq!(
            text(&r),
            [
                "a|1|10.0|7|Kitchen",
                "a|2|40.0|7|Kitchen",
                "b|1|31.0|8|Cellar"
            ]
        );
        let r = rows(&format!("show(r.join(d, {on}, how=\"left\"){sorted})")).await;
        assert_eq!(text(&r)[3], "c|1|-|-|-");
        let r = rows(&format!("show(r.join(d, {on}, how=\"anti\"))")).await;
        assert_eq!(text(&r), ["c|1|-"]);
        // A table joined to itself.
        let r =
            rows("show(d.join(d, on=\"id\", how=\"semi\").join(d, on=\"id\").sort(\"id\"))").await;
        assert_eq!(text(&r), ["a|7|Kitchen|7|Kitchen", "b|8|Cellar|8|Cellar"]);
    }

    #[tokio::test]
    async fn windows_and_replaced_columns() {
        let r = rows(
            "show(r.with_columns(\n\
             \x20   row_number().over(\"Device.Id\", col(\"ts\").desc()).alias(\"n\"),\n\
             \x20   max(\"temp\").over(\"Device.Id\").alias(\"top\"),\n\
             \x20   (col(\"ts\") / 2).alias(\"ts\"))\n\
             \x20 .sort(\"Device.Id\", \"n\").select(\"Device.Id\", \"n\", \"top\", \"ts\"))",
        )
        .await;
        assert_eq!(
            text(&r),
            ["a|1|40.0|1.0", "a|2|40.0|0.5", "b|1|31.0|0.5", "c|1|-|0.5"]
        );
    }

    #[tokio::test]
    async fn functions_of_the_engine_and_of_pnex() {
        let r = rows(
            "show(d.select(upper(\"room\").alias(\"u\"), concat(col(\"id\"), \"-x\").alias(\"c\"),\n\
             \x20 luhn(lit(\"732829320\")).alias(\"l\"), col(\"ts\").cast(\"text\").alias(\"t\"),\n\
             \x20 col(\"id\").is_in([\"a\"]).alias(\"a\")).sort(\"c\"))",
        )
        .await;
        assert_eq!(
            text(&r),
            ["KITCHEN|a-x|true|7|true", "CELLAR|b-x|true|8|false"]
        );
        let r = rows(
            "show(r.group_by().agg(approx_percentile_cont(\"temp\", 0.5).alias(\"p\"),\n\
             \x20 first_value(col(\"temp\"), order_by=\"temp\").alias(\"f\"),\n\
             \x20 count(\"Device.Id\", distinct=True).alias(\"n\")))",
        )
        .await;
        assert_eq!(text(&r), ["31.0|10.0|3"]);
    }

    #[tokio::test]
    async fn an_empty_result_keeps_its_columns() {
        let r = rows("show(r.filter(col(\"temp\") > 1000))").await;
        assert_eq!(r.columns, ["Device.Id", "ts", "temp"]);
        assert!(r.rows.is_empty());
    }

    #[tokio::test]
    async fn a_profile_describes_each_column() {
        let out = cell("profile(r)\nprofile(r.filter(col(\"ts\") > 99))")
            .await
            .unwrap();
        let Computed::Profile(p) = &out[0] else {
            panic!("{out:?}");
        };
        assert_eq!((p.rows, p.truncated), (4, false));
        let (device, temp) = (&p.columns[0], &p.columns[2]);
        assert_eq!((device.nulls, device.distinct), (0, Some(3)));
        assert_eq!(device.min.as_deref(), Some("a"));
        assert_eq!((&device.quartiles, &device.histogram), (&None, &None));
        assert_eq!((temp.nulls, temp.distinct), (1, Some(3)));
        assert_eq!(temp.max.as_deref(), Some("40.0"));
        let h = temp.histogram.as_ref().unwrap();
        assert_eq!((h.len(), h.iter().sum::<u64>()), (20, 3));
        assert_eq!((h[0], h[14], h[19]), (1, 1, 1));
        // One value: every row in the first step.
        assert_eq!(
            p.columns[1].histogram.as_ref().unwrap().iter().sum::<u64>(),
            4
        );
        let Computed::Profile(empty) = &out[1] else {
            panic!("{out:?}");
        };
        assert_eq!((empty.rows, &empty.columns[2].histogram), (0, &None));
    }

    #[tokio::test]
    async fn what_cannot_run_says_why() {
        for (code, why) in [
            ("show(r.select(\"nope\"))", "nope"),
            ("show(r.with_columns(row_number().alias(\"n\")))", "over"),
            (
                "show(r.select(upper(\"temp\", distinct=True).alias(\"u\")))",
                "distinct",
            ),
        ] {
            let e = cell(code).await.expect_err(code).to_string();
            assert!(e.contains(why), "{code}: {e}");
        }
    }
}
