//! The message bus of this process (runtime.md D1128): `settings.iggy.url`.

use loco_rs::config::Config;
use pnex_bus::Bus;

use crate::services::runtime_local::PerRuntime;

/// Its connections are driven by tasks of the runtime that opened them.
static BUS: PerRuntime<Bus> = PerRuntime::new();

/// `None` = no bus configured (tests).
pub fn url(config: &Config) -> Option<String> {
    let url = config
        .settings
        .as_ref()?
        .get("iggy")?
        .get("url")?
        .as_str()?;
    Some(url.trim().to_string()).filter(|u| !u.is_empty())
}

/// Boot check: without the bus, commands and events would vanish in silence.
pub fn require(config: &Config) -> loco_rs::Result<()> {
    match url(config) {
        Some(_) => Ok(()),
        None => Err(loco_rs::Error::string(
            "Iggy is required for messages between processes: set settings.iggy.url (IGGY_URL)",
        )),
    }
}

pub fn bus(config: &Config) -> Option<Bus> {
    let url = url(config)?;
    if BUS.get().is_none() {
        BUS.set(Bus::new(url));
    }
    BUS.get()
}
