// Choice lists must hold every row of the org (docs/journal/audit-2026-12-12-lists.md):
// the server cuts a list at 100 rows, and an object query at its limit, without a word.
import { expect, test } from '../src/fixtures.ts';
import { makePng } from '../src/fixtures-files.ts';
import { NotificationsPage } from '../src/pages/notifications.ts';
import { dialog } from '../src/pages/shell.ts';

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
      // Too many for a menu: the select opens a search (js/select_search.js).
      const select = form.root.locator('select').filter({ hasText: `${prefix} key 100` });
      await select.click();
      const search = form.root.page().getByTestId('select-search');
      await expect(search.getByRole('option')).toHaveCount(8);
      await search.getByRole('combobox').fill(`${prefix} KEY 100`);
      await expect(search.getByRole('option')).toHaveText([`${prefix} key 100`]);
      await search.getByRole('combobox').press('Enter');
      await expect(search).toBeHidden();
      await expect(select).toHaveValue(ids[100]);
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

  // The timeline of the review screen reads 1-9 as "this person speaks".
  test('a digit typed in the person search attributes nothing', async ({ app, page, api, browser, prefix }) => {
    const person = (title: string) =>
      api.post<{ id: string; title: string }>('/ontology/objects', { type_key: 'person', title });
    const first = await person(`${prefix} Ada`);
    const wanted = await person(`${prefix} Unit 1`);
    const name = `${prefix} talk`;
    await app.goto('/media');
    await page.getByRole('main').getByRole('button', { name: app.t('media-upload') }).click();
    const upload = dialog(page, app.t('media-upload-title'));
    await upload
      .locator('input[type=file]')
      .setInputFiles({ name: 'talk.png', mimeType: 'image/png', buffer: await makePng(browser, 'PNeX E2E') });
    await upload.getByRole('textbox', { name: app.t('media-upload-name') }).fill(name);
    await upload.getByRole('button', { name: app.t('media-upload'), exact: true }).click();
    await expect(upload).toBeHidden({ timeout: 30_000 });
    const assets = (await api.get('/media?limit=100')).results as { id: string; name: string }[];
    const id = assets.find((a) => a.name === name)!.id;
    // A transcript needs a speech model: this one is made up.
    const run = '11111111-1111-4111-8111-111111111111';
    const at = '2026-01-01T00:00:00Z';
    await page.route(`**/api/v1/media/${id}/transcript*`, (r) =>
      r.fulfill({
        json: {
          run,
          runs: [{ id: run, origin: 'pnex', created_at: at }],
          segments: [{ start_ms: 0, end_ms: 8000, text: 'hello', turns: [{ label: 'S1', start_ms: 0, end_ms: 8000 }] }],
          attributions: [
            { id: run, object_id: first.id, person: first.title, start_ms: 0, end_ms: 1000, origin: 'manual', status: 'confirmed', version: 1, updated_at: at },
          ],
        },
      }));
    const sent: string[] = [];
    await page.route(`**/api/v1/media/${id}/attributions`, (r) => {
      sent.push(r.request().postDataJSON().object_id);
      return r.fulfill({ status: 404, json: { error: 'not-found', description: 'not found' } });
    });
    await app.goto(`/media/${id}/review`);
    await page.getByText('S1', { exact: true }).click();
    const picker = page.getByTestId('media-review-person');
    await picker.getByRole('button').click();
    await picker.getByTestId('ref-search').pressSequentially(wanted.title);
    const match = picker.getByTestId('ref-option');
    await expect(match).toHaveText([wanted.title]);
    await expect(match).toBeInViewport({ ratio: 1 });
    expect(sent).toEqual([]);
    await match.click();
    await expect.poll(() => sent).toEqual([wanted.id]);
  });
});
