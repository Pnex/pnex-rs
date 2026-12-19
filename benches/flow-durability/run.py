#!/usr/bin/env python3
"""Event loss of the PneX flow runtime against Apache NiFi. Stdlib only, needs docker.

Same shape on both sides: entry -> one sequential HTTP POST -> collector. Each side uses its
native entry: PneX the events its server keeps (D1294), NiFi ListenHTTP. The collector plays
the PneX server: events and cursor in memory here, in `flow_events` and `flow_cursors` for real
(crates/pnex-backend/tests/flow_events.rs covers those). Valkey only carries the wake-up.
An event is "accepted" when the entry took it (kept, HTTP 200).

  benches/flow-durability/run.py [pnex|nifi|all]     (PNEX_BIN = the runtime binary)
"""
import collections, http.client, http.server, json, os, secrets, signal, socket, ssl
import subprocess, sys, tempfile, threading, time, urllib.parse

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../.."))
PNEX_BIN = os.environ.get("PNEX_BIN", f"{ROOT}/target/debug/pnex-flow-runtime")
HOST, SINK, VALKEY, UI, LISTEN = "172.17.0.1", 18090, 16379, 18443, 18081
# name, events, events/s (0 = flat out), collector delay (s), padding (bytes), kill half-way
SCENARIOS = [
    ("kill, flow keeps up", 2000, 100, 0.001, 0, True),
    ("kill, flow is behind", 10000, 1000, 0.002, 0, True),
    ("slow consumer, 5 kB events", 20000, 0, 0.002, 5000, False),
]


class Collector(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    disable_nagle_algorithm = True  # Else each answer waits 40 ms for a delayed ACK.
    seen, delay = collections.Counter(), 0.0
    events, cursor = [], 0  # Position n is events[n - 1].

    def do_POST(self):
        if self.headers.get("Transfer-Encoding") == "chunked":
            body = b""
            while size := int(self.rfile.readline(), 16):
                body += self.rfile.read(size)
                self.rfile.readline()
            self.rfile.readline()
        else:
            body = self.rfile.read(int(self.headers["Content-Length"]))
        event = json.loads(body)
        if self.path.endswith("/events/read"):
            after = Collector.cursor if event.get("after") is None else event["after"]
            found = Collector.events[after:after + event["limit"]]
            answer = json.dumps({"events": [{"position": after + i + 1, "payload": e} for i, e in enumerate(found)],
                                 "next": after + len(found), "more": after + len(found) < len(Collector.events), "skipped": None}).encode()
        elif self.path.endswith("/events/ack"):
            Collector.cursor = max(Collector.cursor, event["up_to"])
            answer = b"{}"
        else:
            time.sleep(Collector.delay)
            Collector.seen[str(event.get("params", event)["reference"])] += 1
            answer = b'{"rows":[],"truncated":false,"next":null,"status":200,"duration_ms":1}'
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(answer)))
        self.end_headers()
        self.wfile.write(answer)

    def log_message(self, *_):
        pass


def sh(*args):
    return subprocess.run(args, check=True, capture_output=True, text=True).stdout.strip()


def wait(what, check, timeout=240):
    end = time.time() + timeout
    while time.time() < end:
        try:
            if (value := check()) is not None and value is not False:
                return value
        except (OSError, http.client.HTTPException, RuntimeError):
            pass
        time.sleep(0.1)
    sys.exit(f"timeout: {what}")


class Pnex:
    name = "PneX"

    def __init__(self):
        sh("docker", "run", "-d", "--rm", "--name", "bench-valkey", "-p", f"127.0.0.1:{VALKEY}:6379", "valkey/valkey:9-alpine")
        self.home = tempfile.mkdtemp(prefix="bench-flow-")
        flow = [
            {"id": "pnexflow1", "type": "tab", "label": "bench", "pnex_flow_id": 1},
            {"id": "in", "type": "pnex-dataset-trigger", "z": "pnexflow1", "dataset": "clean", "on": "committed",
             "pnex_node_id": "in", "pnex_flow_id": 1, "pnex_version": 1, "pnex_org_id": 1, "wires": [["out"]]},
            {"id": "out", "type": "pnex-named-request", "z": "pnexflow1", "params": {"reference": "$msg.payload.reference"}, "output": "array", "on_error": "reject",
             "pnex_node_id": "out", "pnex_flow_id": 1, "pnex_version": 1, "pnex_org_id": 1, "wires": [[]]},
        ]
        with open(f"{self.home}/flows.json", "w") as f:
            json.dump(flow, f)
        self.redis = wait("valkey", lambda: self.ping())
        self.spawn()
        wait("subscription", self.subscribed)

    def ping(self):
        self.redis = socket.create_connection(("127.0.0.1", VALKEY)).makefile("rwb")
        return self.redis if self.cmd("PING") == b"+PONG" else None

    def cmd(self, *args):
        self.redis.write(b"*%d\r\n" % len(args) + b"".join(b"$%d\r\n%s\r\n" % (len(a.encode()), a.encode()) for a in args))
        self.redis.flush()
        if not (line := self.redis.readline()):
            raise OSError("valkey closed")
        return line.strip()

    def spawn(self):
        env = {"PATH": os.environ["PATH"], "PNEX_EGRESS": "open", "VALKEY_URL": f"redis://127.0.0.1:{VALKEY}",
               "PNEX_FLOW_ONTOLOGY_URL": f"http://{HOST}:{SINK}/internal/flow/ontology",
               "PNEX_FLOW_EVENTS_URL": f"http://{HOST}:{SINK}/internal/flow/events", "PNEX_FLOW_WRITE_TOKEN": "bench"}
        self.proc = subprocess.Popen([PNEX_BIN, f"{self.home}/flows.json", "--home", self.home], env=env, stdout=subprocess.DEVNULL, stderr=open(f"{self.home}/log", "a"))

    def subscribed(self):
        self.cmd("PUBSUB", "NUMSUB", "pnex:flowev:v1:1")
        self.redis.readline(), self.redis.readline()
        return int(self.redis.readline()[1:]) > 0

    def send(self, ref, pad):
        event = {"event": "dataset.committed", "dataset_id": "d1", "dataset": "clean", "reference": ref, "counts": {"pad": pad}, "changed": [], "ts_ms": 5}
        Collector.events.append(event)
        self.cmd("PUBLISH", "pnex:flowev:v1:1", "")
        return True

    def crash(self):
        self.proc.send_signal(signal.SIGKILL)
        self.proc.wait()
        # Restarted at once: kinder than the supervisor, which backs off first.
        self.spawn()

    def rss_mb(self):
        with open(f"/proc/{self.proc.pid}/status") as f:
            return next(int(l.split()[1]) // 1024 for l in f if l.startswith("VmRSS"))

    def close(self):
        self.proc.kill()
        sh("docker", "rm", "-f", "bench-valkey")


class Nifi:
    name = "NiFi"

    def __init__(self):
        self.password, self.conn = secrets.token_hex(16), None
        sh("docker", "run", "-d", "--name", "bench-nifi", "-p", f"127.0.0.1:{UI}:{UI}", "-p", f"127.0.0.1:{LISTEN}:8081",
           "-e", f"NIFI_WEB_HTTPS_PORT={UI}", "-e", "NIFI_WEB_HTTPS_HOST=0.0.0.0", "-e", f"NIFI_WEB_PROXY_HOST=localhost:{UI}",
           "-e", "SINGLE_USER_CREDENTIALS_USERNAME=bench", "-e", f"SINGLE_USER_CREDENTIALS_PASSWORD={self.password}",
           # The archive stops every write once the host disk is half full.
           "--entrypoint", "bash", "apache/nifi:latest", "-c",
           "sed -i s/^nifi.content.repository.archive.enabled=.*/nifi.content.repository.archive.enabled=false/ conf/nifi.properties && exec ../scripts/start.sh")
        self.token = None
        self.token = wait("nifi login", self.login)
        listen = self.processor("ListenHTTP", {"Listening Port": "8081", "Base Path": "in"}, [])
        post = self.processor("InvokeHTTP", {"HTTP Method": "POST", "HTTP URL": f"http://{HOST}:{SINK}/"}, ["Original", "Response", "No Retry"])
        self.connect(listen, post, ["success"])
        self.connect(post, post, ["Retry", "Failure"])
        self.api("PUT", "/flow/process-groups/root", {"id": "root", "state": "RUNNING"})

    def api(self, method, path, body=None, form=False):
        # Self-signed certificate of a throwaway container on loopback.
        c = http.client.HTTPSConnection("localhost", UI, context=ssl._create_unverified_context(), timeout=30)
        data = urllib.parse.urlencode(body) if form else json.dumps(body) if body else None
        headers = {"Content-Type": "application/x-www-form-urlencoded" if form else "application/json"}
        if self.token:
            headers["Authorization"] = f"Bearer {self.token}"
        c.request(method, "/nifi-api" + path, data, headers)
        r = c.getresponse()
        text = r.read().decode()
        if r.status >= 300:
            raise RuntimeError(f"{method} {path}: {r.status} {text[:300]}")
        return text if form else json.loads(text)

    def login(self):
        return self.api("POST", "/access/token", {"username": "bench", "password": self.password}, form=True)

    def processor(self, kind, properties, done):
        return self.api("POST", "/process-groups/root/processors", {"revision": {"version": 0}, "component": {
            "type": f"org.apache.nifi.processors.standard.{kind}", "position": {"x": 0, "y": 0},
            "config": {"properties": properties, "autoTerminatedRelationships": done}}})["id"]

    def connect(self, source, target, relationships):
        group = self.api("GET", "/flow/process-groups/root")["processGroupFlow"]["id"]
        self.api("POST", "/process-groups/root/connections", {"revision": {"version": 0}, "component": {
            "source": {"id": source, "groupId": group, "type": "PROCESSOR"}, "destination": {"id": target, "groupId": group, "type": "PROCESSOR"},
            "selectedRelationships": relationships}})

    def post(self, body):
        try:
            self.conn = self.conn or http.client.HTTPConnection("127.0.0.1", LISTEN, timeout=30)
            self.conn.request("POST", "/in", body)
            r = self.conn.getresponse()
            r.read()
            return r.status == 200
        except (OSError, http.client.HTTPException):
            self.conn = None
            return False

    def send(self, ref, pad):
        body = json.dumps({"reference": ref, "pad": pad}).encode()
        wait("nifi accepts", lambda: self.post(body))
        return True

    def crash(self):
        sh("docker", "kill", "bench-nifi")
        sh("docker", "start", "bench-nifi")

    def rss_mb(self):
        value = sh("docker", "stats", "--no-stream", "--format", "{{.MemUsage}}", "bench-nifi").split()[0]
        return int(float(value[:-3]) * (1024 if value.endswith("GiB") else 1))

    def close(self):
        sh("docker", "rm", "-f", "-v", "bench-nifi")


def run(engine, name, count, rate, delay, pad, kill):
    Collector.seen, Collector.delay = collections.Counter(), delay
    accepted, peak, start = set(), engine.rss_mb(), time.time()
    for i in range(count):
        if kill and i == count // 2:
            engine.crash()
        if engine.send(f"{i}", "x" * pad):
            accepted.add(f"{i}")
        if rate and (ahead := start + i / rate - time.time()) > 0:
            time.sleep(ahead)
    sent = time.time() - start
    # Done when everything arrived, or when nothing moved for 15 s.
    last, moved = -1, time.time()
    while len(Collector.seen.keys() & accepted) < len(accepted) and time.time() - moved < 15:
        if len(Collector.seen) != last:
            last, moved = len(Collector.seen), time.time()
        peak = max(peak, engine.rss_mb())
        time.sleep(0.5)
    seen = Collector.seen
    print(f"| {engine.name} | {name} | {count} | {count - len(accepted)} | {len(accepted - seen.keys())} | "
          f"{sum(v - 1 for v in seen.values())} | {sent:.0f} s | {time.time() - start:.0f} s | {peak} MB |", flush=True)


if __name__ == "__main__":
    which = sys.argv[1] if len(sys.argv) > 1 else "all"
    server = http.server.ThreadingHTTPServer((HOST, SINK), Collector)
    server.handle_error = lambda *_: None  # A killed client resets its connection.
    threading.Thread(target=server.serve_forever, daemon=True).start()
    print("| Engine | Scenario | Sent | Refused, gone | Accepted, lost | Duplicates | Sending | Total | Peak memory |\n|---|---|---|---|---|---|---|---|---|", flush=True)
    for cls in [c for c in (Pnex, Nifi) if which in ("all", c.name.lower())]:
        engine = cls()
        try:
            # One event must cross the whole chain, or every loss below is the bench's own.
            engine.send("warmup", "")
            wait(f"{engine.name} end to end", lambda: Collector.seen["warmup"] > 0, 30)
            for scenario in SCENARIOS:
                run(engine, *scenario)
        finally:
            engine.close()
