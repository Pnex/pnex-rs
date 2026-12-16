//! Rebuilds the server when an assistant knowledge card or a pack file
//! changes: both are embedded with `include_dir!`, which cargo does not track
//! by itself (a new pipeline YAML was silently skipped before).
//!
//! The generated API packs (connector-catalog.md D1324) are 2 000 files and 68 MB: they go
//! into one blob, each compressed alone, with an index line per file.

use std::io::Write;
use std::path::Path;

const API_PACKS: &str = "../../connectors/packs";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assistant-kb");
    println!("cargo:rerun-if-changed=packs");
    println!("cargo:rerun-if-changed={API_PACKS}");
    api_packs();
}

/// The files are written by `openapi_packs`, one `key: value` per line: no YAML reader here.
/// The test `the_index_says_what_the_packs_hold` compares both.
fn api_packs() {
    let mut files: Vec<_> = std::fs::read_dir(API_PACKS)
        .expect("connectors/packs")
        .map(|f| f.expect("a pack").path())
        .filter(|f| f.extension().is_some_and(|e| e == "yaml"))
        .collect();
    files.sort();
    let (mut blob, mut index) = (Vec::new(), String::new());
    for f in files {
        let yaml = std::fs::read_to_string(&f).expect("a pack");
        let (head, queries) = yaml.split_once("\nqueries:\n").unwrap_or((&yaml, ""));
        let value = |key: &str| {
            head.lines()
                .find_map(|l| l.strip_prefix(key))
                .map(|v| v.trim().trim_matches('"'))
                .unwrap_or_default()
        };
        let requests = queries.lines().filter(|l| l.starts_with("- key: ")).count();
        let start = blob.len();
        let mut gz = flate2::write::GzEncoder::new(&mut blob, flate2::Compression::default());
        gz.write_all(yaml.as_bytes()).expect("memory");
        gz.finish().expect("memory");
        let fields = [
            value("key:"),
            value("name:"),
            value("  host:"),
            value("    auth:"),
            &requests.to_string(),
            &start.to_string(),
            &blob.len().to_string(),
        ];
        index.push_str(&fields.join("\t"));
        index.push('\n');
    }
    let out = std::env::var("OUT_DIR").expect("OUT_DIR");
    std::fs::write(Path::new(&out).join("api_packs.bin"), blob).expect("api_packs.bin");
    std::fs::write(Path::new(&out).join("api_packs.tsv"), index).expect("api_packs.tsv");
}
