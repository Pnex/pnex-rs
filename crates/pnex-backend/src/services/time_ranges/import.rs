//! CSV / iCalendar import of time ranges (media.md D169): small
//! parsers written here (no new dependency), then the shared upsert keyed
//! by `external_id` (CSV column, ICS `UID`) — re-importing a schedule
//! updates it. Rows are checked one by one; a faulty row is counted with
//! its line, field and machine token, the others go through.
//!
//! - CSV: header row required (`label` mandatory; `external_id`,
//!   `category`, `planned_start`, `planned_end`, `actual_start`,
//!   `actual_end`, `source_url`, `confidence` read when present, other
//!   columns ignored), `,` or `;` separator, RFC 4180 quoting, RFC 3339
//!   timestamps, an empty cell leaves the field as it is.
//! - ICS: `VEVENT`s of a `VCALENDAR`: `UID`, `SUMMARY`, `DTSTART`, `DTEND`
//!   or `DURATION`, `CATEGORIES` (first), `URL`, `DESCRIPTION` (in
//!   `attrs.description`); UTC, `TZID` and all-day dates. Times are planned.

use pnex_core::err_codes;
use pnex_core::ical;
use pnex_core::time_range::{
    RangeImportError, RangeImportResult, RangeOrigin, TimeRangeInput, IMPORT_ERRORS_MAX,
    IMPORT_MAX_ROWS,
};
use sea_orm::ConnectionTrait;

use super::{upsert, RangeError, Scope, Writer};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Csv,
    Ics,
}

impl Format {
    pub fn from_wire(s: &str) -> Option<Self> {
        match s.trim() {
            "csv" => Some(Self::Csv),
            "ics" => Some(Self::Ics),
            _ => None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    /// Not a readable file of the announced format.
    Invalid,
    /// More than [`IMPORT_MAX_ROWS`] rows.
    TooManyRows,
}

/// One parsed row with the line where it starts.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub line: u32,
    pub input: TimeRangeInput,
}

pub fn parse(format: Format, body: &[u8]) -> Result<Vec<Row>, ParseError> {
    let text = std::str::from_utf8(body).map_err(|_| ParseError::Invalid)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    match format {
        Format::Csv => parse_csv(text),
        Format::Ics => match ical::events(text.as_bytes()) {
            Ok(events) => Ok(events
                .into_iter()
                .map(|(line, input)| Row { line, input })
                .collect()),
            Err(ical::Error::TooManyRows) => Err(ParseError::TooManyRows),
            Err(ical::Error::Invalid) => Err(ParseError::Invalid),
        },
    }
}

// ─────────────────────────────── CSV ───────────────────────────────

/// RFC 4180 records with their starting line; quoted fields may hold the
/// separator, `""` and line breaks.
fn csv_records(text: &str, sep: char) -> Vec<(u32, Vec<String>)> {
    let mut out = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut line = 1u32;
    let mut start = 1u32;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                '\n' => {
                    line += 1;
                    field.push(c);
                }
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            '\r' => {}
            '\n' => {
                record.push(std::mem::take(&mut field));
                if record.iter().any(|f| !f.trim().is_empty()) {
                    out.push((start, std::mem::take(&mut record)));
                }
                record.clear();
                line += 1;
                start = line;
            }
            c if c == sep => record.push(std::mem::take(&mut field)),
            _ => field.push(c),
        }
    }
    record.push(field);
    if record.iter().any(|f| !f.trim().is_empty()) {
        out.push((start, record));
    }
    out
}

fn parse_csv(text: &str) -> Result<Vec<Row>, ParseError> {
    let first = text.lines().next().unwrap_or_default();
    let sep = if first.contains(';') && !first.contains(',') {
        ';'
    } else {
        ','
    };
    let mut records = csv_records(text, sep).into_iter();
    let (_, header) = records.next().ok_or(ParseError::Invalid)?;
    let header: Vec<String> = header.iter().map(|h| h.trim().to_lowercase()).collect();
    let col = |name: &str| header.iter().position(|h| h == name);
    if col("label").is_none() {
        return Err(ParseError::Invalid);
    }
    let mut rows = Vec::new();
    for (line, rec) in records {
        if rows.len() == IMPORT_MAX_ROWS {
            return Err(ParseError::TooManyRows);
        }
        // An empty cell is an absent field (keeps the stored value).
        let cell = |name: &str| {
            col(name)
                .and_then(|i| rec.get(i))
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let input = TimeRangeInput {
            label: Some(cell("label").unwrap_or_default()),
            external_id: cell("external_id"),
            category: cell("category"),
            planned_start: cell("planned_start"),
            planned_end: cell("planned_end"),
            actual_start: cell("actual_start"),
            actual_end: cell("actual_end"),
            source_url: cell("source_url"),
            // Unreadable → NaN, refused by the shared check as `invalid`.
            confidence: cell("confidence").map(|c| c.parse().unwrap_or(f64::NAN)),
            ..Default::default()
        };
        rows.push(Row { line, input });
    }
    Ok(rows)
}

// ───────────────────────────── Import ─────────────────────────────

/// Upserts parsed rows into `scope` (origin `import`, provenance
/// `import:<job>`). A row without `external_id` is refused: an import must
/// stay idempotent.
pub async fn run<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    scope: &Scope,
    rows: Vec<Row>,
) -> Result<RangeImportResult, sea_orm::DbErr> {
    let writer = Writer {
        origin: RangeOrigin::Import,
        source_ref: Some(format!("import:{}", uuid::Uuid::new_v4())),
    };
    let mut out = RangeImportResult::default();
    let reject = |out: &mut RangeImportResult, line: u32, field: &str, token: &str| {
        out.rejected += 1;
        if out.errors.len() < IMPORT_ERRORS_MAX {
            out.errors.push(RangeImportError {
                line,
                field: field.to_string(),
                token: token.to_string(),
            });
        }
    };
    for row in rows {
        if row
            .input
            .external_id
            .as_deref()
            .is_none_or(|e| e.trim().is_empty())
        {
            reject(&mut out, row.line, "external_id", err_codes::FIELD_REQUIRED);
            continue;
        }
        match upsert(db, org_id, scope, &row.input, &writer).await {
            Ok((_, true)) => out.created += 1,
            Ok((_, false)) => out.updated += 1,
            Err(RangeError::Invalid { field, token }) => reject(&mut out, row.line, &field, &token),
            Err(RangeError::Db(e)) => return Err(e),
            Err(e) => return Err(sea_orm::DbErr::Custom(e.to_string())),
        }
    }
    Ok(out)
}

/// Deletes the coming imported ranges of `scope` whose `external_id` starts with `prefix`
/// and is not among `named`, the calendar just read whole. A past range stays. When none
/// of `named` is to come, the page probably lost its dates: nothing is deleted.
pub async fn withdraw<C: ConnectionTrait>(
    db: &C,
    org_id: i64,
    scope: &Scope,
    prefix: &str,
    named: Vec<String>,
) -> Result<u64, sea_orm::DbErr> {
    let done = db
        .execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            "WITH calendar AS (SELECT id, external_id FROM time_ranges \
               WHERE org_id = $1 AND scope_kind = $2 AND scope_id = $3 AND origin = $4 \
                 AND starts_with(external_id, $5) AND planned_start > now()) \
             DELETE FROM time_ranges WHERE id IN \
               (SELECT id FROM calendar WHERE external_id <> ALL($6::text[])) \
               AND EXISTS (SELECT 1 FROM calendar WHERE external_id = ANY($6::text[]))",
            [
                org_id.into(),
                scope.kind.wire().into(),
                scope.id.clone().into(),
                RangeOrigin::Import.wire().into(),
                prefix.into(),
                named.into(),
            ],
        ))
        .await?;
    Ok(done.rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_quotes_separators_and_lines() {
        let body = "\u{feff}external_id;label;planned_start;planned_end;extra\r\n\
                    a1;\"Le 7/9; matin\";2026-10-12T07:00:00+02:00;2026-10-12T09:00:00+02:00;x\r\n\
                    \r\n\
                    a2;\"Débat\n\"\"spécial\"\"\";;;\n";
        let rows = parse(Format::Csv, body.as_bytes()).expect("csv");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].line, 2);
        assert_eq!(rows[0].input.external_id.as_deref(), Some("a1"));
        assert_eq!(rows[0].input.label.as_deref(), Some("Le 7/9; matin"));
        assert_eq!(
            rows[0].input.planned_end.as_deref(),
            Some("2026-10-12T09:00:00+02:00")
        );
        assert_eq!(rows[1].line, 4);
        assert_eq!(rows[1].input.label.as_deref(), Some("Débat\n\"spécial\""));
        // Empty cells are absent fields.
        assert_eq!(rows[1].input.planned_start, None);
        assert_eq!(
            parse(Format::Csv, b"id,name\n1,x\n"),
            Err(ParseError::Invalid),
            "no label column"
        );
        assert_eq!(parse(Format::Csv, &[0xff, 0xfe]), Err(ParseError::Invalid));
        let many = format!("label\n{}", "x\n".repeat(IMPORT_MAX_ROWS + 1));
        assert_eq!(
            parse(Format::Csv, many.as_bytes()),
            Err(ParseError::TooManyRows)
        );
        let bad_conf = parse(Format::Csv, b"label,confidence\nx,abc\n").unwrap();
        assert!(bad_conf[0].input.confidence.is_some_and(f64::is_nan));
    }
}
