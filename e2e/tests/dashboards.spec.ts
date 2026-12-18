// Dashboards: widgets bound to a memory key and to a telemetry series
// written by live flows.
import { expect, test } from '../src/fixtures.ts';
import { DashboardsPage } from '../src/pages/dashboards.ts';
import { FlowsPage } from '../src/pages/flows.ts';
import { deployMemoryFlow, deployMetricFlow, memoryKey } from '../src/scenarios.ts';

test.describe('dashboards', { tag: '@dashboards' }, () => {
  test('value widget shows a live memory value from a flow', async ({ app, api, prefix, capture }) => {
    const key = memoryKey(prefix, 'tank');
    const flowName = `${prefix} level feed`;
    const flow = await deployMemoryFlow(app, api, { name: flowName, key, field: 'level', value: 73.4 });

    const name = `${prefix} tank`;
    const dashboards = new DashboardsPage(app);
    await dashboards.open();
    const editor = await dashboards.create(name);
    await editor.addWidget(app.t('lib-kind-stat'));
    await editor.field('insp-widget-title').fill('Tank level');
    await editor.field('insp-source').selectOption({ value: `mem:${key}` });
    await editor.field('insp-unit').fill('%');
    await editor.save();
    await capture('dashboard-value-widget', { caption: 'Value widget bound to a memory key' });

    // Leaving edit mode lands on the live view.
    await editor.back();
    await expect(app.page.getByRole('main').getByText('73.4')).toBeVisible({ timeout: 20_000 });
    await capture('dashboard-live', { caption: 'Live dashboard' });

    await dashboards.backToList();
    await dashboards.view(name);
    await expect(app.page.getByRole('main').getByText('73.4')).toBeVisible({ timeout: 20_000 });
    await dashboards.backToList();
    await dashboards.delete(name);
    await flow.app.goto('/flows');
    const flows = new FlowsPage(app);
    const ed = await flows.openFlow(flowName);
    await ed.stop();
    await ed.back();
    await flows.delete(flowName);
  });

  test('thermo-hygro card and value widget read a telemetry series', async ({ app, api, prefix, capture }) => {
    test.setTimeout(3 * 60_000);
    const flowName = `${prefix} room climate`;
    const { flow, device, series } = await deployMetricFlow(app, api, {
      name: flowName,
      metric: `${prefix}_room`.replace(/[^\w]/g, '_').toLowerCase(),
      fields: { temperature: 21.5, humidity: 48 },
    });

    // Mobile: a thermo-hygro card bound to both series.
    const dashboards = new DashboardsPage(app);
    await dashboards.open();
    const name = `${prefix} bedroom`;
    const editor = await dashboards.create(name, 'mobile');
    await editor.addWidget(app.t('hcard-thermo_hygro'));
    for (const role of ['temperature', 'humidity'] as const) {
      const value = `t|${device}|${series[role]}`;
      // Role label, then its source select.
      const select = editor.inspector
        .getByText(app.t(`hrole-${role}`), { exact: true })
        .first()
        .locator('xpath=(following::select)[1]');
      await select.selectOption({ value });
    }
    await editor.save();
    await editor.back();
    // A new series can take a few 15 s refreshes to come back from the range query.
    await expect(app.page.getByRole('main').getByText('21.5')).toBeVisible({ timeout: 90_000 });
    await expect(app.page.getByRole('main').getByText(app.tr('hcard-humidity'))).toBeVisible();
    await capture('dashboard-thermo-hygro', { caption: 'Thermo-hygro card fed by a telemetry series' });
    await dashboards.backToList();
    await dashboards.delete(name);

    // Desktop: a Value widget on the temperature series.
    await dashboards.open();
    const desk = await dashboards.create(`${prefix} desk`);
    await desk.addWidget(app.t('lib-kind-stat'));
    await desk.field('insp-source').selectOption({ value: device });
    await desk.field('insp-metric').selectOption({ value: series.temperature });
    await desk.save();
    await desk.back();
    // A new series can take a few 15 s refreshes to come back from the range query.
    await expect(app.page.getByRole('main').getByText('21.5')).toBeVisible({ timeout: 90_000 });
    await dashboards.backToList();
    await dashboards.delete(`${prefix} desk`);

    await flow.app.goto('/flows');
    const flows = new FlowsPage(app);
    const ed = await flows.openFlow(flowName);
    await ed.stop();
    await ed.back();
    await flows.delete(flowName);
  });

  test('chart widget draws a chart as code', async ({ app, api, prefix, capture }) => {
    const key = `${prefix}_sales`.replace(/[^\w]/g, '_').toLowerCase();
    const title = `${prefix} sales`;
    const document = [
      'apiVersion: pnex.io/v1',
      'kind: Chart',
      `metadata: { name: ${key} }`,
      'spec:',
      `  name: ${title}`,
      '  data: { query: { sql: "SELECT 1 AS total" } }',
      '  echarts:',
      '    xAxis: { type: category }',
      '    yAxis: { type: value }',
      '    series: [{ type: bar, encode: { x: region, y: total } }]',
    ].join('\n');
    const chart = await api.post<{ id: string }>('/charts', { document });
    // The stack may run no analysis worker: the rows come from here.
    await app.page.route(`**/api/v1/charts/${key}/query`, (route) =>
      route.fulfill({
        json: { rows: [{ region: 'North', total: 7 }, { region: 'South', total: 4 }], truncated: false, duration_ms: 1 },
      }),
    );

    const dashboards = new DashboardsPage(app);
    await dashboards.open();
    const name = `${prefix} board`;
    const editor = await dashboards.create(name);
    await editor.addWidget(app.t('lib-kind-chart'));
    await editor.field('chart-label').selectOption({ value: key });
    await editor.save();
    await editor.back();
    const drawn = app.page.getByTestId('chart-widget');
    await expect(drawn.locator('canvas')).toBeVisible();
    // ECharts writes what it drew for screen readers.
    await expect(drawn.locator('[aria-label*="North"]')).toBeVisible();
    await capture('dashboard-chart-widget', { caption: 'Chart as code on a dashboard' });

    await dashboards.backToList();
    await dashboards.delete(name);
    await api.delete(`/charts/${chart.id}`);
  });

  test('chart widget draws a live series', async ({ app, api, prefix, capture }) => {
    const key = `${prefix}_live`.replace(/[^\w]/g, '_').toLowerCase();
    const document = [
      'apiVersion: pnex.io/v1',
      'kind: Chart',
      `metadata: { name: ${key} }`,
      'spec:',
      `  name: ${prefix} live`,
      '  data: { source: { metric: temperature, device_id: 01234567-89ab-cdef-0123-456789abcdef, window: 24h } }',
      '  echarts:',
      '    xAxis: { type: time }',
      '    yAxis: { type: value }',
      '    series: [{ type: line, encode: { x: time, y: value } }]',
    ].join('\n');
    const chart = await api.post<{ id: string }>('/charts', { document });
    const now = Math.floor(Date.now() / 1000);
    const points = [21.5, 22.25, 23.75].map((value, i) => ({ ts: now - 600 + i * 300, value }));
    await app.page.route('**/api/v1/telemetry/series/query', (route) =>
      route.fulfill({
        json: { available: true, results: [{ available: true, metric: 'temperature', device_id: 'probe', points }] },
      }),
    );

    const dashboards = new DashboardsPage(app);
    await dashboards.open();
    const name = `${prefix} live board`;
    const editor = await dashboards.create(name);
    await editor.addWidget(app.t('lib-kind-chart'));
    await editor.field('chart-label').selectOption({ value: key });
    await editor.save();
    await editor.back();
    const drawn = app.page.getByTestId('chart-widget');
    await expect(drawn.locator('canvas')).toBeVisible();
    await expect(drawn.locator('[aria-label*="23.75"]')).toBeVisible();
    await capture('dashboard-chart-live', { caption: 'Live series in a chart as code' });

    await dashboards.backToList();
    await dashboards.delete(name);
    await api.delete(`/charts/${chart.id}`);
  });

  test('a dashboard filter reaches its charts', async ({ app, api, prefix, capture }) => {
    const key = `${prefix}_filtered`.replace(/[^\w]/g, '_').toLowerCase();
    const document = [
      'apiVersion: pnex.io/v1',
      'kind: Chart',
      `metadata: { name: ${key} }`,
      'spec:',
      `  name: ${prefix} filtered`,
      '  data:',
      '    query: { sql: "SELECT {{region}} AS region", params: [{ name: region, type: text, optional: true }] }',
      '    params: { region: $region }',
      '  echarts:',
      '    xAxis: { type: category }',
      '    yAxis: { type: value }',
      '    series: [{ type: bar, encode: { x: region, y: total } }]',
    ].join('\n');
    const chart = await api.post<{ id: string }>('/charts', { document });
    await app.page.route(`**/api/v1/charts/${key}/query`, (route) => {
      const { region } = route.request().postDataJSON().filters;
      const rows = [{ region: 'North', total: 7 }, { region: 'South', total: 4 }].filter((r) => !region || r.region === region);
      return route.fulfill({ json: { rows, truncated: false, duration_ms: 1 } });
    });

    const dashboards = new DashboardsPage(app);
    await dashboards.open();
    const name = `${prefix} filtered board`;
    const editor = await dashboards.create(name);
    await editor.addWidget(app.t('lib-kind-chart'));
    await editor.field('chart-label').selectOption({ value: key });
    await app.page.getByTestId('filter-add').click();
    await app.page.getByRole('textbox', { name: app.t('nr-param-name') }).fill('region');
    await editor.save();
    await editor.back();
    const drawn = app.page.getByTestId('chart-widget');
    await expect(drawn.locator('[aria-label*="South"]')).toBeVisible();
    await app.page.getByTestId('dashboard-filters').getByRole('textbox').fill('North');
    await expect(drawn.locator('[aria-label*="North"]')).toBeVisible();
    await expect(drawn.locator('[aria-label*="South"]')).toHaveCount(0);
    await capture('dashboard-chart-filter', { caption: 'A dashboard filter and its chart' });
    await app.page.getByTestId('filter-chip-region').click();
    await expect(drawn.locator('[aria-label*="South"]')).toBeVisible();

    await dashboards.backToList();
    await dashboards.delete(name);
    await api.delete(`/charts/${chart.id}`);
  });

  test('a click on a mark sets a dashboard filter', async ({ app, api, prefix }) => {
    const key = `${prefix}_emits`.replace(/[^\w]/g, '_').toLowerCase();
    const document = [
      'apiVersion: pnex.io/v1',
      'kind: Chart',
      `metadata: { name: ${key} }`,
      'spec:',
      `  name: ${prefix} emits`,
      '  data: { query: { sql: "SELECT 1 AS total" } }',
      '  emits: { region: region }',
      '  echarts:',
      '    animation: false',
      '    xAxis: { type: category }',
      '    yAxis: { type: value }',
      '    series: [{ type: bar, encode: { x: region, y: total } }]',
    ].join('\n');
    const chart = await api.post<{ id: string }>('/charts', { document });
    await app.page.route(`**/api/v1/charts/${key}/query`, (route) =>
      route.fulfill({ json: { rows: [{ region: 'North', total: 7 }], truncated: false, duration_ms: 1 } }),
    );

    const dashboards = new DashboardsPage(app);
    await dashboards.open();
    const name = `${prefix} emits board`;
    const editor = await dashboards.create(name);
    await editor.addWidget(app.t('lib-kind-chart'));
    await editor.field('chart-label').selectOption({ value: key });
    await app.page.getByTestId('filter-add').click();
    await app.page.getByRole('textbox', { name: app.t('nr-param-name') }).fill('region');
    await editor.save();
    await editor.back();
    const drawn = app.page.getByTestId('chart-widget');
    await expect(drawn.locator('[aria-label*="North"]')).toBeVisible();
    // The only bar stands in the middle.
    await drawn.locator('canvas').click();
    await expect(app.page.getByTestId('filter-chip-region')).toContainText('North');

    await dashboards.backToList();
    await dashboards.delete(name);
    await api.delete(`/charts/${chart.id}`);
  });
});
