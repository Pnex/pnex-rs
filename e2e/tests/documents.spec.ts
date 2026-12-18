// Document search (doc-search.md P1): real Word / PDF / Excel files are
// uploaded, indexed by the worker and found by the library search; a file
// whose extension lies about its content is refused.
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { expect, test } from '../src/fixtures.ts';
import { dialog } from '../src/pages/shell.ts';

const DOCS = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'fixtures', 'docs');

test.describe('documents', { tag: ['@media', '@i18n'] }, () => {
  test('documents: indexed, searched, fake extension refused', async ({ app, page, prefix, capture }) => {
    test.setTimeout(120_000);
    const main = page.getByRole('main');

    async function upload(file: string, name: string, buffer = readFileSync(path.join(DOCS, file))) {
      await main.getByRole('button', { name: app.t('media-upload') }).click();
      const dlg = dialog(page, app.t('media-upload-title'));
      await dlg.locator('input[type=file]').setInputFiles({ name: file, mimeType: 'application/octet-stream', buffer });
      await dlg.getByRole('textbox', { name: app.t('media-upload-name') }).fill(name);
      await dlg.getByRole('button', { name: app.t('media-upload'), exact: true }).click();
      return dlg;
    }

    await app.goto('/media');
    for (const file of ['manuel.docx', 'manuel.pdf', 'mesures.xlsx']) {
      const dlg = await upload(file, `${prefix} ${file}`);
      await expect(dlg).toBeHidden({ timeout: 30_000 });
    }
    await expect(main.getByRole('cell', { name: app.t('media-kind-document'), exact: true }).first()).toBeVisible();
    await expect(main.getByRole('cell', { name: app.t('media-kind-table'), exact: true }).first()).toBeVisible();

    // An executable renamed .pdf: refused with the localized machine code.
    const dlg = await upload('evil.pdf', `${prefix} evil`, Buffer.from('MZ\x90\x00 not a pdf'));
    await app.expectToast(app.t('err-media-format-unsupported'));
    await dlg.getByRole('button', { name: app.t('common-cancel') }).click();
    await app.clearToasts();

    // Exact fault code: found in the Word and the PDF manual (indexing runs
    // in the worker, so search again until both are there).
    const search = page.getByPlaceholder(app.t('media-search-placeholder'));
    const hit = (name: string) => main.getByRole('button').filter({ hasText: `${prefix} ${name}` })
      .filter({ has: page.locator('mark') });
    await expect(async () => {
      // Typed again: the same words would not search twice.
      await search.fill('');
      await search.fill('E-0457');
      await expect(hit('manuel.docx').first()).toBeVisible({ timeout: 2_000 });
      await expect(hit('manuel.pdf').first()).toBeVisible({ timeout: 2_000 });
    }).toPass({ timeout: 60_000 });
    await expect(hit('manuel.docx').locator('mark', { hasText: 'E-0457' })).toBeVisible();
    await capture('documents-search', { caption: 'Library search: a fault code found in a Word and a PDF manual' });

    // Spreadsheet cell, then stemmed prose (plural form of the source word).
    await search.fill('T-88');
    await expect(hit('mesures.xlsx')).toBeVisible();
    await search.fill('vibrations');
    // The stem is found, not highlighted: the excerpt marks exact words only.
    const prose = main.getByRole('button').filter({ hasText: `${prefix} manuel.docx` });
    await expect(prose).toBeVisible();

    // The hit opens the document in the drawer: indexed state, then reindex.
    await prose.click();
    await page.getByRole('tab', { name: app.t('media-analysis-title') }).click();
    await expect(page.getByText(app.t('media-index-status-indexed'))).toBeVisible();
    await capture('documents-index-state', { caption: 'Indexing state of a Word document' });
    await page.getByRole('button', { name: app.t('media-analysis-rerun'), exact: true }).click();
    await app.expectToast(app.t('media-analysis-started'));
  });
});
