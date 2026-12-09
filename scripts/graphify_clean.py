#!/usr/bin/env python3
"""Post-process graphify-out/graph.json after `graphify update`.

`graphify update` merges into the existing graph and resolves unqualified
calls by name, which leaves three kinds of noise:

1. ghost nodes: their source file was deleted or renamed (file splits,
   migration squash) — `update` never purges them;
2. nodes from paths now listed in .graphifyignore;
3. INFERRED `calls` edges guessed from a bare name: every `.ok()` in the
   workspace attached to one arbitrary `.ok()` definition, `Err(...)` to a
   local `fn err`, or calls between Rust crates that cannot see each other
   (backend -> frontend).

Rules for 3 (INFERRED `calls` only, EXTRACTED edges are never touched):
- drop when an endpoint is a method resolved by name (label `.name()`);
- drop when both endpoints are Rust files of different crates and neither
  crate directly depends on the other (Cargo metadata).

`update` never deletes a symbol either (a renamed function keeps its old
node while its file exists), so `task graph:update` rebuilds the code
layer from scratch and passes the previous graph here: its semantic layer
(docs, decisions, rationale — LLM extracted, not reproducible by `update`)
is carried over onto the fresh code graph.

Semantic chunks left by `/graphify --update` (graphify-out/.graphify_chunk_*.json)
are spliced into PREVIOUS_GRAPH first (see `splice_chunks`).

Usage: python3 scripts/graphify_clean.py [PREVIOUS_GRAPH]
       (then `graphify cluster-only .`)
       python3 scripts/graphify_clean.py selftest
"""

import fnmatch
import json
import os
import subprocess
import sys

GRAPH = "graphify-out/graph.json"
IGNORE = ".graphifyignore"


def ignore_patterns():
    if not os.path.exists(IGNORE):
        return []
    out = []
    for line in open(IGNORE, encoding="utf-8"):
        line = line.strip()
        if line and not line.startswith("#"):
            out.append(line)
    return out


def ignored(path, patterns):
    for pat in patterns:
        if pat.startswith("**/"):
            if pat[3:].rstrip("/") + "/" in path + "/":
                return True
        elif pat.endswith("/"):
            if path.startswith(pat):
                return True
        elif fnmatch.fnmatch(path, pat):
            return True
    return False


def local_crates():
    """(crate dir -> name, name -> set of direct local deps)."""
    meta = json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--format-version", "1", "--offline"],
            stderr=subprocess.DEVNULL,
        )
    )
    root = meta["workspace_root"].rstrip("/") + "/"
    dirs, deps = {}, {}
    local = [p for p in meta["packages"] if p["source"] is None]
    names = {p["name"] for p in local}
    for p in local:
        d = os.path.dirname(p["manifest_path"])[len(root):] + "/"
        dirs[d] = p["name"]
        deps[p["name"]] = {x["name"] for x in p["dependencies"] if x["name"] in names}
    return dirs, deps


def crate_of(path, dirs):
    if not path or not path.endswith(".rs"):
        return None
    best = None
    for d in dirs:
        if path.startswith(d) and (best is None or len(d) > len(best)):
            best = d
    return dirs[best] if best else None


def hyperedges(g):
    """Hyperedges live in `graph.hyperedges` (what graphify reads), with a
    legacy top-level copy; union of both, deduplicated by id."""
    out, seen = [], set()
    for h in (g.get("graph") or {}).get("hyperedges", []) + g.get("hyperedges", []):
        if h.get("id") not in seen:
            seen.add(h.get("id"))
            out.append(h)
    return out


def set_hyperedges(g, hyper):
    if not isinstance(g.get("graph"), dict):
        g["graph"] = {}
    g["graph"]["hyperedges"] = hyper
    g["hyperedges"] = hyper


def carry_semantic(g, prev_path):
    """Add the previous graph's semantic nodes/edges to the fresh code graph.

    Semantic = a node whose file the AST pass did not extract (docs, yaml…)
    or a non-code node (rationale, document) anchored in a code file.
    """
    prev = json.load(open(prev_path, encoding="utf-8"))
    fresh_ids = {n["id"] for n in g["nodes"]}
    ast_files = {n.get("source_file") for n in g["nodes"] if n.get("file_type") == "code"}
    semantic = {
        n["id"]: n
        for n in prev["nodes"]
        if n["id"] not in fresh_ids
        and (n.get("source_file") not in ast_files or n.get("file_type") != "code")
    }
    g["nodes"].extend(semantic.values())
    known = fresh_ids | set(semantic)
    seen = {(e["source"], e["target"], e["relation"]) for e in g["links"]}
    for e in prev["links"]:
        key = (e["source"], e["target"], e["relation"])
        if (
            (e["source"] in semantic or e["target"] in semantic)
            and e["source"] in known
            and e["target"] in known
            and key not in seen
        ):
            g["links"].append(e)
            seen.add(key)
    current = hyperedges(g)
    have = {h.get("id") for h in current}
    set_hyperedges(g, current + [h for h in hyperedges(prev) if h.get("id") not in have])
    print(f"carried {len(semantic)} semantic nodes from {prev_path}", file=sys.stderr)


def splice_chunks(prev_path, chunk_glob="graphify-out/.graphify_chunk_*.json"):
    """Put the semantic chunks of a `/graphify --update` run into the previous graph.

    The skill's own merge drops the LLM nodes of every file the AST pass
    re-extracts (packs in YAML), and its shrink guard then refuses to write.
    So the chunks are spliced here instead: the old semantic nodes of each
    re-read file are replaced, everything else is kept for `carry_semantic`.
    Chunks are deleted afterwards, so a later run never replays stale ones.
    """
    import glob

    paths = sorted(glob.glob(chunk_glob))
    if not paths:
        return
    root = os.getcwd()

    def rel(p):
        return os.path.relpath(p, root) if p and os.path.isabs(p) else p

    nodes, edges, hyper, reread = [], [], [], set()
    for p in paths:
        d = json.load(open(p, encoding="utf-8"))
        nodes += d.get("nodes", [])
        edges += d.get("edges", [])
        hyper += d.get("hyperedges", [])
        reread |= {rel(f) for f, n in (d.get("coverage") or {}).items() if int(n) > 0}
    for x in nodes + edges + hyper:
        x["source_file"] = rel(x.get("source_file"))
        x.setdefault("_origin", "semantic")
    # A file read only in part must not lose its old nodes.
    nodes = [n for n in nodes if n["source_file"] in reread]

    prev = json.load(open(prev_path, encoding="utf-8"))
    drop = {
        n["id"]
        for n in prev["nodes"]
        if n.get("source_file") in reread
        and n.get("_origin") != "ast"
        and n.get("node_kind") not in ("page", "heading")
    }
    prev["nodes"] = [n for n in prev["nodes"] if n["id"] not in drop]
    have = {n["id"] for n in prev["nodes"]}
    for n in nodes:
        if n["id"] not in have:
            prev["nodes"].append(n)
            have.add(n["id"])
    prev["links"] = [e for e in prev["links"] if e["source"] in have and e["target"] in have]
    seen = {(e["source"], e["target"], e.get("relation")) for e in prev["links"]}
    for e in edges:
        key = (e["source"], e["target"], e.get("relation"))
        if e["source"] in have and e["target"] in have and key not in seen:
            prev["links"].append(e)
            seen.add(key)
    kept = [h for h in hyperedges(prev) if h.get("source_file") not in reread]
    set_hyperedges(prev, kept + hyper)
    json.dump(prev, open(prev_path, "w", encoding="utf-8"))
    for p in paths:
        os.remove(p)
    print(
        f"spliced {len(paths)} chunks: {len(reread)} files, -{len(drop)} +{len(nodes)} nodes",
        file=sys.stderr,
    )


def fold_doc_twins(g):
    """Fold the AST page node `<slug>` of a markdown file into its semantic
    `<slug>_doc` twin, as graphify's build_from_json does on reload.

    Done here because `cluster-only` reloads the graph, folds them, then its
    shrink guard does not count the fold and refuses to write graph.json.
    """
    by_id = {n["id"]: n for n in g["nodes"]}
    remap = {}
    for nid, twin in by_id.items():
        bare = by_id.get(nid[:-4]) if nid.endswith("_doc") else None
        if (
            bare
            and twin.get("source_file")
            and bare.get("source_file") == twin.get("source_file")
            and twin.get("file_type") == bare.get("file_type") == "document"
            and twin.get("node_kind") != "heading"
            and twin.get("_origin") != "ast"
            and bare.get("node_kind") == "page"
        ):
            remap[bare["id"]] = nid
    g["nodes"] = [n for n in g["nodes"] if n["id"] not in remap]
    for e in g["links"]:
        e["source"] = remap.get(e["source"], e["source"])
        e["target"] = remap.get(e["target"], e["target"])
    g["links"] = [e for e in g["links"] if e["source"] != e["target"]]
    for h in hyperedges(g):
        h["nodes"] = list(dict.fromkeys(remap.get(x, x) for x in h.get("nodes", [])))
    print(f"folded {len(remap)} doc twins", file=sys.stderr)


def main():
    g = json.load(open(GRAPH, encoding="utf-8"))
    if len(sys.argv) > 1:
        splice_chunks(sys.argv[1])
        carry_semantic(g, sys.argv[1])
    fold_doc_twins(g)
    patterns = ignore_patterns()
    dirs, deps = local_crates()

    def keep_node(n):
        s = n.get("source_file")
        if not s:
            return True
        return not ignored(s, patterns) and os.path.exists(s)

    n0, e0 = len(g["nodes"]), len(g["links"])
    g["nodes"] = [n for n in g["nodes"] if keep_node(n)]
    nodes = {n["id"]: n for n in g["nodes"]}
    g["links"] = [e for e in g["links"] if e["source"] in nodes and e["target"] in nodes]
    e1 = len(g["links"])

    def plausible(e):
        if e.get("confidence") != "INFERRED" or e.get("relation") != "calls":
            return True
        a, b = nodes[e["source"]], nodes[e["target"]]
        if a["label"].startswith(".") or b["label"].startswith("."):
            return False
        ca = crate_of(a.get("source_file"), dirs)
        cb = crate_of(b.get("source_file"), dirs)
        if ca and cb and ca != cb:
            return cb in deps.get(ca, ()) or ca in deps.get(cb, ())
        return True

    g["links"] = [e for e in g["links"] if plausible(e)]
    hyper = []
    for h in hyperedges(g):
        members = [x for x in h.get("nodes", []) if x in nodes]
        if len(members) >= 2:
            h["nodes"] = members
            hyper.append(h)
    set_hyperedges(g, hyper)

    json.dump(g, open(GRAPH, "w", encoding="utf-8"))
    print(
        f"nodes {n0} -> {len(g['nodes'])} | edges {e0} -> {e1} (dangling)"
        f" -> {len(g['links'])} (implausible inferred calls)",
        file=sys.stderr,
    )


def selftest():
    """splice_chunks: re-read file replaced, unread file and YAML nodes kept."""
    import tempfile

    here = os.getcwd()
    with tempfile.TemporaryDirectory() as d:
        os.chdir(d)
        try:
            os.makedirs("graphify-out")
            prev = {
                "nodes": [
                    {"id": "a_page", "source_file": "a.md", "node_kind": "page"},
                    {"id": "a_old", "source_file": "a.md", "_origin": "semantic"},
                    {"id": "b_old", "source_file": "b.md", "_origin": "semantic"},
                    {"id": "y_sem", "source_file": "x.yaml"},
                ],
                "links": [
                    {"source": "a_old", "target": "b_old", "relation": "r"},
                    {"source": "b_old", "target": "y_sem", "relation": "r"},
                ],
                "graph": {"hyperedges": [{"id": "h_old", "source_file": "a.md"}]},
            }
            chunk = {
                "nodes": [
                    {"id": "a_new", "source_file": f"{d}/a.md"},
                    {"id": "b_new", "source_file": f"{d}/b.md"},
                ],
                "edges": [{"source": "a_new", "target": "y_sem", "relation": "r"}],
                "hyperedges": [{"id": "h_new", "source_file": f"{d}/a.md"}],
                "coverage": {f"{d}/a.md": 10, f"{d}/b.md": 0},
            }
            json.dump(prev, open("prev.json", "w"))
            json.dump(chunk, open("graphify-out/.graphify_chunk_01.json", "w"))
            splice_chunks("prev.json")
            g = json.load(open("prev.json"))
            assert {n["id"] for n in g["nodes"]} == {"a_page", "a_new", "b_old", "y_sem"}
            assert {(e["source"], e["target"]) for e in g["links"]} == {
                ("b_old", "y_sem"),
                ("a_new", "y_sem"),
            }
            assert [h["id"] for h in hyperedges(g)] == ["h_new"]
            assert not os.path.exists("graphify-out/.graphify_chunk_01.json")
        finally:
            os.chdir(here)
    print("graphify_clean selftest OK", file=sys.stderr)


if __name__ == "__main__":
    selftest() if sys.argv[1:] == ["selftest"] else main()
