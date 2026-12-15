#!/usr/bin/env python3
"""Coverage of the OpenAPI import over connectors/inventory.csv (connector-catalog.md).

  scripts/connectors.py fetch            download the specs that are missing
  scripts/connectors.py generate <tool>  write one pack per spec, and the measures

<tool> is the example `openapi_packs` of pnex-core. The packs go to connectors/packs.
`generate` writes `operations`, `imported`, `first_page_only`, `refused` and moves a
service from `absent` to `generated`. A status that comes from a test is never touched.
The specs stay in connectors/.cache, out of git: their text belongs to their editors.
"""

import concurrent.futures
import csv
import hashlib
import json
import pathlib
import re
import subprocess
import sys
import urllib.parse
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent / "connectors"
CSV = ROOT / "inventory.csv"
CACHE = ROOT / ".cache"
PACKS = ROOT / "packs"
GURU = "https://api.apis.guru/v2/list.json"
TREE = "https://github.com/APIs-guru/openapi-directory/tree/main/APIs/"
SPEC_MAX = 60 * 1024 * 1024


def get(url: str) -> bytes:
    url = urllib.parse.quote(url, safe=":/?&=%+,;@()")
    req = urllib.request.Request(url, headers={"User-Agent": "openapi-coverage"})
    with urllib.request.urlopen(req, timeout=90) as r:
        body = r.read(SPEC_MAX + 1)
    if len(body) > SPEC_MAX:
        raise ValueError("too large")
    return body


def rows() -> list[dict]:
    with CSV.open(newline="") as f:
        return list(csv.DictReader(f))


def path_of(url: str) -> pathlib.Path:
    return CACHE / hashlib.sha256(url.encode()).hexdigest()[:24]


def urls(row: dict, guru: dict) -> list[str]:
    """The specs of a service: one, or every API of its provider in the directory."""
    spec = row["spec"]
    if row["spec_origin"] == "official index":
        return []
    if not spec.startswith(TREE):
        return [spec] if spec else []
    provider = spec[len(TREE):]
    apis = [a for k, a in guru.items() if k.split(":")[0] == provider]
    return [a["versions"][a["preferred"]]["swaggerYamlUrl"] for a in apis]


def directory() -> dict:
    CACHE.mkdir(exist_ok=True)
    f = CACHE / "guru.json"
    if not f.exists():
        f.write_bytes(get(GURU))
    return json.loads(f.read_bytes())


def key_of(name: str) -> str:
    key = re.sub(r"[^a-z0-9]+", "_", name.lower()).strip("_")[:64]
    return key if key[:1].isalpha() else f"p_{key}"[:64]


def fetch() -> None:
    guru = directory()
    todo = sorted({u for r in rows() for u in urls(r, guru) if not path_of(u).exists()})

    def one(u: str) -> str | None:
        try:
            path_of(u).write_bytes(get(u))
        except Exception as e:  # one dead address must not stop the others
            return f"{u}: {e}"
        return None

    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        failed = [e for e in pool.map(one, todo) if e]
    print(f"{len(todo) - len(failed)} fetched, {len(failed)} failed")
    print("\n".join(failed[:20]))


def generate(tool: str) -> None:
    guru, table = directory(), rows()
    named = {a["versions"][a["preferred"]]["swaggerYamlUrl"]: k for k, a in guru.items()}
    jobs, keys = {}, set()
    for r in table:
        for u in urls(r, guru):
            # One API of a provider with several has its own name.
            name = r["service"] if urls(r, guru) == [u] else named[u]
            key = base = key_of(name)
            n = 2
            while key in keys:
                key, n = f"{base[:60]}_{n}", n + 1
            f = str(path_of(u))
            if f not in jobs:
                keys.add(key)
                jobs[f] = {"file": f, "key": key, "name": name}
    wanted = set(jobs)
    PACKS.mkdir(exist_ok=True)
    for old in PACKS.glob("*.yaml"):
        old.unlink()
    lines = "".join(json.dumps(j) + "\n" for j in jobs.values() if pathlib.Path(j["file"]).exists())
    out = subprocess.run([tool, str(PACKS)], input=lines, capture_output=True, text=True, check=True).stdout
    measured = {m["file"]: m for m in map(json.loads, out.splitlines())}
    for r in table:
        of = [measured.get(str(path_of(u)), {"error": "unreachable"}) for u in urls(r, guru)]
        good = [m for m in of if "error" not in m]
        refused: dict[str, int] = {}
        for m in good:
            for k, n in m["refused"].items():
                refused[k] = refused.get(k, 0) + n
        total = lambda k: sum(m[k] for m in good)
        r.pop("fits_pct", None)
        r["specs"] = f"{len(good)}/{len(of)}" if of else ""
        for k in ("operations", "imported", "first_page_only"):
            r[k] = total(k) if good else ""
        r["refused"] = " ".join(f"{k}={n}" for k, n in sorted(refused.items()))
        r["auth_missing"] = " ".join(sorted({m["auth_missing"] for m in good if m["auth_missing"]}))
        if r["status"] in ("absent", "generated"):
            r["status"] = "generated" if r["imported"] else "absent"
    head = ["service", "listed_by", "spec_origin", "spec", "specs", "operations", "imported",
            "first_page_only", "refused", "auth", "auth_missing", "local_image", "status"]
    with CSV.open("w", newline="") as f:
        w = csv.DictWriter(f, head, lineterminator="\n")
        w.writeheader()
        w.writerows(table)
    ok = [m for m in measured.values() if "error" not in m]
    ops, done = sum(m["operations"] for m in ok), sum(m["imported"] for m in ok)
    bad: dict[str, int] = {}
    for m in measured.values():
        if "error" in m:
            bad[m["error"]] = bad.get(m["error"], 0) + 1
    print(f"specs {len(ok)}/{len(wanted)} {bad}, operations {done}/{ops} = {100 * done / ops:.1f} %")
    print(f"first page only {sum(m['first_page_only'] for m in ok)}")
    why: dict[str, int] = {}
    for m in ok:
        for k, n in m["refused"].items():
            why[k] = why.get(k, 0) + n
    print(dict(sorted(why.items(), key=lambda x: -x[1])))


if __name__ == "__main__":
    match sys.argv[1:]:
        case ["fetch"]:
            fetch()
        case ["generate", tool]:
            generate(tool)
        case _:
            sys.exit(__doc__)
