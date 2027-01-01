//! Cross-check: every literal error code the backend answers must be registered in `pnex_core::err_codes::ALL`
//! (or belong to the GENERIC allowlist below — legacy sites still awaiting
//! their specific code). This guarantees the frontend can resolve
//! `err-<kebab>` for any server error the UI may display, with verbatim
//! fallback otherwise (i18n effort — see `crates/pnex-core/src/err_codes.rs`).

use std::path::PathBuf;

/// Existing dynamic-detail codes (message embeds the actual runtime/engine
/// error) — verbatim display is the contract until they are re-coined with
/// structured args. Do not grow this list with new sites: coin a specific
/// code instead.
const DYNAMIC_ALLOWED: &[&str] = &[
    // "flow_runtime" — pruned: flows/functions now coin flow-runtime (args.detail).
    "upstream", // oauth2.rs — embeds the IdP error
    // "last_version" — pruned: media.rs 409 now coins media-last-version.
    // "render" — pruned: notify templates now coin notify-template-render.
    // Read by the flow runtime only: the worker lost its orgs, the device is not there.
    "fenced",
    "offline",
    "coolprop-error", // thermo.rs, fluid_mixtures.rs: embeds the CoolProp error
];

#[test]
fn error_detail_codes_are_registered() {
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    // The call and its code are often on different lines: read over the whole file.
    let site = regex::Regex::new(
        r#"(?:ErrorDetail::new\(|(?:coded_error|\brefused)\(\s*(?:\w+::)*StatusCode::[A-Z_]+,|\brefused\()\s*"([^"]+)"|"code":\s*"([a-z0-9-]+)""#,
    )
    .unwrap();
    let mut violations: Vec<String> = Vec::new();
    let mut sites = 0;
    for path in rust_files(&src) {
        let text = strip_comments(&std::fs::read_to_string(&path).unwrap_or_default());
        // Test modules close their file.
        let text = text.split("#[cfg(test)]\nmod ").next().unwrap_or_default();
        for found in site.captures_iter(text) {
            sites += 1;
            let code = found.get(1).or(found.get(2)).expect("one of two").as_str();
            if !DYNAMIC_ALLOWED.contains(&code) && !pnex_core::err_codes::exists(code) {
                violations.push(format!("{} → \"{code}\"", path.display()));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "Unregistered error codes (add the const to pnex_core::err_codes::ALL and the \
         err-<kebab> key to BOTH locales/*.ftl):\n{}",
        violations.join("\n")
    );
    assert!(sites > 5, "sterile sweep: only {sites} codes read");
}

/// The studio shows these tokens as `err-<kebab>` (D934): one without a text is shown raw.
#[test]
fn every_token_of_a_pipeline_document_has_a_text() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let read = |p: &str| std::fs::read_to_string(root.join(p)).expect("a source file");
    let bad = regex::Regex::new(r#"\bbad\([^;]*?,\s*(?:&format!\(\s*)?"([a-z_]+)[":]"#).unwrap();
    let doc = read("pnex-core/src/pipeline/doc.rs");
    let doc = doc.split("#[cfg(test)]\nmod ").next().unwrap_or_default();
    let mut tokens: std::collections::BTreeSet<&str> = bad
        .captures_iter(doc)
        .map(|c| c.get(1).unwrap().as_str())
        .collect();
    assert!(tokens.len() > 15, "sterile sweep: only {tokens:?} read");
    // Said by `services/pipelines.rs` and `pipeline_engine/replay.rs`.
    tokens.extend(["yaml", "cycle", "timeout", "rows", "column", "row"]);
    for locale in ["fr-FR", "en-US"] {
        let ftl = read(&format!("pnex-frontend/locales/{locale}.ftl"));
        let missing: Vec<_> = tokens
            .iter()
            .filter(|t| !ftl.contains(&format!("\nerr-{} =", t.replace('_', "-"))))
            .collect();
        assert!(
            missing.is_empty(),
            "no err-<token> text in {locale}: {missing:?}"
        );
    }
}

/// Std-only recursive walker (no walkdir dependency).
fn rust_files(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }
    out
}

fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        if let Some(idx) = line.find("//") {
            out.push_str(&line[..idx]);
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}
