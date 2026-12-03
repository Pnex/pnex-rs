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
    await capture('proposals-panel', { caption: 'A proposal open beside the table, one ticked' });
    await batch.getByRole('button', { name: app.t('proposals-batch-clear') }).click();
    await expect(batch).toBeHidden();

    // R on the open row: the rejection dialog, with its reason.
    await row.click();
    await page.keyboard.press('r');
    const form = dialog(page, app.t('proposals-reject'));
    await form.getByRole('textbox').fill('wrong pump');
    await form.getByRole('button', { name: app.t('proposals-reject') }).click();
    await expect(page.getByRole('row').filter({ hasText: title })).toHaveCount(0);

    await page.getByRole('tab', { name: new RegExp(app.t('proposals-status-rejected')) }).click();
    await page.getByRole('row').filter({ hasText: title }).click();
    await expect(page.getByTestId('proposal-detail')).toContainText('wrong pump');
  });
});
