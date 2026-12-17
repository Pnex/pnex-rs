#!/usr/bin/env python3
"""Isolation of the flows of one pnex-flow-runtime. Stdlib only, Linux only.

  benches/flow-isolation/run.py [threads|memory|crash|cost]     (PNEX_BIN = the runtime binary)

threads: how many flows with one JS function start under the production memory limit.
memory:  one org fills the JS heaps its nodes are allowed; does the flow of another org survive?
crash:   one flow is killed over and over; do the others go on, and does it come back?
cost:    memory of n flows, all processes of the runtime together.
"""
import json, os, resource, signal, subprocess, sys, tempfile, threading, time

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "../.."))
PNEX_BIN = os.environ.get("PNEX_BIN", f"{ROOT}/target/release/pnex-flow-runtime")
CAP = 4096 * 1024 * 1024  # PNEX_FLOW_RUNTIME_MAX_MEMORY_MB, default of the supervisor.


def flow(fid, func=None, repeat="1"):
    tab = f"pnexflow{fid}"
    nodes = [
        {"id": tab, "type": "tab", "label": tab, "pnex_flow_id": fid},
        {"id": f"i{fid}", "type": "inject", "z": tab, "props": [{"p": "payload"}], "repeat": repeat, "once": True,
         "payload": "x", "payloadType": "str", "wires": [[f"f{fid}" if func else f"d{fid}"]]},
        {"id": f"d{fid}", "type": "debug", "z": tab, "active": True, "tosidebar": True, "console": False,
         "complete": "payload", "wires": []},
    ]
    if func:
        nodes.append({"id": f"f{fid}", "type": "function", "z": tab, "outputs": 1, "func": func, "wires": [[f"d{fid}"]]})
    return nodes


class Runtime:
    def __init__(self, nodes, cap=CAP):
        self.home = tempfile.mkdtemp(prefix="bench-iso-")
        with open(f"{self.home}/flows.json", "w") as f:
            json.dump(nodes, f)
        self.started, self.ready, self.debug, self.errors = 0, False, {}, []
        # Only the runtime gets the cap, as in the supervisor.
        self.proc = subprocess.Popen(
            [PNEX_BIN, f"{self.home}/flows.json", "--home", self.home],
            env={"PATH": os.environ["PATH"], "PNEX_FLOW_LOG": "error"}, text=True,
            stdout=subprocess.PIPE, stderr=open(f"{self.home}/log", "w"),
            preexec_fn=(lambda: resource.setrlimit(resource.RLIMIT_DATA, (cap, cap))) if cap else None)
        threading.Thread(target=self.pump, daemon=True).start()

    def pump(self):
        for line in self.proc.stdout:
            event = json.loads(line)
            if event["event"] == "flow_started":
                self.started += 1
            elif event["event"] == "started":
                self.ready = True
            elif event["event"] == "flow_error":
                self.errors.append(event)
            elif event["event"] == "debug":
                self.debug[event["flow"]] = time.time()

    def wait_ready(self, seconds=120):
        end = time.time() + seconds
        while time.time() < end and not self.ready and self.proc.poll() is None:
            time.sleep(0.05)

    def pids(self):
        with open(f"/proc/{self.proc.pid}/task/{self.proc.pid}/children") as f:
            direct = f.read().split()
        for task in os.listdir(f"/proc/{self.proc.pid}/task"):
            with open(f"/proc/{self.proc.pid}/task/{task}/children") as f:
                direct += f.read().split()
        return [str(self.proc.pid), *sorted(set(direct))]

    def memory_mb(self):
        out = {"processes": 0, "Pss": 0, "Private_Dirty": 0}
        for pid in self.pids():
            with open(f"/proc/{pid}/smaps_rollup") as f:
                out["processes"] += 1
                for line in f:
                    key, _, value = line.partition(":")
                    if key in ("Pss", "Private_Dirty"):
                        out[key] += int(value.split()[0])
        return {k: v if k == "processes" else v // 1024 for k, v in out.items()}

    def log(self):
        with open(f"{self.home}/log") as f:
            return f.read()

    def close(self):
        if self.proc.poll() is None:
            self.proc.send_signal(signal.SIGKILL)
        self.proc.wait()


def report(rt, **row):
    code = rt.proc.poll()
    row |= {"exit": code, "flows_with_output": len(rt.debug), "errors": len(rt.errors)}
    print(json.dumps(row | (rt.memory_mb() if code is None else {})), flush=True)


def threads():
    for n in (50, 500, 2000):
        start = time.time()
        rt = Runtime([x for i in range(1, n + 1) for x in flow(i, "return msg;", "5")])
        rt.wait_ready()
        ready = round(time.time() - start, 1)
        time.sleep(12)
        report(rt, flows=n, ready_s=ready)
        rt.close()


def memory():
    # 100 MiB kept per node, under the 128 MiB QuickJS limit: no node breaks its own rule.
    hog = "if (!globalThis.k) { globalThis.k = []; for (let i = 0; i < 100; i++) { globalThis.k.push(new Uint8Array(1048576).fill(1)); } } return msg;"
    for n in (40, 100):
        rt = Runtime(flow(1) + [x for i in range(2, n + 2) for x in flow(i, hog)])
        rt.wait_ready()
        time.sleep(15)
        report(rt, hog_flows=n, healthy_flow_alive=time.time() - rt.debug.get(1, 0) < 3)
        rt.close()


def crash():
    rt = Runtime([x for i in range(1, 101) for x in flow(i, "return msg;")])
    rt.wait_ready()
    time.sleep(3)
    for _ in range(4):
        victim = next(p for p in rt.pids()[1:] if "/flow-7/" in open(f"/proc/{p}/cmdline").read())
        os.kill(int(victim), signal.SIGKILL)
        killed = time.time()
        while rt.debug.get(7, 0) < killed:
            time.sleep(0.01)
        back = time.time() - killed
        others = sum(time.time() - at < 2.5 for fid, at in rt.debug.items() if fid != 7)
        print(json.dumps({"back_s": round(back, 2), "others_alive": others, "error": rt.errors[-1]["error"]}), flush=True)
    rt.close()


def cost():
    for name, func in (("inject > debug", None), ("inject > function JS > debug", "return msg;")):
        for n in (1, 10, 100):
            rt = Runtime([x for i in range(1, n + 1) for x in flow(i, func)], 0)
            rt.wait_ready()
            time.sleep(5)
            report(rt, flow=name, flows=n)
            rt.close()


if __name__ == "__main__":
    for name in sys.argv[1:] or ["threads", "memory", "crash", "cost"]:
        print(f"== {name}", flush=True)
        {"threads": threads, "memory": memory, "crash": crash, "cost": cost}[name]()
