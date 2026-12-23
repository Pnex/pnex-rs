//! Cells typed as the document's columns say. Decimals stay exact; a time
//! without an offset is read in its IANA zone, daylight saving included.

use std::sync::Arc;

use arrow_array::builder::{
    BooleanBuilder, Date32Builder, Decimal128Builder, Float64Builder, Int64Builder, StringBuilder,
    TimestampMicrosecondBuilder,
};
use arrow_array::{ArrayRef, RecordBatch};
use arrow_schema::{DataType, Field, Schema, SchemaRef, TimeUnit};
use chrono::{DateTime, NaiveDate, NaiveDateTime};
use pnex_core::pipeline::doc::{Column, ColumnType, Read};
use pnex_core::pipeline::{template, tz};
use serde_json::{json, Value};

use crate::{fail, text, Cols, Emit, Failure};

/// Time zone of the timestamps the engine writes.
pub const UTC: &str = "+00:00";
/// Rows of one batch.
const BATCH_ROWS: usize = 64 * 1024;
/// Text of one batch: wide rows give a batch early, whatever their number.
const BATCH_TEXT: usize = 32 * 1024 * 1024;

/// Where a value comes from in a record.
pub(crate) enum At {
    Index(Vec<usize>),
    Key(Vec<String>),
}

/// A time read in its zone: a fixed offset (`-05:00`) or an IANA name.
enum Zone {
    Utc,
    Fixed(i32),
    Named(tz::Tz),
}

impl Zone {
    fn of(name: Option<&str>) -> Result<Self, Failure> {
        let Some(name) = name.map(str::trim) else {
            return Ok(Zone::Utc);
        };
        let bad = || {
            fail(
                "invalid_value",
                json!({ "name": "timezone", "value": name }),
            )
        };
        if let Some(rest) = name.strip_prefix(['+', '-']) {
            let (h, m) = rest.split_once(':').ok_or_else(bad)?;
            let secs = h.parse::<i32>().map_err(|_| bad())? * 3600
                + m.parse::<i32>().map_err(|_| bad())? * 60;
            return Ok(Zone::Fixed(if name.starts_with('-') {
                -secs
            } else {
                secs
            }));
        }
        tz::zone(name).map(Zone::Named).map_err(|_| bad())
    }

    fn to_utc(&self, wall: NaiveDateTime) -> NaiveDateTime {
        match self {
            Zone::Utc => wall,
            Zone::Fixed(secs) => wall - chrono::Duration::seconds(i64::from(*secs)),
            Zone::Named(z) => tz::wall_to_utc(wall, z),
        }
    }
}

/// A cell read as its column's type.
enum Cell {
    Null,
    Text(String),
    Int(i64),
    Dec(i128),
    Float(f64),
    Bool(bool),
    Date(i32),
    Ts(i64),
}

impl Cell {
    /// `None` when the text does not read as the column's type.
    fn parse(c: &Column, format: Option<&str>, zone: &Zone, raw: &str) -> Option<Cell> {
        let v = raw.trim();
        Some(match c.kind {
            ColumnType::Text | ColumnType::Json => Cell::Text(raw.to_string()),
            ColumnType::Integer => Cell::Int(v.parse().ok()?),
            ColumnType::Decimal => Cell::Dec(decimal(v, c.scale.unwrap_or(0))?),
            ColumnType::Float => Cell::Float(v.parse::<f64>().ok().filter(|x| x.is_finite())?),
            ColumnType::Bool => Cell::Bool(match v.to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" => true,
                "false" | "0" | "no" => false,
                _ => return None,
            }),
            ColumnType::Date => {
                let d = match format {
                    Some(f) => NaiveDate::parse_from_str(v, f).ok()?,
                    // A date cell of a sheet can carry a time.
                    None => NaiveDate::parse_from_str(v, "%Y-%m-%d")
                        .or_else(|_| NaiveDateTime::parse_from_str(v, SHEET_TIME).map(|t| t.date()))
                        .ok()?,
                };
                let epoch = NaiveDate::from_ymd_opt(1970, 1, 1)?;
                Cell::Date(i32::try_from((d - epoch).num_days()).ok()?)
            }
            ColumnType::Timestamp => Cell::Ts(timestamp(v, format, zone)?),
        })
    }

    /// Whether a number lies in `[lo, hi]`; anything else does.
    fn within(&self, c: &Column, [lo, hi]: [f64; 2]) -> bool {
        let x = match self {
            Cell::Int(v) => *v as f64,
            Cell::Float(v) => *v,
            Cell::Dec(v) => *v as f64 / 10f64.powi(c.scale.unwrap_or(0) as i32),
            _ => return true,
        };
        (lo..=hi).contains(&x)
    }
}

enum Builder {
    Text(StringBuilder),
    Int(Int64Builder),
    Dec(Decimal128Builder, u32),
    Float(Float64Builder),
    Bool(BooleanBuilder),
    Date(Date32Builder),
    Ts(TimestampMicrosecondBuilder),
}

impl Builder {
    fn new(c: &Column) -> Self {
        match c.kind {
            ColumnType::Text | ColumnType::Json => Builder::Text(StringBuilder::new()),
            ColumnType::Integer => Builder::Int(Int64Builder::new()),
            ColumnType::Decimal => Builder::Dec(Decimal128Builder::new(), c.scale.unwrap_or(0)),
            ColumnType::Float => Builder::Float(Float64Builder::new()),
            ColumnType::Bool => Builder::Bool(BooleanBuilder::new()),
            ColumnType::Date => Builder::Date(Date32Builder::new()),
            ColumnType::Timestamp => Builder::Ts(TimestampMicrosecondBuilder::new()),
        }
    }

    fn data_type(c: &Column) -> DataType {
        match c.kind {
            ColumnType::Text | ColumnType::Json => DataType::Utf8,
            ColumnType::Integer => DataType::Int64,
            ColumnType::Decimal => DataType::Decimal128(38, c.scale.unwrap_or(0) as i8),
            ColumnType::Float => DataType::Float64,
            ColumnType::Bool => DataType::Boolean,
            ColumnType::Date => DataType::Date32,
            ColumnType::Timestamp => DataType::Timestamp(TimeUnit::Microsecond, Some(UTC.into())),
        }
    }

    fn null(&mut self) {
        match self {
            Builder::Text(b) => b.append_null(),
            Builder::Int(b) => b.append_null(),
            Builder::Dec(b, _) => b.append_null(),
            Builder::Float(b) => b.append_null(),
            Builder::Bool(b) => b.append_null(),
            Builder::Date(b) => b.append_null(),
            Builder::Ts(b) => b.append_null(),
        }
    }

    fn append(&mut self, cell: Cell) {
        match (self, cell) {
            (b, Cell::Null) => b.null(),
            (Builder::Text(b), Cell::Text(v)) => b.append_value(v),
            (Builder::Int(b), Cell::Int(v)) => b.append_value(v),
            (Builder::Dec(b, _), Cell::Dec(v)) => b.append_value(v),
            (Builder::Float(b), Cell::Float(v)) => b.append_value(v),
            (Builder::Bool(b), Cell::Bool(v)) => b.append_value(v),
            (Builder::Date(b), Cell::Date(v)) => b.append_value(v),
            (Builder::Ts(b), Cell::Ts(v)) => b.append_value(v),
            (b, _) => b.null(),
        }
    }

    fn finish(self, c: &Column) -> Result<ArrayRef, Failure> {
        let bad = |_| fail("invalid_value", json!({ "name": c.name }));
        Ok(match self {
            Builder::Text(mut b) => Arc::new(b.finish()),
            Builder::Int(mut b) => Arc::new(b.finish()),
            Builder::Dec(mut b, scale) => Arc::new(
                b.finish()
                    .with_precision_and_scale(38, scale as i8)
                    .map_err(bad)?,
            ),
            Builder::Float(mut b) => Arc::new(b.finish()),
            Builder::Bool(mut b) => Arc::new(b.finish()),
            Builder::Date(mut b) => Arc::new(b.finish()),
            Builder::Ts(mut b) => Arc::new(b.finish().with_timezone(UTC)),
        })
    }
}

/// An exact decimal with `scale` places: more places is a refusal, never a
/// rounding.
pub fn decimal(s: &str, scale: u32) -> Option<i128> {
    let (neg, digits) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let (int, frac) = digits.split_once('.').unwrap_or((digits, ""));
    if (int.is_empty() && frac.is_empty())
        || frac.len() > scale as usize
        || !int.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let mut v: i128 = if int.is_empty() { 0 } else { int.parse().ok()? };
    for _ in 0..scale {
        v = v.checked_mul(10)?;
    }
    if !frac.is_empty() {
        let pad = 10i128.checked_pow(scale - frac.len() as u32)?;
        v = v.checked_add(frac.parse::<i128>().ok()?.checked_mul(pad)?)?;
    }
    Some(if neg { -v } else { v })
}

/// A wall-clock time without its zone.
const SHEET_TIME: &str = "%Y-%m-%dT%H:%M:%S%.f";

/// Microseconds since the epoch, UTC. Formats: a chrono pattern (the wall
/// clock of `zone`), `epoch_s`, `epoch_ms`, `epoch_us`, or RFC 3339 when
/// absent.
fn timestamp(v: &str, format: Option<&str>, zone: &Zone) -> Option<i64> {
    let epoch = |mult: i64| v.parse::<i64>().ok()?.checked_mul(mult);
    match format {
        Some("epoch_s") => epoch(1_000_000),
        Some("epoch_ms") => epoch(1_000),
        Some("epoch_us") => epoch(1),
        // The unit from the number of digits: Binance moved from ms to µs in 2025.
        Some("epoch") => match v.trim_start_matches('-').len() {
            0..=10 => epoch(1_000_000),
            11..=13 => epoch(1_000),
            14..=16 => epoch(1),
            _ => v.parse::<i64>().ok().map(|ns| ns / 1_000),
        },
        Some(f) => {
            let wall = NaiveDateTime::parse_from_str(v, f).ok()?;
            Some(zone.to_utc(wall).and_utc().timestamp_micros())
        }
        None => match DateTime::parse_from_rfc3339(v) {
            Ok(t) => Some(t.timestamp_micros()),
            Err(_) => {
                let wall = NaiveDateTime::parse_from_str(v, SHEET_TIME)
                    // A sheet writes midnight as the day alone.
                    .or_else(|_| NaiveDate::parse_from_str(v, "%Y-%m-%d").map(NaiveDateTime::from))
                    .ok()?;
                Some(zone.to_utc(wall).and_utc().timestamp_micros())
            }
        },
    }
}

pub(crate) fn decode(bytes: &[u8], encoding: Option<&str>) -> Result<String, Failure> {
    let latin1 = |b: &[u8]| b.iter().map(|&c| c as char).collect::<String>();
    match encoding {
        Some("latin1") => Ok(latin1(bytes)),
        Some(_) => String::from_utf8(bytes.to_vec())
            .map_err(|_| fail("unreadable", json!({ "what": "utf-8" }))),
        None => Ok(String::from_utf8(bytes.to_vec()).unwrap_or_else(|e| latin1(e.as_bytes()))),
    }
}

fn at_of(c: &Column, header: &[String]) -> Result<At, Failure> {
    // Named as the file writes it: the column a user looks for in the source.
    let source_name = match &c.at {
        Some(Value::String(s)) => s.clone(),
        _ => c.name.clone(),
    };
    let missing = || {
        fail(
            "schema_changed",
            json!({ "column": c.name, "columns": source_name }),
        )
    };
    let one = |v: &Value| -> Result<At, Failure> {
        match v {
            Value::Number(n) => Ok(At::Index(vec![n.as_u64().ok_or_else(missing)? as usize])),
            Value::String(s) if s.starts_with('/') || s.starts_with("^/") => {
                Ok(At::Key(vec![s.clone()]))
            }
            Value::String(s) if header.is_empty() => Ok(At::Key(vec![s.clone()])),
            Value::String(s) => header
                .iter()
                .position(|h| h.trim() == s)
                .map(|i| At::Index(vec![i]))
                .ok_or_else(missing),
            _ => Err(missing()),
        }
    };
    match &c.at {
        None => one(&Value::String(c.name.clone())),
        Some(Value::Array(parts)) => {
            let (mut idx, mut keys) = (Vec::new(), Vec::new());
            for p in parts {
                match one(p)? {
                    At::Index(i) => idx.extend(i),
                    At::Key(k) => keys.extend(k),
                }
            }
            Ok(if keys.is_empty() {
                At::Index(idx)
            } else {
                At::Key(keys)
            })
        }
        Some(v) => one(v),
    }
}

pub(crate) fn cell_of_json(record: &Value, key: &str, as_json: bool) -> Option<String> {
    let v = match key {
        // The whole record, for a `json` column the mapping reads.
        "/" => Some(record),
        k if k.starts_with('/') => record.pointer(k),
        k => record.get(k),
    }?;
    match v {
        Value::Null => None,
        v if as_json => Some(v.to_string()),
        Value::String(s) => Some(s.clone()),
        v => Some(v.to_string()),
    }
}

/// Typed rows of one file, built batch by batch.
pub(crate) struct Typed<'a> {
    columns: Vec<Column>,
    /// Column name → globs one of which its cell must match (`where`).
    r_where: std::collections::BTreeMap<String, Vec<String>>,
    skip_invalid: bool,
    /// Per column: not a constant (`None`), a null, or a text of the file's row.
    fixed: Vec<Option<Option<String>>>,
    /// Per column: the divisor's power of ten, resolved for this file.
    divide: Vec<Option<u32>>,
    /// Per column: the instant a binary count of time is added to, µs.
    base_us: Vec<Option<i64>>,
    pub(crate) ats: Vec<Option<At>>,
    zones: Vec<Zone>,
    schema: SchemaRef,
    builders: Vec<Builder>,
    pending: usize,
    pending_text: usize,
    out: &'a mut Emit<'a>,
}

impl<'a> Typed<'a> {
    pub(crate) fn new(
        r: &Read,
        row: &Cols,
        header: &[String],
        out: &'a mut Emit<'a>,
    ) -> Result<Self, Failure> {
        let columns: Vec<Column> = if r.columns.is_empty() {
            header
                .iter()
                .map(|h| Column {
                    name: h.trim().to_string(),
                    optional: true,
                    ..Default::default()
                })
                .collect()
        } else {
            r.columns.clone()
        };
        let ats = columns
            .iter()
            .map(|c| {
                if c.value.is_some() {
                    Ok(None)
                } else {
                    at_of(c, header).map(Some)
                }
            })
            .collect::<Result<_, _>>()?;
        let zones = columns
            .iter()
            .map(|c| Zone::of(c.timezone.as_deref()))
            .collect::<Result<_, _>>()?;
        let fields: Vec<Field> = columns
            .iter()
            .map(|c| Field::new(&c.name, Builder::data_type(c), true))
            .collect();
        let of_row = |t: &str| {
            template::fill(t, false, |n| text(row, n))
                .map_err(|n| fail("missing_value", json!({ "name": n })))
        };
        let fixed = columns
            .iter()
            .map(|c| match &c.value {
                None => Ok(None),
                Some(Value::Null) => Ok(Some(None)),
                Some(Value::String(t)) => of_row(t).map(|v| Some(Some(v))),
                Some(v) => Ok(Some(Some(v.to_string()))),
            })
            .collect::<Result<_, Failure>>()?;
        let divide = columns
            .iter()
            .map(|c| {
                c.divide
                    .as_deref()
                    .map(|t| {
                        of_row(t)?
                            .trim()
                            .parse::<u32>()
                            .ok()
                            .filter(|d| *d <= 18)
                            .ok_or_else(|| {
                                fail("invalid_value", json!({ "name": c.name, "value": t }))
                            })
                    })
                    .transpose()
            })
            .collect::<Result<_, Failure>>()?;
        let base_us = columns
            .iter()
            .map(|c| {
                c.base
                    .as_deref()
                    .map(|t| {
                        let v = of_row(t)?;
                        chrono::DateTime::parse_from_rfc3339(v.trim())
                            .map(|d| d.timestamp_micros())
                            .map_err(|_| {
                                fail("invalid_value", json!({ "name": c.name, "value": v }))
                            })
                    })
                    .transpose()
            })
            .collect::<Result<_, Failure>>()?;
        let builders = columns.iter().map(Builder::new).collect();
        Ok(Typed {
            r_where: r.r#where.clone(),
            skip_invalid: r.skip_invalid,
            columns,
            fixed,
            divide,
            base_us,
            ats,
            zones,
            schema: Arc::new(Schema::new(fields)),
            builders,
            pending: 0,
            pending_text: 0,
            out,
        })
    }

    /// Whether every typed cell of a CSV record reads as its type (an `auto`
    /// header is the first line that does not).
    pub(crate) fn reads(&self, cells: &[String]) -> bool {
        self.columns.iter().zip(&self.ats).all(|(c, at)| match at {
            Some(At::Index(idx)) if c.kind != ColumnType::Text => {
                let raw: Vec<&str> = idx
                    .iter()
                    .filter_map(|k| cells.get(*k).map(String::as_str))
                    .collect();
                Cell::parse(c, c.format.as_deref(), &Zone::Utc, &raw.join(" ")).is_some()
            }
            _ => true,
        })
    }

    /// Whether the row was kept.
    pub(crate) fn push(
        &mut self,
        line: usize,
        cell: impl Fn(&Column, &At) -> Option<String>,
    ) -> Result<bool, Failure> {
        let mut cells = Vec::with_capacity(self.columns.len());
        for (j, c) in self.columns.iter().enumerate() {
            let raw = match (&self.fixed[j], &self.ats[j]) {
                (Some(v), _) => v.clone(),
                (None, Some(at)) => cell(c, at),
                (None, None) => None,
            };
            let raw = raw.map(|s| {
                c.map
                    .get(s.trim())
                    .or_else(|| c.map.get("*"))
                    .cloned()
                    .unwrap_or(s)
            });
            let raw = match self.divide[j] {
                Some(d) => raw.map(|s| shifted(&s, d)),
                None => raw,
            };
            let raw = match self.base_us[j] {
                Some(base) => raw.and_then(|s| {
                    let unit = match c.format.as_deref() {
                        Some("epoch_s") => 1_000_000,
                        Some("epoch_us") => 1,
                        _ => 1_000,
                    };
                    let t = s.trim();
                    // A count with a fraction (`72946.01` s) rounds to the µs.
                    let n = match t.parse::<i64>() {
                        Ok(n) => n.checked_mul(unit)?,
                        Err(_) => {
                            let x = t.parse::<f64>().ok()? * unit as f64;
                            (x.is_finite() && x.abs() < 9e18).then_some(x.round() as i64)?
                        }
                    };
                    Some(base.checked_add(n)?.to_string())
                }),
                None => raw,
            };
            let raw = raw.filter(|s| {
                let t = s.trim();
                let empty = if c.kind == ColumnType::Text {
                    s.is_empty()
                } else {
                    t.is_empty()
                };
                !empty && !c.null_if.iter().any(|n| n.eq_ignore_ascii_case(t))
            });
            if let Some(globs) = self.r_where.get(&c.name) {
                let kept = raw
                    .as_deref()
                    .is_some_and(|v| globs.iter().any(|g| pnex_core::pipeline::glob_match(g, v)));
                if !kept {
                    return Ok(false);
                }
            }
            // A count added to a base is already in µs.
            let format = match self.base_us[j] {
                Some(_) => Some("epoch_us"),
                None => c.format.as_deref(),
            };
            let cell = match raw {
                None if c.optional || c.value.is_some() => Some(Cell::Null),
                None => None,
                Some(s) => match Cell::parse(c, format, &self.zones[j], &s) {
                    Some(v) if c.range.is_none_or(|r| v.within(c, r)) => Some(v),
                    Some(_) if c.optional => Some(Cell::Null),
                    _ => None,
                },
            };
            match cell {
                Some(v) => cells.push(v),
                None if self.skip_invalid => return Ok(false),
                None => {
                    return Err(fail(
                        "unreadable",
                        json!({ "line": line, "column": c.name }),
                    ));
                }
            }
        }
        for (b, v) in self.builders.iter_mut().zip(cells) {
            if let Cell::Text(t) = &v {
                self.pending_text += t.len();
            }
            b.append(v);
        }
        self.pending += 1;
        if self.pending == BATCH_ROWS || self.pending_text >= BATCH_TEXT {
            self.flush()?;
        }
        Ok(true)
    }

    fn flush(&mut self) -> Result<(), Failure> {
        if self.pending == 0 {
            return Ok(());
        }
        let builders = std::mem::replace(
            &mut self.builders,
            self.columns.iter().map(Builder::new).collect(),
        );
        let arrays: Vec<ArrayRef> = builders
            .into_iter()
            .zip(&self.columns)
            .map(|(b, c)| b.finish(c))
            .collect::<Result<_, _>>()?;
        let batch = RecordBatch::try_new(self.schema.clone(), arrays)
            .map_err(|_| fail("unreadable", json!({ "what": "batch" })))?;
        (self.pending, self.pending_text) = (0, 0);
        (self.out)(batch)
    }

    pub(crate) fn finish(mut self) -> Result<(), Failure> {
        self.flush()
    }
}

/// One record of a format whose records are ours: each column by its name.
pub(crate) fn push_record(typed: &mut Typed<'_>, line: usize, rec: &Value) -> Result<(), Failure> {
    typed.push(line, |c, at| {
        let At::Key(keys) = at else { return None };
        let as_json = c.kind == ColumnType::Json;
        let cells: Option<Vec<String>> =
            keys.iter().map(|k| cell_of_json(rec, k, as_json)).collect();
        cells.map(|c| c.join(" "))
    })?;
    Ok(())
}

/// The fields a read writes, its columns typed.
pub fn fields(r: &Read) -> Vec<Field> {
    r.with_record_columns()
        .columns
        .iter()
        .map(|c| Field::new(&c.name, Builder::data_type(c), true))
        .collect()
}

/// An integer as a decimal of `places` places (`108012`, 5 → `1.08012`);
/// anything else is left for the column to refuse.
fn shifted(s: &str, places: u32) -> String {
    let t = s.trim();
    let (neg, digits) = match t.strip_prefix('-') {
        Some(d) => ("-", d),
        None => ("", t),
    };
    if places == 0 || digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return s.to_string();
    }
    let p = places as usize;
    let padded = format!("{digits:0>width$}", width = p + 1);
    let (int, frac) = padded.split_at(padded.len() - p);
    format!("{neg}{int}.{frac}")
}

pub(crate) fn cell_of(at: &At, cells: &[String]) -> Option<String> {
    match at {
        At::Index(idx) => {
            let parts: Option<Vec<&str>> = idx
                .iter()
                .map(|k| cells.get(*k).map(String::as_str))
                .collect();
            parts.map(|p| p.join(" "))
        }
        At::Key(_) => None,
    }
}
