// "To review" (proposals.md D374): a filed proposal shows in the table and its detail
// panel, the kind filter keeps it, a tick opens the batch bar, and R rejects it from the
// keyboard. Its author may reject it, never accept it, so the test rejects.
import { expect, test } from '../src/fixtures.ts';
import { dialog } from '../src/pages/shell.ts';

test.describe('proposals', { tag: ['@ontology', '@i18n'] }, () => {
  test.beforeEach(async ({ api }) => {
    await api.post('/ontology/packs/maintenance/install', {}).catch(() =>
      api.post('/ontology/packs/maintenance/install', {}),
    );
  });

  test('reviews a proposal in the panel and rejects it from the keyboard', async ({
    app,
    page,
    api,
    prefix,
    capture,
  }) => {
    // Unique per run: filing the same proposal again answers the one filed (and rejected) before.
    const title = `${prefix} proposed pump ${Date.now()}`;
    // Filed first, so listed right under it: the newest comes first.
    const next = `${title} next`.replace('proposed', 'following');
    await api.post('/proposals', { type_key: 'pump', title: next, values: { serial: 'S-78' } });
    await api.post('/proposals', { type_key: 'pump', title, values: { serial: 'S-77' } });

    await app.goto('/proposals');
    await page.getByRole('button', { name: app.t('proposals-group-objects') }).click();
    const row = page.getByRole('row').filter({ hasText: title });
    await expect(row).toBeVisible();
    await row.click();
    const panel = page.getByTestId('proposal-detail');
    await expect(panel.getByRole('heading', { name: title })).toBeVisible();
    await expect(panel).toContainText('S-77');
    await expect(row).toHaveAttribute('aria-current', 'true');

    // A tick opens the batch bar; cancelling clears it.
    await row.getByRole('checkbox').check();
    const batch = page.getByRole('region', { name: app.t('proposals-batch') });
    await expect(batch).toBeVisible();
    await capture('proposals-panel', { caption: 'A proposal open in the drawer, one ticked' });
    await batch.getByRole('button', { name: app.t('proposals-batch-clear') }).click();
    await expect(batch).toBeHidden();

    // R on the open row: the rejection dialog, with its reason.
    await row.click();
    await page.keyboard.press('r');
    const form = dialog(page, app.t('proposals-reject'));
    await form.getByRole('textbox').fill('wrong pump');
    await form.getByRole('button', { name: app.t('proposals-reject') }).click();
    await expect(page.getByRole('row').filter({ hasText: title })).toHaveCount(0);
    // The drawer moved to the next proposal and kept the keyboard: Escape closes it.
    await expect(panel.getByRole('heading', { name: next })).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(panel).toHaveCount(0);

    await page.getByRole('tab', { name: new RegExp(app.t('proposals-status-rejected')) }).click();
    await page.getByRole('row').filter({ hasText: title }).click();
    await expect(page.getByTestId('proposal-detail')).toContainText('wrong pump');
  });

  test('a status change that needs approvals waits with its steps', async ({ app, page, api, prefix }) => {
    // proposals.md D1062, D1064: the type keeps `done` behind two steps; the change writes
    // nothing and waits as a proposal listing each step with the count it needs.
    const typeKey = `wo${Date.now().toString(36)}`;
    await api.post('/ontology/types', {
      def: {
        key: typeKey,
        name: `${prefix} work order`,
        properties: [
          {
            key: 'status',
            name: 'Status',
            kind: 'enum',
            values: ['open', 'done'],
            transitions: [
              { to: 'open' },
              {
                from: 'open',
                to: 'done',
                approval: [
                  { who: { kind: 'role', ref: 'admin' }, count: 1 },
                  { who: { kind: 'role', ref: 'owner' }, count: 2 },
                ],
              },
            ],
          },
        ],
      },
    });
    const title = `${prefix} pump P-12 ${Date.now()}`;
    const obj = await api.post<any>('/ontology/objects', {
      type_key: typeKey,
      title,
      properties: { status: 'open' },
    });
    const filed = await api.put<any>(`/ontology/objects/${obj.id}`, {
      type_key: typeKey,
      title,
      properties: { status: 'done' },
      expected_version: obj.version,
    });
    expect(filed.proposal_id).toBeTruthy();
    expect((await api.get<any>(`/ontology/objects/${obj.id}`)).properties.status).toBe('open');

    await app.goto('/proposals');
    await page.getByRole('button', { name: app.t('proposals-group-objects') }).click();
    await page.getByRole('row').filter({ hasText: title }).click();
    const steps = page.getByTestId('proposal-approvals');
    await expect(steps.getByRole('heading', { name: app.t('proposals-approvals') })).toBeVisible();
    const items = steps.getByRole('listitem');
    await expect(items).toHaveCount(2);
    // Fluent wraps each argument in isolation marks: match the counts around them.
    await expect(items.nth(0)).toHaveText(/\(\W*0\W*\/\W*1\W*\)/);
    await expect(items.nth(1)).toHaveText(/\(\W*0\W*\/\W*2\W*\)/);
    // With steps, nothing is corrected on the way: each approver accepts the same change.
    const panel = page.getByTestId('proposal-detail');
    await expect(panel.getByRole('button', { name: app.t('proposals-correct') })).toHaveCount(0);
  });
});
