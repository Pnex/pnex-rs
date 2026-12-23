// Filters and object sets of the Objects tab (ontology-evolution.md D1440, D1441), and the
// conversion asked when a type loses a value its objects hold (D1437).
import { expect, test } from '../src/fixtures.ts';
import { mobileLayoutIssues } from '../src/mobile-layout.ts';

test.describe('filters of objects', { tag: ['@ontology', '@i18n'] }, () => {
  test('filtered, counted, followed, saved, compared, and converted', async ({
    app,
    page,
    api,
    prefix,
    capture,
  }) => {
    const run = `${prefix}-${Date.now()}`.replace(/[^a-z0-9-]/gi, '-').toLowerCase();
    const key = (p: string) => `${p}_${run.replace(/-/g, '_')}`.slice(0, 40);
    const [site, room, holds] = [key('s'), key('r'), key('h')];
    const status = { key: 'status', name: 'Status', kind: 'enum', values: ['open', 'paused', 'closed'] };
    for (const [k, name] of [[site, 'Sites'], [room, 'Rooms']]) {
      await api.post('/ontology/types', {
        def: { key: k, name: `${name} ${run}`, icon: 'cube', properties: k === site ? [status] : [] },
      });
    }
    await api.post('/ontology/link-types', {
      key: holds,
      name: 'Holds',
      inverse_name: 'Held by',
      from_types: [site],
      to_types: [room],
      attributes: [],
    });
    const make = (type_key: string, title: string, properties = {}) =>
      api.post<any>('/ontology/objects', { type_key, title: `${run} ${title}`, properties });
    const north = await make(site, 'north', { status: 'open' });
    const south = await make(site, 'south', { status: 'paused' });
    const east = await make(site, 'east', { status: 'closed' });
    const hall = await make(room, 'hall');
    await api.post('/ontology/links', { link_type: holds, source_id: north.id, target_id: hall.id });

    // A filter leaves the other rows out, and the export holds the rows shown.
    await app.goto('/ontology');
    await page.getByTestId('onto-type-filter').selectOption(site);
    const row = (o: any) => page.getByRole('row').filter({ hasText: o.title });
    for (const o of [north, south, east]) await expect(row(o)).toBeVisible();
    const bar = page.getByTestId('onto-explore');
    await bar.getByTestId('onto-filter-add').click();
    await bar.locator('[data-filter="0"] input').fill('open');
    await expect(row(south)).toHaveCount(0);
    await expect(row(north)).toBeVisible();
    const download = page.waitForEvent('download');
    await page.getByTestId('onto-export').click();
    const csv = await (await (await download).createReadStream()).toArray();
    const text = Buffer.concat(csv).toString();
    expect(text).toContain(north.title);
    expect(text).not.toContain(south.title);

    // Saved as an object set of the org, then found again in the list.
    await page.getByTestId('onto-save-query').click();
    const dlg = page.getByRole('dialog');
    await dlg.locator('#set-name').fill(`${run} open`);
    await dlg.getByTestId('set-is-org').check();
    await capture('guide-save-filter', { caption: 'A filter saved as an object set' });
    await dlg.getByRole('button', { name: app.t('common-save') }).click();
    await app.expectToast(app.t('onto-set-saved'));

    // From the filtered site to its rooms.
    await bar.getByTestId('onto-follow-link').selectOption({ index: 1 });
    await expect(row(hall)).toBeVisible();
    await capture('guide-filter-objects', { caption: 'A filter and a link followed' });
    await page.setViewportSize({ width: 360, height: 780 });
    expect(await mobileLayoutIssues(page)).toEqual([]);
    await capture('filter-objects-phone');
    await page.setViewportSize({ width: 1440, height: 900 });

    // Every site, spread by status, without one value; then against the saved set.
    await app.goto('/ontology');
    await page.getByTestId('onto-type-filter').selectOption(site);
    await page.getByTestId('onto-count-by').selectOption('status');
    const drop = app.t('onto-count-exclude');
    await page.getByRole('button', { name: new RegExp(`^${drop}.*closed`, 'i') }).click();
    await expect(row(east)).toHaveCount(0);
    await expect(row(south)).toBeVisible();
    await page.getByTestId('onto-compare').click();
    await dlg.locator('#compare-with').selectOption({ label: `${run} open` });
    await dlg.getByRole('tab', { name: app.t('onto-compare-left') }).click();
    await expect(dlg.getByText(south.title)).toBeVisible();
    await expect(dlg.getByText(north.title)).toHaveCount(0);
    await capture('compare-objects');
    await page.keyboard.press('Escape');

    // A value still held by an object leaves the type: PNeX asks what becomes of it.
    await app.goto(`/ontology/types/${site}`);
    const values = page.getByTestId('onto-enum-values').first();
    await values.fill('open, closed');
    await values.blur();
    await page.getByTestId('onto-save-type').click();
    const convert = page.getByTestId('onto-convert');
    await expect(convert).toBeVisible();
    await convert.locator('#convert-status').selectOption('map');
    await convert.locator('#convert-status-paused').selectOption('closed');
    await capture('guide-type-conversion', { caption: 'What becomes of the values' });
    await page.setViewportSize({ width: 360, height: 780 });
    expect(await mobileLayoutIssues(page)).toEqual([]);
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.getByTestId('onto-convert-save').click();
    await page.getByTestId('onto-plan-apply').click();
    await expect
      .poll(async () => (await api.get<any>(`/ontology/objects/${south.id}`)).properties.status)
      .toBe('closed');

    const sets = await api.get<any>('/ontology/object-sets?limit=100');
    for (const s of sets.results.filter((s: any) => s.name === `${run} open`)) {
      await api.delete(`/ontology/object-sets/${s.id}`);
    }
    for (const o of [north, south, east, hall]) await api.delete(`/ontology/objects/${o.id}`);
  });
});
