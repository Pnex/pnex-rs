//! Reads every rule of a Sigma repository and plays its test cases: the gate of an engine
//! upgrade (detection-rules.md §4). Then turns them all on and measures the events of these
//! cases going through.
//!
//!   cargo run --release -p pnex-detect --example corpus -- <path of the repository>

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use pnex_core::detection::{with_enabled, wrap, DetectionSource, RunningRule};
use pnex_detect::stream::RuleSet;
use pnex_detect::Rule;
use serde_json::{Map, Value};

#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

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

/// Memory of the process, in MB.
fn memory() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find_map(|l| l.strip_prefix("VmRSS:"));
    let kb = line.and_then(|l| l.trim().trim_end_matches(" kB").parse::<usize>().ok());
    kb.unwrap_or(0) / 1024
}

fn measure(rules: &[RunningRule], events: &[Vec<u8>], product: &str, category: Option<&str>) {
    let source = DetectionSource {
        product: Some(product.into()),
        category: category.map(Into::into),
        ..Default::default()
    };
    let (before, start) = (memory(), Instant::now());
    let (set, refused) = RuleSet::new(&source, rules, "").unwrap_or_else(|v| panic!("{v:?}"));
    let (built, memory) = (start.elapsed(), memory().saturating_sub(before));
    let (mut unseen, mut found, mut n) = (set.unseen(), 0, 0);
    let many: Vec<&[u8]> = events.iter().cycle().take(2048).map(|e| &e[..]).collect();
    let start = Instant::now();
    while start.elapsed().as_secs() < 3 {
        let all = set.find_all(&many, &mut unseen);
        found += all.iter().map(|(f, _)| f.len()).sum::<usize>();
        n += many.len();
    }
    println!(
        "{product} {}: {} rules, {} refused, ready in {built:.1?}, {memory} MB, {:.0} events/s, {found} found in {n}",
        category.unwrap_or("*"),
        set.len(),
        refused.len(),
        n as f64 / start.elapsed().as_secs_f64(),
    );
}

fn main() {
    let root = PathBuf::from(std::env::args().nth(1).expect("path of the repository"));
    let start = Instant::now();
    let (mut rules, mut refused) = (HashMap::new(), 0);
    let (mut on, mut played) = (Vec::new(), Vec::new());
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
                    let document = wrap(&text).and_then(|t| with_enabled(&t, true));
                    on.push(RunningRule {
                        id: on.len().to_string(),
                        version: 1,
                        document: document.unwrap_or_default(),
                    });
                    rules.insert(r.head.id.clone().unwrap_or_default(), r);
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
            played.push(event.to_string().into_bytes());
            rule.test(&event).is_ok_and(|r| r.matched)
        });
        if matched {
            seen += 1;
        } else {
            missed += 1;
            println!("missed {id} {}", rule.head.title);
        }
    }
    println!("{seen} cases seen, {missed} missed");
    measure(&on, &played, "windows", Some("process_creation"));
    measure(&on, &played, "windows", None);
    measure(&on, &played, "linux", None);
}
