//! Anyone may register and paste a rule: a hostile one is refused or read in bounded time,
//! on the small stack of a server thread. It never takes the process down.

use std::time::{Duration, Instant};

use pnex_core::detection::wrap;
use pnex_detect::Rule;

/// Reads a rule as the server does, on a thread of 2 MB.
fn read(name: &str, detection: &str) {
    let sigma = format!("title: T\nlogsource: {{ product: windows }}\ndetection:\n{detection}");
    // As a manifest too: what wraps a rule alone must not be the only thing that holds.
    let inside: String = sigma.lines().map(|l| format!("    {l}\n")).collect();
    let manifest = format!(
        "apiVersion: pnex.io/v1\nkind: DetectionRule\nmetadata: {{ name: t }}\nspec:\n  rule: |\n{inside}"
    );
    let began = Instant::now();
    let done = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            let alone = wrap(&sigma).is_some();
            (alone, Rule::read(&manifest).is_ok())
        })
        .unwrap()
        .join();
    let took = began.elapsed();
    println!("{name}: {done:?} in {took:?}");
    assert!(done.is_ok(), "{name} panicked");
    assert!(took < Duration::from_secs(10), "{name} took {took:?}");
}

#[test]
fn a_hostile_rule_never_takes_the_process_down() {
    const DEEP: usize = 100_000;
    let nested = |open: &str, close: &str| (open.repeat(DEEP), close.repeat(DEEP));
    let (open, close) = nested("(", ")");
    read(
        "parentheses",
        &format!("  s: {{ A: 1 }}\n  condition: {open}s{close}\n"),
    );
    let not = "not ".repeat(DEEP);
    read("not", &format!("  s: {{ A: 1 }}\n  condition: {not}s\n"));
    let and = " and s".repeat(60_000);
    read("and", &format!("  s: {{ A: 1 }}\n  condition: s{and}\n"));
    let (open, close) = nested("[", "]");
    read("lists", &format!("  s: {open}{close}\n  condition: s\n"));
    let (open, close) = nested("{a: ", "}");
    read("maps", &format!("  s: {open}1{close}\n  condition: s\n"));
    let mut bomb = String::from("  a0: &a0 [x, x, x, x, x, x, x, x, x, x]\n");
    for i in 1..12 {
        let ten = vec![format!("*a{}", i - 1); 10].join(", ");
        bomb += &format!("  a{i}: &a{i} [{ten}]\n");
    }
    read("aliases", &format!("{bomb}  condition: a11\n"));
    let dashes = "-a ".repeat(40);
    read(
        "windash",
        &format!("  s:\n    A|windash|contains: '{dashes}'\n  condition: s\n"),
    );
    let many: String = (0..25_000).map(|i| format!("      - v{i}\n")).collect();
    read(
        "values",
        &format!("  s:\n    A|base64offset|contains:\n{many}  condition: s\n"),
    );
    let names: String = (0..10_000)
        .map(|i| format!("  s{i}: {{ A: {i} }}\n"))
        .collect();
    read("names", &format!("{names}  condition: 1 of s*\n"));
}
