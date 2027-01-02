//! Minimal runtime logger: the engine logs (`log` crate) go out as
//! **JSON-lines on stderr** — the stdout channel is reserved for the machine
//! events (`started`, `debug`, `redeployed`…) consumed by the Loco
//! supervisor. No log4rs: useless dependency for a headless daemon.

use std::io::Write;

pub struct JsonLogger {
    level: log::LevelFilter,
}

impl JsonLogger {
    /// Level from `PNEX_FLOW_LOG` (default: info).
    pub fn from_env() -> Self {
        Self {
            level: max_level_from_env(),
        }
    }
}

/// Global log level, shared between the logger and `log::set_max_level`.
pub fn max_level_from_env() -> log::LevelFilter {
    std::env::var("PNEX_FLOW_LOG")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(log::LevelFilter::Info)
}

impl log::Log for JsonLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= self.level
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = serde_json::json!({
            "ts": epoch_secs(),
            "level": record.level().as_str(),
            "target": record.target(),
            "message": record.args().to_string(),
        });
        write_line(&mut std::io::stderr(), &line);
    }

    fn flush(&self) {
        let _ = std::io::stderr().flush();
    }
}

/// One JSON line in one `write`. Every flow process shares this stderr, and
/// `writeln!` on it writes each fragment apart: lines of two processes mix.
// shortcut: a pipe keeps one write whole up to 4096 bytes, lock if longer lines mix
pub fn write_line(out: &mut impl Write, line: &serde_json::Value) {
    let _ = out.write_all(format!("{line}\n").as_bytes());
}

pub fn epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_line_is_a_single_write() {
        struct Writes(Vec<Vec<u8>>);
        impl Write for Writes {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.push(buf.to_vec());
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut out = Writes(Vec::new());
        let line = serde_json::json!({ "level": "INFO", "message": "a \"b\"\nc" });
        write_line(&mut out, &line);
        assert_eq!(out.0.len(), 1);
        assert_eq!(out.0[0], format!("{line}\n").into_bytes());
    }
}
