//! The program Arroyo runs for a continuous pipeline (pipelines.md D1607, D1609). The
//! author writes one `SELECT`; the sources and the sink are written here. The query is a
//! hostile input: it is planned first in the closed session of a transform, and Arroyo
//! gets the text of what was planned, never the text that was typed.

use std::collections::BTreeMap;
use std::sync::Arc;

use datafusion::arrow::datatypes::{
    DataType, Field, Fields, IntervalUnit, Schema, SchemaRef, TimeUnit,
};
use datafusion::datasource::empty::EmptyTable;
use datafusion::error::DataFusionError;
use datafusion::logical_expr::{create_udf, ColumnarValue, Volatility};
use datafusion::prelude::SessionContext;
use datafusion::sql::parser::{DFParser, Statement};
use datafusion::sql::sqlparser::ast::Statement as Sql;
use pnex_core::err_codes;
use pnex_core::pipeline::doc::{duration_ms, Stream};
use serde_json::json;

use crate::engine::{self, Joins, Limits};
use crate::step::{Queued, Written};
use crate::{cut, Failure, Worker};

/// Stream of the followed tables and of the results.
pub const STREAM: &str = "pnex-tables";
/// Variables Arroyo reads its account from: the program holds no secret.
pub const USER_VAR: &str = "PNEX_ARROYO_IGGY_USER";
pub const PASSWORD_VAR: &str = "PNEX_ARROYO_IGGY_PASSWORD";

/// A followed table: its columns, and the topic its rows go to.
pub struct Source {
    pub schema: SchemaRef,
    pub topic: String,
}

pub struct Program {
    pub sql: String,
    /// Columns of the result, as its Table keeps them.
    pub result: Fields,
}

fn refused(message: impl std::fmt::Display) -> Failure {
    Failure::new(
        err_codes::PIPELINE_SQL_INVALID,
        json!({ "reason": cut(&message.to_string()) }),
    )
}

/// The type of a column in the program; `None` for one a stream cannot carry.
// shortcut: decimals and dates are left out, JSON carries them as text; cast them in
// the feeder when a continuous pipeline needs one.
fn type_of(t: &DataType) -> Option<&'static str> {
    Some(match t {
        DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View => "TEXT",
        t if t.is_integer() => "BIGINT",
        t if t.is_floating() => "DOUBLE",
        DataType::Boolean => "BOOLEAN",
        DataType::Timestamp(..) => "TIMESTAMP",
        _ => return None,
    })
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn text(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Refuses a query two parsers could cut at different places. Arroyo has its own dialect:
/// what is one literal here (`Q'[ .. ]'`, `r'..'`) can end sooner there, and the rest
/// becomes statements of the author, with any connector (SEC-163). Only quotes that both
/// dialects read alike are left, and no `;` outside them.
fn read_alike(query: &str) -> Result<(), String> {
    let mut chars = query.chars().peekable();
    let mut before = ' ';
    while let Some(c) = chars.next() {
        match c {
            '\'' | '"' => {
                if before.is_ascii_alphanumeric() || matches!(before, '_' | '\'' | '"') {
                    return Err(format!("a prefix before {c} is not allowed in a stream"));
                }
                loop {
                    match chars.next() {
                        Some(q) if q == c => {
                            if chars.next_if_eq(&c).is_none() {
                                break;
                            }
                        }
                        Some(q) if q == '\\' || q.is_control() => {
                            return Err(format!("{q:?} is not allowed in quotes in a stream"));
                        }
                        Some(_) => {}
                        None => return Err("a quote is not closed".into()),
                    }
                }
            }
            '-' if before == '-' => return Err("a comment is not allowed in a stream".into()),
            '/' | '*' if before == '/' => {
                return Err("a comment is not allowed in a stream".into());
            }
            ' ' | '\n' | '_' | '(' | ')' | ',' | '.' | '+' | '-' | '*' | '/' | '%' | '<' | '>'
            | '=' | '|' | ':' => {}
            c if c.is_ascii_alphanumeric() => {}
            c => return Err(format!("{c:?} is not allowed in a stream")),
        }
        before = c;
    }
    Ok(())
}

/// `tumble`, `hop` and `session` for the planner: Arroyo computes them, here they only
/// have a type.
fn register_windows(ctx: &SessionContext) {
    let interval = DataType::Interval(IntervalUnit::MonthDayNano);
    let instant = DataType::Timestamp(TimeUnit::Nanosecond, None);
    let window = DataType::Struct(Fields::from(vec![
        Field::new("start", instant.clone(), false),
        Field::new("end", instant, false),
    ]));
    for (name, args) in [("tumble", 1), ("hop", 2), ("session", 1)] {
        ctx.register_udf(create_udf(
            name,
            vec![interval.clone(); args],
            window.clone(),
            Volatility::Volatile,
            Arc::new(|_: &[ColumnarValue]| {
                Err(DataFusionError::Plan("a window runs in a stream".into()))
            }),
        ));
    }
}

/// Checks the query of `q` and writes its program. `sources` has one entry per name of
/// `q.tables`.
pub async fn program(
    limits: &Limits,
    q: &Stream,
    sources: &BTreeMap<String, Source>,
    sink: &str,
    endpoint: &str,
) -> Result<Program, Failure> {
    let ctx = engine::session(limits, Joins::Hash).map_err(refused)?;
    // Functions of the worker alone: Arroyo does not know them.
    let own = ["digits", "luhn"].map(str::to_string);
    let zones = crate::tz::udfs().into_iter().map(|f| f.name().to_string());
    for name in own.into_iter().chain(zones) {
        ctx.deregister_udf(&name);
    }
    register_windows(&ctx);
    // Arroyo lowers a name that is not quoted: both must read the same column.
    ctx.state_ref()
        .write()
        .config_mut()
        .options_mut()
        .sql_parser
        .enable_ident_normalization = true;

    let connector = |kind: &str, topic: &str| {
        format!(
            "connector = 'iggy', type = '{kind}', endpoint = {}, \
             'auth.username' = '{{{{ {USER_VAR} }}}}', \
             'auth.password' = '{{{{ {PASSWORD_VAR} }}}}', \
             stream = '{STREAM}', topic = {}, format = 'json'",
            text(endpoint),
            text(topic),
        )
    };
    let late = duration_ms(&q.late).ok_or_else(|| refused("late: invalid duration"))?;
    let mut sql = String::new();
    for (name, followed) in &q.tables {
        let source = sources
            .get(name)
            .ok_or_else(|| refused(format!("table '{name}' is missing")))?;
        let time = &followed.time;
        let is_time = |f: &Field| f.name() == time && type_of(f.data_type()) == Some("TIMESTAMP");
        if !source.schema.fields().iter().any(|f| is_time(f)) {
            return Err(refused(format!(
                "column '{time}' of '{name}' does not hold a time"
            )));
        }
        // Arroyo compares this name as it is written: quoted, it finds no column.
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
        if !time.chars().all(plain) || time.starts_with(|c: char| c.is_ascii_digit()) {
            return Err(refused(format!(
                "the time column '{time}' must be named with letters, digits and '_' only"
            )));
        }
        let mut columns = Vec::new();
        let mut fields = Vec::new();
        for f in source.schema.fields() {
            let Some(t) = type_of(f.data_type()) else {
                continue;
            };
            let required = if f.name() == time { " NOT NULL" } else { "" };
            columns.push(format!("{} {t}{required}", quoted(f.name())));
            fields.push(f.clone());
        }
        let at = quoted(time);
        // The document allows only plain names here; Arroyo keeps the quotes of others.
        sql.push_str(&format!(
            "CREATE TABLE {name} ({}, WATERMARK FOR {time} AS {at} - INTERVAL '{late} milliseconds') \
             WITH ({}, 'source.offset' = 'earliest', bad_data = 'drop');\n",
            columns.join(", "),
            connector("source", &source.topic),
        ));
        ctx.register_table(
            name.as_str(),
            Arc::new(EmptyTable::new(Arc::new(Schema::new(fields)))),
        )
        .map_err(refused)?;
    }

    let mut statements = DFParser::parse_sql(&q.sql).map_err(refused)?;
    let query = match (statements.pop_front(), statements.is_empty()) {
        (Some(Statement::Statement(s)), true) if matches!(*s, Sql::Query(_)) => s.to_string(),
        _ => return Err(refused("one SELECT expected")),
    };
    // The rendered text, the one Arroyo gets.
    read_alike(&query).map_err(refused)?;
    let plan = ctx
        .sql_with_options(&query, engine::read_only())
        .await
        .map_err(refused)?;
    let result = plan.schema().fields().clone();
    let mut columns = Vec::new();
    for f in &result {
        let t = type_of(f.data_type()).ok_or_else(|| {
            refused(format!(
                "column '{}' has a type a stream cannot give: {}",
                f.name(),
                f.data_type()
            ))
        })?;
        columns.push(format!("{} {t}", quoted(f.name())));
    }
    // A name of the author cannot take the one of the sink: theirs start with no `_pnex`.
    let out = "_pnex_result";
    if q.tables.contains_key(out) {
        return Err(refused(format!("'{out}' is reserved")));
    }
    sql.push_str(&format!(
        "CREATE TABLE {out} ({}) WITH ({});\nINSERT INTO {out} {query};\n",
        columns.join(", "),
        connector("sink", sink),
    ));
    Ok(Program { sql, result })
}

impl Worker {
    /// The program of a `stream_check` step: its text is the query, its settings say
    /// where Arroyo reads and writes.
    pub(crate) async fn stream_program(&self, q: &Queued) -> Result<Written, Failure> {
        let set = |k: &str| q.settings.get(k).cloned().unwrap_or_default();
        let query: Stream = serde_json::from_value(set("stream")).map_err(Failure::storage)?;
        let topics: BTreeMap<String, String> =
            serde_json::from_value(set("topics")).map_err(Failure::storage)?;
        let [sink, endpoint] = ["sink", "endpoint"].map(|k| set(k).as_str().map(str::to_string));
        let (Some(sink), Some(endpoint)) = (sink, endpoint) else {
            return Err(Failure::storage("stream_check without its topics"));
        };
        let mut sources = BTreeMap::new();
        for (name, topic) in topics {
            let table = &query.tables.get(&name).ok_or_else(|| refused(&name))?.table;
            let input = self.input(q.org_id, &name, table).await?;
            let ctx = self
                .session(q.org_id, &[], Joins::Hash)
                .await
                .map_err(Failure::storage)?;
            let frame = self.read(&ctx, &input).await.map_err(Failure::storage)?;
            let schema = Arc::new(frame.schema().as_arrow().clone());
            sources.insert(name, Source { schema, topic });
        }
        let limits = &self.config.limits;
        let p = program(limits, &query, &sources, &sink, &endpoint).await?;
        let columns: Vec<_> = p
            .result
            .iter()
            .map(|f| json!({ "name": f.name(), "type": type_of(f.data_type()) }))
            .collect();
        Ok(Written {
            rows: 0,
            bytes: 0,
            sha256: None,
            result: Some(json!({ "arroyo_sql": p.sql, "columns": columns })),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn of(sql: &str) -> Result<Program, Failure> {
        let limits = Limits {
            memory_bytes: 64 * 1024 * 1024,
            partitions: 2,
            spill_dir: std::env::temp_dir(),
            spill_max_bytes: 1024 * 1024,
        };
        let schema = Schema::new(vec![
            Field::new(
                "at",
                DataType::Timestamp(TimeUnit::Microsecond, Some("UTC".into())),
                true,
            ),
            Field::new("host", DataType::Utf8, true),
            Field::new("n", DataType::Float64, true),
            Field::new("price", DataType::Decimal128(18, 4), true),
        ]);
        let source = Source {
            schema: Arc::new(schema),
            topic: "t-in".into(),
        };
        let q: Stream = serde_json::from_value(json!({
            "as": "r", "tables": {"m": {"table": "Measures", "time": "at"}}, "sql": sql
        }))
        .unwrap();
        program(
            &limits,
            &q,
            &BTreeMap::from([("m".to_string(), source)]),
            "t-out",
            "iggy:8090",
        )
        .await
    }

    #[tokio::test]
    async fn a_window_becomes_a_program() {
        let p = of(
            "SELECT w.start AS at, host, total FROM (SELECT tumble(INTERVAL '1 minute') AS w, \
             host, sum(n) AS total FROM m GROUP BY 1, 2)",
        )
        .await
        .unwrap();
        let names: Vec<_> = p.result.iter().map(|f| f.name().as_str()).collect();
        assert_eq!(names, ["at", "host", "total"]);
        assert!(p.sql.contains(
            "CREATE TABLE m (\"at\" TIMESTAMP NOT NULL, \"host\" TEXT, \"n\" DOUBLE, \
             WATERMARK FOR at AS \"at\" - INTERVAL '10000 milliseconds')"
        ));
        assert!(p.sql.contains(
            "CREATE TABLE _pnex_result (\"at\" TIMESTAMP, \"host\" TEXT, \"total\" DOUBLE)"
        ));
        let account = "'auth.password' = '{{ PNEX_ARROYO_IGGY_PASSWORD }}'";
        assert_eq!(p.sql.matches(account).count(), 2, "{}", p.sql);
    }

    /// Text that Arroyo would cut elsewhere never reaches it (SEC-163).
    #[tokio::test]
    async fn no_statement_hides_in_a_quote() {
        let hidden = "CREATE TABLE f (value TEXT) WITH (connector = 'single_file', \
                      path = '/proc/self/environ'); --";
        for sql in [
            format!("SELECT at, host FROM m WITH ((SELECT Q'[x')); {hidden}]'))"),
            format!("SELECT at, host FROM m WITH ((SELECT q'(x')); {hidden})'))"),
            format!("SELECT host FROM m WHERE host = r'''x'; {hidden}'''"),
            format!("SELECT host FROM m WHERE host = r'x\\'; {hidden}'"),
            format!("SELECT host FROM m WHERE host = E'x\\'; {hidden}'"),
            format!("SELECT host FROM m WHERE host = '\\'; {hidden}'"),
            format!("SELECT host FROM m WHERE host = $$x'; {hidden}$$"),
            format!("SELECT host FROM m WHERE host = N'x'; {hidden}"),
            format!("SELECT host AS `x\"; {hidden}` FROM m"),
        ] {
            let e = of(&sql).await.err();
            assert_eq!(
                e.map(|e| e.code),
                Some(err_codes::PIPELINE_SQL_INVALID),
                "{sql}"
            );
        }
        for text in [
            "SELECT Q'[a]'",
            "SELECT 'a' 'b'",
            "SELECT 'a\\'",
            "SELECT a; SELECT b",
            "SELECT a -- b",
            "SELECT a /* b */",
            "SELECT 'a",
            "SELECT {{ X }}",
        ] {
            let ok = text == "SELECT 'a' 'b'";
            assert_eq!(read_alike(text).is_ok(), ok, "{text}");
        }
    }

    /// Quotes, `;` and dashes that are only text stay allowed.
    #[tokio::test]
    async fn plain_text_stays_text() {
        let sql = "SELECT host AS \"the \"\"host\"\"\", n * -1 AS n FROM m \
                   WHERE host <> 'it''s; -- é' AND n >= 1.5 AND CAST(n AS BIGINT) % 2 = 0";
        let p = of(sql).await.map_err(|e| e.args).unwrap();
        assert!(p.sql.contains("'it''s; -- é'"), "{}", p.sql);
    }

    /// Every way out of the followed tables is refused (D572).
    #[tokio::test]
    async fn anything_but_a_select_on_the_followed_tables_is_refused() {
        for sql in [
            "",
            "SELECT 1; SELECT 2",
            "CREATE TABLE f (a TEXT) WITH (connector = 'filesystem', path = '/etc/passwd')",
            "INSERT INTO m SELECT * FROM m",
            "SELECT host INTO other FROM m",
            "EXPLAIN SELECT host FROM m",
            "SELECT * FROM other",
            "SELECT * FROM '/etc/passwd'",
            "SELECT * FROM _pnex_result",
            "SELECT repeat(host, 1000000) FROM m",
            "SELECT digits(host) FROM m",
            "SELECT price FROM m",
            "SELECT tumble(INTERVAL '1 minute') AS w FROM m",
        ] {
            let e = of(sql).await.err();
            assert_eq!(
                e.map(|e| e.code),
                Some(err_codes::PIPELINE_SQL_INVALID),
                "{sql}"
            );
        }
    }
}
