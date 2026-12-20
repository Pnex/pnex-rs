// Live monitoring (live-monitoring.md D1391-D1401): the events of a source that can only
// send become series in a Table, a flow reads it page by page, and an unusual series is
// proposed to the cases. Needs the flow runtime and a pipeline worker for its last part.
import { createHmac } from 'node:crypto';
import { expect, test } from '../src/fixtures.ts';
import { FlowsPage } from '../src/pages/flows.ts';
import { dialog } from '../src/pages/shell.ts';

const WORKER = process.env.PNEX_E2E_PIPELINE_WORKER === '1';
const STEP = 2;
const STEPS = 14;

test.describe('live series', { tag: '@pipelines' }, () => {
  test('from a webhook to a case', async ({ app, page, api, prefix, capture }) => {
    test.setTimeout(300_000);
    const slug = Date.now().toString(36);
    const table = `login_failures_${slug}`;
    const account = `acc-${slug}`;
    await api.post('/ontology/packs/investigation/install', {});
    await api.post('/datasets', { name: table });

    // The webhook, from the screen.
    const main = page.getByRole('main');
    await app.goto('/pipelines');
    await main.getByRole('button', { name: app.t('pipe-tab-connectors') }).click();
    await main.getByRole('button', { name: app.t('pipe-connector-add') }).click();
    const form = dialog(page, app.t('pipe-connector-add'));
    await form.getByRole('radio', { name: new RegExp(app.t('pipe-connector-kind-webhook')) }).check();
    await form.getByLabel(app.t('pipe-col-name'), { exact: true }).fill(`${prefix} logins`);
    await form.getByRole('radio', { name: app.t('pipe-series-add-up') }).check();
    await form.locator('#conn-series-name').fill('logins');
    await form.locator('#conn-series-time').fill('at');
    await form.locator('#conn-by-name-0').fill('account');
    await form.locator('#conn-by-field-0').fill('user.name');
    await form.locator('#conn-measure-name-0').fill('failures');
    await form.locator('#conn-measure-only-0').fill('result');
    await form.locator('#conn-measure-values-0').fill('denied, locked');
    await form.locator('#conn-series-step').fill(String(STEP));
    await form.locator('#conn-series-grace').fill('2');
    await form.locator('#conn-series-table').fill(table);
    await capture('webhook-series', { caption: 'A webhook that adds its events up', target: form });
    await form.getByRole('button', { name: app.t('pipe-save'), exact: true }).click();
    const shown = page.getByRole('dialog').filter({ has: page.getByLabel(app.t('pipe-connector-url')) });
    const url = await shown.getByLabel(app.t('pipe-connector-url')).inputValue();
    const secret = await shown.getByLabel(app.t('pipe-connector-secret'), { exact: true }).inputValue();
    await shown.getByRole('button', { name: app.t('pipe-connector-done') }).click();

    // The flow, then its two new nodes on the screen.
    const object = await api.post('/ontology/objects', { type_key: 'vehicle', title: `${prefix} gateway`, properties: {} });
    await api.put(`/ontology/objects/${object.id}/external-ids/siem`, { external_id: account, direction: 'in' });
    const fn = await api.post('/functions', {
      name: `per_account_${slug}`,
      language: 'js',
      code: 'function handle(inputs, msg) {\n  return { topic: msg.payload.account, payload: msg.payload.failures, at: Date.parse(msg.payload.at) / 1000 };\n}',
      inputs: [],
      outputs: [],
    });
    const name = `${prefix} logins`;
    const flow = await api.post('/flows', {
      name,
      graph: {
        nodes: [
          { id: 'read', kind: 'table_consumer', config: { dataset: table, from: 'beginning' }, position: { x: 60, y: 160 }, outputs: [{ port: 0, targets: ['rows'] }] },
          { id: 'rows', kind: 'json_split', config: {}, position: { x: 300, y: 160 }, outputs: [{ port: 0, targets: ['split'] }] },
          { id: 'split', kind: 'pnex_function', config: { function_id: fn.id, function_name: fn.name, version_number: 1, language: 'js' }, position: { x: 540, y: 160 }, outputs: [{ port: 0, targets: ['odd'] }] },
          { id: 'odd', kind: 'anomaly', config: { min_samples: 8, window: 50, threshold: 8 }, position: { x: 540, y: 290 }, outputs: [{ port: 0, targets: ['tell'] }] },
          { id: 'tell', kind: 'case_detection', config: { object_type: 'vehicle', key: '@external:siem', label: 'Failed logins' }, position: { x: 780, y: 290 } },
        ],
      },
    });
    const editor = await new FlowsPage(app).open().then(() => new FlowsPage(app).openFlow(name));
    await editor.select(app.t('flows-palette-table-consumer'));
    await expect(editor.inspector.getByTestId('table-consumer-table')).toHaveValue(table);
    await capture('table-consumer', { caption: 'A flow that reads a Table' });
    await editor.closeInspector();
    await editor.select(app.t('flows-palette-case-detection'));
    await expect(editor.inspector.getByTestId('case-detection-system')).toHaveValue('siem');
    await expect(editor.inspector.getByTestId('case-detection-label')).toHaveValue('Failed logins');
    await capture('case-detection', { caption: 'The node that reports an anomaly to a case' });
    test.skip(!WORKER, 'the flow reads a Table through a pipeline worker');
    await editor.deploy();

    // One or two failures a step, then sixty. Sent live: a late event is dropped.
    const send = async (failures: number) => {
      const at = new Date().toISOString();
      const body = JSON.stringify(
        Array.from({ length: failures + 1 }, (_, n) => ({ at, user: { name: account }, result: n ? 'denied' : 'ok' })),
      );
      const signature = `sha256=${createHmac('sha256', secret).update(body).digest('hex')}`;
      const sent = await page.request.post(url, {
        headers: { 'content-type': 'application/json', 'x-signature': signature },
        data: body,
      });
      expect(sent.status()).toBe(202);
      await page.waitForTimeout(STEP * 1000);
    };
    for (let i = 0; i < STEPS; i++) await send(1 + (i % 2));
    const peak = Date.now();
    await send(60);

    // One proposal, named by its object and not by the account.
    const proposals = async () =>
      (await api.list<any>(`/proposals?kind=case_event&object_id=${object.id}`));
    await expect.poll(async () => (await proposals()).length, { timeout: 120_000, intervals: [2000] }).toBe(1);
    const [p] = await proposals();
    expect(p.title).toBe('Failed logins');
    expect(p.values.payload.measures.value).toBe(60);
    expect(JSON.stringify(p)).not.toContain(account);
    // Dated by the step of the row, not by its arrival in the flow.
    expect(Math.abs(p.values.from_ms - peak)).toBeLessThanOrEqual(STEP * 1000);

    await app.goto('/proposals');
    const row = page.getByRole('row').filter({ hasText: 'Failed logins' }).first();
    await row.click();
    const panel = page.getByTestId('proposal-detail');
    await expect(panel).toContainText(app.t('proposals-new-case'));
    await expect(panel).toContainText(`${prefix} gateway`);
    await capture('proposal', { caption: 'An unusual series to decide on' });

    const done = await api.post(`/proposals/${p.id}/decision`, { decision: 'accept' });
    expect(done.status).toBe('accepted');
    const linked = async (id: string, type: string) => {
      const l = (await api.list<any>(`/ontology/objects/${id}/links`)).find((l) => l.link_type === type);
      return l.source.id === id ? l.target : l.source;
    };
    const opened = await linked((await linked(object.id, 'involves')).id, 'in_case');
    await app.goto(`/cases/${opened.id}`);
    await expect(page.getByRole('main')).toContainText('Failed logins');
    await capture('case', { caption: 'The case opened by the decision' });
    await api.post(`/flows/${flow.id}/stop`, {});
  });

  test('a detection rule reads the events of a webhook', async ({ app, page, api, prefix, capture }) => {
    test.setTimeout(180_000);
    const slug = Date.now().toString(36);
    for (const t of ['logins', 'findings']) await api.post('/datasets', { name: `${t}_${slug}` });
    const rule = await api.post('/detection-rules', {
      document:
        `apiVersion: pnex.io/v1\nkind: DetectionRule\nmetadata: { name: log_cleared_${slug} }\nspec:\n  enabled: true\n` +
        `  rule: |\n    title: ${prefix} log cleared\n    logsource: { product: windows }\n    detection:\n` +
        `      s: { EventID: 1102 }\n      other: { Image: x }\n      condition: s and not other\n    level: high\n`,
    });
    const main = page.getByRole('main');
    await app.goto('/pipelines');
    await main.getByRole('button', { name: app.t('pipe-tab-connectors') }).click();
    await main.getByRole('button', { name: app.t('pipe-connector-add') }).click();
    const form = dialog(page, app.t('pipe-connector-add'));
    await form.getByRole('radio', { name: new RegExp(app.t('pipe-connector-kind-webhook')) }).check();
    await form.getByLabel(app.t('pipe-col-name'), { exact: true }).fill(`${prefix} windows`);
    await form.getByRole('radio', { name: app.t('pipe-series-add-up') }).check();
    await form.locator('#conn-series-name').fill('windows');
    await form.locator('#conn-series-time').fill('at');
    await form.locator('#conn-by-name-0').fill('account');
    await form.locator('#conn-by-field-0').fill('user.name');
    await form.locator('#conn-series-step').fill('2');
    await form.locator('#conn-series-grace').fill('2');
    await form.locator('#conn-series-table').fill(`logins_${slug}`);
    await form.locator('#conn-detect-on').check();
    await form.locator('#conn-detect-product').fill('windows');
    await form.locator('#conn-detect-fields').fill('EventID = event.code');
    await form.locator('#conn-detect-table').fill(`findings_${slug}`);
    await expect(form.locator('#conn-detect-from')).toHaveValue('high');
    await capture('webhook-detection', { caption: 'Detection rules on a webhook', target: form });
    await form.getByRole('button', { name: app.t('pipe-save'), exact: true }).click();
    const shown = page.getByRole('dialog').filter({ has: page.getByLabel(app.t('pipe-connector-url')) });
    const url = await shown.getByLabel(app.t('pipe-connector-url')).inputValue();
    const secret = await shown.getByLabel(app.t('pipe-connector-secret'), { exact: true }).inputValue();
    await shown.getByRole('button', { name: app.t('pipe-connector-done') }).click();

    // The step under way is not followed: send until one is.
    const found = async () => (await api.list<any>('/datasets')).find((d) => d.name === `findings_${slug}`);
    await expect
      .poll(
        async () => {
          const body = JSON.stringify({ at: new Date().toISOString(), user: { name: 'ada' }, event: { code: 1102 } });
          const signature = `sha256=${createHmac('sha256', secret).update(body).digest('hex')}`;
          const sent = await page.request.post(url, {
            headers: { 'content-type': 'application/json', 'x-signature': signature },
            data: body,
          });
          expect(sent.status()).toBe(202);
          return (await found()).rows;
        },
        { timeout: 90_000, intervals: [2000] },
      )
      .toBeGreaterThan(0);
    // The rule is a high one: a person is asked about that account. Another rule of the org
    // that asked first has this rule join its question.
    await app.goto('/proposals');
    const asked = page.getByRole('row').filter({ hasText: 'log cleared: account ada' });
    await expect(asked.first()).toBeVisible({ timeout: 30_000 });
    await capture('detection-proposal', { caption: 'What a detection rule found, to validate' });

    // The form tells the field no event carried.
    await app.goto('/pipelines');
    await main.getByRole('button', { name: app.t('pipe-tab-connectors') }).click();
    await main.getByText(`${prefix} windows`).first().click();
    await expect(page.getByText(app.tr('detect-stream-unseen'))).toBeVisible({ timeout: 30_000 });
    await api.delete(`/detection-rules/${rule.id}`);
  });
});
