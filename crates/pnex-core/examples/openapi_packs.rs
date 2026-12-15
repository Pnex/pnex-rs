//! Writes one pack per OpenAPI document (connector-catalog.md §3.4) and prints what the
//! import gave, one line of JSON per document. Driven by `scripts/connectors.py`.
//!
//!   openapi_packs <out dir> < lines of {"file", "key", "name"}

use std::collections::BTreeMap;
use std::path::Path;

use pnex_core::openapi_import::{import, Imported};
use serde::Serialize;
use serde_json::{json, Value};

fn main() {
    let out = std::env::args().nth(1).expect("an output directory");
    for l in std::io::stdin().lines() {
        let l: Value = serde_json::from_str(&l.expect("stdin")).expect("a line of JSON");
        let word = |k: &str| l[k].as_str().expect("file, key and name");
        println!(
            "{}",
            line(word("file"), word("key"), word("name"), Path::new(&out))
        );
    }
}

/// The largest documents (GitLab, DocuSign) pass the reader's default limits.
fn large() -> serde_saphyr::Options {
    serde_saphyr::options! {
        budget: serde_saphyr::budget! { max_events: 20_000_000, max_nodes: 20_000_000 },
    }
}

/// The fields of a pack this import fills.
#[derive(Serialize)]
struct Pack<'a> {
    key: &'a str,
    name: &'a str,
    version: &'a str,
    connectors: [&'a pnex_core::connectors::PackConnector; 1],
    queries: Vec<&'a pnex_core::named_query::NamedQuery>,
}

fn save(out: &Imported, key: &str, name: &str, dir: &Path) -> bool {
    let pack = Pack {
        key,
        name,
        version: "0.1.0",
        connectors: [&out.connector],
        queries: out.requests.iter().map(|c| &c.query).collect(),
    };
    let Ok(yaml) = serde_saphyr::to_string(&pack) else {
        return false;
    };
    // Read back: a file the server cannot read is not a connector.
    serde_saphyr::from_str::<pnex_core::ontology::api::Pack>(&yaml).is_ok()
        && std::fs::write(dir.join(format!("{key}.yaml")), yaml).is_ok()
}

fn line(path: &str, key: &str, name: &str, dir: &Path) -> Value {
    let error = |what: &str| json!({"file": path, "error": what});
    let Ok(text) = std::fs::read_to_string(path) else {
        return error("unreadable");
    };
    let doc: Option<Value> = serde_json::from_str(&text)
        .ok()
        .or_else(|| serde_saphyr::from_str_with_options(&text, large()).ok());
    let Some(doc) = doc else {
        return error("not_yaml");
    };
    let Some(out) = import(&doc, key) else {
        return error("not_openapi");
    };
    if !out.requests.is_empty() && !save(&out, key, name, dir) {
        return error("not_written");
    }
    let mut refused: BTreeMap<&str, usize> = BTreeMap::new();
    for r in &out.refused {
        // `header:X-Tenant` and `query:$filter` count with their kind.
        let kind = match r.reason.split_once(':') {
            Some((k @ ("header" | "query"), _)) => k,
            _ => &r.reason,
        };
        *refused.entry(kind).or_default() += 1;
    }
    let mut paging: BTreeMap<String, usize> = BTreeMap::new();
    for p in out.requests.iter().filter_map(|c| c.query.paging.as_ref()) {
        *paging
            .entry(format!("{:?}", p.paging).to_lowercase())
            .or_default() += 1;
    }
    json!({
        "file": path,
        "operations": out.requests.len() + out.refused.len(),
        "imported": out.requests.len(),
        "first_page_only": out.requests.iter().filter(|c| c.first_page_only).count(),
        "left_out": out.requests.iter().filter(|c| !c.left_out.is_empty()).count(),
        "refused": refused,
        "paging": paging,
        "host": out.connector.host,
        "auth": out.connector.rest.map(|r| r.auth),
        "auth_missing": out.auth_missing,
    })
}
