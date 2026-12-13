// Choice lists must hold every row of the org (docs/journal/audit-2026-12-12-lists.md):
// the server cuts a list at 100 rows, and an object query at its limit, without a word.
import { expect, test } from '../src/fixtures';
import { NotificationsPage } from '../src/pages/notifications';
import { dialog } from '../src/pages/shell';

test.describe('choice lists', () => {
  test('a secret past the hundredth can be picked', async ({ app, api, prefix }) => {
    test.setTimeout(120_000);
    const ids: string[] = [];
    try {
      for (let i = 0; i < 101; i += 1) {
        const s = await api.post<{ id: string }>('/secrets', {
          name: `${prefix} key ${String(i).padStart(3, '0')}`,
          value: 'not-a-real-key',
        });
        ids.push(s.id);
      }
      const notifications = new NotificationsPage(app);
      await notifications.open();
      const form = await notifications.newChannel('slack');
      await form.root.getByRole('button', { name: app.t('secret-field-pick') }).first().click();
      await expect(form.root.locator('option').filter({ hasText: `${prefix} key ` })).toHaveCount(101);
    } finally {
      for (const id of ids) await api.delete(`/secrets/${id}`).catch(() => {});
    }
  });

  test('a link to any type finds its target by name', async ({ app, page, api, prefix }) => {
    const object = (type_key: string, title: string) =>
      api.post<{ id: string; title: string }>('/ontology/objects', { type_key, title, properties: { status: 'open' } });
    const from = await object('case', `${prefix} file`);
    // More matches than the search shows: typing must reach the one that is hidden.
    for (let i = 0; i < 10; i += 1) await object('case', `${prefix} a${i}`);
    const target = await object('case', `${prefix} zzz`);
    await app.goto(`/ontology/object/${from.id}`);
    await page.getByRole('tab', { name: app.t('onto-tab-links') }).click();
    await page.getByTestId('onto-add-link').click();
    const form = dialog(page, app.t('onto-add-link'));
    await form.getByTestId('onto-link-type').selectOption('in_case:in');
    await form.getByTestId('ref-search').fill(prefix);
    await expect(form.getByTestId('ref-option')).toHaveCount(8);
    // Never the object itself.
    await form.getByTestId('ref-search').fill(`${prefix} file`);
    await expect(form.getByTestId('ref-option')).toHaveCount(0);
    await form.getByTestId('ref-search').fill('ZZZ');
    await form.getByTestId('ref-option').filter({ hasText: target.title }).click();
    await expect(form.getByTestId('ref-chosen')).toHaveText(target.title);
  });
});
