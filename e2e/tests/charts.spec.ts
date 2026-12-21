// The page of the charts as code (viz.md D1179): created from a form, edited as YAML or seen
// drawn, then shown by its key.
import { readFileSync } from 'node:fs';
import { expect, test } from '../src/fixtures.ts';

test('a chart is created, previewed while written and saved @charts', async ({ app, page, prefix, capture }) => {
  test.setTimeout(120_000);
  // The stack may run no analysis worker: the rows come from here, the second time with the
  // new query.
  let b = 5;
  await page.route('**/api/v1/charts/*/query', (route) =>
    route.fulfill({ json: { rows: [{ label: 'A', value: 3 }, { label: 'B', value: b }], truncated: false, duration_ms: 1 } }),
  );
  await app.goto('/charts');
  await page.getByRole('button', { name: app.t('charts-add') }).first().click();
  await page.locator('#chart-name').fill(`${prefix} sales`);
  await page.getByRole('button', { name: app.t('common-create'), exact: true }).click();

  const yaml = page.getByRole('button', { name: app.t('charts-view-yaml'), exact: true });
  const chart = page.getByRole('button', { name: app.t('chart-label'), exact: true });
  const text = page.getByRole('textbox', { name: app.t('charts-document') });
  const drawn = page.getByTestId('chart-widget').locator('div[role=img]');
  await expect(drawn).toHaveAttribute('aria-label', /A.*3.*B.*5/, { timeout: 60_000 });
  await yaml.click();
  await expect(text).toHaveValue(/kind: Chart/, { timeout: 30_000 });
  await expect(drawn).toHaveCount(0);
  const save = page.getByRole('button', { name: app.t('common-save'), exact: true });
  await expect(save).toBeDisabled();

  // A wrong field is named, and nothing can be saved.
  const good = await text.inputValue();
  await text.fill(good.replace('type: bar', 'type: ""'));
  await expect(page.getByRole('alert').first()).toContainText('spec.echarts.series.0.type');
  await expect(save).toBeDisabled();

  // Long lines in a long text: the selection lies on what is read only when both layers
  // wrap at the same width. The frame must scroll, not the text area: a scrollbar in it
  // (hidden in headless) would narrow its lines.
  await text.fill(`${good}\n${`# ${'word '.repeat(90)}\n`.repeat(40)}`);
  const layers = await text.evaluate((area: HTMLTextAreaElement) => {
    const pre = area.parentElement!.querySelector('pre')!;
    const frame = area.parentElement!.parentElement!.parentElement!;
    return {
      width: area.clientWidth - pre.clientWidth,
      height: area.scrollHeight - pre.scrollHeight,
      scrolls: frame.scrollHeight > frame.clientHeight,
      areaScrolls: area.scrollHeight > area.clientHeight,
      selected: getComputedStyle(area, '::selection').color,
    };
  });
  expect(layers).toEqual({ width: 0, height: 0, scrolls: true, areaScrolls: false, selected: 'rgba(0, 0, 0, 0)' });

  // The look changes at once; another query is read after the save.
  await text.fill(good.replace('type: bar', 'type: pie').replace('encode: { x: label, y: value }', 'encode: { itemName: label, value: value }'));
  await chart.click();
  await expect(drawn).toHaveAttribute('aria-label', /pie/i, { timeout: 30_000 });
  await capture('chart-editor', { caption: 'A chart drawn from its YAML' });
  const saving = page.waitForEvent('download');
  await page.getByTestId('chart-widget').hover();
  await page.getByRole('button', { name: app.t('chart-download-svg') }).click();
  const file = await saving;
  expect(file.suggestedFilename()).toMatch(/\.svg$/);
  const svg = readFileSync((await file.path())!, 'utf8');
  const opens = await page.evaluate((text) => {
    const doc = new DOMParser().parseFromString(text, 'image/svg+xml');
    return doc.documentElement.tagName === 'svg' && !doc.querySelector('parsererror, script');
  }, svg);
  expect(opens).toBe(true);
  expect(svg).toContain('>B</text>');
  await yaml.click();
  await text.fill(good.replace("'B', 5", "'B', 8"));
  await chart.click();
  await expect(page.getByTestId('chart-widget')).toContainText(app.t('chart-preview-save'));
  b = 8;
  await save.click();
  await expect(drawn).toHaveAttribute('aria-label', /B.*8/, { timeout: 60_000 });
  await expect(save).toBeDisabled();
});
