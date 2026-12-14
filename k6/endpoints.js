// One user, one call at a time: which read is slow on its own, without load.
// The operations come from the API contract, so a new list is measured without a change here.
import { Trend } from 'k6/metrics';
import http from 'k6/http';
import { get, query } from './lib.js';

const spec = JSON.parse(open('../docs/contracts/openapi.json'));
// Not plain reads: downloads of a whole org, a scan of the local network, platform admin pages.
const SKIP = /\/(export|journal|lan-scan|verify)$|\/system\//;

const calls = [
  // Baselines: network + server, then + authentication and permissions.
  get('meta_version', '/api/v1/meta/version'),
  get('iam_me_permissions', '/api/v1/iam/me/permissions'),
  query('ontology_query', { limit: 500 }),
];
for (const [path, { get: op }] of Object.entries(spec.paths)) {
  if (!op || path.includes('{') || SKIP.test(path) || op.operationId === 'iam_me_permissions') continue;
  const p = op.parameters || [];
  const required = p.filter((x) => x.required).map((x) => x.name);
  if (required.join() !== 'X-Org-Id') continue;
  calls.push(get(op.operationId, path + (p.some((x) => x.name === 'limit') ? '?limit=100' : '')));
}

const ROUNDS = Number(__ENV.ROUNDS || 5);
export const options = {
  scenarios: { one_user: { executor: 'shared-iterations', vus: 1, iterations: ROUNDS * calls.length, maxDuration: '30m' } },
};

const wait = new Trend('call_wait', true);
const size = new Trend('call_bytes');
const status = new Trend('call_status');

// k6 only reports a tagged value that a threshold names.
options.thresholds = {};
for (const c of calls) {
  for (const m of ['call_wait', 'call_bytes', 'call_status']) options.thresholds[`${m}{op:${c[3].tags.name}}`] = ['max>=0'];
}

export default function () {
  const call = calls[__ITER % calls.length];
  const res = http.request(...call);
  const op = { op: call[3].tags.name };
  wait.add(res.timings.waiting, op);
  size.add(res.body ? res.body.length : 0, op);
  status.add(res.status, op);
}

export function handleSummary({ metrics }) {
  const of = (m, op) => metrics[`${m}{op:${op}}`].values;
  const rows = calls.map((c) => {
    const op = c[3].tags.name;
    return { op, ms: of('call_wait', op), kb: of('call_bytes', op).max / 1024, status: of('call_status', op).max };
  });
  rows.sort((a, b) => b.ms.med - a.ms.med);
  const line = (op, med, max, kb, st) => `${op.padEnd(40)}${med.padStart(9)}${max.padStart(9)}${kb.padStart(9)}${st.padStart(8)}\n`;
  let out = line('operation', 'med ms', 'max ms', 'KB', 'status');
  for (const r of rows) out += line(r.op, r.ms.med.toFixed(0), r.ms.max.toFixed(0), r.kb.toFixed(0), String(r.status));
  return { stdout: `\n${out}\n` };
}
