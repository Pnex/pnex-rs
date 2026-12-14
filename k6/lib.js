// Shared by the k6 scripts: target, credentials, read calls.
import http from 'k6/http';
import { fail } from 'k6';

const BASE = (__ENV.PNEX_URL || 'http://localhost:5150').replace(/\/+$/, '');
// An access key of a service account (one org, read-only), or a person's access token with PNEX_ORG.
const KEY = __ENV.PNEX_KEY;
const ORG = __ENV.PNEX_ORG ? { 'X-Org-Id': __ENV.PNEX_ORG } : {};
if (!KEY) throw new Error('PNEX_KEY is required: an access key (pnex_sk_...) of a service account, see k6/README.md');

const params = (name) => ({
  headers: { Authorization: `Bearer ${KEY}`, 'Content-Type': 'application/json', ...ORG },
  // `name` groups the URLs of one call: ids and offsets do not make new metrics.
  tags: { name },
  timeout: '120s',
});

export const get = (name, path) => ['GET', BASE + path, null, params(name)];
export const query = (name, body) => ['POST', `${BASE}/api/v1/ontology/query`, JSON.stringify(body), params(name)];

/** JSON of one call that the rest of the run needs. */
export function json(call) {
  const res = http.request(...call);
  if (res.status !== 200) fail(`${call[3].tags.name}: ${res.status} ${res.body}`);
  return res.json();
}

/** Every page of a list: the first one gives `count`, the others go together (`options.batch` at once). */
export function allPages(size, call) {
  const first = json(call(0));
  const rest = [];
  for (let offset = size; offset < first.count; offset += size) rest.push(call(offset));
  http.batch(rest);
  return first;
}
