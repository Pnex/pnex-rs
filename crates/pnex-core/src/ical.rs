//! iCalendar (RFC 5545): the events of a calendar file and the invitation of
//! a mail. `VEVENT`s of a `VCALENDAR`: `UID`, `SUMMARY`, `DTSTART`, `DTEND` or
//! `DURATION`, `CATEGORIES` (first), `URL`, `DESCRIPTION` (in
//! `attrs.description`); UTC, `TZID` and all-day dates. Times are planned.

use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};

use crate::time_range::{TimeRangeInput, IMPORT_MAX_ROWS};

/// Longest `DESCRIPTION` kept (characters), so `attrs` stays bounded.
const DESCRIPTION_MAX: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Not a readable calendar.
    Invalid,
    /// More than [`IMPORT_MAX_ROWS`] events.
    TooManyRows,
}

/// Unfolded content lines (RFC 5545 §3.1) with their first physical line.
fn unfold(text: &str) -> Vec<(u32, String)> {
    let mut out: Vec<(u32, String)> = Vec::new();
    for (i, raw) in text.split('\n').enumerate() {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        match (raw.strip_prefix([' ', '\t']), out.last_mut()) {
            (Some(rest), Some((_, last))) => last.push_str(rest),
            _ if raw.is_empty() => {}
            _ => out.push((i as u32 + 1, raw.to_string())),
        }
    }
    out
}

/// `(NAME, VALUE)` parameters of a content line.
type Params = Vec<(String, String)>;

/// `NAME;P=V;…:value` → (upper-case name, params, value). Quoted parameter
/// values may hold `:` and `;`.
fn property(line: &str) -> Option<(String, Params, String)> {
    let mut quoted = false;
    let colon = line.char_indices().find_map(|(i, c)| {
        match c {
            '"' => quoted = !quoted,
            ':' if !quoted => return Some(i),
            _ => {}
        }
        None
    })?;
    let (head, value) = (&line[..colon], &line[colon + 1..]);
    let mut parts = head.split(';');
    let name = parts.next()?.trim().to_ascii_uppercase();
    let params = parts
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| {
            (
                k.trim().to_ascii_uppercase(),
                v.trim_matches('"').to_string(),
            )
        })
        .collect();
    Some((name, params, value.to_string()))
}

fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// ICS date or date-time → RFC 3339. Unreadable values are returned as
/// they are: the shared check then refuses the field as `invalid`.
fn ics_time(value: &str, params: &[(String, String)]) -> String {
    let v = value.trim();
    let param = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    if param("VALUE") == Some("DATE") || v.len() == 8 {
        return NaiveDate::parse_from_str(v, "%Y%m%d")
            .ok()
            .and_then(|d| d.and_hms_opt(0, 0, 0))
            .map(|d| Utc.from_utc_datetime(&d).to_rfc3339())
            .unwrap_or_else(|| v.to_string());
    }
    let (local, utc) = match v.strip_suffix('Z') {
        Some(rest) => (rest, true),
        None => (v, false),
    };
    let Ok(naive) = NaiveDateTime::parse_from_str(local, "%Y%m%dT%H%M%S") else {
        return v.to_string();
    };
    if utc {
        return Utc.from_utc_datetime(&naive).to_rfc3339();
    }
    match param("TZID") {
        Some(tz) => tz
            .parse::<chrono_tz::Tz>()
            .ok()
            .or_else(|| windows_tz(tz)?.parse().ok())
            .and_then(|tz| tz.from_local_datetime(&naive).earliest())
            .map(|t| t.to_rfc3339())
            .unwrap_or_else(|| v.to_string()),
        // shortcut: floating times are read as UTC; upgrade if a real
        // schedule ships floating times (a per-import timezone then).
        None => Utc.from_utc_datetime(&naive).to_rfc3339(),
    }
}

/// IANA zone of a Windows time zone name, as Outlook and Exchange write
/// in `TZID` (CLDR `windowsZones`, territory 001).
// shortcut: the most used zones only, an unknown one keeps the raw time;
// add a line when an invitation shows another one.
fn windows_tz(name: &str) -> Option<&'static str> {
    Some(match name {
        "UTC" | "Coordinated Universal Time" => "Etc/UTC",
        "GMT Standard Time" => "Europe/London",
        "Greenwich Standard Time" => "Atlantic/Reykjavik",
        "W. Europe Standard Time" => "Europe/Berlin",
        "Romance Standard Time" => "Europe/Paris",
        "Central Europe Standard Time" => "Europe/Budapest",
        "Central European Standard Time" => "Europe/Warsaw",
        "W. Central Africa Standard Time" => "Africa/Lagos",
        "Morocco Standard Time" => "Africa/Casablanca",
        "GTB Standard Time" => "Europe/Bucharest",
        "E. Europe Standard Time" => "Europe/Chisinau",
        "FLE Standard Time" => "Europe/Kiev",
        "South Africa Standard Time" => "Africa/Johannesburg",
        "Egypt Standard Time" => "Africa/Cairo",
        "Israel Standard Time" => "Asia/Jerusalem",
        "Turkey Standard Time" => "Europe/Istanbul",
        "Russian Standard Time" => "Europe/Moscow",
        "Arabian Standard Time" => "Asia/Dubai",
        "Arab Standard Time" => "Asia/Riyadh",
        "E. Africa Standard Time" => "Africa/Nairobi",
        "Mauritius Standard Time" => "Indian/Mauritius",
        "Pakistan Standard Time" => "Asia/Karachi",
        "India Standard Time" => "Asia/Calcutta",
        "SE Asia Standard Time" => "Asia/Bangkok",
        "China Standard Time" => "Asia/Shanghai",
        "Singapore Standard Time" => "Asia/Singapore",
        "Tokyo Standard Time" => "Asia/Tokyo",
        "Korea Standard Time" => "Asia/Seoul",
        "AUS Eastern Standard Time" => "Australia/Sydney",
        "New Zealand Standard Time" => "Pacific/Auckland",
        "Eastern Standard Time" => "America/New_York",
        // Not Windows: the BLS release schedule's own name.
        "US-Eastern" => "America/New_York",
        "Central Standard Time" => "America/Chicago",
        "Mountain Standard Time" => "America/Denver",
        "US Mountain Standard Time" => "America/Phoenix",
        "Pacific Standard Time" => "America/Los_Angeles",
        "Alaskan Standard Time" => "America/Anchorage",
        "Hawaiian Standard Time" => "Pacific/Honolulu",
        "Atlantic Standard Time" => "America/Halifax",
        "SA Western Standard Time" => "America/La_Paz",
        "E. South America Standard Time" => "America/Sao_Paulo",
        "Argentina Standard Time" => "America/Buenos_Aires",
        "Central Standard Time (Mexico)" => "America/Mexico_City",
        "Canada Central Standard Time" => "America/Regina",
        "SA Pacific Standard Time" => "America/Bogota",
        _ => return None,
    })
}

/// `DURATION` (`P1DT2H30M`, `PT45M`, `P1W`) in seconds.
fn ics_duration(v: &str) -> Option<i64> {
    let rest = v
        .trim()
        .strip_prefix('+')
        .unwrap_or(v.trim())
        .strip_prefix('P')?;
    let (mut total, mut num, mut time) = (0i64, String::new(), false);
    for c in rest.chars() {
        match c {
            '0'..='9' => num.push(c),
            'T' => time = true,
            unit => {
                let n: i64 = num.parse().ok()?;
                num.clear();
                total += n * match (unit, time) {
                    ('W', false) => 7 * 86_400,
                    ('D', false) => 86_400,
                    ('H', true) => 3600,
                    ('M', true) => 60,
                    ('S', true) => 1,
                    _ => return None,
                };
            }
        }
    }
    (num.is_empty() && total > 0).then_some(total)
}

/// The events of a calendar, each with the line where it starts.
pub fn events(body: &[u8]) -> Result<Vec<(u32, TimeRangeInput)>, Error> {
    let text = std::str::from_utf8(body).map_err(|_| Error::Invalid)?;
    parse(text.strip_prefix('\u{feff}').unwrap_or(text))
}

fn parse(text: &str) -> Result<Vec<(u32, TimeRangeInput)>, Error> {
    let lines = unfold(text);
    if !lines
        .iter()
        .any(|(_, l)| l.trim().eq_ignore_ascii_case("BEGIN:VCALENDAR"))
    {
        return Err(Error::Invalid);
    }
    let mut rows = Vec::new();
    // (line of BEGIN:VEVENT, input, DURATION) of the open event.
    let mut event: Option<(u32, TimeRangeInput, Option<String>)> = None;
    // Depth of components nested in the event (VALARM…), skipped.
    let mut nested = 0usize;
    for (line, l) in &lines {
        let Some((name, params, value)) = property(l) else {
            continue;
        };
        let upper = value.trim().to_ascii_uppercase();
        match (name.as_str(), event.as_mut()) {
            ("BEGIN", None) if upper == "VEVENT" => {
                if rows.len() == IMPORT_MAX_ROWS {
                    return Err(Error::TooManyRows);
                }
                event = Some((*line, TimeRangeInput::default(), None));
            }
            ("BEGIN", Some(_)) => nested += 1,
            ("END", Some(_)) if nested > 0 => nested -= 1,
            ("END", Some(_)) if upper == "VEVENT" => {
                let (start_line, mut input, duration) = event.take().expect("open event");
                if input.planned_end.is_none() {
                    let start = input
                        .planned_start
                        .as_deref()
                        .and_then(|s| DateTime::parse_from_rfc3339(s).ok());
                    if let (Some(s), Some(d)) = (start, duration.as_deref().and_then(ics_duration))
                    {
                        input.planned_end = Some((s + chrono::Duration::seconds(d)).to_rfc3339());
                    }
                }
                input.label.get_or_insert_with(String::new);
                rows.push((start_line, input));
            }
            (_, Some(_)) if nested > 0 => {}
            (_, Some((_, input, duration))) => match name.as_str() {
                "UID" => input.external_id = Some(unescape(&value)),
                "SUMMARY" => input.label = Some(unescape(&value)),
                "DTSTART" => input.planned_start = Some(ics_time(&value, &params)),
                "DTEND" => input.planned_end = Some(ics_time(&value, &params)),
                "DURATION" => *duration = Some(value.clone()),
                "CATEGORIES" => {
                    input.category = unescape(&value)
                        .split(',')
                        .map(str::trim)
                        .find(|c| !c.is_empty())
                        .map(str::to_string)
                }
                "URL" => input.source_url = Some(value.trim().to_string()),
                "DESCRIPTION" => {
                    let d: String = unescape(&value).chars().take(DESCRIPTION_MAX).collect();
                    input.attrs = Some(serde_json::json!({ "description": d }));
                }
                _ => {}
            },
            _ => {}
        }
    }
    Ok(rows)
}

/// The first event of a mail's `text/calendar` part (mail.md D466): its
/// times from [`parse`], then method, status, place and people.
pub fn invitation(text: &str) -> Option<crate::mail::MailInvitation> {
    use crate::mail::{MailAddress, MailInvitation, ADDRESS_MAX, RECIPIENTS_MAX};
    let first = parse(text).ok()?.into_iter().next()?.1;
    let uid = first.external_id.filter(|u| !u.trim().is_empty())?;
    let person = |params: &Params, value: &str| {
        let v = value.trim();
        let address = v
            .get(..7)
            .filter(|p| p.eq_ignore_ascii_case("mailto:"))
            .map_or(v, |_| &v[7..])
            .trim()
            .to_ascii_lowercase();
        (address.contains('@') && address.len() <= ADDRESS_MAX).then(|| MailAddress {
            name: params
                .iter()
                .find(|(k, _)| k == "CN")
                .map(|(_, n)| n.chars().take(200).collect())
                .unwrap_or_default(),
            address,
        })
    };
    let mut inv = MailInvitation {
        uid: uid.chars().take(200).collect(),
        summary: first.label.unwrap_or_default().chars().take(200).collect(),
        start: first.planned_start,
        end: first.planned_end,
        ..Default::default()
    };
    let (mut depth, mut seen_event) = (0usize, false);
    for (_, l) in unfold(text) {
        let Some((name, params, value)) = property(&l) else {
            continue;
        };
        let upper = value.trim().to_ascii_uppercase();
        match name.as_str() {
            "BEGIN" if upper == "VEVENT" && !seen_event => depth = 1,
            "BEGIN" if depth > 0 => depth += 1,
            "END" if depth == 1 => {
                depth = 0;
                seen_event = true;
            }
            "END" if depth > 1 => depth -= 1,
            "METHOD" if depth == 0 => inv.method = upper.chars().take(32).collect(),
            "STATUS" if depth == 1 && upper == "CANCELLED" => inv.method = "CANCEL".into(),
            "LOCATION" if depth == 1 => {
                inv.location = Some(unescape(&value).chars().take(500).collect())
            }
            "ORGANIZER" if depth == 1 => inv.organizer = person(&params, &value),
            "ATTENDEE" if depth == 1 && inv.attendees.len() < RECIPIENTS_MAX => {
                inv.attendees.extend(person(&params, &value))
            }
            _ => {}
        }
    }
    Some(inv)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ics_windows_zone_names_as_outlook_writes() {
        let tz = |n: &str| vec![("TZID".to_string(), n.to_string())];
        assert_eq!(
            ics_time("20261027T200000", &tz("Romance Standard Time")),
            "2026-10-27T20:00:00+01:00"
        );
        assert_eq!(
            ics_time("20260701T090000", &tz("Eastern Standard Time")),
            "2026-07-01T09:00:00-04:00"
        );
        assert_eq!(
            ics_time("20261027T200000", &tz("Mars Time")),
            "20261027T200000"
        );
    }

    #[test]
    fn ics_events_times_and_folding() {
        let body = "BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
BEGIN:VEVENT\r\n\
UID:show-1@radio.example\r\n\
SUMMARY:Le journal\\, édition\r\n  du matin\r\n\
DTSTART;TZID=Europe/Paris:20261012T070000\r\n\
DTEND;TZID=Europe/Paris:20261012T073000\r\n\
CATEGORIES:news,info\r\n\
URL:https://radio.example/grille\r\n\
DESCRIPTION:Avec A.\\nEt B.\r\n\
BEGIN:VALARM\r\n\
DESCRIPTION:ignored\r\n\
END:VALARM\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\n\
UID:show-2\r\n\
SUMMARY:Nuit\r\n\
DTSTART:20261012T220000Z\r\n\
DURATION:PT1H30M\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\n\
UID:day\r\n\
SUMMARY:Journée\r\n\
DTSTART;VALUE=DATE:20261013\r\n\
DTEND;VALUE=DATE:20261014\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\n\
UID:bad\r\n\
DTSTART:demain\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";
        let rows = events(body.as_bytes()).expect("ics");
        assert_eq!(rows.len(), 4);
        let a = &rows[0].1;
        assert_eq!(rows[0].0, 3);
        assert_eq!(a.external_id.as_deref(), Some("show-1@radio.example"));
        assert_eq!(a.label.as_deref(), Some("Le journal, édition du matin"));
        assert_eq!(
            a.planned_start.as_deref(),
            Some("2026-10-12T07:00:00+02:00")
        );
        assert_eq!(a.planned_end.as_deref(), Some("2026-10-12T07:30:00+02:00"));
        assert_eq!(a.category.as_deref(), Some("news"));
        assert_eq!(
            a.source_url.as_deref(),
            Some("https://radio.example/grille")
        );
        assert_eq!(
            a.attrs,
            Some(serde_json::json!({ "description": "Avec A.\nEt B." }))
        );
        let b = &rows[1].1;
        assert_eq!(
            b.planned_start.as_deref(),
            Some("2026-10-12T22:00:00+00:00")
        );
        assert_eq!(b.planned_end.as_deref(), Some("2026-10-12T23:30:00+00:00"));
        assert_eq!(
            rows[2].1.planned_start.as_deref(),
            Some("2026-10-13T00:00:00+00:00")
        );
        // Unreadable time kept raw (the shared check refuses it); no label.
        assert_eq!(rows[3].1.planned_start.as_deref(), Some("demain"));
        assert_eq!(rows[3].1.label.as_deref(), Some(""));
        assert_eq!(
            events(b"BEGIN:VEVENT\n"),
            Err(Error::Invalid)
        );
    }

    #[test]
    fn ics_durations() {
        assert_eq!(ics_duration("PT1H30M"), Some(5400));
        assert_eq!(ics_duration("P1DT1S"), Some(86_401));
        assert_eq!(ics_duration("P1W"), Some(604_800));
        assert_eq!(ics_duration("PT"), None);
        assert_eq!(ics_duration("P1H"), None);
        assert_eq!(ics_duration("1H"), None);
    }

    #[test]
    fn an_invitation_names_its_people_and_its_cancellation() {
        let ics = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:m1@acme.fr\r\n\
SUMMARY:Revue devis\r\nDTSTART:20261103T090000Z\r\nDTEND:20261103T100000Z\r\n\
LOCATION:Lyon\\, salle 2\r\nORGANIZER;CN=\"Martin, Élodie\":mailto:Elodie@Acme.fr\r\n\
ATTENDEE;CN=Bob;RSVP=TRUE:MAILTO:bob@example.com\r\nATTENDEE:mailto:not-an-address\r\n\
BEGIN:VALARM\r\nATTENDEE:mailto:alarm@x.fr\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let inv = invitation(ics).unwrap();
        assert_eq!(
            (inv.uid.as_str(), inv.method.as_str(), inv.summary.as_str()),
            ("m1@acme.fr", "REQUEST", "Revue devis")
        );
        assert_eq!(inv.start.as_deref(), Some("2026-11-03T09:00:00+00:00"));
        assert_eq!(inv.location.as_deref(), Some("Lyon, salle 2"));
        let o = inv.organizer.as_ref().unwrap();
        assert_eq!(
            (o.name.as_str(), o.address.as_str()),
            ("Martin, Élodie", "elodie@acme.fr")
        );
        assert_eq!(
            inv.attendees
                .iter()
                .map(|a| a.address.as_str())
                .collect::<Vec<_>>(),
            ["bob@example.com"]
        );
        assert!(!inv.cancelled());
        let cancel = ics.replace("METHOD:REQUEST", "METHOD:CANCEL");
        assert!(invitation(&cancel).unwrap().cancelled());
        assert!(invitation("BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n").is_none());
    }
}
