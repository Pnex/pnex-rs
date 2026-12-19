//! The outpost's own journal (D1325): one JSON line per event on the standard output,
//! carried away by the client's log collector, where PneX cannot write.
//!
//! Each line holds the hash of the one before it, so a line removed or changed in the
//! middle shows.
//! shortcut: a chain starts with each process, so lines cut at the end of one do not show
//! here; the comparison with the server's journal finds them.

use std::io::{self, Write};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{json, Map, Value};

/// Cloned for each subscription: one chain, whoever writes.
pub struct Audit<W>(Arc<Mutex<Chain<W>>>);

impl<W> Clone for Audit<W> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

struct Chain<W> {
    out: W,
    environment: String,
    boot: String,
    seq: u64,
    prev: String,
}

impl<W: Write> Audit<W> {
    pub fn new(out: W, environment: &str) -> Self {
        Self(Arc::new(Mutex::new(Chain {
            out,
            environment: environment.to_string(),
            boot: uuid::Uuid::new_v4().to_string(),
            seq: 0,
            prev: String::new(),
        })))
    }

    /// Writes one line, flushed. The caller gives up on an error: no line, no action.
    pub fn write(&self, event: &str, fields: Value) -> io::Result<()> {
        let mut chain = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut record = match fields {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        record.insert("event".into(), json!(event));
        record.insert("at".into(), json!(chrono::Utc::now().to_rfc3339()));
        record.insert("environment".into(), json!(chain.environment));
        record.insert("boot".into(), json!(chain.boot));
        record.insert("seq".into(), json!(chain.seq));
        record.insert("prev".into(), json!(chain.prev));
        let text = Value::Object(record).to_string();
        let hash = crate::sha256(text.as_bytes());
        // The record goes out byte for byte as it was hashed.
        writeln!(chain.out, "{{\"hash\":\"{hash}\",\"record\":{text}}}")?;
        chain.out.flush()?;
        chain.seq += 1;
        chain.prev = hash;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn out(&self) -> W
    where
        W: Clone,
    {
        self.0.lock().unwrap().out.clone()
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
        let a = Audit::new(Vec::new(), "test");
        for n in 0..3 {
            a.write("action_requested", json!({ "n": n })).unwrap();
        }
        let text = String::from_utf8(a.out()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert!(intact(&lines));
        assert!(!intact(&[lines[0], lines[2]]));
        let changed = lines[1].replace("\"n\":1", "\"n\":9");
        assert!(!intact(&[lines[0], &changed, lines[2]]));
    }
}
