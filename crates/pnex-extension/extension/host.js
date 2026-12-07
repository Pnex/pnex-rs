// Browser glue of the PNeX browser agent: thin wrappers over the extension
// APIs, WebCrypto and IndexedDB. Every decision lives in the Rust code
// (src/), compiled to wasm; this file only reaches what wasm cannot.

// The page side of navigation rules, the same file the server browser plays
// (D780). Absolute: wasm-bindgen moves this module under pkg/snippets/.
import * as rulePage from "/rule_page.js";

const api = globalThis.browser ?? globalThis.chrome;

/** Longest wait for a script injected in a tab before it counts as failed. */
const EXEC_TIMEOUT_MS = 20000;

/**
 * `scripting.executeScript` bounded in time: a tab that never answers (frozen,
 * discarded, stuck navigation) fails with `tab-timeout` instead of hanging the
 * mission forever.
 */
function exec(details) {
  let timer;
  const timeout = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error("tab-timeout")), EXEC_TIMEOUT_MS);
  });
  // The agent's tabs are loaded before any read: waiting for "document_idle"
  // (idle tasks, throttled in a hidden tab) only delays or hangs it.
  const run = api.scripting.executeScript({ injectImmediately: true, ...details });
  return Promise.race([run, timeout])
    .catch((e) => {
      // A tab that stopped answering stays broken (frozen by the browser's
      // energy saver): close it so the next run starts in a fresh one.
      if (e?.message === "tab-timeout") close_tab(details.target.tabId);
      throw e;
    })
    .finally(() => clearTimeout(timer));
}

// ── HTTP ────────────────────────────────────────────────────────────────

/**
 * Returns JSON text `{"status": n, "body": "..."}`; throws on network errors.
 * `extra`: JSON object of more headers (signed uploads), or "".
 */
export async function http(method, url, bearer, org, body, extra) {
  const headers = extra ? JSON.parse(extra) : {};
  if (bearer) headers["Authorization"] = `Bearer ${bearer}`;
  if (org) headers["X-Org-Id"] = org;
  if (body) headers["Content-Type"] = "application/json";
  const res = await fetch(url, { method, headers, body: body || undefined, credentials: "omit" });
  return JSON.stringify({ status: res.status, body: await res.text() });
}

export function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

export function now_ms() {
  return Date.now();
}

/** `n` random bytes, base64url without padding. */
export function random_b64(n) {
  return b64url(crypto.getRandomValues(new Uint8Array(n)));
}

/** SHA-256 of a string, base64url without padding (PKCE S256). */
export async function sha256_b64(text) {
  return b64url(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text))));
}

function b64url(bytes) {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

// ── Storage ─────────────────────────────────────────────────────────────

export async function store_get(key) {
  const got = await api.storage.local.get(key);
  return got[key] ?? null;
}

export async function store_set(key, value) {
  await api.storage.local.set({ [key]: value });
}

export async function store_remove(key) {
  await api.storage.local.remove(key);
}

/** Live state for the options page (session storage: gone with the browser). */
// Mission traces in the service worker console, switched on from the options page.
const DEBUG_KEY = "pnex.debug";
let debug = false;
api.storage.local.get(DEBUG_KEY).then((r) => (debug = !!r[DEBUG_KEY]), () => {});
api.storage.onChanged.addListener((changes, area) => {
  if (area === "local" && DEBUG_KEY in changes) debug = !!changes[DEBUG_KEY].newValue;
});

export function debug_log(line) {
  if (debug) console.log(line);
}

export function set_status(json) {
  api.storage.session?.set({ "pnex.status": json }).catch(() => {});
}

/** `server.json` shipped in the zip by the PNeX server it was downloaded from. */
export async function bundled_server() {
  try {
    const res = await fetch(api.runtime.getURL("server.json"));
    return res.ok ? (await res.json()).server ?? null : null;
  } catch {
    return null;
  }
}

// ── Install key (D266): ECDSA P-256, private key never extractable ──────

function keyStore() {
  return new Promise((resolve, reject) => {
    const req = indexedDB.open("pnex-agent", 1);
    req.onupgradeneeded = () => req.result.createObjectStore("keys");
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
}

function idb(db, mode, run) {
  return new Promise((resolve, reject) => {
    const req = run(db.transaction("keys", mode).objectStore("keys"));
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
}

async function installPair() {
  const db = await keyStore();
  let pair = await idb(db, "readonly", (s) => s.get("install"));
  if (!pair) {
    pair = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, false, ["sign", "verify"]);
    await idb(db, "readwrite", (s) => s.put(pair, "install"));
  }
  return pair;
}

/** Raw public key (65 bytes), base64url. */
export async function install_key() {
  const pair = await installPair();
  return b64url(new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey)));
}

/** ECDSA P-256 SHA-256 signature (64 bytes r‖s), base64url. */
export async function sign(message) {
  const pair = await installPair();
  const sig = await crypto.subtle.sign(
    { name: "ECDSA", hash: "SHA-256" },
    pair.privateKey,
    new TextEncoder().encode(message),
  );
  return b64url(new Uint8Array(sig));
}

/** What the browser tells about itself (JSON of `AgentFingerprint`). */
export function fingerprint() {
  const ua = navigator.userAgentData;
  const brands = (ua?.brands ?? []).filter((b) => !/Not.?A.?Brand/i.test(b.brand));
  // "Google Chrome", "Microsoft Edge"… before the "Chromium" every one lists.
  const brand = brands.find((b) => b.brand !== "Chromium") ?? brands[0];
  const firefox = /Firefox\/([\d.]+)/.exec(navigator.userAgent);
  return JSON.stringify({
    browser: brand?.brand ?? (firefox ? "Firefox" : ""),
    browser_version: brand?.version ?? firefox?.[1] ?? "",
    os: ua?.platform ?? navigator.platform ?? "",
    arch: "",
    language: navigator.language ?? "",
    timezone: Intl.DateTimeFormat().resolvedOptions().timeZone ?? "",
    screen: globalThis.screen ? `${screen.width}x${screen.height}` : "",
    extension_version: api.runtime.getManifest().version,
  });
}

// ── Tabs ────────────────────────────────────────────────────────────────

/** Foreground tab (sign-in). */
export async function open_tab(url) {
  return (await api.tabs.create({ url, active: true })).id;
}

export async function close_tab(id) {
  await api.tabs.remove(id).catch(() => {});
}

function loaded(id, timeoutMs) {
  return new Promise((resolve) => {
    const done = () => {
      api.tabs.onUpdated.removeListener(listener);
      clearTimeout(timer);
      resolve();
    };
    const listener = (tabId, info) => {
      if (tabId === id && info.status === "complete") done();
    };
    const timer = setTimeout(done, timeoutMs);
    api.tabs.onUpdated.addListener(listener);
  });
}

/**
 * The agent's tab of a platform (D255): navigates the existing one, or opens
 * a background tab in the "PNeX" group. Resolves once loaded (30 s cap).
 */
export async function agent_tab(id, url) {
  let tab = null;
  if (id >= 0) tab = await api.tabs.get(id).catch(() => null);
  // The caller's id map dies with the agent session (reconnect, worker restart):
  // reuse the tab this agent already opened on the same site instead of leaking one.
  tab ??= await ownTabOn(url);
  // A frozen or discarded tab runs no script: replace it.
  if (tab && (tab.frozen || tab.discarded)) {
    await close_tab(tab.id);
    tab = null;
  }
  const wait = (tabId) => loaded(tabId, 30000);
  if (tab) {
    const ready = wait(tab.id);
    await api.tabs.update(tab.id, { url });
    await ready;
    return tab.id;
  }
  tab = await api.tabs.create({ url, active: false });
  const ready = wait(tab.id);
  await groupTab(tab.id);
  await remember(tab.id);
  await ready;
  return tab.id;
}

const hostOf = (url) => {
  try {
    return new URL(url).hostname;
  } catch {
    return "";
  }
};

/** Ids of the tabs this agent opened; storage.session outlives the worker, not the browser (like tab ids). */
async function ownTabs() {
  const { "pnex.tabs": ids } = await api.storage.session.get("pnex.tabs");
  return ids ?? [];
}

async function remember(tabId) {
  await api.storage.session.set({ "pnex.tabs": [...(await ownTabs()), tabId] });
}

/** A still-open tab of this agent on the host of `url`; forgets the closed ones. */
async function ownTabOn(url) {
  const host = hostOf(url);
  const alive = [];
  let found = null;
  for (const id of await ownTabs()) {
    const tab = await api.tabs.get(id).catch(() => null);
    if (!tab) continue;
    alive.push(id);
    if (!found && host && hostOf(tab.url ?? tab.pendingUrl ?? "") === host) found = tab;
  }
  await api.storage.session.set({ "pnex.tabs": alive });
  return found;
}

async function groupTab(tabId) {
  if (!api.tabs.group || !api.tabGroups) return; // Firefox: no tab groups
  try {
    const { "pnex.group": known } = await api.storage.session.get("pnex.group");
    const exists = known != null && (await api.tabGroups.get(known).catch(() => null));
    const groupId = await api.tabs.group(exists ? { groupId: known, tabIds: [tabId] } : { tabIds: [tabId] });
    // Kept expanded: the tabs of a collapsed group often freeze, and a frozen tab runs no script.
    await api.tabGroups.update(groupId, exists ? { collapsed: false } : { title: "PNeX", color: "blue", collapsed: false });
    if (!exists) await api.storage.session.set({ "pnex.group": groupId });
  } catch {
    // Grouping is cosmetic.
  }
}

/** Reads one element of the tab: JSON `{"found": bool, "value": "..."}`. */
export async function read_value(tabId, selector, attr) {
  const [result] = await exec({
    target: { tabId },
    args: [selector, attr],
    func: (sel, how) => {
      const el = document.querySelector(sel);
      if (!el) return { found: false, value: "" };
      const value = how.startsWith("attr:") ? el.getAttribute(how.slice(5)) ?? "" : el.textContent ?? "";
      return { found: true, value: value.trim().slice(0, 256) };
    },
  });
  return JSON.stringify(result?.result ?? { found: false, value: "" });
}

/** Readable text of the tab: JSON `{"url", "title", "text"}` (1 MB cap). */
export async function read_page(tabId) {
  const [result] = await exec({
    target: { tabId },
    func: () => ({
      url: location.href,
      title: document.title ?? "",
      text: (document.body?.innerText ?? "").slice(0, 1000000),
    }),
  });
  return JSON.stringify(result?.result ?? { url: "", title: "", text: "" });
}

/** Scrolls the tab by most of a screen, like a reader would. */
export async function scroll(tabId) {
  await exec({
    target: { tabId },
    // Recent browsers return a promise from scrollBy/scrollTo that settles when
    // the scroll ends, never in a hidden tab: returning it hung executeScript.
    // "smooth" never animates there either.
    func: () => {
      window.scrollBy({ top: Math.round(window.innerHeight * 0.8), behavior: "instant" });
    },
  });
}

/** A global the page set before any request (named by the plan), JSON or "null". */
export async function read_page_global(tabId, name) {
  if (!/^[A-Za-z_$][\w$]*$/.test(name)) return "null";
  const [result] = await exec({
    target: { tabId },
    world: "MAIN",
    args: [name],
    func: (n) => {
      try {
        return JSON.stringify(window[n] ?? null);
      } catch {
        return "null";
      }
    },
  });
  return result?.result ?? "null";
}

/** Text of a URL the extension may read (a caption track); throws on HTTP errors. */
export async function fetch_text(url) {
  const res = await fetch(url, { credentials: "omit" });
  if (!res.ok) throw new Error(`fetch ${res.status}`);
  return res.text();
}

// Downloaded files stay on this side: wasm only signs their digest.
const blobs = new Map();
let nextBlob = 1;

/** Downloads `url`: JSON `{"id", "sha256", "size"}` (hex digest); throws on HTTP errors. */
export async function fetch_blob(url, maxBytes) {
  const res = await fetch(url, { credentials: "omit" });
  if (!res.ok) throw new Error(`download ${res.status}`);
  const bytes = new Uint8Array(await res.arrayBuffer());
  if (bytes.length === 0 || bytes.length > maxBytes) throw new Error(`size ${bytes.length}`);
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  const id = nextBlob++;
  blobs.set(id, bytes);
  const sha256 = Array.from(digest, (b) => b.toString(16).padStart(2, "0")).join("");
  return JSON.stringify({ id, sha256, size: bytes.length });
}

/** Keeps bytes for an upload: JSON `{"id", "sha256", "size"}` (hex digest). */
async function keep(bytes) {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  const id = nextBlob++;
  blobs.set(id, bytes);
  const sha256 = Array.from(digest, (b) => b.toString(16).padStart(2, "0")).join("");
  return JSON.stringify({ id, sha256, size: bytes.length });
}

/** A text (UTF-8) kept for an upload. */
export async function text_blob(text) {
  return keep(new TextEncoder().encode(text));
}

/**
 * Full-page screenshot of the tab (D310): scrolls screen by screen, captures
 * each with captureVisibleTab (at most 2 a second, the browser quota) and
 * stitches them into one PNG, cut at `maxCss` CSS pixels (and the canvas
 * limit). No chrome.debugger. Brings the tab to the front: a capture sees
 * only the visible tab.
 */
export async function capture_full_page(tabId, maxCss) {
  const tab = await api.tabs.update(tabId, { active: true });
  if (tab?.windowId != null) await api.windows.update(tab.windowId, { focused: true }).catch(() => {});
  const [first] = await exec({
    target: { tabId },
    func: () => ({ h: document.documentElement.scrollHeight, vh: innerHeight, w: innerWidth, dpr: devicePixelRatio || 1 }),
  });
  const d = first?.result;
  if (!d || !d.vh) throw new Error("no page");
  const height = Math.min(d.h, maxCss, Math.floor(32000 / d.dpr));
  const canvas = new OffscreenCanvas(Math.round(d.w * d.dpr), Math.round(height * d.dpr));
  const ctx = canvas.getContext("2d");
  for (let y = 0; y < height; y += d.vh) {
    const top = Math.min(y, Math.max(0, height - d.vh));
    await exec({ target: { tabId }, args: [top], func: (t) => {
      window.scrollTo(0, t);
    } });
    await sleep(600);
    const url = await api.tabs.captureVisibleTab(tab.windowId, { format: "png" });
    const bmp = await createImageBitmap(await (await fetch(url)).blob());
    ctx.drawImage(bmp, 0, Math.round(top * d.dpr));
    bmp.close();
  }
  await exec({ target: { tabId }, func: () => {
    window.scrollTo(0, 0);
  } });
  const png = await canvas.convertToBlob({ type: "image/png" });
  return keep(new Uint8Array(await png.arrayBuffer()));
}

/** The rendered DOM without scripts, frames, embeds nor inline handlers (5 MB cap). */
export async function read_clean_html(tabId) {
  const [result] = await exec({
    target: { tabId },
    func: () => {
      const root = document.documentElement.cloneNode(true);
      root.querySelectorAll("script,iframe,frame,frameset,object,embed,noscript,template").forEach((e) => e.remove());
      for (const el of root.querySelectorAll("*")) {
        for (const a of [...el.attributes]) {
          if (a.name.startsWith("on") || /^\s*javascript:/i.test(a.value)) el.removeAttribute(a.name);
        }
      }
      return ("<!doctype html>\n" + root.outerHTML).slice(0, 5000000);
    },
  });
  return keep(new TextEncoder().encode(result?.result ?? ""));
}

/** Links of the tab, absolute, without fragment: JSON array (2,000 at most). */
export async function read_links(tabId) {
  const [result] = await exec({
    target: { tabId },
    func: () => {
      const out = new Set();
      for (const a of document.querySelectorAll("a[href]")) {
        try {
          const u = new URL(a.getAttribute("href"), location.href);
          u.hash = "";
          out.add(u.href);
        } catch {}
        if (out.size >= 2000) break;
      }
      return [...out];
    },
  });
  return JSON.stringify(result?.result ?? []);
}

/** POSTs a downloaded file, then forgets it: JSON `{"status", "body"}`. */
export async function upload_blob(id, url, bearer, extra, contentType) {
  const bytes = blobs.get(id);
  blobs.delete(id);
  if (!bytes) throw new Error("no such download");
  const headers = { ...JSON.parse(extra), Authorization: `Bearer ${bearer}`, "Content-Type": contentType };
  const res = await fetch(url, { method: "POST", headers, body: bytes, credentials: "omit" });
  return JSON.stringify({ status: res.status, body: await res.text() });
}

/** Origin pattern of a page (`https://host/*`). */
function originOf(url) {
  return `${new URL(url).origin}/*`;
}

export async function has_origin(url) {
  // A pattern with a wildcard host (`https://*.tiktok.com/`) is asked as is.
  const origin = url.includes("*") ? `${url.replace(/\/+$/, "")}/*` : originOf(url);
  return api.permissions.contains({ origins: [origin] });
}

/** Brings the agent's tab and its window to the front (D269). */
export async function focus_tab(tabId) {
  const tab = await api.tabs.update(tabId, { active: true });
  if (tab?.windowId != null) await api.windows.update(tab.windowId, { focused: true }).catch(() => {});
}

/** Whether the page of the tab is visible (`document.visibilityState`). */
export async function is_tab_visible(tabId) {
  const [result] = await exec({
    target: { tabId },
    func: () => document.visibilityState === "visible",
  });
  return result?.result === true;
}

// ── Recording (recorder.js in the tab, chunks gathered by background.js) ──

globalThis.__pnexRecordings ??= new Map();

/** Starts recording the tab's video; resolves once the recorder is asked. */
export async function start_recording(tabId, id, maxMs, bitrate, live, maxBytes, fromMs) {
  globalThis.__pnexRecordings.set(id, { chunks: [], size: 0, max: maxBytes, done: false, reason: null });
  await exec({ target: { tabId }, files: ["recorder.js"] });
  await api.tabs.sendMessage(tabId, { t: "pnex-record", id, maxMs, bitrate, live, fromMs });
}

/** JSON `{"done", "reason", "size"}` of a recording. */
export function recording_state(id) {
  const rec = globalThis.__pnexRecordings.get(id);
  return JSON.stringify(rec ? { done: rec.done, reason: rec.reason, size: rec.size } : { done: true, reason: "lost", size: 0 });
}

/** Turns a finished recording into a download (see upload_blob): JSON `{"id", "sha256", "size"}`. */
export async function recording_to_blob(id) {
  const rec = globalThis.__pnexRecordings.get(id);
  globalThis.__pnexRecordings.delete(id);
  if (!rec || rec.chunks.length === 0) throw new Error("empty recording");
  const bytes = new Uint8Array(rec.chunks.reduce((n, c) => n + c.length, 0));
  let at = 0;
  for (const c of rec.chunks) {
    bytes.set(c, at);
    at += c.length;
  }
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  const blobId = nextBlob++;
  blobs.set(blobId, bytes);
  const sha256 = Array.from(digest, (b) => b.toString(16).padStart(2, "0")).join("");
  return JSON.stringify({ id: blobId, sha256, size: bytes.length });
}

// ── Websocket ───────────────────────────────────────────────────────────

const sockets = new Map();
let nextSocket = 1;

/** Opens a websocket; resolves with its handle once open, rejects on failure. */
export function ws_open(url, onText, onClose) {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(url);
    const id = nextSocket++;
    let open = false;
    ws.onopen = () => {
      open = true;
      sockets.set(id, ws);
      resolve(id);
    };
    ws.onmessage = (e) => {
      if (typeof e.data === "string") onText(e.data);
    };
    ws.onclose = (e) => {
      sockets.delete(id);
      if (open) onClose(e.code);
      else reject(new Error(`websocket closed (${e.code})`));
    };
  });
}

export function ws_send(id, text) {
  sockets.get(id)?.send(text);
}

/** Closes without calling back: the wasm closures may be gone by then. */
export function ws_close(id) {
  const ws = sockets.get(id);
  if (!ws) return;
  ws.onmessage = null;
  ws.onclose = null;
  sockets.delete(id);
  ws.close();
}

// ── Navigation rules (D780) ─────────────────────────────────────────────

const RULE_FUNCTIONS = new Set([
  "pnexFind", "pnexClick", "pnexType", "pnexPress", "pnexCards", "pnexSelectorText", "pnexCount",
]);

/** Calls one function of the page side of a rule in the tab: JSON of its result. */
export async function rule_call(tabId, name, args) {
  if (!RULE_FUNCTIONS.has(name)) throw new Error("unknown rule function");
  const [result] = await exec({ target: { tabId }, func: rulePage[name], args: JSON.parse(args) });
  return JSON.stringify(result?.result ?? null);
}

/** After an action that may navigate: a pause, then the load if one started (30 s cap). */
export async function settle(tabId, ms) {
  await sleep(ms);
  const tab = await api.tabs.get(tabId).catch(() => null);
  if (tab && tab.status === "loading") await loaded(tabId, 30000);
}
