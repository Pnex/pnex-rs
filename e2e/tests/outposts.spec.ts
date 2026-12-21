// Outposts (it-operations.md D1018, D1029, D1325): declared from the list, with a code
// shown once, then managed and revoked from their page. Worst case (break-ui): served rows
// with the longest names, every state of a read, and a wide result.
import { expect, test } from '../src/fixtures.ts';

const ID = '00000000-0000-4000-8000-000000000001';
const LONG = 'a-very-long-environment-name-that-fills-its-sixty-four-bytes-end';
const outpost = (i: number, environment: string) => ({
  id: `00000000-0000-4000-8000-${String(i).padStart(12, '0')}`,
  environment,
  keep_rows_hours: 24,
  llm_rows: false,
  online: i % 3 === 1,
  policy_digest: i % 3 ? 'd'.repeat(64) : null,
  outpost_version: i % 3 ? '0.1.0' : null,
  last_seen_at: i % 3 ? '2026-12-17T08:00:00Z' : null,
  reads: [],
  created_at: '2026-12-16T08:00:00Z',
});
const states = ['queued', 'claimed', 'succeeded', 'refused', 'failed', 'expired', 'lost'];
const read = (i: number) => ({
  id: `00000000-0000-4000-9000-${String(i).padStart(12, '0')}`,
  outpost_id: ID,
  environment: LONG,
  name: i ? `read-${i}` : LONG,
  version: 1,
  params: { site_id: 14 },
  requested_by: 'user:1',
  case_id: ID,
  state: states[i % states.length],
  code: states[i % states.length] === 'refused' ? 'action-not-in-policy' : null,
  row_count: 2,
  truncated: true,
  duration_ms: 12,
  created_at: '2026-12-17T08:00:00Z',
  finished_at: '2026-12-17T08:00:01Z',
});
const page_of = (results: unknown[]) => ({ count: 45, next: null, previous: null, results });

test.describe('outposts', { tag: ['@outposts', '@i18n'] }, () => {
  test('an outpost is declared, managed and revoked', async ({ app, page, capture }) => {
    const environment = `e2e-${Date.now().toString(36)}-${app.t('common-create').length}`;
    await app.goto('/outposts');
    await page.getByRole('button', { name: app.t('outposts-add') }).first().click();
    const create = page.getByRole('button', { name: app.t('common-create'), exact: true });
    await page.getByLabel(app.t('outposts-col-environment')).fill('Not Valid');
    await expect(create).toBeDisabled();
    await page.getByLabel(app.t('outposts-col-environment')).fill(environment);
    await create.click();
    const dialog = page.getByRole('dialog');
    await expect(dialog.getByText(/^pnoutpost_/)).toBeVisible();
    await expect(dialog.getByText(`environment: ${environment}`)).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page).toHaveURL(/\/outposts\/[0-9a-f-]{36}/);
    await expect(page.getByText(app.t('outposts-never'))).toBeVisible();
    await expect(page.getByText(app.t('outposts-reads-empty'))).toBeVisible();

    await page.getByRole('button', { name: app.t('outposts-settings') }).click();
    await page.getByLabel(app.t('outposts-keep'), { exact: true }).fill('48');
    await page.getByRole('button', { name: app.t('common-save'), exact: true }).click();
    await expect(page.getByText(/^\W*48\W*h$/)).toBeVisible();
    // The rows stay away from the LLM until someone opens them.
    await expect(page.getByText(app.t('outposts-llm-closed'), { exact: true })).toBeVisible();
    await page.getByRole('button', { name: app.t('outposts-settings') }).click();
    await page.getByLabel(app.t('outposts-llm-allow')).check();
    await capture('settings');
    await page.getByRole('button', { name: app.t('common-save'), exact: true }).click();
    await expect(page.getByText(app.t('outposts-llm-open'), { exact: true })).toBeVisible();
    await expect(page.getByText(/^\W*48\W*h$/)).toBeVisible();

    await page.getByRole('button', { name: app.t('outposts-revoke') }).click();
    await page
      .getByRole('alertdialog')
      .getByRole('button', { name: app.t('outposts-revoke') })
      .click();
    await expect(page).toHaveURL(/\/outposts$/);
    await expect(page.getByText(environment)).toHaveCount(0);
  });

  test('worst case: long names, every state, a wide result', async ({ app, page, capture }) => {
    await page.route('**/api/v1/outposts?*', (r) =>
      r.fulfill({
        json: page_of(Array.from({ length: 20 }, (_, i) => outpost(i + 1, i ? `env-${i}` : LONG))),
      }),
    );
    await page.route(`**/api/v1/outposts/${ID}`, (r) => r.fulfill({ json: outpost(1, LONG) }));
    await page.route(`**/api/v1/outposts/${ID}/actions?*`, (r) =>
      r.fulfill({ json: page_of(Array.from({ length: 20 }, (_, i) => read(i))) }),
    );
    await page.route('**/api/v1/outpost-actions/*', (r) =>
      r.fulfill({ json: { ...read(2), rows: [{ label: 'x'.repeat(400) }, { label: 'b' }] } }),
    );
    const fits = async () =>
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth),
      ).toBeLessThanOrEqual(1);

    await app.goto('/outposts');
    for (const key of ['online', 'offline', 'never']) {
      await expect(page.getByText(app.t(`outposts-${key}`)).first()).toBeVisible();
    }
    await fits();
    await capture('outposts', { caption: 'Outposts and their state' });

    await app.goto(`/outposts/${ID}`);
    for (const state of states) {
      await expect(page.getByText(app.t(`outposts-read-${state}`)).first()).toBeVisible();
    }
    await fits();
    await capture('outpost', { caption: 'One outpost and the reads it played' });
    await page.getByText('read-2').first().click();
    await expect(page.getByRole('dialog').getByText(app.t('outposts-read-truncated'))).toBeVisible();
    // A line per row, whole; nothing to retain outside a case.
    const rows = page.getByTestId('read-rows');
    await expect(rows.getByRole('columnheader')).toHaveText(['label']);
    await expect(rows.getByRole('cell', { name: 'x'.repeat(400) })).toBeVisible();
    await expect(page.getByTestId('read-retain')).toHaveCount(0);
    await fits();
    await capture('outpost-read', { caption: 'One read with its rows' });
  });

  test('the streams an outpost follows, and their Table', async ({ app, page, capture }) => {
    const sub = (name: string, by: string[], measures: string[], rest: object) => ({
      name, by, measures, step_secs: 60, max_entities: 1000,
      dataset_id: ID, dataset_name: 'login_failures', kept_until: '2026-12-17T08:00:00Z', error: null, ...rest,
    });
    let subscriptions = [
      sub('logins', ['account', 'site'], ['failures', 'attempts'], {}),
      sub('firewall', ['address'], ['denied'], { dataset_id: null, dataset_name: null, kept_until: null }),
    ];
    await page.route(`**/api/v1/outposts/${ID}`, (r) =>
      r.fulfill({ json: { ...outpost(1, 'datacentre'), subscriptions } }),
    );
    await page.route(`**/api/v1/outposts/${ID}/actions?*`, (r) => r.fulfill({ json: page_of([]) }));
    await app.goto(`/outposts/${ID}`);
    await expect(page.getByText(app.t('outposts-subs-waits'))).toBeVisible();
    await expect(page.getByLabel(app.t('outposts-subs-table')).first()).toHaveValue(ID);
    await capture('subscriptions', { caption: 'The streams an outpost follows, and their Table' });

    subscriptions = [
      sub(LONG, Array.from({ length: 8 }, (_, i) => `${LONG.slice(0, 50).replaceAll('-', '_')}_${i}`), ['n'], {
        dataset_name: 'y'.repeat(120), error: 'dataset-not-found',
      }),
    ];
    await page.setViewportSize({ width: 390, height: 844 });
    await app.goto(`/outposts/${ID}`);
    await expect(page.getByText(LONG, { exact: true })).toBeVisible();
    await expect(page.getByRole('alert').first()).toBeVisible();
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth),
    ).toBeLessThanOrEqual(1);
    await capture('subscriptions-worst');
  });

  test('the detection rules are put on a subscription its policy opens', async ({ app, page, capture }) => {
    const sub = (name: string, rest: object) => ({
      name, by: ['account'], measures: ['failures'], step_secs: 60, max_entities: 1000,
      dataset_id: ID, dataset_name: 'login_failures', kept_until: '2026-12-17T08:00:00Z', error: null, ...rest,
    });
    let detections: Record<string, any> = {};
    let sent: any;
    await page.route(`**/api/v1/outposts/${ID}`, async (r) => {
      if (r.request().method() === 'PATCH') {
        sent = r.request().postDataJSON();
        detections = sent.detections;
      }
      const subscriptions = [
        sub('logins', { detections: true, unseen_fields: ['Image', 'ParentImage'] }),
        sub('firewall', { detections: false }),
      ];
      await r.fulfill({ json: { ...outpost(1, 'datacentre'), subscriptions, detections } });
    });
    await page.route(`**/api/v1/outposts/${ID}/actions?*`, (r) => r.fulfill({ json: page_of([]) }));
    await app.goto(`/outposts/${ID}`);
    await expect(page.getByText(app.t('detect-stream-closed'))).toHaveCount(1);
    const id = '#outpost-detect-logins';
    const save = page.getByRole('button', { name: app.t('detect-stream-save') });
    await expect(save).toHaveCount(0);
    await page.locator(`${id}-on`).check();
    await expect(save).toBeDisabled();
    await page.locator(`${id}-product`).fill('windows');
    await page.locator(`${id}-service`).fill('security');
    await page.locator(`${id}-fields`).fill('EventID');
    await expect(page.getByRole('alert')).toBeVisible();
    await page.locator(`${id}-fields`).fill('EventID = event.code');
    await expect(page.getByRole('alert')).toHaveCount(0);
    await page.locator(`${id}-table`).fill('findings');
    await page.getByText(app.tr('detect-stream-unseen')).click();
    await capture('detection-stream', { caption: 'The detection rules on a subscription of an outpost' });
    await save.click();
    await expect(save).toHaveCount(0);
    expect(sent.detections.logins).toEqual({
      source: { product: 'windows', service: 'security', fields: { EventID: 'event.code' } },
      table: 'findings',
      cases: { from: 'high' },
    });
    // Without a Table, the server takes them off.
    await page.locator(`${id}-on`).uncheck();
    await save.click();
    await expect.poll(() => sent.detections.logins.table).toBe('');
    await page.setViewportSize({ width: 390, height: 844 });
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth),
    ).toBeLessThanOrEqual(1);
  });

  test('a read is asked from a case and sits on its timeline', async ({ app, page, api, prefix, capture }) => {
    await api.post('/ontology/packs/investigation/install', {}).catch(() => undefined);
    const c = await api.post('/ontology/objects', {
      type_key: 'case', title: `${prefix} read`, properties: { status: 'open' },
    });
    const offer = (name: string, approval = false) => ({
      name, version: 1, approval,
      params: [
        { name: 'site_id', type: 'integer', description: 'x'.repeat(200) },
        { name: 'period', type: 'choice', values: ['day', 'y'.repeat(120)], optional: true },
      ],
    });
    await page.route('**/api/v1/outposts?*', (r) =>
      r.fulfill({
        json: page_of([{ ...outpost(1, LONG), reads: [offer(LONG), offer('guarded', true)] }, outpost(2, 'silent')]),
      }),
    );
    let asked: Record<string, unknown> | undefined;
    let proposed: unknown;
    await page.route('**/api/v1/outposts/*/proposals', (r) => {
      proposed = r.request().postDataJSON();
      return r.fulfill({
        json: {
          id: ID, kind: 'outpost_read', status: 'proposed', type_key: 'guarded', title: 'guarded', refs: [],
          values: {}, evidence: null, origin: 'outpost', created_at: '2026-12-17T08:00:00Z',
        },
      });
    });
    let polls = 0;
    const now = new Date().toISOString();
    const made = () => {
      const done = polls > 1;
      const thing = (id: string, kind: string, inside?: string) => ({ id, kind, name: id.split('/').pop(), inside });
      const things = [
        thing('cluster', 'kubernetes'), thing('cluster/shop', 'Namespace', 'cluster'),
        thing('cluster/shop/Deployment/api', 'Deployment', 'cluster/shop'),
        thing('cluster/shop/Pod/api-1', 'Pod', 'cluster/shop/Deployment/api'),
      ];
      return { ...read(0), things: done ? things : [], case_id: c.id, created_at: now, state: done ? 'succeeded' : 'queued', finished_at: done ? now : null };
    };
    await page.route('**/api/v1/outposts/*/actions', (r) => {
      asked = r.request().postDataJSON();
      return r.fulfill({ json: made() });
    });
    await page.route('**/api/v1/outpost-actions?*', (r) => r.fulfill({ json: page_of(asked ? [made()] : []) }));
    await page.route('**/api/v1/outpost-actions/*', (r) => {
      polls += 1;
      return r.fulfill({ json: { ...made(), rows: polls > 1 ? [{ label: 'licence' }] : null } });
    });

    await app.goto(`/cases/${c.id}`);
    await expect(page.getByTestId('case-reads-lane')).toHaveCount(0);
    await page.getByTestId('case-read-ask').click();
    const dialog = page.getByRole('dialog');
    const send = dialog.getByRole('button', { name: app.t('cw-read-send'), exact: true });
    await expect(dialog.getByRole('option', { name: 'silent' })).toHaveCount(0);
    await dialog.getByLabel(app.t('outposts-col-environment')).selectOption({ label: LONG });
    await dialog.getByLabel(app.t('outposts-read-name')).selectOption({ label: 'guarded v1' });
    await expect(dialog.getByText(app.t('cw-read-approval'))).toBeVisible();
    const propose = dialog.getByRole('button', { name: app.t('cw-read-propose'), exact: true });
    await dialog.getByLabel('site_id').fill('14');
    await expect(propose).toBeDisabled();
    await dialog.getByLabel(app.t('cw-read-reason')).fill('Ticket 12');
    await capture('case-read-approval', { caption: 'A read that wants an approval' });
    await propose.click();
    await expect(page.getByText(app.t('cw-read-proposed'))).toBeVisible();
    await expect(dialog).toHaveCount(0);
    expect(proposed).toEqual({
      read: { name: 'guarded', version: 1, params: { site_id: '14' }, case_id: c.id },
      reason: 'Ticket 12',
    });
    await page.getByTestId('case-read-ask').click();
    await dialog.getByLabel(app.t('outposts-col-environment')).selectOption({ label: LONG });
    await dialog.getByLabel(app.t('outposts-read-name')).selectOption({ label: `${LONG} v1` });
    await expect(send).toBeDisabled();
    await dialog.getByLabel('site_id').fill('14');
    await capture('case-read-ask', { caption: 'Ask an outpost for a read, from a case' });
    await send.click();
    // Opened at once, followed until the answer comes.
    await expect(page.getByRole('dialog').getByText(/licence/)).toBeVisible();
    expect(asked).toEqual({ name: LONG, version: 1, params: { site_id: '14' }, case_id: c.id });
    await page.keyboard.press('Escape');
    await page.getByTestId('case-read').first().click();
    await expect(page.getByRole('dialog').getByText(/licence/)).toBeVisible();
    await page.keyboard.press('Escape');
    await capture('case-reads', { caption: 'The reads of a case on its timeline' });

    // What the read looked at is in the graph; a click opens the read.
    const env = read(0).environment;
    const spot = (id: string) =>
      page.evaluate((i) => JSON.parse((window as any).pnexGraph?.screenPos('cw-graph-sigma', i) ?? 'null'), `seen:${env}${id}`);
    for (const id of ['', '/cluster', '/cluster/shop', '/cluster/shop/Deployment/api', '/cluster/shop/Pod/api-1'])
      await expect.poll(() => spot(id), { message: id }).not.toBeNull();
    await expect(page.getByText(app.t('cw-empty-title'))).toHaveCount(0);
    await capture('case-graph-reads', { caption: 'What the reads looked at, in the graph of the case' });
    await expect(async () => {
      const p = await spot('/cluster/shop/Pod/api-1');
      await page.mouse.click(p.x, p.y);
      await expect(page.getByRole('dialog').getByText(/licence/)).toBeVisible({ timeout: 1000 });
    }).toPass();
  });
});
