//! SQL Server connectors (connectors.md D1631): the session, and its values as text
//! and as JSON.

use std::net::SocketAddr;

use pnex_core::err_codes;
use pnex_core::named_query::{tsql, ParamKind};
use serde_json::{json, Map, Value};
use tiberius::numeric::Numeric;
use tiberius::{Client, ColumnData, Config, FromSql, Query, QueryItem, QueryStream};
use tokio::net::TcpStream;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

use super::connectors::{Refusal, CONNECT_TIMEOUT};

pub(crate) struct MsTarget {
    pub(crate) addr: SocketAddr,
    pub(crate) config: Config,
}

pub(crate) type Conn = Client<Compat<TcpStream>>;

impl MsTarget {
    pub(crate) async fn connect(self) -> Result<Conn, Refusal> {
        let connect = async {
            let tcp = TcpStream::connect(self.addr).await?;
            tcp.set_nodelay(true)?;
            // A server that answers "go to this other address" gets an error: only the
            // checked address is reached.
            Client::connect(self.config, tcp.compat_write()).await
        };
        match tokio::time::timeout(CONNECT_TIMEOUT, connect).await {
            Ok(Ok(conn)) => Ok(conn),
            Ok(Err(e)) => {
                tracing::info!(error = %e, "connector not connected");
                Err(err_codes::CONNECTOR_UNREACHABLE)
            }
            Err(_) => Err(err_codes::CONNECTOR_UNREACHABLE),
        }
    }
}

/// What the caller may know of an error: its number. The text can quote the data.
pub(crate) fn args_of(e: &tiberius::error::Error) -> Value {
    tracing::info!(error = %e, "connector query refused");
    json!({ "sqlstate": e.code().map(|c| c.to_string()) })
}

/// Starts a read: one `SELECT`, in a transaction nobody commits. Dropping the
/// connection undoes it.
pub(crate) async fn read<'c>(
    conn: &'c mut Conn,
    text: &str,
    values: &[(ParamKind, Option<String>)],
) -> Result<(Vec<String>, QueryStream<'c>), Value> {
    if !tsql::reads_only(text) {
        return Err(json!({ "reason": "only_select" }));
    }
    conn.begin_transaction().await.map_err(|e| args_of(&e))?;
    let mut rows = bound(text, values)
        .query(conn)
        .await
        .map_err(|e| args_of(&e))?;
    let names: Vec<String> = rows
        .columns()
        .await
        .map_err(|e| args_of(&e))?
        .unwrap_or_default()
        .iter()
        .map(|c| c.name().to_string())
        .collect();
    // The server allows both; a table and a JSON object do not.
    for (i, n) in names.iter().enumerate() {
        if n.is_empty() || names[..i].contains(n) {
            return Err(json!({ "reason": "column_name", "column": i + 1 }));
        }
    }
    match names.is_empty() {
        true => Err(json!({ "reason": "only_select" })),
        false => Ok((names, rows)),
    }
}

/// The next row, as its values.
pub(crate) async fn next(rows: &mut QueryStream<'_>) -> Result<Option<Vec<Value>>, Value> {
    use futures_util::TryStreamExt;
    while let Some(item) = rows.try_next().await.map_err(|e| args_of(&e))? {
        if let QueryItem::Row(row) = item {
            return row
                .into_iter()
                .map(value)
                .collect::<Result<_, _>>()
                .map(Some);
        }
    }
    Ok(None)
}

pub(crate) fn object(names: &[String], row: Vec<Value>) -> Map<String, Value> {
    names.iter().cloned().zip(row).collect()
}

/// A value as a cell of a CSV: nothing for a null.
pub(crate) fn cell(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub(crate) fn bound<'a>(text: &'a str, values: &[(ParamKind, Option<String>)]) -> Query<'a> {
    let mut q = Query::new(text);
    for (kind, text) in values {
        let text = text.as_deref();
        match kind {
            ParamKind::Integer => q.bind(text.and_then(|t| t.parse::<i64>().ok())),
            ParamKind::Number => q.bind(text.and_then(|t| t.parse::<f64>().ok())),
            ParamKind::Date => q.bind(text.and_then(|t| t.parse::<chrono::NaiveDate>().ok())),
            ParamKind::Timestamp => {
                q.bind(text.and_then(|t| t.parse::<chrono::DateTime<chrono::Utc>>().ok()))
            }
            ParamKind::Uuid => q.bind(text.and_then(|t| t.parse::<uuid::Uuid>().ok())),
            ParamKind::Text | ParamKind::Choice | ParamKind::Json | ParamKind::Table => {
                q.bind(text.map(str::to_string))
            }
        }
    }
    q
}

/// Every digit kept: a `Numeric` shown by its crate loses the sign of `-0.5`.
fn decimal(n: Numeric) -> String {
    let (digits, scale) = (n.value().unsigned_abs().to_string(), n.scale() as usize);
    let digits = format!("{digits:0>width$}", width = scale + 1);
    let (whole, part) = digits.split_at(digits.len() - scale);
    let sign = if n.value() < 0 { "-" } else { "" };
    match part {
        "" => format!("{sign}{whole}"),
        part => format!("{sign}{whole}.{part}"),
    }
}

fn number(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| text.into())
}

fn value(data: ColumnData<'static>) -> Result<Value, Value> {
    use chrono::{DateTime, Duration, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime};
    // The server keeps 7 digits of a second and refuses a text that has more.
    fn seven(mut s: String) -> String {
        s.truncate(s.len() - 2);
        s
    }
    fn of<'a, T: FromSql<'a>>(data: &'a ColumnData<'static>) -> Result<Option<T>, Value> {
        T::from_sql(data).map_err(|e| args_of(&e))
    }
    Ok(match &data {
        ColumnData::U8(v) => json!(v),
        ColumnData::I16(v) => json!(v),
        ColumnData::I32(v) => json!(v),
        ColumnData::I64(v) => json!(v),
        // Its own digits, not those of its double.
        ColumnData::F32(v) => v.map_or(Value::Null, |v| number(&v.to_string())),
        ColumnData::F64(v) => json!(v),
        ColumnData::Bit(v) => json!(v),
        ColumnData::String(v) => json!(v),
        ColumnData::Guid(v) => json!(v),
        ColumnData::Binary(v) => v.as_ref().map_or(Value::Null, |b| {
            let hex: String = b.iter().map(|b| format!("{b:02x}")).collect();
            format!("0x{hex}").into()
        }),
        ColumnData::Numeric(v) => v.map_or(Value::Null, |n| number(&decimal(n))),
        ColumnData::Xml(v) => v.as_ref().map_or(Value::Null, |x| x.to_string().into()),
        // Counted in 1/300 s, shown by the server to the nearest millisecond.
        ColumnData::DateTime(_) => of::<NaiveDateTime>(&data)?
            .map(|t| t + Duration::microseconds(500))
            .map(|t| t.format("%FT%T%.3f").to_string())
            .into(),
        ColumnData::SmallDateTime(_) => of::<NaiveDateTime>(&data)?
            .map(|t| t.format("%FT%T").to_string())
            .into(),
        ColumnData::DateTime2(_) => of::<NaiveDateTime>(&data)?
            .map(|t| seven(t.format("%FT%T%.9f").to_string()))
            .into(),
        ColumnData::Time(_) => of::<NaiveTime>(&data)?
            .map(|t| seven(t.format("%T%.9f").to_string()))
            .into(),
        ColumnData::Date(_) => of::<NaiveDate>(&data)?.map(|d| d.to_string()).into(),
        ColumnData::DateTimeOffset(_) => of::<DateTime<FixedOffset>>(&data)?
            .map(|t| seven(t.format("%FT%T%.9f").to_string()) + &t.format("%:z").to_string())
            .into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_decimal_keeps_its_sign_and_digits() {
        for (v, scale, text) in [
            (-5, 1, "-0.5"),
            (12_340, 3, "12.340"),
            (7, 0, "7"),
            (-7, 3, "-0.007"),
        ] {
            assert_eq!(decimal(Numeric::new_with_scale(v, scale)), text);
        }
        let max = "99999999999999999999999999999999999999";
        let n = Numeric::new_with_scale(max.parse().unwrap(), 0);
        assert_eq!(cell(&number(&decimal(n))), max);
    }
}
