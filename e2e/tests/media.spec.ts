// Media library: upload a photo, find it in the list, delete it.
import { expect, test } from '../src/fixtures.ts';
import { makePng } from '../src/fixtures-files.ts';
import { confirmDialog, dialog } from '../src/pages/shell.ts';

test.describe('media', { tag: '@media' }, () => {
  test('photo: uploaded, listed, deleted', async ({ app, page, browser, prefix, capture }) => {
    const name = `${prefix} site photo`;
    await app.goto('/media');
    await page.getByRole('main').getByRole('button', { name: app.t('media-upload') }).click();
    const dlg = dialog(page, app.t('media-upload-title'));
    await dlg.locator('input[type=file]').setInputFiles({
      name: 'site-photo.png',
      mimeType: 'image/png',
      buffer: await makePng(browser, 'PNeX E2E'),
    });
    await dlg.getByRole('textbox', { name: app.t('media-upload-name') }).fill(name);
    await dlg.getByRole('button', { name: app.t('media-upload'), exact: true }).click();
    await expect(dlg).toBeHidden({ timeout: 30_000 });

    const row = page.getByRole('main').getByText(name).first();
    await expect(row).toBeVisible();
    await capture('media-library', { caption: 'Media library with an uploaded photo' });

    // The row opens the drawer: tabs, then the page of the media and back.
    await row.click();
    const drawer = page.getByRole('dialog', { name, exact: true });
    await expect(drawer.getByRole('img', { name })).toBeVisible();
    await expect(drawer.getByRole('tab', { name: app.t('media-analysis-title') })).toHaveCount(0);
    await capture('media-drawer', { caption: 'A photo open in the drawer of the library' });
    await drawer.getByRole('link', { name: app.t('media-open-sheet') }).click();
    await expect(page).toHaveURL(/\/media\/[0-9a-f-]{36}$/);
    await expect(page.getByRole('img', { name })).toBeVisible();
    await page.getByRole('button', { name: app.t('media-versions'), exact: true }).click();
    const versions = page.getByRole('dialog', { name: app.t('media-versions'), exact: true });
    await expect(versions.getByText('v1', { exact: true })).toBeVisible();
    await page.getByRole('button', { name: app.t('media-pane-info'), exact: true }).click();
    await capture('media-sheet', { caption: 'The page of a photo, its details open' });
    const info = page.getByRole('dialog', { name: app.t('media-pane-info'), exact: true });
    await info.getByRole('button', { name: app.t('media-delete') }).click();
    await confirmDialog(page, app.t('media-delete-confirm-title')).getByRole('button', { name: app.t('common-delete') }).click();
    await expect(page).toHaveURL(/\/media(\?.*)?$/);
    await expect(page.getByRole('main').getByText(name)).toHaveCount(0);
  });
});
