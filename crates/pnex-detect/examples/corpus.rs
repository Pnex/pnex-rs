//! Reads every rule of a Sigma repository and plays its test cases: the gate of an engine
//! upgrade (detection-rules.md §4).
//!
//!   cargo run --release -p pnex-detect --example corpus -- <path of the repository>

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use pnex_core::detection::wrap;
use pnex_detect::Rule;
use serde_json::{Map, Value};

fn files(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            files(&p, ext, out);
        } else if p.extension().is_some_and(|x| x == ext) {
            out.push(p);
        }
    }
}

/// The names the rules use, out of the XML shape of a Windows event.
fn flat(v: &Value, out: &mut Map<String, Value>) {
    for (k, v) in v.as_object().into_iter().flatten() {
        match v {
            Value::Object(_) if k == "Provider" => {
                out.insert("Provider_Name".into(), v["#attributes"]["Name"].clone());
            }
            Value::Object(_) => flat(v, out),
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
}

fn main() {
    let root = PathBuf::from(std::env::args().nth(1).expect("path of the repository"));
    let start = Instant::now();
    let (mut rules, mut refused) = (HashMap::new(), 0);
    for dir in std::fs::read_dir(&root).expect("a directory").flatten() {
        if !dir.file_name().to_string_lossy().starts_with("rules") {
            continue;
        }
        let mut found = Vec::new();
        files(&dir.path(), "yml", &mut found);
        for p in found {
            let text = std::fs::read_to_string(&p).expect("a readable rule");
            let read = wrap(&text).map(|t| Rule::read(&t));
            match read {
                Some(Ok(r)) => {
                    rules.insert(r.sigma.id.clone().unwrap_or_default(), r);
                }
                wrong => {
                    refused += 1;
                    println!("refused {}: {:?}", p.display(), wrong.map(|w| w.err()));
                }
            }
        }
    }
    println!(
        "{} rules, {refused} refused, {:?}",
        rules.len(),
        start.elapsed()
    );
    let mut cases = Vec::new();
    files(&root.join("regression_data"), "json", &mut cases);
    let (mut seen, mut missed) = (0, 0);
    for p in cases {
        let id = p
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let text = std::fs::read_to_string(&p).expect("a readable event");
        let Some(rule) = rules.get(&id) else {
            missed += 1;
            println!("no rule for {}", p.display());
            continue;
        };
        // One event, or one per line: one of them is the attack.
        let events = serde_json::Deserializer::from_str(&text).into_iter::<Value>();
        let matched = events.flatten().any(|event| {
            let mut names = Map::new();
            for part in ["System", "EventData", "UserData"] {
                flat(&event["Event"][part], &mut names);
            }
            let event = if names.is_empty() {
                event
            } else {
                Value::Object(names)
            };
            rule.test(&event).is_ok_and(|r| r.matched)
        });
        if matched {
            seen += 1;
        } else {
            missed += 1;
            println!("missed {id} {}", rule.sigma.title);
        }
    }
    println!("{seen} cases seen, {missed} missed");
}
