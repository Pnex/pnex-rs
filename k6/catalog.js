// A client that reads its whole catalogue when it starts, then opens objects one by one:
// every object of TYPE (and what LINK reaches from them), every point of the map,
// OPEN objects with their graph, then the change feed.
import { group } from 'k6';
import http from 'k6/http';
import { allPages, get, json, query } from './lib.js';

const TYPE = __ENV.TYPE;
if (!TYPE) throw new Error('TYPE is required: the key of the object type to read');
const LINK = __ENV.LINK; // `<link type>:<in|out>`
const PARALLEL = Number(__ENV.PARALLEL || 8); // Pages one client asks at once.
const OPEN = Number(__ENV.OPEN || 10);
const FEED_PAGES = Number(__ENV.FEED_PAGES || 10);
const CLIENTS = Number(__ENV.CLIENTS || 1);

const STEPS = ['objects', ...(LINK ? ['linked'] : []), 'pois', 'changes', 'open'];
const CALLS = ['ontology_query', ...(LINK ? ['ontology_query_linked'] : []), 'pois_list', 'ontology_changes_list', 'ontology_objects_get', 'ontology_objects_graph'];
export const options = {
  scenarios: { start: { executor: 'per-vu-iterations', vus: CLIENTS, iterations: 1, maxDuration: '30m' } },
  batch: PARALLEL,
  batchPerHost: PARALLEL,
  summaryTrendStats: ['count', 'med', 'p(95)', 'max'],
  thresholds: {
    http_req_failed: ['rate<0.01'],
    // Named so that the summary shows each step and each call.
    ...Object.fromEntries(STEPS.map((s) => [`group_duration{group:::${s}}`, ['max>=0']])),
    ...Object.fromEntries(CALLS.map((c) => [`http_req_duration{name:${c}}`, ['max>=0']])),
  },
};

export default function () {
  let first;
  group('objects', () => {
    first = allPages(500, (offset) => query('ontology_query', { type_key: TYPE, limit: 500, offset }));
  });
  if (LINK) {
    const [link_type, direction] = LINK.split(':');
    group('linked', () => {
      allPages(500, (offset) => query('ontology_query_linked', { type_key: TYPE, traverse: [{ link_type, direction }], limit: 500, offset }));
    });
  }
  group('pois', () => {
    allPages(100, (offset) => get('pois_list', `/api/v1/pois?limit=100&offset=${offset}`));
  });
  group('open', () => {
    for (const { object } of first.rows.slice(0, OPEN)) {
      const path = `/api/v1/ontology/objects/${object.id}`;
      http.batch([get('ontology_objects_get', path), get('ontology_objects_graph', `${path}/graph?depth=2`)]);
    }
  });
  // Last: a 410 of the feed stops the client.
  group('changes', () => {
    let since = '0';
    for (let i = 0; i < FEED_PAGES && since; i++) {
      const page = json(get('ontology_changes_list', `/api/v1/ontology/changes?since=${since}&limit=1000`));
      since = page.more ? page.next : null;
    }
  });
}
