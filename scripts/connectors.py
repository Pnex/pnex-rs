#!/usr/bin/env python3
"""Coverage of the OpenAPI import over connectors/inventory.csv (connector-catalog.md).

  scripts/connectors.py fetch [service…]            download the specs that are missing
  scripts/connectors.py generate <tool> [service…]  write one pack per spec, and the measures

With services, the others and their packs are left alone. Without, `generate` rewrites every
pack, and one whose spec is not in the cache is lost: fetch everything first.

<tool> is the example `openapi_packs` of pnex-core. The packs go to connectors/packs.
`generate` writes `operations`, `imported`, `first_page_only`, `refused` and moves a
service from `absent` to `generated`. A status that comes from a test is never touched.
The specs stay in connectors/.cache, out of git: their text belongs to their editors.
"""

import base64
import concurrent.futures
import csv
import hashlib
import html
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


DEPENDENCY_TRACK = "http://127.0.0.1:18107/api/openapi.json"
SONARQUBE = "http://127.0.0.1:18108/api/webservices/list"


def join(doc: dict, other: dict, prefix: str, word: str) -> dict:
    """The second API of a service in the document of the first: one connector for both."""
    other = json.loads(json.dumps(other).replace('"#/', f'"#/{word}/'))
    doc[word] = other
    for path, item in other["paths"].items():
        ops = {k: o for k, o in item.items() if not (isinstance(o, dict) and o.get("x-internal"))}
        for o in ops.values():
            if isinstance(o, dict) and "tags" in o:
                o["tags"] = [f"{word} {t}" for t in o["tags"]]
        if not path.startswith("/internal/"):
            doc["paths"][prefix + path] = ops
    return doc


def dependency_track(url: str) -> dict:
    import yaml  # PyYAML: its second API is served in YAML only

    second = yaml.safe_load(get(url.replace("/api/openapi.json", "/api/v2/openapi.yaml")))
    doc = json.loads(get(url))
    for o in (o for item in doc["paths"].values() for o in item.values() if isinstance(o, dict)):
        # Its pages are declared as text, and twice: by number and by offset.
        if any(p.get("name") == "pageNumber" for p in o.get("parameters", [])):
            o["parameters"] = [p for p in o["parameters"] if p.get("name") not in ("offset", "limit")]
            for p in o["parameters"]:
                if p.get("name") in ("pageNumber", "pageSize"):
                    p["schema"] = {"type": "integer", "minimum": 1}
    return join(doc, second, "/v2", "v2")


NEXTCLOUD = "https://raw.githubusercontent.com/nextcloud/server/master/core/openapi.json"


def nextcloud(url: str) -> dict:
    """Users and shares, each app of the server having its own document."""
    doc = json.loads(get(url))
    for app in ("provisioning_api", "files_sharing"):
        doc = join(doc, json.loads(get(url.replace("/core/", f"/apps/{app}/"))), "", app)
    return doc


MATTERMOST = "https://raw.githubusercontent.com/mattermost/mattermost/master/api/Makefile"


def mattermost(url: str) -> dict:
    """Its document is built by joining source files in the order of its Makefile."""
    import yaml  # PyYAML: the sources are YAML

    base = url.rsplit("/", 1)[0] + "/v4/source/"
    parts = re.findall(r"\$\(V4_SRC\)/([a-z_]+\.yaml)", get(url).decode())
    return yaml.safe_load(b"".join(get(base + f) for f in dict.fromkeys(parts)))


# Dolibarr writes its document from the modules that are on, for the user who asks: it comes
# from the server of its checks (connectors/dolibarr), started with its seed.
DOLIBARR = "http://127.0.0.1:18122/api/index.php/explorer/swagger.json"


def dolibarr(url: str) -> dict:
    req = urllib.request.Request(url, headers={"DOLAPIKEY": "pnexcheckpnexcheck0001"})
    with urllib.request.urlopen(req, timeout=90) as r:
        doc = json.loads(r.read(SPEC_MAX))
    doc.pop("host")  # the check server: each org gives its own
    # Its pages count from 0, which the document does not say (D1571).
    for o in (o for item in doc["paths"].values() for o in item.values() if isinstance(o, dict)):
        for p in o.get("parameters", []):
            if p.get("name") == "page" and p.get("in") == "query":
                p["default"] = 0
    return doc


# Odoo has no OpenAPI document: its JSON-2 API describes each model of a database. The
# description comes from the server of its checks (connectors/odoo), whose seed prints the key.
ODOO = "http://127.0.0.1:18123/doc-bearer/"
ODOO_MODELS = ["res.partner", "res.company", "res.currency", "account.move", "account.move.line",
               "account.account", "account.journal", "account.payment", "account.tax",
               "product.product", "product.template", "uom.uom"]
# The methods a connector needs, and those that change nothing.
ODOO_METHODS = {"search_read": True, "read": True, "search_count": True, "create": False,
                "write": False}


def odoo(url: str) -> dict:
    import os

    key = os.environ["PNEX_LIVE_ODOO"]
    paths = {}
    for model in ODOO_MODELS:
        req = urllib.request.Request(f"{url}{model}.json", headers={"Authorization": f"bearer {key}"})
        with urllib.request.urlopen(req, timeout=90) as r:
            desc = json.loads(r.read(SPEC_MAX))
        for method, reads in ODOO_METHODS.items():
            m = desc["methods"].get(method)
            if not m:
                continue
            props = {k: {"description": html.unescape(re.sub("<[^>]+>", "", v.get("doc") or ""))[:500]}
                     for k, v in m["parameters"].items() if k not in ("read_kwargs", "kwargs")}
            op = {"operationId": f"{model.replace('.', '_')}_{method}", "tags": [desc["name"]],
                  "summary": f"{desc['name']}: {method.replace('_', ' ')}",
                  "requestBody": {"required": True, "content": {"application/json": {"schema": {
                      "type": "object", "properties": props}}}},
                  "responses": {"200": {"description": "OK", "content": {"application/json": {}}}}}
            if method == "search_read":
                op["x-pnex-read"] = {"records": "", "paging": {
                    "paging": "offset", "page_param": "offset", "size_param": "limit",
                    "page_size": 10}}
            elif reads:
                op["x-pnex-read"] = {"records": ""}
            paths[f"/json/2/{model}/{method}"] = {"post": op}
    return {"openapi": "3.0.3", "info": {"title": "Odoo", "version": "19"},
            "components": {"securitySchemes": {"machine": {"type": "http", "scheme": "bearer"}}},
            "security": [{"machine": []}], "paths": paths}


# EspoCRM writes its document from the entities of the instance, for an API user: it comes
# from the server of its checks (connectors/espocrm), for its administrator.
ESPOCRM = "http://127.0.0.1:18125/api/v1/OpenApi"


def espocrm(url: str) -> dict:
    admin = base64.b64encode(b"admin:pnex-Check-2026").decode()
    req = urllib.request.Request(url, headers={"Authorization": f"Basic {admin}"})
    with urllib.request.urlopen(req, timeout=90) as r:
        doc = json.loads(r.read(SPEC_MAX))
    # A list pages by `offset` and `maxSize` and gives its rows in `list` (D1564).
    for item in doc["paths"].values():
        get = item.get("get")
        names = {q.get("name") for q in (get or {}).get("parameters", [])}
        if get and {"offset", "maxSize"} <= names:
            get["x-pnex-read"] = {"records": "/list", "paging": {
                "paging": "offset", "page_param": "offset", "size_param": "maxSize",
                "page_size": 50}}
    return doc


INVOICE_NINJA = "https://raw.githubusercontent.com/invoiceninja/invoiceninja/v5-stable/openapi/api-docs.yaml"


# An action of SonarQube can have 49 parameters and a request 12: these come first.
SONAR_FIRST = ["components", "project", "projectKey", "branch", "pullRequest", "issueStatuses", "status",
               "impactSeverities", "impactSoftwareQualities", "types", "severities", "rules", "languages",
               "createdAfter", "inNewCodePeriod"]


def sonarqube(url: str) -> dict:
    """SonarQube describes its first API in a format of its own, without the answers: their
    shape comes from its examples."""
    base = url.removesuffix("/api/webservices/list")

    def shape(v: object, depth: int = 0) -> dict:
        if isinstance(v, dict) and depth < 2:
            return {"type": "object", "properties": {k: shape(x, depth + 1) for k, x in v.items()}}
        return {"type": "array", "items": {}} if isinstance(v, list) else {}

    def answer(path: str, action: dict) -> dict:
        if not action["hasResponseExample"]:
            return {"description": ""}
        q = urllib.parse.urlencode({"controller": path, "action": action["key"]})
        example = json.loads(get(f"{base}/api/webservices/response_example?{q}"))
        if example["format"] != "json":
            return {"description": "", "content": {"text/plain": {}}}
        try:
            rows = json.loads(example["example"])
            # The meaning of the rows, not the rows.
            if isinstance(rows, dict) and path == "api/measures":
                rows = {k: v for k, v in rows.items() if k not in ("metrics", "periods")}
            schema = shape(rows)
        except ValueError:  # some examples are cut
            schema = {}
        return {"description": "", "content": {"application/json": {"schema": schema}}}

    def text(s: str) -> str:
        return " ".join(html.unescape(re.sub(r"<[^>]+>", " ", s)).split())

    def param(p: dict) -> dict:
        about = text(p.get("description", ""))
        schema: dict = {"type": "string"}
        if p["key"] in ("p", "ps"):
            schema = {"type": "integer", "minimum": 1}
            if "maximumValue" in p:
                schema["maximum"] = p["maximumValue"]
        elif "possibleValues" in p and "omma-separated" not in about and "maxValuesAllowed" not in p:
            schema["enum"] = p["possibleValues"]
        return {"in": "query", "name": p["key"], "required": p["required"], "description": about, "schema": schema}

    def operation(path: str, action: dict) -> dict:
        params = [p for p in action.get("params", []) if not p["internal"] and "deprecatedSince" not in p]
        params.sort(key=lambda p: SONAR_FIRST.index(p["key"]) if p["key"] in SONAR_FIRST else 99)
        secret = [p for p in params if re.search("password|secret|token", p["key"], re.I)]
        about = text(action.get("description", ""))
        op = {"summary": f"{path.removeprefix('api/')} {action['key']}", "description": about,
              "tags": [path.removeprefix("api/")], "responses": {"200": answer(path, action)},
              "parameters": [param(p) for p in params if p not in secret]}
        if any(p["required"] for p in secret):  # a form only: an address ends up in logs
            op["requestBody"] = {"required": True, "content": {"application/x-www-form-urlencoded": {}}}
        return op

    paths = {
        f"/{s['path']}/{a['key']}": {"post" if a["post"] else "get": operation(s["path"], a)}
        for s in json.loads(get(url))["webServices"] for a in s["actions"]
        if not a["internal"]
    }
    doc = {"openapi": "3.0.0", "info": {"title": "SonarQube"}, "paths": paths}
    return join(doc, json.loads(get(f"{base}/api/v2/api-docs")), "/api/v2", "v2")


# A service that describes its API elsewhere than in one OpenAPI document.
BUILT = {DEPENDENCY_TRACK: dependency_track, SONARQUBE: sonarqube, NEXTCLOUD: nextcloud, MATTERMOST: mattermost, DOLIBARR: dolibarr, ODOO: odoo, ESPOCRM: espocrm}

OPENSEARCH = ("https://github.com/opensearch-project/opensearch-api-specification/releases/"
              "download/main-latest/opensearch-openapi.yaml")

# The title of the folders, and how a machine signs in, where the document says nothing or
# puts a person's way first.
SIGN_IN = {
    DEPENDENCY_TRACK: ("Dependency-Track", {"type": "apiKey", "in": "header", "name": "X-Api-Key"}),
    SONARQUBE: ("SonarQube", {"type": "http", "scheme": "bearer"}),
    "https://github.com/openobserve/openobserve/releases/download/v1.2.0/openapi.json":
        ("OpenObserve", {"type": "http", "scheme": "basic"}),
    # A database token goes as `Authorization: Token <key>`: PNeX writes the word (D1568).
    "https://api.baserow.io/api/schema.json":
        ("Baserow", {"type": "apiKey", "in": "header", "name": "Authorization",
                     "x-pnex-prefix": "Token "}),
    # The security plugin signs a person in, through `basic`.
    OPENSEARCH: ("OpenSearch", {"type": "http", "scheme": "basic"}),
    # A user and an app password: a token of a person's session is no way for a machine.
    NEXTCLOUD: ("Nextcloud", {"type": "http", "scheme": "basic"}),
    # The key of a user, in a header: the document gives it in the URL.
    DOLIBARR: ("Dolibarr", {"type": "apiKey", "in": "header", "name": "DOLAPIKEY"}),
    # The token of a company, which the document gives as a header of each operation.
    INVOICE_NINJA: ("Invoice Ninja", {"type": "apiKey", "in": "header", "name": "X-API-TOKEN"}),
    # A personal access token or the token of a bot.
    MATTERMOST: ("Mattermost", {"type": "http", "scheme": "bearer"}),
    # An API user and its token, as `user:token`.
    "https://raw.githubusercontent.com/knadh/listmonk/master/docs/static/docs/swagger/collections.yaml":
        ("listmonk", {"type": "http", "scheme": "basic"}),
    # `{host}`: the server of the org (D1324). Its realm may be another one.
    "https://www.keycloak.org/docs-api/latest/rest-api/openapi.json":
        ("Keycloak", {"type": "oauth2", "flows": {"clientCredentials": {
            "tokenUrl": "https://{host}/realms/master/protocol/openid-connect/token"}}}),
}

# Headers a service asks on every call, which its document declares on each operation (D1570).
HEADERS = {NEXTCLOUD: {"OCS-APIRequest": "true"},
           INVOICE_NINJA: {"X-Requested-With": "XMLHttpRequest"}}

# The fixed user of a `basic` sign-in, the secret being a key (D1568).
USERS = {"https://community.openproject.org/api/v3/spec.json": "apikey"}

# The `POST` that a person has read and found to change nothing, with its records and paging
# (D1286), and the paging a `GET` spec leaves out (D1564). The import never guesses it.
MISP = "https://raw.githubusercontent.com/MISP/MISP/2.5/app/webroot/doc/openapi.yaml"
QDRANT = "https://raw.githubusercontent.com/qdrant/qdrant/master/docs/redoc/master/openapi.json"
READS = {
    QDRANT: {"scroll_points": {"records": "/result/points", "paging": {
        "paging": "cursor", "cursor_pointer": "/result/next_page_offset",
        "cursor_param": "offset", "size_param": "limit", "page_size": 10}}},
    # restSearch changes nothing: it pages by `page` and `limit` of its body.
    MISP: {"restSearchEvents": {"records": "/response", "paging": {
        "paging": "page", "page_param": "page", "size_param": "limit", "page_size": 10}}},
    # The hits of a search: the spec gives `from` and `size`, not where the list is.
    OPENSEARCH: {"search.2": {"records": "/hits/hits", "paging": {
        "paging": "offset", "page_param": "from", "size_param": "size", "page_size": 10}}},
    # The user list pages by `limit` and `offset`: the spec gives them, not the list.
    NEXTCLOUD: {"users-get-users": {"records": "/ocs/data/users", "paging": {
        "paging": "offset", "page_param": "offset", "size_param": "limit", "page_size": 10}}},
    # Its server pages every list with `limit` and `offset`, the spec says nothing of it.
    "https://www.metabase.com/docs/latest/api.json": {"get-api-user": {"records": "/data",
        "paging": {"paging": "offset", "page_param": "offset", "size_param": "limit",
                   "page_size": 10}}},
}


def load(raw: bytes) -> dict:
    try:
        return json.loads(raw)
    except ValueError:
        import yaml  # only a YAML document that needs a sign-in needs it

        return yaml.safe_load(raw)


def spec_of(url: str) -> bytes:
    if not any(url in t for t in (SIGN_IN, READS, USERS, HEADERS, BUILT)):
        return get(url)
    doc = BUILT[url](url) if url in BUILT else load(get(url))
    if url in SIGN_IN:
        title, scheme = SIGN_IN[url]
        if "swagger" in doc:
            doc["securityDefinitions"] = {"machine": scheme}
            doc["security"] = [{"machine": []}]
        else:
            doc.setdefault("components", {})["securitySchemes"] = {"machine": scheme}
        doc["info"]["title"] = title
    if url in HEADERS:
        doc["x-pnex-headers"] = HEADERS[url]
    for scheme in doc.get("components", {}).get("securitySchemes", {}).values():
        if url in USERS and scheme.get("scheme") == "basic":
            scheme["x-pnex-username"] = USERS[url]
    reads = READS.get(url, {})
    for item in doc["paths"].values():
        for op in (item.get("get"), item.get("post")):
            if isinstance(op, dict) and op.get("operationId") in reads:
                op["x-pnex-read"] = reads[op["operationId"]]
    return json.dumps(doc).encode()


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


def fetch(only: list[str]) -> None:
    guru = directory()
    todo = sorted({u for r in rows() if not only or r["service"] in only for u in urls(r, guru) if not path_of(u).exists()})

    def one(u: str) -> str | None:
        try:
            path_of(u).write_bytes(spec_of(u))
        except Exception as e:  # one dead address must not stop the others
            return f"{u}: {e}"
        return None

    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        failed = [e for e in pool.map(one, todo) if e]
    print(f"{len(todo) - len(failed)} fetched, {len(failed)} failed")
    print("\n".join(failed[:20]))


def generate(tool: str, only: list[str]) -> None:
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
    if only:
        mine = {str(path_of(u)) for r in table if r["service"] in only for u in urls(r, guru)}
        jobs = {f: j for f, j in jobs.items() if f in mine}
        wanted = set(jobs)
    else:
        for old in PACKS.glob("*.yaml"):
            old.unlink()
    lines = "".join(json.dumps(j) + "\n" for j in jobs.values() if pathlib.Path(j["file"]).exists())
    out = subprocess.run([tool, str(PACKS)], input=lines, capture_output=True, text=True, check=True).stdout
    measured = {m["file"]: m for m in map(json.loads, out.splitlines())}
    for r in table:
        if only and r["service"] not in only:
            continue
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
        case ["fetch", *only]:
            fetch(only)
        case ["generate", tool, *only]:
            generate(tool, only)
        case _:
            sys.exit(__doc__)
