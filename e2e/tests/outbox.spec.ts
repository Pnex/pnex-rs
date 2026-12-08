// Outbox tab (ontology.md D1061): declare a consumer of the pumps, see a change waiting
// for it, change its types, then delete it. The key is derived from the test prefix:
// consumers are not swept between runs.
import { expect, test } from '../src/fixtures.ts';
import { confirmDialog, dialog } from '../src/pages/shell.ts';

test.describe('outbox', { tag: ['@ontology', '@i18n'] }, () => {
  test.beforeEach(async ({ api }) => {
    await api.post('/ontology/packs/maintenance/install', {}).catch(() =>
      api.post('/ontology/packs/maintenance/install', {}),
    );
  });

  test('declares a consumer, shows its waiting change and deletes it', async ({
    app,
    page,
    api,
    prefix,
    capture,
  }) => {
    const key = `${prefix.toLowerCase().replace(/[^a-z0-9_-]/g, '-').slice(0, 50)}-erp`;
    // A type of its own: tests running in parallel create pumps and would add changes.
    const typeKey = `ob${Date.now().toString(36)}`;
    await api.post('/ontology/types', { def: { key: typeKey, name: `${prefix} outbox item`, properties: [] } });

    await app.goto('/ontology?tab=outbox');
    await page.getByRole('button', { name: app.t('onto-outbox-new') }).click();
    const form = dialog(page, app.t('onto-outbox-new'));
    await form.getByLabel(app.t('onto-outbox-consumer')).fill(key);
    const create = form.getByRole('button', { name: app.t('common-create') });
    // No type picked yet: nothing to follow.
    await expect(create).toBeDisabled();
    await form.getByRole('checkbox', { name: new RegExp(`\\b${typeKey}$`) }).check();
    await create.click();
    const row = page.getByRole('row').filter({ hasText: key });
    await expect(row.getByTestId('outbox-pending')).toHaveText('0');

    // An object made after the declaration waits for the consumer.
    await api.post('/ontology/objects', { type_key: typeKey, title: `${prefix} outbox item`, properties: {} });
    await page.getByRole('button', { name: app.t('common-refresh') }).click();
    await expect(row.getByTestId('outbox-pending')).toHaveText('1');
    await capture('outbox-tab', { caption: 'A consumer with one change waiting' });

    // Following one more type keeps the cursor.
    await row.getByTestId('outbox-edit').click();
    const edit = dialog(page, app.t('onto-outbox-edit'));
    await expect(edit.getByLabel(app.t('onto-outbox-consumer'))).toBeDisabled();
    // The type key ends the name; \b keeps `bom_line` of other packs out.
    await edit.getByRole('checkbox', { name: /\bline$/ }).check();
    await edit.getByRole('button', { name: app.t('common-save') }).click();
    // The row shows type labels, in the page's language: the API says what is followed.
    await expect(edit).toBeHidden();
    await expect
      .poll(async () => (await api.list<any>('/ontology/outbox-consumers')).find((c) => c.key === key)?.object_types)
      .toContain('line');

    await row.getByRole('button', { name: app.t('common-delete') }).click();
    await confirmDialog(page, app.t('onto-outbox-delete'))
      .getByRole('button', { name: app.t('common-delete') })
      .click();
    await expect(page.getByRole('row').filter({ hasText: key })).toHaveCount(0);
  });
});
