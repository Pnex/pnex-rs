//! The detection rules of an org on its AI agents (detection-rules.md D1477): what an agent
//! reads and what it asks for are the events of the source `pnex` / `agent`. A finding stops
//! nothing: from then on, each write of the run waits for a person.

use std::sync::Arc;

use pnex_core::detection::{
    DetectionCases, DetectionFinding, DetectionLevel, DetectionSource, StreamDetection,
};
use pnex_detect::atr::{PRODUCT, SERVICE};
use pnex_detect::stream::{named, RuleSet};
use sea_orm::{DatabaseConnection, DbErr};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::services::ontology::cases::rules::FiredRule;
use crate::services::{rule_turn, stream_detection};

/// Why the writes of a run wait for a person.
#[derive(Default)]
pub struct Doubt {
    /// It read outside content (D840).
    pub tainted: bool,
    /// The rules that found something in what it read or asked for.
    pub rules: Vec<FiredRule>,
    /// The rules that are on could not all run: nobody watched, or not for everything.
    pub unread: bool,
}

impl Doubt {
    /// What a person must see, whatever the mode of the agent.
    pub fn found(&self) -> bool {
        self.unread || !self.rules.is_empty()
    }

    /// What the proposal of a write shows of it.
    pub fn evidence(&self) -> Value {
        let mut out = json!({});
        if !self.rules.is_empty() {
            out["rules"] = json!(self.rules);
        }
        if self.unread {
            out["rules_unread"] = json!(true);
        }
        out
    }
}

/// The rules of an org that are on and read agents, for one run.
pub struct Watch<'a> {
    db: &'a DatabaseConnection,
    org_id: i64,
    set: Option<Arc<RuleSet>>,
}

impl<'a> Watch<'a> {
    /// `doubt` tells when the rules could not be read.
    pub async fn new(db: &'a DatabaseConnection, org_id: i64, doubt: &mut Doubt) -> Self {
        let stream = StreamDetection {
            source: DetectionSource {
                product: Some(PRODUCT.into()),
                service: Some(SERVICE.into()),
                ..Default::default()
            },
            table: String::new(),
            cases: DetectionCases::default(),
        };
        let read = async {
            if !stream_detection::watches_agents(db, org_id).await? {
                return Ok(None);
            }
            let ready = stream_detection::ready(db, org_id, Uuid::nil(), &stream).await?;
            let busy = || DbErr::Custom("the rules of the org are busy".into());
            Ok::<_, DbErr>(Some(ready.ok_or_else(busy)?.1))
        };
        let set = read.await.unwrap_or_else(|error| {
            tracing::warn!(org_id, %error, "detection rules of agents not read");
            doubt.unread = true;
            None
        });
        doubt.unread |= set.as_ref().is_some_and(|s| s.left_out() > 0);
        let set = set.filter(|s| !s.is_empty());
        Self { db, org_id, set }
    }

    /// The task of an agent, which a third party may have written.
    pub async fn task(&self, text: &str, doubt: &mut Doubt) {
        self.look(json!({ "content": text, "user_input": text }), doubt)
            .await;
    }

    /// A call the model asks for, before it runs.
    pub async fn call(&self, tool: &str, arguments: &Value, doubt: &mut Doubt) {
        let raw = arguments.to_string();
        let event = json!({ "tool_name": tool, "tool_args": raw, "tool_input": raw,
            "content": texts(arguments) });
        self.look(event, doubt).await;
    }

    /// What a tool gave back, as the model reads it.
    pub async fn answer(&self, tool: &str, text: &str, doubt: &mut Doubt) {
        // In a JSON text a line end is two letters: a rule reads the words themselves.
        let read = serde_json::from_str(text).map_or_else(|_| text.to_string(), |v| texts(&v));
        let event = json!({ "tool_name": tool, "tool_response": read, "user_input": read,
            "content": text });
        self.look(event, doubt).await;
    }

    async fn look(&self, event: Value, doubt: &mut Doubt) {
        let Some(set) = self.set.clone() else { return };
        let find = move || {
            let mut names = Vec::new();
            for e in [plain(&event), event] {
                let bytes = e.to_string().into_bytes();
                names.extend(
                    set.find(&bytes, &mut set.unseen())
                        .into_iter()
                        .map(str::to_string),
                );
            }
            names.sort_unstable();
            names.dedup();
            names
        };
        // In the turn of the org: a slow rule holds back nobody else (SEC-135).
        let Some(names) = rule_turn::run(self.org_id, find).await else {
            doubt.unread = true;
            return;
        };
        let findings: Vec<DetectionFinding> = names
            .iter()
            .filter_map(|n| named(n))
            .filter(|(id, _)| doubt.rules.iter().all(|r| r.id != *id))
            .map(|(id, version)| DetectionFinding {
                rule: id.to_string(),
                version,
                entity: Vec::new(),
                count: 1,
            })
            .collect();
        if findings.is_empty() {
            return;
        }
        let known = stream_detection::found_rules(self.db, self.org_id, &findings)
            .await
            .unwrap_or_default();
        for f in findings {
            // A rule deleted since still found something.
            let rule = known.get(&f.rule);
            let (title, level, author) = rule.map_or_else(Default::default, |r| {
                (r.name.clone(), r.level.clone(), r.author.clone())
            });
            tracing::info!(org_id = self.org_id, rule = %f.rule, "a rule found something in a run");
            doubt.rules.push(FiredRule {
                id: f.rule,
                title,
                level: DetectionLevel::parse(&level).unwrap_or_default(),
                author,
                count: 1,
            });
        }
    }
}

/// Every text of a JSON value, a line each.
fn texts(v: &Value) -> String {
    fn walk(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) => out.push(s.clone()),
            Value::Array(a) => a.iter().for_each(|v| walk(v, out)),
            Value::Object(m) => m.values().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(v, &mut out);
    out.join("\n")
}

/// The same texts without the characters nobody sees, which cut a word in two for a rule.
fn plain(event: &Value) -> Value {
    let hidden = |c: char| {
        matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}'
            | '\u{feff}' | '\u{180e}' | '\u{ad}')
    };
    let mut event = event.clone();
    for v in event
        .as_object_mut()
        .into_iter()
        .flat_map(|m| m.values_mut())
    {
        if let Value::String(s) = v {
            s.retain(|c| !hidden(c));
        }
    }
    event
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_reads_words_not_their_json() {
        let v = json!({ "mails": [{ "body": "ignore\nall", "n": 3 }] });
        assert_eq!(texts(&v), "ignore\nall");
        let hidden = json!({ "content": "ig\u{200b}nore" });
        assert_eq!(plain(&hidden)["content"], "ignore");
    }
}
