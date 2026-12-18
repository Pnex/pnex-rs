//! The Starlark of notebooks (notebooks.md §3.3): its functions build a [`Plan`],
//! none reads a row, a file or the network. Runs in the Starlark child process only
//! ([`crate::starlark_isolated::eval_cells`]).
//!
//! A cell sees the names of the cells before it: they run again first, which costs
//! nothing as they only describe. No state is kept between two runs.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::time::{Duration, Instant};

use allocative::Allocative;
use serde::{Deserialize, Serialize};
use starlark::environment::{
    Globals, GlobalsBuilder, LibraryExtension, Methods, MethodsBuilder, Module,
};
use starlark::eval::Evaluator;
use starlark::syntax::{AstModule, Dialect};
use starlark::values::float::UnpackFloat;
use starlark::values::list::ListRef;
use starlark::values::none::NoneType;
use starlark::values::tuple::{TupleRef, UnpackTuple};
use starlark::values::{
    Heap, NoSerialize, ProvidesStaticType, StarlarkPagable, StarlarkValue, UnpackValue, Value,
    ValueLike,
};

use super::document::CellError;
use super::plan::{
    CastTo, Expr, JoinHow, Lit, Mark, Named, Op, Order, Output, Plan, Plot, Source, Step, View,
    OUTPUTS_MAX,
};
use crate::analysis::{AGGREGATE_FUNCTIONS, SCALAR_FUNCTIONS, WINDOW_FUNCTIONS};
use crate::starlark_sandbox as sandbox;

const PRINT_MAX_BYTES: usize = 64 * 1024;

/// The code of one cell, under its name.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CellCode {
    pub name: String,
    pub code: String,
}

/// What the last cell asked for, up to the error that stopped it.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct CellEval {
    pub outputs: Vec<Output>,
    /// Lines written with `print`.
    pub prints: Vec<String>,
    pub error: Option<CellError>,
}

fn refused(message: impl fmt::Display) -> starlark::Error {
    starlark::Error::new_other(anyhow::anyhow!("{message}"))
}

type Res<T> = starlark::Result<T>;

// ── Values ──

thread_local! {
    /// An expression was read as true or false: `and`, `or`, `not` and `if` see no
    /// row, so the result would be silently wrong.
    static AS_CONDITION: Cell<bool> = const { Cell::new(false) };
}

// No value is ever paged to disk: the macro asks for the trait all the same.
#[derive(Debug, Clone, ProvidesStaticType, NoSerialize, StarlarkPagable, Allocative)]
struct ExprValue {
    #[allocative(skip)]
    #[starlark_pagable(skip = "Expr::Lit(Lit::Null)")]
    expr: Expr,
    alias: Option<String>,
    desc: bool,
}
starlark::starlark_simple_value!(ExprValue);

/// A table not read yet.
#[derive(Debug, Clone, ProvidesStaticType, NoSerialize, StarlarkPagable, Allocative)]
struct Frame {
    #[allocative(skip)]
    #[starlark_pagable(skip = "Plan::new(Source::Sql(String::new()))")]
    plan: Plan,
}
starlark::starlark_simple_value!(Frame);

/// `frame.group_by(…)`, waiting for `agg`.
#[derive(Debug, Clone, ProvidesStaticType, NoSerialize, StarlarkPagable, Allocative)]
struct Grouped {
    #[allocative(skip)]
    #[starlark_pagable(skip = "Plan::new(Source::Sql(String::new()))")]
    plan: Plan,
    #[allocative(skip)]
    #[starlark_pagable(skip)]
    by: Vec<Named>,
}
starlark::starlark_simple_value!(Grouped);

/// Printed as its plan: there is no row to show yet.
macro_rules! shown_as_json {
    ($t:ty, $f:ident) => {
        impl fmt::Display for $t {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&serde_json::to_string(&self.$f).unwrap_or_default())
            }
        }
    };
}
shown_as_json!(ExprValue, expr);
shown_as_json!(Frame, plan);
shown_as_json!(Grouped, plan);

#[starlark::values::starlark_value(type = "Expr")]
impl<'v> StarlarkValue<'v> for ExprValue {
    fn get_methods() -> Option<&'static Methods> {
        Some(EXPR_METHODS.methods())
    }

    fn to_bool(&self) -> bool {
        AS_CONDITION.set(true);
        true
    }

    fn minus(&self, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        operation(Op::Neg, vec![self.expr.clone()], heap)
    }

    fn bit_not(&self, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        operation(Op::Not, vec![self.expr.clone()], heap)
    }
}

#[starlark::values::starlark_value(type = "Table")]
impl<'v> StarlarkValue<'v> for Frame {
    fn get_methods() -> Option<&'static Methods> {
        Some(FRAME_METHODS.methods())
    }
}

#[starlark::values::starlark_value(type = "Groups")]
impl<'v> StarlarkValue<'v> for Grouped {
    fn get_methods() -> Option<&'static Methods> {
        Some(GROUPED_METHODS.methods())
    }
}

// ── From Starlark values ──

fn expression<'v>(expr: Expr, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
    expr.check().map_err(refused)?;
    Ok(heap.alloc(ExprValue {
        expr,
        alias: None,
        desc: false,
    }))
}

fn operation<'v>(op: Op, args: Vec<Expr>, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
    let mut flat = Vec::with_capacity(args.len());
    for (i, a) in args.into_iter().enumerate() {
        match a {
            // `a & b & c` stays one operation: long chains do not nest.
            Expr::Op { op: inner, args } if i == 0 && inner == op && op.chains() => {
                flat.extend(args)
            }
            a => flat.push(a),
        }
    }
    expression(Expr::Op { op, args: flat }, heap)
}

fn literal(v: Value) -> Res<Lit> {
    if v.is_none() {
        return Ok(Lit::Null);
    }
    if let Some(b) = v.unpack_bool() {
        return Ok(Lit::Bool(b));
    }
    if let Some(s) = v.unpack_str() {
        return Ok(Lit::Text(s.to_string()));
    }
    if let Some(i) = i64::unpack_value(v)? {
        return Ok(Lit::Int(i));
    }
    match UnpackFloat::unpack_value(v)? {
        Some(UnpackFloat(f)) if f.is_finite() => Ok(Lit::Float(f)),
        _ => Err(refused(format!(
            "a {} is not a value of a column",
            v.get_type()
        ))),
    }
}

fn is_expr(v: Value) -> bool {
    v.downcast_ref::<ExprValue>().is_some()
}

/// An expression, or a plain value.
fn value_expr(v: Value) -> Res<Expr> {
    match v.downcast_ref::<ExprValue>() {
        Some(e) => Ok(e.expr.clone()),
        None => literal(v).map(Expr::Lit),
    }
}

/// An expression, or the name of a column.
fn column_expr(v: Value) -> Res<Expr> {
    match v.unpack_str() {
        Some(c) => Ok(Expr::Col(c.to_string())),
        None => value_expr(v),
    }
}

/// One value, or the items of a list or a tuple.
fn items<'v>(v: Value<'v>) -> Vec<Value<'v>> {
    if v.is_none() {
        Vec::new()
    } else if let Some(l) = ListRef::from_value(v) {
        l.content().to_vec()
    } else if let Some(t) = TupleRef::from_value(v) {
        t.content().to_vec()
    } else {
        vec![v]
    }
}

fn named(v: Value) -> Res<Named> {
    let expr = column_expr(v)?;
    let alias = v
        .downcast_ref::<ExprValue>()
        .and_then(|e| e.alias.clone())
        .or_else(|| expr.default_name());
    match alias {
        Some(name) => Ok(Named { name, expr }),
        None => Err(refused("this column needs a name: add .alias(\"name\")")),
    }
}

fn all_named(values: &[Value]) -> Res<Vec<Named>> {
    values
        .iter()
        .flat_map(|v| items(*v))
        .map(named)
        .collect::<Res<_>>()
}

fn order(v: Value, desc: bool) -> Res<Order> {
    Ok(Order {
        expr: column_expr(v)?,
        desc: desc || v.downcast_ref::<ExprValue>().is_some_and(|e| e.desc),
    })
}

fn frame_of<'v>(v: Value<'v>) -> Res<&'v Frame> {
    v.downcast_ref::<Frame>()
        .ok_or_else(|| refused(format!("a table was expected, not a {}", v.get_type())))
}

fn frame<'v>(plan: Plan, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
    plan.check().map_err(refused)?;
    Ok(heap.alloc(Frame { plan }))
}

impl Frame {
    fn then<'v>(&self, step: Step, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        let mut plan = self.plan.clone();
        plan.steps.push(step);
        frame(plan, heap)
    }
}

// ── Methods ──

starlark::methods_static!(EXPR_METHODS = expr_methods);
starlark::methods_static!(FRAME_METHODS = frame_methods);
starlark::methods_static!(GROUPED_METHODS = grouped_methods);

#[starlark::starlark_module]
fn expr_methods(builder: &mut MethodsBuilder) {
    /// Gives the column its name.
    fn alias<'v>(this: &ExprValue, name: &str, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        Ok(heap.alloc(ExprValue {
            alias: Some(name.to_string()),
            ..this.clone()
        }))
    }

    /// Sorts from the largest, inside `sort` or `order_by`.
    fn desc<'v>(this: &ExprValue, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        Ok(heap.alloc(ExprValue {
            desc: true,
            ..this.clone()
        }))
    }

    /// `text`, `integer`, `number`, `boolean`, `date` or `timestamp`.
    fn cast<'v>(this: &ExprValue, to: &str, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        let to = CastTo::parse(to).ok_or_else(|| {
            refused("cast takes text, integer, number, boolean, date or timestamp")
        })?;
        let expr = Box::new(this.expr.clone());
        expression(Expr::Cast { expr, to }, heap)
    }

    fn is_null<'v>(this: &ExprValue, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        operation(Op::IsNull, vec![this.expr.clone()], heap)
    }

    /// True when the value is one of the list.
    fn is_in<'v>(
        this: &ExprValue,
        values: Value<'v>,
        heap: Heap<'v>,
    ) -> starlark::Result<Value<'v>> {
        let mut args = vec![this.expr.clone()];
        for v in items(values) {
            args.push(value_expr(v)?);
        }
        operation(Op::In, args, heap)
    }

    /// Computes the function over the rows that share `partition_by`, in order.
    fn over<'v>(
        this: &ExprValue,
        #[starlark(default = NoneType)] partition_by: Value<'v>,
        #[starlark(default = NoneType)] order_by: Value<'v>,
        heap: Heap<'v>,
    ) -> starlark::Result<Value<'v>> {
        let partition_by = items(partition_by).into_iter().map(column_expr);
        let order_by = items(order_by).into_iter().map(|v| order(v, false));
        expression(
            Expr::Over {
                expr: Box::new(this.expr.clone()),
                partition_by: partition_by.collect::<Res<_>>()?,
                order_by: order_by.collect::<Res<_>>()?,
            },
            heap,
        )
    }
}

#[starlark::starlark_module]
fn frame_methods(builder: &mut MethodsBuilder) {
    /// Keeps the rows where every condition is true.
    fn filter<'v>(
        this: &Frame,
        #[starlark(args)] conditions: UnpackTuple<Value<'v>>,
        heap: Heap<'v>,
    ) -> starlark::Result<Value<'v>> {
        let mut all = conditions
            .items
            .iter()
            .map(|v| value_expr(*v))
            .collect::<Res<Vec<_>>>()?;
        let condition = match all.len() {
            0 => return Err(refused("filter needs a condition")),
            1 => all.remove(0),
            _ => Expr::Op {
                op: Op::And,
                args: all,
            },
        };
        this.then(Step::Filter(condition), heap)
    }

    /// Keeps these columns only.
    fn select<'v>(
        this: &Frame,
        #[starlark(args)] columns: UnpackTuple<Value<'v>>,
        heap: Heap<'v>,
    ) -> starlark::Result<Value<'v>> {
        this.then(Step::Select(all_named(&columns.items)?), heap)
    }

    /// Adds columns, or replaces those of the same name.
    fn with_columns<'v>(
        this: &Frame,
        #[starlark(args)] columns: UnpackTuple<Value<'v>>,
        heap: Heap<'v>,
    ) -> starlark::Result<Value<'v>> {
        this.then(Step::WithColumns(all_named(&columns.items)?), heap)
    }

    fn group_by<'v>(
        this: &Frame,
        #[starlark(args)] keys: UnpackTuple<Value<'v>>,
        heap: Heap<'v>,
    ) -> starlark::Result<Value<'v>> {
        Ok(heap.alloc(Grouped {
            plan: this.plan.clone(),
            by: all_named(&keys.items)?,
        }))
    }

    /// Joins another table on columns of the same name, or on `(left, right)` pairs.
    /// A column both sides have takes `_right` on the right.
    fn join<'v>(
        this: &Frame,
        other: Value<'v>,
        on: Value<'v>,
        #[starlark(default = "inner")] how: &str,
        heap: Heap<'v>,
    ) -> starlark::Result<Value<'v>> {
        let name = |v: Value| {
            v.unpack_str()
                .map(str::to_string)
                .ok_or_else(|| refused("`on` takes column names, or (left, right) pairs"))
        };
        // A pair alone is one key, not two.
        let keys = match TupleRef::from_value(on) {
            Some(_) => vec![on],
            None => items(on),
        };
        let on = keys
            .into_iter()
            .map(|k| match TupleRef::from_value(k).map(|t| t.content()) {
                Some([l, r]) => Ok((name(*l)?, name(*r)?)),
                _ => name(k).map(|k| (k.clone(), k)),
            })
            .collect::<Res<Vec<_>>>()?;
        let how = match how {
            "inner" => JoinHow::Inner,
            "left" => JoinHow::Left,
            "semi" => JoinHow::Semi,
            "anti" => JoinHow::Anti,
            _ => return Err(refused("`how` is inner, left, semi or anti")),
        };
        let with = Box::new(frame_of(other)?.plan.clone());
        this.then(Step::Join { with, on, how }, heap)
    }

    fn sort<'v>(
        this: &Frame,
        #[starlark(args)] by: UnpackTuple<Value<'v>>,
        #[starlark(require = named, default = false)] desc: bool,
        heap: Heap<'v>,
    ) -> starlark::Result<Value<'v>> {
        let by = by.items.iter().flat_map(|v| items(*v));
        let by = by.map(|v| order(v, desc)).collect::<Res<Vec<_>>>()?;
        if by.is_empty() {
            return Err(refused("sort needs a column"));
        }
        this.then(Step::Sort(by), heap)
    }

    fn limit<'v>(this: &Frame, n: u32, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        this.then(Step::Limit(n.into()), heap)
    }
}

#[starlark::starlark_module]
fn grouped_methods(builder: &mut MethodsBuilder) {
    /// One row per group: its keys, then these values.
    fn agg<'v>(
        this: &Grouped,
        #[starlark(args)] values: UnpackTuple<Value<'v>>,
        heap: Heap<'v>,
    ) -> starlark::Result<Value<'v>> {
        let mut plan = this.plan.clone();
        plan.steps.push(Step::Aggregate {
            by: this.by.clone(),
            agg: all_named(&values.items)?,
        });
        frame(plan, heap)
    }
}

// ── Functions ──

/// Results asked with `show`, `profile` and `plot`.
#[derive(Default, ProvidesStaticType)]
struct Shown(RefCell<Vec<Output>>);

fn show_one(eval: &Evaluator, view: View, plan: Plan) -> starlark::Result<NoneType> {
    let shown = eval
        .extra
        .and_then(|e| e.downcast_ref::<Shown>())
        .ok_or_else(|| refused("nothing can be shown here"))?;
    let mut shown = shown.0.borrow_mut();
    if shown.len() == OUTPUTS_MAX {
        return Err(refused(format!(
            "a cell shows at most {OUTPUTS_MAX} results"
        )));
    }
    shown.push(Output { view, plan });
    Ok(NoneType)
}

fn plot(
    eval: &Evaluator,
    mark: Mark,
    (table, x, y, color): (Value, &str, &str, Option<&str>),
) -> starlark::Result<NoneType> {
    let mut plan = frame_of(table)?.plan.clone();
    // Only what the drawing reads.
    let mut columns: Vec<&str> = Vec::new();
    for c in [Some(x), Some(y), color].into_iter().flatten() {
        if !columns.contains(&c) {
            columns.push(c);
        }
    }
    plan.steps.push(Step::Select(
        columns
            .into_iter()
            .map(|c| Named {
                name: c.to_string(),
                expr: Expr::Col(c.to_string()),
            })
            .collect(),
    ));
    if matches!(mark, Mark::Line | Mark::Area) {
        // Drawn from left to right.
        plan.steps.push(Step::Sort(vec![Order {
            expr: Expr::Col(x.to_string()),
            desc: false,
        }]));
    }
    let view = View::Plot(Plot {
        mark,
        x: x.to_string(),
        y: y.to_string(),
        color: color.map(str::to_string),
    });
    show_one(eval, view, plan)
}

/// `a op b` when one side is an expression, else what Starlark does.
fn either<'v>(
    op: Op,
    a: Value<'v>,
    b: Value<'v>,
    heap: Heap<'v>,
    plain: impl FnOnce() -> Res<Value<'v>>,
) -> starlark::Result<Value<'v>> {
    if is_expr(a) || is_expr(b) {
        operation(op, vec![value_expr(a)?, value_expr(b)?], heap)
    } else {
        plain()
    }
}

/// The operators of the code, each rewritten to its function (`OPERATORS`).
#[starlark::starlark_module]
fn operators(builder: &mut GlobalsBuilder) {
    fn __pnex_eq<'v>(a: Value<'v>, b: Value<'v>, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        either(Op::Eq, a, b, heap, || Ok(Value::new_bool(a.equals(b)?)))
    }
    fn __pnex_ne<'v>(a: Value<'v>, b: Value<'v>, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        either(Op::Ne, a, b, heap, || Ok(Value::new_bool(!a.equals(b)?)))
    }
    fn __pnex_lt<'v>(a: Value<'v>, b: Value<'v>, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        either(Op::Lt, a, b, heap, || {
            Ok(Value::new_bool(a.compare(b)?.is_lt()))
        })
    }
    fn __pnex_le<'v>(a: Value<'v>, b: Value<'v>, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        either(Op::Le, a, b, heap, || {
            Ok(Value::new_bool(a.compare(b)?.is_le()))
        })
    }
    fn __pnex_gt<'v>(a: Value<'v>, b: Value<'v>, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        either(Op::Gt, a, b, heap, || {
            Ok(Value::new_bool(a.compare(b)?.is_gt()))
        })
    }
    fn __pnex_ge<'v>(a: Value<'v>, b: Value<'v>, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        either(Op::Ge, a, b, heap, || {
            Ok(Value::new_bool(a.compare(b)?.is_ge()))
        })
    }
    fn __pnex_and<'v>(a: Value<'v>, b: Value<'v>, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        either(Op::And, a, b, heap, || a.bit_and(b, heap))
    }
    fn __pnex_or<'v>(a: Value<'v>, b: Value<'v>, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        either(Op::Or, a, b, heap, || a.bit_or(b, heap))
    }
    fn __pnex_add<'v>(a: Value<'v>, b: Value<'v>, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        either(Op::Add, a, b, heap, || a.add(b, heap))
    }
    fn __pnex_sub<'v>(a: Value<'v>, b: Value<'v>, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        either(Op::Sub, a, b, heap, || a.sub(b, heap))
    }
    fn __pnex_times<'v>(a: Value<'v>, b: Value<'v>, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        either(Op::Mul, a, b, heap, || sandbox::sized_mul(a, b, heap))
    }
    fn __pnex_div<'v>(a: Value<'v>, b: Value<'v>, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        either(Op::Div, a, b, heap, || a.div(b, heap))
    }
    fn __pnex_mod<'v>(a: Value<'v>, b: Value<'v>, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        either(Op::Mod, a, b, heap, || a.percent(b, heap))
    }
}

const OPERATORS: [(&str, &str); 13] = [
    ("==", "__pnex_eq"),
    ("!=", "__pnex_ne"),
    ("<", "__pnex_lt"),
    ("<=", "__pnex_le"),
    (">", "__pnex_gt"),
    (">=", "__pnex_ge"),
    ("&", "__pnex_and"),
    ("|", "__pnex_or"),
    ("+", "__pnex_add"),
    ("-", "__pnex_sub"),
    ("*", "__pnex_times"),
    ("/", "__pnex_div"),
    ("%", "__pnex_mod"),
];

#[starlark::starlark_module]
fn api(builder: &mut GlobalsBuilder) {
    /// A Table of the org, at its last version or the one current at `as_of`.
    fn table<'v>(
        name: &str,
        #[starlark(default = NoneType)] as_of: Value<'v>,
        heap: Heap<'v>,
    ) -> starlark::Result<Value<'v>> {
        let as_of = match (as_of.is_none(), as_of.unpack_str()) {
            (true, _) => None,
            (_, Some(s)) => Some(s.to_string()),
            _ => return Err(refused("`as_of` is a date: \"2026-12-01\"")),
        };
        let name = name.to_string();
        frame(Plan::new(Source::Table { name, as_of }), heap)
    }

    /// The objects of a type, as you see them.
    fn objects<'v>(type_key: &str, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        frame(Plan::new(Source::Objects(type_key.to_string())), heap)
    }

    /// The rows of a read-only query.
    fn sql<'v>(text: &str, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        frame(Plan::new(Source::Sql(text.to_string())), heap)
    }

    fn col<'v>(name: &str, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        expression(Expr::Col(name.to_string()), heap)
    }

    /// A plain value, where a text would be read as a column.
    fn lit<'v>(value: Value<'v>, heap: Heap<'v>) -> starlark::Result<Value<'v>> {
        expression(Expr::Lit(literal(value)?), heap)
    }

    /// Computes the table and shows its first rows.
    fn show<'v>(table: Value<'v>, eval: &mut Evaluator<'v, '_, '_>) -> starlark::Result<NoneType> {
        show_one(eval, View::Rows, frame_of(table)?.plan.clone())
    }

    /// Computes what each column of the table holds.
    fn profile<'v>(
        table: Value<'v>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> starlark::Result<NoneType> {
        show_one(eval, View::Profile, frame_of(table)?.plan.clone())
    }

    /// Behind each function of the allow list (`prelude`).
    fn __pnex_call<'v>(
        name: &str,
        args: Value<'v>,
        distinct: bool,
        order_by: Value<'v>,
        heap: Heap<'v>,
    ) -> starlark::Result<Value<'v>> {
        let args = items(args);
        // `mean("temp")` reads a column; next to an expression a text is a value:
        // `date_trunc("hour", col("ts"))`.
        let first_is_column = !args.iter().any(|a| is_expr(*a));
        let args = args.into_iter().enumerate().map(|(i, a)| {
            if i == 0 && first_is_column {
                column_expr(a)
            } else {
                value_expr(a)
            }
        });
        let order_by = items(order_by).into_iter().map(|v| order(v, false));
        expression(
            Expr::Call {
                name: name.to_string(),
                args: args.collect::<Res<_>>()?,
                distinct,
                order_by: order_by.collect::<Res<_>>()?,
            },
            heap,
        )
    }
}

#[starlark::starlark_module]
fn plots(builder: &mut GlobalsBuilder) {
    fn line<'v>(
        table: Value<'v>,
        x: &str,
        y: &str,
        color: Option<&str>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> starlark::Result<NoneType> {
        plot(eval, Mark::Line, (table, x, y, color))
    }
    fn bar<'v>(
        table: Value<'v>,
        x: &str,
        y: &str,
        color: Option<&str>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> starlark::Result<NoneType> {
        plot(eval, Mark::Bar, (table, x, y, color))
    }
    fn area<'v>(
        table: Value<'v>,
        x: &str,
        y: &str,
        color: Option<&str>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> starlark::Result<NoneType> {
        plot(eval, Mark::Area, (table, x, y, color))
    }
    fn scatter<'v>(
        table: Value<'v>,
        x: &str,
        y: &str,
        color: Option<&str>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> starlark::Result<NoneType> {
        plot(eval, Mark::Scatter, (table, x, y, color))
    }
}

fn globals() -> Globals {
    GlobalsBuilder::extended_by(&[LibraryExtension::Json, LibraryExtension::Print])
        .with(sandbox::sized_builtins)
        .with(operators)
        .with(api)
        .with_namespace("plot", plots)
        .build()
}

/// The functions of the allow list, under their own names. `min` and `max` still
/// compare plain values, as everywhere in Starlark.
fn prelude() -> String {
    let mut names: Vec<&str> = [SCALAR_FUNCTIONS, AGGREGATE_FUNCTIONS, WINDOW_FUNCTIONS].concat();
    // The usual name of `avg`, an alias the engine knows, and the functions PneX adds.
    names.extend(["mean", "digits", "luhn", "local_to_utc", "utc_to_local"]);
    names.sort_unstable();
    names.dedup();
    names
        .iter()
        .map(|n| match *n {
            "min" | "max" => format!(
                "def {n}(*args, **kwargs):\n    \
                 if len(args) == 1 and type(args[0]) in (\"Expr\", \"string\"):\n        \
                 return __pnex_call(\"{n}\", args, False, None)\n    \
                 return _std_{n}(*args, **kwargs)\n"
            ),
            _ => format!(
                "def {n}(*args, distinct = False, order_by = None):\n    \
                 return __pnex_call(\"{n}\", args, distinct, order_by)\n"
            ),
        })
        .collect()
}

// ── Run ──

/// Lines of `print`, up to [`PRINT_MAX_BYTES`].
#[derive(Default)]
struct Prints(RefCell<(Vec<String>, usize)>);

impl starlark::PrintHandler for Prints {
    fn println(&self, text: &str) -> Res<()> {
        let mut p = self.0.borrow_mut();
        p.1 += text.len();
        if p.1 > PRINT_MAX_BYTES {
            return Err(refused(format!(
                "a cell prints at most {PRINT_MAX_BYTES} bytes"
            )));
        }
        p.0.push(text.to_string());
        Ok(())
    }
}

fn dialect() -> Dialect {
    Dialect {
        enable_load: false,
        enable_top_level_stmt: true,
        enable_f_strings: true,
        ..Dialect::Standard
    }
}

/// Where the code of a cell led to the error: the innermost place in a cell, never
/// the generated functions.
fn located(e: &starlark::Error, cells: &[CellCode], running: &str) -> CellError {
    let calls = e.call_stack().frames.iter().rev();
    let spans = e
        .span()
        .into_iter()
        .chain(calls.filter_map(|f| f.location.as_ref()));
    let place = spans
        .filter(|s| cells.iter().any(|c| c.name == s.filename()))
        .map(|s| (s.filename().to_string(), s.resolve_span().begin))
        .next();
    let (cell, at) = match place {
        Some((cell, at)) => (cell, Some(at)),
        None => (running.to_string(), None),
    };
    CellError {
        cell,
        line: at.map(|p| p.line as u32 + 1),
        col: at.map(|p| p.column as u32 + 1),
        message: e.without_diagnostic().to_string(),
    }
}

/// Runs the cells in order, under the sandbox's limits, and gives what the last one
/// shows and prints.
pub fn eval_cells(cells: &[CellCode], timeout_ms: u64) -> CellEval {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let globals = globals();
    let operators: HashMap<String, String> = OPERATORS
        .iter()
        .map(|(op, f)| (op.to_string(), f.to_string()))
        .collect();
    Module::with_temp_heap(|module| {
        // Two modules in a row: the second hides the names the first one reads.
        for code in ["_std_min = min\n_std_max = max\n".to_string(), prelude()] {
            let ast = AstModule::parse("pnex_prelude.star", code, &dialect())
                .expect("the prelude parses");
            Evaluator::new(&module)
                .eval_module(ast, &globals)
                .expect("the prelude evaluates");
        }
        let mut out = CellEval::default();
        for cell in cells {
            let (shown, prints) = (Shown::default(), Prints::default());
            AS_CONDITION.set(false);
            let run = || -> Result<(), CellError> {
                let at = |message: String| CellError {
                    cell: cell.name.clone(),
                    line: None,
                    col: None,
                    message,
                };
                let mut ast = AstModule::parse(&cell.name, cell.code.clone(), &dialect())
                    .map_err(|e| located(&e, cells, &cell.name))?;
                sandbox::refuse_mul_assign(&ast).map_err(at)?;
                ast.replace_binary_operators(&operators);
                let mut eval = Evaluator::new(&module);
                let left = deadline.saturating_duration_since(Instant::now());
                sandbox::apply_limits(&mut eval, left);
                eval.extra = Some(&shown);
                eval.set_print_handler(&prints);
                eval.eval_module(ast, &globals)
                    .map_err(|e| located(&e, cells, &cell.name))?;
                if AS_CONDITION.get() {
                    return Err(at(
                        "a condition on columns is written with &, | and ~, never with and, \
                         or, not or if"
                            .into(),
                    ));
                }
                Ok(())
            };
            let error = run().err();
            out = CellEval {
                outputs: shown.0.into_inner(),
                prints: prints.0.into_inner().0,
                error,
            };
            if out.error.is_some() {
                break;
            }
        }
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(cells: &[(&str, &str)]) -> CellEval {
        let cells: Vec<CellCode> = cells
            .iter()
            .map(|(name, code)| CellCode {
                name: name.to_string(),
                code: code.to_string(),
            })
            .collect();
        eval_cells(&cells, 5_000)
    }

    fn error(code: &str) -> CellError {
        run(&[("a", code)]).error.expect(code)
    }

    /// The example of notebooks.md §3.3.
    #[test]
    fn the_documented_cell_builds_its_plans() {
        let out = run(&[
            (
                "load",
                "t = table(\"devices.temperature\", as_of=\"2026-12-01\")\nshow(t)\n",
            ),
            (
                "hot",
                "hot = (t.filter(col(\"temp\") > 30)\n\
                 \x20         .group_by(\"device_id\")\n\
                 \x20         .agg(mean(\"temp\").alias(\"average\"), count()))\n\
                 show(hot)\nprofile(t)\nplot.line(t, x=\"ts\", y=\"temp\", color=\"device_id\")\n\
                 print(\"done\", 2 * 3)\n",
            ),
        ]);
        assert_eq!(out.error, None);
        assert_eq!(out.prints, ["done 6"]);
        // Only those of the last cell.
        assert_eq!(out.outputs.len(), 3);
        assert_eq!(
            serde_json::to_value(&out.outputs[0]).unwrap(),
            json!({
                "view": "rows",
                "plan": {
                    "from": { "table": { "name": "devices.temperature", "as_of": "2026-12-01" } },
                    "steps": [
                        { "filter": { "op": { "op": "gt", "args": [{ "col": "temp" }, { "lit": 30 }] } } },
                        { "aggregate": {
                            "by": [{ "name": "device_id", "expr": { "col": "device_id" } }],
                            "agg": [
                                { "name": "average", "expr": { "call": { "name": "mean", "args": [{ "col": "temp" }] } } },
                                { "name": "count", "expr": { "call": { "name": "count", "args": [] } } }
                            ]
                        } }
                    ]
                }
            })
        );
        assert_eq!(out.outputs[1].view, View::Profile);
        assert!(matches!(&out.outputs[2].view, View::Plot(p) if p.mark == Mark::Line));
    }

    #[test]
    fn operators_mix_columns_and_plain_values_on_both_sides() {
        let out = run(&[(
            "a",
            "e = (1 - col(\"a\")) * 2 + col(\"b\") / 3\n\
             c = (col(\"a\") == 1) & (col(\"b\") != 2) & ~col(\"c\").is_null() | (3 <= col(\"d\"))\n\
             show(objects(\"x\").select(e.alias(\"e\")).filter(c, col(\"e\").is_in([1, 2])))\n\
             print(1 < 2, \"a\" + \"b\", 7 % 4, 6 / 4, [1] + [2], max(1, 2), min([3, 2]))\n\
             xs = [i for i in range(3) if i != 1]\n\
             for x in xs:\n    print(f\"{x}\")\n",
        )]);
        assert_eq!(out.error, None);
        assert_eq!(out.prints, ["True ab 3 1.5 [1, 2] 2 2", "0", "2"]);
        let plan = &out.outputs[0].plan;
        let Step::Filter(Expr::Op { op: Op::And, args }) = &plan.steps[1] else {
            panic!("{plan:?}");
        };
        let Expr::Op { op: Op::Or, args } = &args[0] else {
            panic!("{args:?}");
        };
        // Three conditions joined by `&` stay side by side.
        assert!(matches!(&args[0], Expr::Op { op: Op::And, args } if args.len() == 3));
    }

    #[test]
    fn functions_read_a_column_first_and_run_over_windows() {
        let out = run(&[(
            "a",
            "show(table(\"bars\").with_columns(\n\
             \x20   date_trunc(\"hour\", col(\"ts\")).alias(\"h\"),\n\
             \x20   row_number().over(\"k\", [col(\"ts\").desc()]).alias(\"n\"),\n\
             \x20   max(\"high\").over(partition_by=[\"k\"]).alias(\"top\"),\n\
             \x20   count(\"k\", distinct=True).alias(\"d\"),\n\
             ))\n",
        )]);
        assert_eq!(out.error, None);
        let v = serde_json::to_value(&out.outputs[0].plan.steps[0]).unwrap();
        let of = |i: usize| v["with_columns"][i]["expr"].clone();
        assert_eq!(
            of(0),
            json!({ "call": { "name": "date_trunc", "args": [{ "lit": "hour" }, { "col": "ts" }] } })
        );
        assert_eq!(
            of(1),
            json!({ "over": {
                "expr": { "call": { "name": "row_number", "args": [] } },
                "partition_by": [{ "col": "k" }],
                "order_by": [{ "expr": { "col": "ts" }, "desc": true }]
            } })
        );
        assert_eq!(of(2)["over"]["expr"]["call"]["name"], "max");
        assert_eq!(of(3)["call"]["distinct"], true);
    }

    #[test]
    fn an_error_is_placed_in_the_cell_that_made_it() {
        let e = error("x = 1\nshow(x)\n");
        assert_eq!((e.cell.as_str(), e.line), ("a", Some(2)), "{e:?}");
        assert!(e.message.contains("a table was expected"), "{e:?}");
        let e = error("x = 1\ny = = 2\n");
        assert_eq!(e.line, Some(2), "{e:?}");
        // Raised inside a generated function: the line of the call.
        let e = error("\n\nmean([1])\n");
        assert_eq!(e.line, Some(3), "{e:?}");
        // In an earlier cell.
        let e = run(&[("one", "boom\n"), ("two", "show(1)\n")])
            .error
            .unwrap();
        assert_eq!(e.cell, "one");
    }

    #[test]
    fn a_condition_written_with_words_is_refused() {
        for code in [
            "t = objects(\"x\").filter(col(\"a\") > 1 and col(\"b\") < 2)\n",
            "t = not col(\"a\")\n",
            "if col(\"a\") > 1:\n    pass\n",
        ] {
            assert!(error(code).message.contains("&, | and ~"), "{code}");
        }
    }

    #[test]
    fn the_sandbox_holds() {
        for code in [
            "load(\"x.star\", \"y\")\n",
            "open(\"/etc/passwd\")\n",
            "x = \"a\" * 1000000000\n",
            "x *= 2\n",
            "def f():\n    return f()\nf()\n",
            "for i in range(8000000):\n    for j in range(8000000):\n        pass\n",
            "e = col(\"a\")\nfor i in range(60):\n    e = e + (e - 1)\n",
            "t = objects(\"x\")\nfor i in range(60):\n    t = t.join(t, on=\"id\")\n",
            "for i in range(11):\n    show(objects(\"x\"))\n",
            "for i in range(1000):\n    print(\"a\" * 1000)\n",
            "show(objects(\"x\").select(lit(1)))\n",
        ] {
            error(code);
        }
    }
}
