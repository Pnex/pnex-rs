//! The names two repositories share (code-map.md D1371): API routes, container
//! images, topics, tables and environment variables, each with the side that
//! provides it and the side that uses it. The text says it, so a file needs no
//! grammar. A name built by the code at run time gives no row.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use super::code::Symbol;
use super::secrets::pattern;

const NAME_MAX: usize = 300;
const WRITTEN_MAX: usize = 200;
/// How far back the symbol around a line is looked for.
const SYMBOLS_BACK: usize = 1_000;
/// How far an attribute may be from the function it describes.
const ATTRIBUTE_LINES: usize = 60;

/// Variables every machine has: they link nothing.
const SYSTEM: [&str; 7] = ["HOME", "LANG", "PATH", "PWD", "SHELL", "TMPDIR", "USER"];

const PROVIDES: &str = "provides";
const USES: &str = "uses";

#[derive(Debug, PartialEq)]
pub(crate) struct SharedName {
    pub kind: &'static str,
    pub role: &'static str,
    /// The same text on both sides: `/orders/{}`, `shop/api`.
    pub name: String,
    /// What the file says there, with the verb or the host.
    pub written: String,
    pub in_symbol: Option<String>,
    pub line: usize,
}

/// What a file is, for the rules that read it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum File {
    /// A language with a grammar.
    Code,
    /// YAML or JSON.
    Data,
    Docker,
    Env,
    Sql,
    /// A script, or a file of build commands.
    Shell,
}

use File::{Code, Data, Docker, Env, Shell, Sql};

fn file_of(path: &str, language: Option<&str>) -> Option<File> {
    if language.is_some() {
        return Some(Code);
    }
    let name = path.rsplit('/').next()?.to_ascii_lowercase();
    if name.starts_with("dockerfile") || name.starts_with("containerfile") {
        return Some(Docker);
    }
    if name == ".env" || name.starts_with(".env.") {
        return Some(Env);
    }
    if name == "makefile" || name == "justfile" {
        return Some(Shell);
    }
    Some(match name.rsplit_once('.')?.1 {
        "dockerfile" => Docker,
        "env" => Env,
        "yaml" | "yml" | "json" => Data,
        "sql" => Sql,
        "sh" | "bash" | "zsh" | "mk" => Shell,
        // A document gives examples, not facts.
        _ => return None,
    })
}

struct Rule {
    kind: &'static str,
    role: &'static str,
    files: &'static [File],
    /// Its group `name` is the name.
    says: Regex,
}

/// A path, after an optional host or the variable that holds it.
const URL: &str = r#"(?:https?://[^/"'`\s]+|\$?\{[^}"'`\s]*\})?(?P<name>/[^"'`\s]*)"#;
const TABLE: &str = r#"["`]?(?P<name>[A-Za-z_][\w.]*)["`]?"#;

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    let rule = |kind, role, files, says: &str| Rule {
        kind,
        role,
        files,
        says: pattern(&says.replace("<URL>", URL).replace("<TABLE>", TABLE)),
    };
    vec![
        rule(
            "env",
            USES,
            &[Code],
            r#"(?:\benv::var(?:_os)?|\b(?:option_)?env!|\bgetenv|\benviron\.get|\bENV\.fetch|\bGetenv|\bLookupEnv|\bGetEnvironmentVariable)\s*\(\s*["'](?P<name>\w+)["']"#,
        ),
        rule(
            "env",
            USES,
            &[Code],
            r#"\b(?:environ|process\.env|import\.meta\.env|ENV)\[\s*["'](?P<name>\w+)["']\s*\]"#,
        ),
        rule(
            "env",
            USES,
            &[Code],
            r"\b(?:process\.env|import\.meta\.env)\.(?P<name>\w+)",
        ),
        rule(
            "env",
            PROVIDES,
            &[Docker],
            r"(?m)^[ \t]*(?:ENV|ARG)[ \t]+(?P<name>\w+)",
        ),
        rule(
            "env",
            PROVIDES,
            &[Env],
            r"(?m)^[ \t]*(?:export[ \t]+)?(?P<name>[A-Z][A-Z0-9_]*)=",
        ),
        // Kubernetes, then a list, then a mapping.
        rule(
            "env",
            PROVIDES,
            &[Data],
            r#"(?m)^[ \t]*-[ \t]*name:[ \t]*["']?(?P<name>[A-Z][A-Z0-9_]*)["']?[ \t]*\r?\n[ \t]*value(?:From)?:"#,
        ),
        rule(
            "env",
            PROVIDES,
            &[Data],
            r#"(?m)^[ \t]*-[ \t]*["']?(?P<name>[A-Z][A-Z0-9_]*)="#,
        ),
        rule(
            "env",
            PROVIDES,
            &[Data],
            r#"(?m)^[ \t]+["']?(?P<name>[A-Z][A-Z0-9]*_[A-Z0-9_]+)["']?:(?:[ \t]|$)"#,
        ),
        rule(
            "image",
            USES,
            &[Docker],
            r"(?mi)^[ \t]*FROM[ \t]+(?:--\S+[ \t]+)*(?P<name>\S+)",
        ),
        rule(
            "image",
            USES,
            &[Data],
            r#"(?m)(?:^[ \t]*(?:-[ \t]*)?|[{,][ \t]*)["']?image["']?:[ \t]*["']?(?P<name>[^\s"'#,]+)"#,
        ),
        // Helm: the registry tells an image from a repository of code.
        rule(
            "image",
            USES,
            &[Data],
            r#"(?m)^[ \t]*repository:[ \t]*["']?(?P<name>[\w-]+\.[\w.-]+(?::\d+)?/[^\s"'#]+)"#,
        ),
        rule(
            "image",
            PROVIDES,
            &[Shell, Data],
            r#"\bbuild\b(?:[^\n\\]|\\\r?\n|\\)*?\s(?:-t|--tag)[ =]["']?(?P<name>[^\s"']+)"#,
        ),
        rule(
            "image",
            PROVIDES,
            &[Data],
            r#"(?m)^[ \t]*(?:tags|images):[ \t]*(?:[|>]-?[ \t]*\r?\n[ \t]*)?["']?(?P<name>[^\s"'\[,]+/[^\s"',]+)"#,
        ),
        // A path of an OpenAPI document; the caller checks that it is one.
        rule(
            "route",
            PROVIDES,
            &[Data],
            r#"(?m)^[ \t]*["']?(?P<name>/[^\s"':]*)["']?:[ \t]*(?:\{|\r?$)"#,
        ),
        rule(
            "route",
            PROVIDES,
            &[Code],
            r#"@\w+(?:\.\w+)*\.(?:get|post|put|patch|delete|route|websocket)\(\s*["'](?P<name>/[^"']*)["']"#,
        ),
        rule(
            "route",
            PROVIDES,
            &[Code],
            r#"@(?:Get|Post|Put|Patch|Delete|Request)Mapping\(\s*(?:(?:value|path)\s*=\s*)?\{?\s*"(?P<name>/[^"]*)""#,
        ),
        rule(
            "route",
            PROVIDES,
            &[Code],
            r#"(?i)\b(?:app|router|server|mux|route)(?:\.|::|->)(?:get|post|put|patch|delete|all)\(\s*["'`](?P<name>/[^"'`]*)["'`]\s*,"#,
        ),
        rule(
            "route",
            PROVIDES,
            &[Code],
            r#"(?:\.route|\bHandle(?:Func)?)\(\s*"(?:[A-Z]+ )?(?P<name>/[^"]*)"\s*,"#,
        ),
        rule(
            "route",
            PROVIDES,
            &[Code],
            r#"\butoipa::path\s*\([^)]*?\bpath\s*=\s*"(?P<name>/[^"]*)""#,
        ),
        // A call that takes a URL, with the verb before it or not.
        rule(
            "route",
            USES,
            &[Code],
            r#"(?:\bfetch|\baxios|\burlopen|\brequest|[.:>](?:get|post|put|patch|delete|head))\(\s*(?:["'][A-Z]+["']\s*,\s*|(?:\w+::)*[A-Z]+\s*,\s*)?(?:[\w.$]+\s*\+\s*)?&?(?:format!\(\s*)?[fbru]?["'`]<URL>["'`]"#,
        ),
        // Any text that starts as an API does: calls go through helpers.
        rule("route", USES, &[Code], r#"["'`]<URL>["'`]"#),
        rule(
            "route",
            USES,
            &[Shell],
            r#"\bcurl\b(?:[^\n\\]|\\\r?\n|\\)*?(?:https?://[^/\s"']+|\$\{?\w+\}?)(?P<name>/[^\s"'\\]*)"#,
        ),
        rule(
            "topic",
            PROVIDES,
            &[Code],
            r#"(?:[.>:](?:publish|produce)|\bFutureRecord::to|\bProducerRecord(?:<[^>\n]*>)?|\b(?:producer|kafkaTemplate)\.send(?:_and_wait)?)\(\s*(?:\{\s*topic:\s*)?&?(?:format!\(\s*)?[fbru]?["'`](?P<name>[^"'`\s]+)["'`]"#,
        ),
        rule(
            "topic",
            USES,
            &[Code],
            r#"(?:[.>:]p?subscribe|\bKafkaConsumer)\(\s*(?:\{\s*topics?:\s*)?&?\[?\s*&?(?:format!\(\s*)?[fbru]?["'`](?P<name>[^"'`\s]+)["'`]"#,
        ),
        rule(
            "topic",
            USES,
            &[Code],
            r#"@KafkaListener\([^)]*?\btopics\s*=\s*\{?\s*"(?P<name>[^"\s]+)""#,
        ),
        rule(
            "table",
            PROVIDES,
            &[Code, Sql],
            r"(?i)\bCREATE\s+TABLE\s+(?:IF\s+NOT\s+EXISTS\s+)?<TABLE>",
        ),
        rule(
            "table",
            USES,
            &[Sql],
            r"(?i)\b(?:FROM|JOIN|INSERT\s+INTO|UPDATE)\s+<TABLE>",
        ),
        // In a program, SQL is told from a sentence by its capitals.
        rule(
            "table",
            USES,
            &[Code],
            r"\b(?:FROM|JOIN|INSERT\s+INTO)\s+<TABLE>",
        ),
        rule("table", USES, &[Code], r"\bUPDATE\s+<TABLE>\s+SET\b"),
    ]
});

static OPENAPI: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#"(?m)^[ \t]*\{?[ \t]*["']?(?:openapi|swagger)["']?:[ \t]*["']?\d"#));
static DEFAULT: LazyLock<Regex> = LazyLock::new(|| pattern(r"\$\{\w+:-([^}]*)\}"));
static IMAGE: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[a-z0-9][a-z0-9._:/-]*$"));
static STAGE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?mi)^[ \t]*FROM[ \t][^\n]*[ \t]AS[ \t]+(\S+)"));

/// The variable parts of a path become `{}`: each side names them its own way.
fn template(path: &str) -> String {
    let variable = |s: &str| s.contains(['{', '<', '$', '*']) || s == "+" || s.starts_with(':');
    path.split('/')
        .map(|s| if variable(s) { "{}" } else { s })
        .collect::<Vec<_>>()
        .join("/")
}

/// A route without its query; None when nothing in it is a name.
fn route(said: &str, goes_on: bool) -> Option<String> {
    // A `?` or `#` inside `{…}` belongs to the variable.
    let mut depth = 0;
    let end = said.find(|c| {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        depth == 0 && matches!(c, '?' | '#')
    });
    let mut path = template(&said[..end.unwrap_or(said.len())]);
    match goes_on && path.ends_with('/') {
        true => path.push_str("{}"),
        false => path.truncate(path.trim_end_matches('/').len()),
    }
    is_named(&path).then_some(path)
}

/// Whether something is left beside the variable parts and the root of an API.
fn is_named(template: &str) -> bool {
    template
        .split('/')
        .any(|s| !is_root(s) && s.contains(|c: char| c.is_alphabetic()))
}

/// An image without its version: one side builds it, the other pins it.
fn image(said: &str) -> Option<String> {
    let said = DEFAULT.replace_all(said, "$1");
    let said = said.split('@').next()?;
    // The version may hold a variable, the name may not.
    let name = match said.rfind('/').unwrap_or(0) {
        at if said[at..].contains(':') => &said[..at + said[at..].find(':')?],
        _ => said,
    };
    let name = name.strip_prefix("docker.io/").unwrap_or(name);
    let name = name.strip_prefix("library/").unwrap_or(name);
    (IMAGE.is_match(name) && name != "scratch").then(|| name.to_string())
}

fn table(said: &str) -> Option<String> {
    const WORDS: [&str; 8] = [
        "if", "lateral", "only", "select", "set", "the", "unnest", "values",
    ];
    let name = said.trim_end_matches('.').to_ascii_lowercase();
    let name = name.strip_prefix("public.").unwrap_or(&name);
    (!WORDS.contains(&name)).then(|| name.to_string())
}

/// Text nobody runs.
fn is_comment(line: &str) -> bool {
    let line = line.trim_start();
    ["//", "/*", "* ", "--", "<!--"]
        .iter()
        .any(|s| line.starts_with(s))
        || (line.starts_with('#') && !line.starts_with("#["))
}

/// A part every API has: `api`, `v1`.
fn is_root(part: &str) -> bool {
    let version = part.strip_prefix('v');
    part == "api" || version.is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// Whether a text alone, outside a call, is a route.
fn is_api(path: &str) -> bool {
    path.split('/').nth(1).is_some_and(is_root)
}

/// The names a file gives to other repositories, or takes from them, in its order.
pub(crate) fn shared_names(
    path: &str,
    language: Option<&str>,
    src: &str,
    symbols: &[Symbol],
) -> Vec<SharedName> {
    let Some(file) = file_of(path, language) else {
        return Vec::new();
    };
    let openapi = file == Data && OPENAPI.is_match(src);
    let stages: HashSet<&str> = match file {
        Docker => STAGE
            .captures_iter(src)
            .map(|c| c.get(1).expect("a group").as_str())
            .collect(),
        _ => HashSet::new(),
    };
    // One place is one name: the first rule that reads it says what it is.
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for rule in RULES.iter().filter(|r| r.files.contains(&file)) {
        for c in rule.says.captures_iter(src) {
            let (all, said) = (c.get(0).expect("a match"), &c["name"]);
            let at = c.name("name").expect("a group").start();
            let begin = src[..at].rfind('\n').map_or(0, |n| n + 1);
            if said.len() > NAME_MAX || is_comment(&src[begin..at]) {
                continue;
            }
            let name = match rule.kind {
                "route" if file == Data && !openapi => None,
                "route" => {
                    let alone = all.as_str().starts_with(['"', '\'', '`']);
                    let next = src[all.end()..].trim_start();
                    route(said, next.starts_with('+')).filter(|n| !alone || is_api(n))
                }
                "image" if stages.contains(said) => None,
                "image" => image(said),
                "topic" => Some(template(said)).filter(|n| is_named(n)),
                "table" => table(said),
                "env" if SYSTEM.contains(&said) => None,
                _ => Some(said.to_string()),
            };
            if let Some(name) = name.filter(|_| seen.insert((rule.kind, at))) {
                found.push((at, rule, name, all.as_str()));
            }
        }
    }
    found.sort_by_key(|(at, ..)| *at);
    let (mut line, mut from) = (1, 0);
    found
        .into_iter()
        .map(|(at, rule, name, written)| {
            line += src[from..at].matches('\n').count();
            from = at;
            let before = symbols.partition_point(|s| s.line <= line);
            let within = symbols[..before]
                .iter()
                .rev()
                .take(SYMBOLS_BACK)
                .find(|s| s.end_line >= line);
            // An attribute stands above its function, outside of it.
            let above = written.starts_with('@') || written.starts_with("utoipa");
            let held = within.is_some_and(|s| matches!(s.kind.as_str(), "function" | "method"));
            let next = symbols[before..]
                .first()
                .filter(|s| above && !held && s.line - line <= ATTRIBUTE_LINES);
            let written = written.split_whitespace().collect::<Vec<_>>().join(" ");
            SharedName {
                kind: rule.kind,
                role: rule.role,
                name,
                written: written.chars().take(WRITTEN_MAX).collect(),
                in_symbol: next.or(within).map(Symbol::full),
                line,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::code::tests::read;
    use super::*;

    fn said(path: &str, language: Option<&str>, src: &str) -> Vec<String> {
        shared_names(path, language, src, &[])
            .into_iter()
            .map(|n| format!("{} {} {} {}", n.line, n.role, n.kind, n.name))
            .collect()
    }

    /// Each way to write a name, and what both sides end up with.
    #[test]
    fn a_name_is_the_same_on_both_sides() {
        for (path, language, src, want) in [
            // Routes a server gives.
            (
                "a.py",
                Some("python"),
                "@app.get('/orders/{order_id}')",
                "1 provides route /orders/{}",
            ),
            (
                "a.js",
                Some("javascript"),
                "router.post('/orders/:id/', pay)",
                "1 provides route /orders/{}",
            ),
            (
                "a.rs",
                Some("rust"),
                "#[utoipa::path(\n  get,\n  path = \"/api/v1/orders/{id}\")]",
                "3 provides route /api/v1/orders/{}",
            ),
            (
                "a.rs",
                Some("rust"),
                "r.route(\"/orders\", get(list))",
                "1 provides route /orders",
            ),
            (
                "a.go",
                Some("go"),
                "mux.HandleFunc(\"GET /orders/{id}\", one)",
                "1 provides route /orders/{}",
            ),
            (
                "A.java",
                Some("java"),
                "@GetMapping(\"/orders/{id}\")",
                "1 provides route /orders/{}",
            ),
            (
                "api.yaml",
                None,
                "openapi: 3.1.0\npaths:\n  /orders/{id}:\n    get: {}",
                "3 provides route /orders/{}",
            ),
            // Routes a client takes.
            (
                "a.js",
                Some("javascript"),
                "fetch(`${BASE}/orders/${id}?full=1`)",
                "1 uses route /orders/{}",
            ),
            (
                "a.js",
                Some("javascript"),
                "axios.get(base + '/orders/' + id)",
                "1 uses route /orders/{}",
            ),
            (
                "a.py",
                Some("python"),
                "requests.get(f\"https://shop.example/orders/{id}\")",
                "1 uses route /orders/{}",
            ),
            (
                "a.rs",
                Some("rust"),
                "client::request(\n  Method::GET,\n  &format!(\"/api/v1/orders/{id}\"))",
                "3 uses route /api/v1/orders/{}",
            ),
            (
                "a.py",
                Some("python"),
                "listed(org, \"/api/v1/orders\")",
                "1 uses route /api/v1/orders",
            ),
            (
                "a.sh",
                None,
                "curl -s \\\n  \"$HOST/orders/7\"",
                "2 uses route /orders/7",
            ),
            // Images.
            (
                "Dockerfile",
                None,
                "FROM --platform=x docker.io/shop/base:1.2 AS build\nFROM build\nFROM scratch",
                "1 uses image shop/base",
            ),
            (
                "compose.yaml",
                None,
                "    image: ${REG:-docker.io/shop}/api:${TAG:?run it}",
                "1 uses image shop/api",
            ),
            (
                "pod.yaml",
                None,
                "  - { name: api, image: \"shop/api:1\", command: [run] }",
                "1 uses image shop/api",
            ),
            (
                "values.yaml",
                None,
                "  repository: ghcr.io/shop/api",
                "1 uses image ghcr.io/shop/api",
            ),
            (
                "build.sh",
                None,
                "docker build -q \\\n  -t shop/api:dev .",
                "2 provides image shop/api",
            ),
            (
                "ci.yml",
                None,
                "   tags: |\n     ghcr.io/shop/api:${{ github.sha }}",
                "2 provides image ghcr.io/shop/api",
            ),
            // Environment.
            (
                "a.rs",
                Some("rust"),
                "std::env::var(\"SHOP_URL\")",
                "1 uses env SHOP_URL",
            ),
            (
                "a.ts",
                Some("typescript"),
                "process.env.SHOP_URL",
                "1 uses env SHOP_URL",
            ),
            (
                "a.py",
                Some("python"),
                "os.environ[\"SHOP_URL\"]",
                "1 uses env SHOP_URL",
            ),
            (
                ".env.example",
                None,
                "SHOP_URL=x",
                "1 provides env SHOP_URL",
            ),
            (
                "pod.yaml",
                None,
                "  - name: SHOP_URL\n    value: x",
                "1 provides env SHOP_URL",
            ),
            (
                "compose.yaml",
                None,
                "    SHOP_URL: x",
                "1 provides env SHOP_URL",
            ),
            // Topics.
            (
                "a.js",
                Some("javascript"),
                "producer.send({ topic: 'orders.paid' })",
                "1 provides topic orders.paid",
            ),
            (
                "a.py",
                Some("python"),
                "client.subscribe(\"shop/+/paid\")",
                "1 uses topic shop/{}/paid",
            ),
            // Tables.
            (
                "1.sql",
                None,
                "create table if not exists public.Orders (id int)",
                "1 provides table orders",
            ),
            (
                "a.py",
                Some("python"),
                "q = \"SELECT * FROM orders WHERE id = 1\"",
                "1 uses table orders",
            ),
        ] {
            assert_eq!(said(path, language, src), [want], "{src}");
        }
    }

    /// A wrong name is worse than a missing one (D1370).
    #[test]
    fn what_is_not_a_shared_name_gives_no_row() {
        for (path, language, src) in [
            ("a.js", Some("javascript"), "// fetch('/orders')"),
            ("a.js", Some("javascript"), "open('/tmp/file')"),
            ("a.js", Some("javascript"), "fetch(`${BASE}/${id}`)"),
            ("a.js", Some("javascript"), "stream.subscribe((x) => x)"),
            ("a.js", Some("javascript"), "bus.publish(`${TOPIC}`, 1)"),
            ("a.js", Some("javascript"), "const ROOT = '/api/v1'"),
            ("a.js", Some("javascript"), "fetch(`${BASE}/api/v1${path}`)"),
            ("a.js", Some("javascript"), "process.env.HOME"),
            ("a.py", Some("python"), "from orders import pay"),
            ("a.rs", Some("rust"), "let s = \"UPDATE the orders\";"),
            ("README.md", None, "curl http://shop.example/orders"),
            ("compose.yaml", None, "    image: ${IMAGE}"),
            ("compose.yaml", None, "  /orders:\n"),
            ("ci.yml", None, "    tags: [\"v*\"]"),
            ("ci.yml", None, "    repository: shop/api"),
        ] {
            assert_eq!(said(path, language, src), Vec::<String>::new(), "{src}");
        }
    }

    #[test]
    fn a_name_says_the_symbol_around_it() {
        let src = "fn one() {}\nfn two() {\n    get(\"/api/orders\");\n}\n";
        let names = shared_names("a.rs", Some("rust"), src, &read("a.rs", src).symbols);
        assert_eq!(names[0].in_symbol.as_deref(), Some("two"), "{names:?}");
        let src = "class A:\n    @app.get('/orders')\n    def list(self):\n        pass\n";
        let names = shared_names("a.py", Some("python"), src, &read("a.py", src).symbols);
        assert_eq!(names[0].in_symbol.as_deref(), Some("A.list"), "{names:?}");
    }
}
