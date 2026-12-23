import { expect, test } from '../src/fixtures.ts';
import { mobileLayoutIssues } from '../src/mobile-layout.ts';

// The effect of a change is read before it is applied, a lock refuses what breaks, and a
// person decides what a machine proposes (ontology-evolution.md D1510).
test.describe('type plan', { tag: '@ontology' }, () => {
  test('a person reads what a change breaks, then applies it', async ({ app, page, api, capture }) => {
    const run = `plan${Date.now()}`;
    const text = (key: string) => ({ key, name: key, kind: 'text' });
    const def = (...keys: string[]) => ({ key: run, name: run, properties: keys.map(text) });
    await api.post('/ontology/types', { def: def('phone', 'site', 'note') });
    const o = await api.post<any>('/ontology/objects', {
      type_key: run,
      title: `${run} A`,
      properties: { site: 'North' },
    });
    const query = { type_key: run, filters: [{ key: 'phone', op: 'exists' }] };
    await api.post('/ontology/object-sets', { name: `${run} reachable`, query });

    // No object holds a phone: only the filter breaks.
    await app.goto(`/ontology/types/${run}`);
    // The first Delete of the page is the one of the type.
    await page.getByRole('button', { name: app.t('common-delete') }).nth(1).click();
    await page.getByTestId('onto-save-type').click();
    const plan = page.getByTestId('onto-plan');
    await expect(plan.getByRole('link', { name: `${run} reachable` })).toBeVisible();
    await expect(plan.locator('[data-plan-effect="Broken"]')).toBeVisible();
    await capture('guide-type-plan', { caption: 'The effect of the change' });
    await page.setViewportSize({ width: 360, height: 780 });
    expect(await mobileLayoutIssues(page)).toEqual([]);
    await capture('type-plan-phone');
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.keyboard.press('Escape');

    // Locked: the change is refused.
    await page.getByTestId('onto-lock').click();
    await page.locator('#onto-lock-reason').fill('Used by the weekly report');
    await page.getByTestId('onto-lock-send').click();
    await expect(page.getByTestId('onto-lock-note')).toContainText('Used by the weekly report');
    await capture('type-locked');
    await page.getByTestId('onto-save-type').click();
    await expect(page.getByText(/weekly report/).nth(1)).toBeVisible();
    await expect(plan).toHaveCount(0);
    await page.getByTestId('onto-lock').click();
    await page.locator('#onto-lock-reason').fill('The report moved');
    await page.getByTestId('onto-lock-send').click();
    await expect(page.getByTestId('onto-lock-note')).toHaveCount(0);

    await page.getByTestId('onto-save-type').click();
    await page.getByTestId('onto-plan-apply').click();
    await app.expectToast(app.t('onto-type-saved'));
    expect((await api.get<any>(`/ontology/types/${run}`)).version).toBe(2);

    // Proposed without a conversion of the site: the person gives one while deciding.
    const p = await api.post<any>(`/ontology/types/${run}/propose`, { def: def('note') });
    await app.goto('/proposals');
    await page.getByText(run).first().click();
    const detail = page.getByTestId('proposal-detail');
    await expect(detail.getByTestId('onto-plan')).toBeVisible();
    await capture('type-proposal');
    await detail.getByTestId('onto-plan-correct').click();
    await page.locator('#convert-site').selectOption('move:note');
    await page.getByTestId('onto-convert-save').click();
    await expect(detail.getByText(app.t('onto-plan-unresolved'))).toHaveCount(0);
    await capture('type-proposal-corrected');
    await detail.getByRole('button', { name: app.t('proposals-accept'), exact: true }).click();
    await expect
      .poll(async () => (await api.get<any>(`/proposals/${p.id}`)).status)
      .toBe('accepted');
    expect((await api.get<any>(`/ontology/objects/${o.id}`)).properties.note).toBe('North');

    const sets = await api.get<any>('/ontology/object-sets?limit=100');
    for (const s of sets.results.filter((s: any) => s.name.startsWith(run))) {
      await api.delete(`/ontology/object-sets/${s.id}`);
    }
    await api.delete(`/ontology/objects/${o.id}`);
  });
});
