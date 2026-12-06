"""Fail on `key:` attributes Dioxus silently ignores.

The rsx macro reads a key only on the FIRST root node of a template body:
an `rsx!` root, a `for`/`if`/`else` body, or a component's children. A key
on any other node (a child of an element, a second root) compiles but never
remounts anything. Wrap such a node in its own block instead:

    div { { rsx! { Child { key: "{id}", .. } } } }

Usage: python3 scripts/rsx_key_guard.py check [files...]  (default: the
frontend and recorder sources) | selftest
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
DEFAULT_DIRS = ["crates/pnex-frontend/src", "crates/pnex-recorder/src"]
RAW_STR = re.compile(r'(?:b|c)?r(#*)"')
CHAR = re.compile(r"'(\\.|[^\\'])'")
NAME = re.compile(r"[A-Za-z_]\w*(\s*::\s*[A-Za-z_]\w*)*")
OPEN, CLOSE = "([{", ")]}"


def skip_string(s, i):
    m = RAW_STR.match(s, i)
    if m and (i == 0 or not s[i - 1].isalnum()):
        return s.index('"' + m.group(1), m.end()) + 1 + len(m.group(1))
    i += 1
    while s[i] != '"':
        i += 2 if s[i] == "\\" else 1
    return i + 1


def skip_trivia(s, i, end):
    while i < end:
        if s[i].isspace():
            i += 1
        elif s.startswith("//", i):
            nl = s.find("\n", i)
            i = end if nl < 0 else nl
        elif s.startswith("/*", i):
            i = s.index("*/", i) + 2
        else:
            break
    return i


def is_string(s, i):
    return s[i] == '"' or (s[i] in "bcr" and RAW_STR.match(s, i) and (i == 0 or not s[i - 1].isalnum()))


def scan_to(s, i, stop):
    """Index of the first top-level char of `stop` from i (strings, chars,
    comments and bracket groups skipped)."""
    depth = 0
    while i < len(s):
        c = s[i]
        if is_string(s, i):
            i = skip_string(s, i)
            continue
        m = CHAR.match(s, i)
        if c == "'" and m:
            i = m.end()
            continue
        if s.startswith("//", i):
            i = s.find("\n", i)
            continue
        if depth == 0 and c in stop:
            return i
        if c in OPEN:
            depth += 1
        elif c in CLOSE:
            depth -= 1
            if depth < 0:
                return i
        i += 1
    return i


def close_of(s, i):
    """s[i] opens a group: index after its closer."""
    return scan_to(s, i + 1, "") + 1


def walk(s, i, end, template, owner, found):
    """Nodes of s[i:end]. `template`: this is a template body. `owner`:
    (is_first_root, node name) of the node whose attributes these are."""
    index = 0
    while True:
        i = skip_trivia(s, i, end)
        if i >= end:
            return
        if s[i] == ",":
            i += 1
            continue
        kw = re.match(r"(for|if|match)\b", s[i:end])
        if kw:
            j = scan_to(s, i, "{")
            k = close_of(s, j)
            if kw.group(1) != "match":
                walk(s, j + 1, k - 1, True, None, found)
                i = skip_trivia(s, k, end)
                while s.startswith("else", i):
                    j = scan_to(s, i, "{")
                    k = close_of(s, j)
                    walk(s, j + 1, k - 1, True, None, found)
                    i = skip_trivia(s, k, end)
            else:
                i = k
            index += 1
            continue
        if is_string(s, i):
            i = skip_string(s, i)
            index += 1
            continue
        if s[i] == "{":
            i = close_of(s, i)
            index += 1
            continue
        m = NAME.match(s, i)
        if not m:
            i += 1
            continue
        name = m.group(0)
        j = skip_trivia(s, m.end(), end)
        if j < end and s[j] == ":" and s[j + 1] != ":":
            k = scan_to(s, j + 1, ",")
            if name == "key" and owner and not owner[0]:
                found.append((s.count("\n", 0, i) + 1, owner[1]))
            i = k
            continue
        if j < end and s[j] == "{":
            k = close_of(s, j)
            component = name[0].isupper() or "::" in name
            walk(s, j + 1, k - 1, component, (template and index == 0, name), found)
            i = k
            index += 1
            continue
        i = max(j, i + 1)


def mask(source):
    """Blank string and comment contents (newlines kept): an `rsx! {` in a
    string or a comment is not a template."""
    out, i = [], 0
    while i < len(source):
        if is_string(source, i):
            j = skip_string(source, i)
        elif source.startswith("//", i):
            j = source.find("\n", i)
            j = len(source) if j < 0 else j
        elif source.startswith("/*", i):
            j = source.index("*/", i) + 2
        else:
            out.append(source[i])
            i += 1
            continue
        out.append(re.sub(r"[^\n]", " ", source[i:j]))
        i = j
    return "".join(out)


def ignored_keys(source):
    found = []
    source = mask(source)
    for m in re.finditer(r"\brsx!\s*\{", source):
        j = m.end() - 1
        walk(source, j + 1, close_of(source, j) - 1, True, None, found)
    return sorted(set(found))


def selftest():
    ok = """
    rsx! { Child { key: "{a}" } }
    rsx! { for x in xs { div { key: "{x}", span {} } } }
    rsx! { if c { Comp { key: "{c}" } } else { div { key: "{d}" } } }
    rsx! { div { { rsx! { Child { key: "{a}" } } } } }
    rsx! { Outer { Inner { key: "{a}" } } }
    rsx! { div { onclick: move |_| { let k = 1; }, "x" } }
    let s = "rsx! { div { Child { key: \\"{a}\\" } } }";
    // rsx! { div { Child { key: "{a}" } } }
    """
    bad = """
    rsx! { div { Child { key: "{a}" } } }
    rsx! { div {} Child { key: "{b}" } }
    rsx! { for x in xs { span {} div { key: "{x}" } } }
    """
    assert ignored_keys(ok) == [], ignored_keys(ok)
    assert [name for _, name in ignored_keys(bad)] == ["Child", "Child", "div"], ignored_keys(bad)
    print("rsx_key_guard selftest ok")


def main(argv):
    if argv[:1] == ["selftest"]:
        selftest()
        return 0
    if argv[:1] != ["check"]:
        print(__doc__)
        return 2
    files = [Path(f) for f in argv[1:]] or [
        p for d in DEFAULT_DIRS for p in sorted((ROOT / d).rglob("*.rs"))
    ]
    bad = 0
    for path in files:
        for line, name in ignored_keys(path.read_text()):
            print(f"{path}:{line}: key on `{name}` is ignored by Dioxus (not the first root of its block)")
            bad += 1
    if bad:
        print(f"{bad} ignored key(s): wrap the node in `{{ rsx! {{ ... }} }}` (see the docstring)")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
