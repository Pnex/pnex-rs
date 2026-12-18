//! `--notebook-cells`: the line the server reads, for a plan, an error of the code and
//! a memory bomb, which stops its sandbox only.

use std::process::Command;

fn cells(code: &str) -> (bool, serde_json::Value, String) {
    let file = std::env::temp_dir().join(format!("pnex-cells-{:x}.json", rand_id(code)));
    let request = serde_json::json!([{ "name": "c", "code": code }]);
    std::fs::write(&file, request.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_pnex-flow-runtime"))
        .arg("--notebook-cells")
        .arg(&file)
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&file);
    (
        out.status.success(),
        serde_json::from_slice(&out.stdout).unwrap_or_default(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// One file per code and process: the tests run side by side.
fn rand_id(code: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    (code, std::process::id()).hash(&mut h);
    h.finish()
}

#[test]
fn a_cell_gives_its_plans_or_its_error() {
    let (ok, out, err) = cells("show(table(\"a\").limit(3))\n");
    assert!(ok, "{err}");
    assert_eq!(out["error"], serde_json::Value::Null);
    let steps = serde_json::json!([{ "limit": 3 }]);
    assert_eq!(out["outputs"][0]["plan"]["steps"], steps);

    let (ok, out, _) = cells("\nboom\n");
    assert!(ok, "an error of the code is an answer");
    assert_eq!(out["error"]["line"], 2);
}

#[test]
fn a_memory_bomb_stops_the_sandbox_only() {
    let bomb = "s = \"x\" * 1000000\nt = \"\".join([s] * 8000000)\n";
    let (ok, _, err) = cells(bomb);
    assert!(!ok);
    assert!(err.contains("memory limit"), "{err}");
}
