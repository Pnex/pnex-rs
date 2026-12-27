// Thin REST client for test setup, assertions and cleanup.
//
// Tests drive features through the UI; the API only seeds preconditions,
// checks what the UI persisted, and removes what a test created.
import type { APIRequestContext, APIResponse } from '@playwright/test';
import { BASE_URL } from './env.ts';

export interface Page<T> {
  count: number;
  results: T[];
}

export class ApiError extends Error {
  constructor(
    readonly method: string,
    readonly path: string,
    readonly status: number,
    readonly body: string,
  ) {
    super(`${method} ${path} -> ${status} ${body.slice(0, 300)}`);
  }
}

export class Api {
  constructor(
    private readonly request: APIRequestContext,
    private readonly access: string,
    readonly orgId?: number,
  ) {}

  /** Same client scoped to another org (`X-Org-Id`). */
  forOrg(orgId: number): Api {
    return new Api(this.request, this.access, orgId);
  }

  private headers(): Record<string, string> {
    const h: Record<string, string> = { Authorization: `Bearer ${this.access}` };
    if (this.orgId != null) h['X-Org-Id'] = String(this.orgId);
    return h;
  }

  private async send(method: string, path: string, data?: unknown): Promise<APIResponse> {
    const res = await this.request.fetch(`${BASE_URL}/api/v1${path}`, {
      method,
      headers: this.headers(),
      data,
      // A pack install makes thousands of queries: seconds at best, more on a busy machine.
      timeout: path.endsWith('/install') ? 60_000 : undefined,
    });
    if (!res.ok()) throw new ApiError(method, path, res.status(), await res.text());
    return res;
  }

  async get<T = any>(path: string): Promise<T> {
    return (await this.send('GET', path)).json();
  }

  async post<T = any>(path: string, data?: unknown): Promise<T> {
    const res = await this.send('POST', path, data);
    return res.status() === 204 ? (undefined as T) : res.json();
  }

  async put<T = any>(path: string, data?: unknown): Promise<T> {
    const res = await this.send('PUT', path, data);
    return res.status() === 204 ? (undefined as T) : res.json();
  }

  /** Path of an update with the revision of the item now (api.md D1569). */
  async fresh(path: string): Promise<string> {
    const item = path === '/profile' ? (await this.get('/user-info')).profile : await this.get(path);
    return `${path}?expected_revision=${item.revision}`;
  }

  async patch<T = any>(path: string, data?: unknown): Promise<T> {
    const res = await this.send('PATCH', path, data);
    return res.status() === 204 ? (undefined as T) : res.json();
  }

  /** Raw upload (octet-stream body, metadata in the query string). */
  async upload<T = any>(path: string, body: Buffer, contentType = 'application/octet-stream'): Promise<T> {
    const res = await this.request.fetch(`${BASE_URL}/api/v1${path}`, {
      method: 'POST',
      headers: { ...this.headers(), 'Content-Type': contentType },
      data: body,
    });
    if (!res.ok()) throw new ApiError('POST', path, res.status(), await res.text());
    return res.json();
  }

  /** Raw body of a GET (binary downloads). */
  async download(path: string): Promise<Buffer> {
    return (await this.send('GET', path)).body();
  }

  async delete(path: string): Promise<void> {
    await this.send('DELETE', path);
  }

  /** Every item of a paginated list (`{ count, results }`). */
  async list<T = any>(path: string): Promise<T[]> {
    const sep = path.includes('?') ? '&' : '?';
    const out: T[] = [];
    for (let offset = 0; ; ) {
      const page = await this.get<Page<T>>(`${path}${sep}limit=100&offset=${offset}`);
      out.push(...page.results);
      offset += page.results.length;
      if (!page.results.length || offset >= page.count) return out;
    }
  }

  /** Items of a list whose `name` starts with `prefix`. */
  async named<T extends { name: string }>(path: string, prefix: string): Promise<T[]> {
    return (await this.list<T>(path)).filter((r) => r.name?.startsWith(prefix));
  }
}

/**
 * Collections emptied by `sweep()`. The test org belongs to the suite, so
 * the global setup sweeps it whole (`prefix = ''`); a test may sweep its own
 * prefix to stay independent of its neighbours.
 */
export const SWEPT_COLLECTIONS = [
  '/functions',
  '/flows',
  '/dashboards',
  '/charts',
  '/detection-rules',
  '/fluid-mixtures',
  '/notify/channels',
  '/notify/templates',
  '/secrets',
  // Tours and annotation sets reference media: delete them first.
  '/tours',
  '/annotation-layers',
  '/media',
  '/firmware-projects',
  '/instructions',
  // Access management (iam.md): their assignments go with them.
  '/iam/service-accounts',
  '/iam/teams',
  '/iam/roles',
] as const;

/** Collections without a name field, emptied whole by the global setup. */
export const SWEPT_REFERENTIALS = ['/edge/wifi-credentials', '/edge/hosts', '/pois'] as const;

export async function sweep(api: Api, prefix: string): Promise<void> {
  // Referentials first: Wi-Fi credentials hold vault secrets.
  if (!prefix) {
    for (const path of SWEPT_REFERENTIALS) {
      const items = await api.list<{ id: number | string }>(path).catch(() => []);
      for (const it of items) await api.delete(`${path}/${it.id}`).catch(() => {});
    }
  }
  // Ontology objects of earlier runs: archived (DELETE), which drops them
  // from queries and pickers. Mirrors of native resources (`system`) follow
  // their resource. Pages of 500, until none is left.
  if (!prefix) {
    for (let round = 0; round < 20; round++) {
      const res = await api
        .post<{ rows: { object: { id: string; title: string; system: boolean } }[] }>('/ontology/query', {
          text: 'e2e-',
          limit: 500,
        })
        .catch(() => ({ rows: [] }));
      const doomed = res.rows.map((r) => r.object).filter((o) => o.title.startsWith('e2e-') && !o.system);
      if (doomed.length === 0) break;
      let archived = 0;
      for (const o of doomed) {
        if (await api.delete(`/ontology/objects/${o.id}`).then(() => true, () => false)) archived++;
      }
      if (archived === 0) break;
    }
  }
  const geo = await api.list<{ id: string; name: string }>('/geo/providers').catch(() => []);
  for (const p of geo.filter((g) => g.name.startsWith(prefix))) {
    await api.delete(`/geo/providers/${p.id}`).catch(() => {});
  }
  for (const path of SWEPT_COLLECTIONS) {
    let items: { id: number | string; name: string }[];
    try {
      items = await api.named(path, prefix);
    } catch {
      continue;
    }
    for (const it of items) await api.delete(`${path}/${it.id}`).catch(() => {});
  }
}
