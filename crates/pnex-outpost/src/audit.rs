//! The outpost's own journal (D1325): one JSON line per event on the standard output,
//! carried away by the client's log collector, where PneX cannot write.
//!
//! Each line holds the hash of the one before it, so a line removed or changed in the
//! middle shows.
//! shortcut: a chain starts with each process, so lines cut at the end of one do not show
//! here; the comparison with the server's journal finds them.

use std::io::{self, Write};

use serde_json::{json, Map, Value};

pub struct Audit<W> {
    out: W,
    environment: String,
    boot: String,
    seq: u64,
    prev: String,
}

impl<W: Write> Audit<W> {
    pub fn new(out: W, environment: &str) -> Self {
        Self {
            out,
            environment: environment.to_string(),
            boot: uuid::Uuid::new_v4().to_string(),
            seq: 0,
            prev: String::new(),
        }
    }

    /// Writes one line, flushed. The caller gives up on an error: no line, no action.
    pub fn write(&mut self, event: &str, fields: Value) -> io::Result<()> {
        let mut record = match fields {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        record.insert("event".into(), json!(event));
        record.insert("at".into(), json!(chrono::Utc::now().to_rfc3339()));
        record.insert("environment".into(), json!(self.environment));
        record.insert("boot".into(), json!(self.boot));
        record.insert("seq".into(), json!(self.seq));
        record.insert("prev".into(), json!(self.prev));
        let text = Value::Object(record).to_string();
        let hash = crate::sha256(text.as_bytes());
        // The record goes out byte for byte as it was hashed.
        writeln!(self.out, "{{\"hash\":\"{hash}\",\"record\":{text}}}")?;
        self.out.flush()?;
        self.seq += 1;
        self.prev = hash;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn out(&self) -> &W {
        &self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks the chain from the text of the lines alone, as a client would.
    fn intact(lines: &[&str]) -> bool {
        let mut prev = String::new();
        lines.iter().enumerate().all(|(i, line)| {
            let hash = &line[9..73];
            let text = &line[84..line.len() - 1];
            let record: Value = serde_json::from_str(text).expect("a record");
            let ok = crate::sha256(text.as_bytes()) == hash
                && record["prev"] == json!(prev)
                && record["seq"] == json!(i);
            prev = hash.to_string();
            ok
        })
    }

    #[test]
    fn a_removed_or_changed_line_shows() {
        let mut a = Audit::new(Vec::new(), "test");
        for n in 0..3 {
            a.write("action_requested", json!({ "n": n })).unwrap();
        }
        let text = String::from_utf8(a.out().clone()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert!(intact(&lines));
        assert!(!intact(&[lines[0], lines[2]]));
        let changed = lines[1].replace("\"n\":1", "\"n\":9");
        assert!(!intact(&[lines[0], &changed, lines[2]]));
    }
}
