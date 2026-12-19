//! Secrets written in a source, hidden before a row holds them (code-map.md
//! §4, requirement 13). A net with holes, not a proof: a repository with a
//! secret must still change it.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::{Captures, Regex};

const MASK: &str = "***";

/// ASCII words: the engine is many times slower on the Unicode ones, as soon as
/// a file holds an accent.
pub(crate) fn pattern(s: &str) -> Regex {
    let s = s
        .replace(r"\b", r"(?-u:\b)")
        .replace(r"[\w", "[0-9A-Za-z_")
        .replace(r"\w", "[0-9A-Za-z_]");
    Regex::new(&s).expect("a valid pattern")
}

/// Values known by their shape, wherever they are.
static SHAPES: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"\b(?:gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{30,}|glpat-[A-Za-z0-9_.-]{20,}",
        r"|(?:AKIA|ASIA)[A-Z0-9]{16}|xox[abeprs]-[A-Za-z0-9-]{10,}|AIza[A-Za-z0-9_-]{35}",
        r"|sk-[A-Za-z0-9_-]{20,}|[rs]k_live_[A-Za-z0-9]{20,}|npm_[A-Za-z0-9]{36}",
        r"|eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}",
        r"|pnex_sk_[A-Za-z0-9_-]{16,}|[rs]k_test_[A-Za-z0-9]{20,}|whsec_[A-Za-z0-9+/=]{20,}",
        r"|SG\.[A-Za-z0-9_-]{16,}\.[A-Za-z0-9_-]{16,}|hf_[A-Za-z0-9]{30,}|pypi-[A-Za-z0-9_-]{40,}",
        r"|GOCSPX-[A-Za-z0-9_-]{20,}|glrt-[A-Za-z0-9_-]{20,}",
        r"|hooks\.slack\.com/services/[A-Za-z0-9/]{20,})",
    ))
});

/// Up to its end, or to what a key cannot hold: code may only name one.
static PRIVATE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"(-----BEGIN [A-Z ]*PRIVATE KEY(?: BLOCK)?-----)",
        r#"([A-Za-z0-9+/=\\\s:,"'-]*?)"#,
        r#"(-----END [A-Z ]*PRIVATE KEY|[^A-Za-z0-9+/=\\\s:,"'-]|\z)"#,
    ))
});

/// What a name that holds a secret contains.
const NAMES: &str = r"(?:password|passwd|passphrase|[_-]pass\b|\bpwd|_pwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|account[_-]?key|credentials?)[a-z0-9_-]*";

/// A name, `=`, and a value in quotes; a type may stand between the two.
const ASSIGNED: &str = concat!(
    r#"["']?\]?\s*"#,
    r"(?:(?::=|=>|[:=])\s*|[\[:a-z&*][\w&'<>\[\]:.*?| ]{0,60}=\s*)",
    r"(?:\w*String::\w+\(\s*)?[a-z@$]{0,2}#?",
);
const SETTERS: &str = r"\b(?:define|env|getenv|setenv|putenv|get|set|header|set_header)";

/// Whether a name is there at all: most files have none.
static NAMED: LazyLock<Regex> = LazyLock::new(|| pattern(&format!("(?i){NAMES}")));

/// Each gives what stays before, the value, and what stays after.
static VALUES: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        pattern(r#"(://[^\s:/@"'<>{}$]*:)([^\s:/@"'<>{}$]{3,})(@)"#),
        pattern(r#"(://)([^\s:/@"'<>{}$]{16,})(@)"#),
        pattern(r"(?i)(\b(?:bearer|basic)\s+)([a-z0-9._~+/=-]{16,})()"),
    ]
});

/// The same, next to a name.
static NAMED_VALUES: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    let mut all = vec![
        // A connection string, the parameters of an address.
        pattern(&format!(
            r#"(?i)([;?&]\s*{NAMES}\s*=\s*)([^;&\s"'`{{}}$<>()]{{3,}})()"#
        )),
        pattern(&format!(r"(?i)(<[^<>/]*{NAMES}>)([^<>\s]{{6,}})(</)")),
    ];
    for q in ['"', '\'', '`'] {
        // `{{name}}` and `${NAME}` say where the value is, not what it is.
        let value = format!(r"{q})((?:[^{q}\s{{$][^{q}\s]|[{{$][^{q}\s{{])[^{q}\s]{{6,}})({q})");
        all.push(pattern(&format!("(?i)({NAMES}{ASSIGNED}{value}")));
        all.push(pattern(&format!(
            r#"(?i)({SETTERS}\s*\(\s*["'][\w.-]*{NAMES}["']\s*,\s*{value}"#
        )));
        all.push(pattern(&format!(
            r"(?i)(\.(?:password|secret|api_?key)\w*\(\s*{value}"
        )));
    }
    all
});

/// A file of settings writes its values without quotes.
static BARE: LazyLock<[Regex; 2]> = LazyLock::new(|| {
    let value = r#"([^\s"'`$<>{}(),;][^\s"'`<>{}]{7,})(\s*$|\s+#.*$)"#;
    [
        pattern(&format!(
            r#"(?im)({NAMES}["']?\s*(?::=|=>|[:=])\s*){value}"#
        )),
        pattern(&format!(r"(?im)(^\s*(?:env|arg)\s+\w*{NAMES}\s+){value}")),
    ]
});

/// `text` without its secrets, and how many were hidden. Line breaks stay.
/// `code`: a value has quotes, and a bare word is a name.
pub(crate) fn masked(text: &str, code: bool) -> (Cow<'_, str>, usize) {
    let mut hidden = 0;
    let mut out = Cow::Borrowed(text);
    let mut hide = |p: &Regex, kept: bool| {
        let next = p.replace_all(&out, |c: &Captures<'_>| {
            // Hidden by a rule before this one.
            if kept && &c[2] == MASK {
                return c[0].to_string();
            }
            hidden += 1;
            match kept {
                false => MASK.to_string(),
                true => format!("{}{MASK}{}{}", &c[1], breaks(&c[2]), &c[3]),
            }
        });
        if let Cow::Owned(next) = next {
            out = Cow::Owned(next);
        }
    };
    hide(&PRIVATE_KEY, true);
    hide(&SHAPES, false);
    VALUES.iter().for_each(|p| hide(p, true));
    if NAMED.is_match(text) {
        NAMED_VALUES.iter().for_each(|p| hide(p, true));
        if !code {
            BARE.iter().for_each(|p| hide(p, true));
        }
    }
    (out, hidden)
}

fn breaks(s: &str) -> String {
    s.chars().filter(|c| *c == '\n').collect()
}

#[cfg(test)]
mod tests {
    use super::masked;

    #[test]
    fn a_secret_is_hidden_and_its_lines_stay() {
        let key =
            "a\n-----BEGIN RSA PRIVATE KEY-----\nMIIabc\ndef\n-----END RSA PRIVATE KEY-----\nb";
        let (out, n) = masked(key, true);
        assert_eq!((n, out.lines().count()), (1, key.lines().count()));
        assert!(!out.contains("MIIabc"), "{out}");
        for (src, code, secret) in [
            (
                "let t = \"ghp_0123456789abcdefghijABCDEFGHIJ012345\";",
                true,
                "ghp_",
            ),
            ("url = postgres://app:hunter22@db/x", true, "hunter22"),
            ("const API_KEY = 'q8w7e6r5t4';", true, "q8w7"),
            ("const TOKEN: &'static str = \"q8w7e6r5t4\";", true, "q8w7"),
            ("const token string = \"q8w7e6r5t4\"", true, "q8w7"),
            ("char api_key[] = \"q8w7e6r5t4\";", true, "q8w7"),
            ("secret: bytes = b\"q8w7e6r5t4\"", true, "q8w7"),
            ("{\"password\": \"correct-horse\"}", false, "correct"),
            ("$config['password'] = 'q8w7e6r5t4';", true, "q8w7"),
            ("os.environ[\"API_KEY\"] = \"q8w7e6r5t4\"", true, "q8w7"),
            ("define('DB_PASSWORD', 'q8w7e6r5t4');", true, "q8w7"),
            ("os.getenv(\"TOKEN\", \"q8w7e6r5t4\")", true, "q8w7"),
            ("c(\"Server=db;Password=q8w7e6;Pooling=1\")", true, "q8w7"),
            ("jdbc:x://db/a?user=b&password=q8w7e6", false, "q8w7"),
            (
                "h(\"Authorization\", \"Bearer q8w7e6r5t4y3u2i1\")",
                true,
                "q8w7",
            ),
            (".password(\"q8w7e6r5t4\")", true, "q8w7"),
            ("let token = String::from(\"q8w7e6r5t4\");", true, "q8w7"),
            ("password = \"abcdefgh'ijklmnop\"", true, "ijkl"),
            ("<password>q8w7e6r5t4</password>", false, "q8w7"),
            ("api-key: q8w7e6r5t4", false, "q8w7"),
            ("DB_PASS=q8w7e6r5t4 # prod", false, "q8w7"),
            ("DB_PASSWORD=q8w7$e6r5(t4", false, "q8w7"),
            ("ENV DB_PASSWORD q8w7e6r5t4", false, "q8w7"),
            ("DB_PASSWORD=correct-horse", false, "correct"),
            ("token: abcdef123456", false, "abcdef"),
        ] {
            let (out, n) = masked(src, code);
            assert!(n == 1 && !out.contains(secret), "{src}: {out}");
        }
    }

    #[test]
    fn code_that_only_names_a_secret_stays() {
        for (src, code) in [
            ("let token = read_token(&config);", true),
            ("password: Option<String>,", true),
            ("password: ${DB_PASSWORD}", false),
            ("token = \"\"", true),
            ("token: \"{{oauth_token}}\"", false),
            ("password: \"${DB_PASSWORD}\"", false),
            ("[\"password\", \"description\"]", true),
            ("this.password=password;this.token=token;", true),
            ("map.get(\"token\").unwrap_or(\"something\")", true),
            ("It uses basic authentication.", false),
            ("if token == \"abcdefghij\" {", true),
            ("fn token(a: &str) -> X { f(\"abcdefghij\") }", true),
            ("https://example.org:8080/a", true),
            ("secretName: {{ .Values.name }}", false),
        ] {
            assert_eq!(masked(src, code).1, 0, "{src}");
        }
        let named = "if s.contains(\"-----BEGIN PRIVATE KEY-----\") {\n  refuse();\n}";
        assert!(masked(named, true).0.ends_with(") {\n  refuse();\n}"));
    }
}
