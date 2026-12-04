// Notices of proposals (proposals.md D1063 lot 2, D1067): the org edits a notice text and
// goes back to the default; a proposal handed to a role rings the bell of its members and
// the panel lists who was told.
import { expect, test } from '../src/fixtures.ts';
import { dialog } from '../src/pages/shell.ts';

test.describe('notices', { tag: ['@ontology', '@i18n'] }, () => {
  test('edits a notice text, then resets it to the default', async ({ app, page, api }) => {
    // A text left edited by an earlier run would hide the Edit -> Edited step.
    await api.delete('/notify/notice-templates/proposal_request').catch(() => undefined);

    await app.goto('/notifications');
    await page.getByRole('tab', { name: app.t('notify-tab-notices') }).click();
    const row = page.getByRole('row').filter({ hasText: app.t('notice-kind-proposal-request') });
    await expect(row).toContainText(app.t('notices-text-default'));

    await row.getByRole('button', { name: app.t('notify-edit') }).click();
    const form = dialog(page, app.t('notice-kind-proposal-request'));
    await form.getByLabel(app.t('notices-body')).fill('Please decide {{ title }}.');
    await form.getByRole('button', { name: app.t('common-save') }).click();
    await expect(row).toContainText(app.t('notices-text-own'));

    await row.getByRole('button', { name: app.t('notices-reset') }).click();
    await expect(row).toContainText(app.t('notices-text-default'));
  });

  test('a proposal handed to a role rings the bell and lists who was told', async ({
    app,
    page,
    api,
    prefix,
  }) => {
    await api.post('/ontology/packs/maintenance/install', {}).catch(() =>
      api.post('/ontology/packs/maintenance/install', {}),
    );
    const title = `${prefix} told pump ${Date.now()}`;
    const p = await api.post<any>('/proposals', { type_key: 'pump', title, values: { serial: 'S-79' } });
    await api.patch(`/proposals/${p.id}/routing`, { assignee: { kind: 'role', ref: 'owner' } });

    await app.goto('/proposals');
    await page.getByTestId('notice-bell').click();
    const list = page.getByTestId('notice-list');
    await expect(list).toContainText(title);
    // A notice opens its page and closes the list.
    await list.getByText(title).click();
    await expect(list).toBeHidden();

    await page.getByRole('row').filter({ hasText: title }).click();
    const panel = page.getByTestId('proposal-detail');
    await expect(panel.getByRole('heading', { name: app.t('proposals-notices'), exact: true })).toBeVisible();
    await expect(panel).toContainText(app.t('proposals-notice-via-app'));
  });
});
