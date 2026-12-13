// Data catalog (catalog.md D1189–D1190) and definitions (ontology.md D1220): a Table with
// its sheet, the definition of a type written in the editor and shown on its objects.
// Every text is the longest the server takes, or a name without a break opportunity.
import { expect, test } from '../src/fixtures.ts';
import { mobileLayoutIssues } from '../src/mobile-layout.ts';
import { escapeRe } from '../src/pages/notifications.ts';

const WORD = 'Donaudampfschifffahrtsgesellschaftskapitänsmützenabzeichenverordnung';
const fit = (text: string, max: number) => text.repeat(Math.ceil(max / text.length)).slice(0, max);

test.describe('data catalog', { tag: ['@ontology', '@i18n'] }, () => {
  test.beforeEach(async ({ api }) => {
    await api.post('/ontology/packs/data_catalog/install', {}).catch(() =>
      api.post('/ontology/packs/data_catalog/install', {}),
    );
  });

  test('a Table shows its sheet, is found by a search and fits a phone', async ({
    app,
    page,
    api,
    prefix,
    capture,
  }) => {
    const id = Date.now().toString(36);
    const name = fit(`t${id}_customer_invoices_consolidated_group_`, 255);
    const table = await api.post('/datasets', { name });

    await app.goto(`/pipelines/tables/${table.id}`);
    const panel = page.getByTestId('table-catalog');
    await expect(panel).toContainText(app.t('pipe-table-catalog-empty'));

    const object = await api.get(`/ontology/resolve/dataset/${table.id}`);
    const url = 'https://intranet.example.com/finance/consolidation/2026/rules?version=12&lang=en';
    const description = fit(`One line per invoice, VAT excluded.\n${url}${url} ${WORD} `, 4000).trim();
    await api.put(`/ontology/objects/${object.id}`, {
      expected_version: object.version,
      properties: { description },
    });
    const steward = await api.post('/ontology/objects', {
      type_key: 'org_unit',
      title: `${prefix} ${id} ${WORD}`,
      properties: { kind: 'department' },
    });
    const team = await api.post('/iam/teams', { name: `${prefix} ${id}` });
    const person = await api.post('/ontology/objects', { type_key: 'person', title: 'Jo' });
    const domain = await api.post('/ontology/objects', {
      type_key: 'data_domain',
      title: fit(`${prefix} ${WORD} `, 250).trim(),
    });
    const terms = [];
    for (let i = 0; i < 12; i++) {
      terms.push(
        await api.post('/ontology/objects', {
          type_key: 'glossary_term',
          title: i ? `${prefix} 客户 🧾 ${i}` : `${prefix} ${WORD}`,
          properties: { definition: 'x', status: 'draft' },
        }),
      );
    }
    for (const [link_type, target] of [
      ['stewarded_by', steward],
      ['stewarded_by', person],
      ['in_domain', domain],
      ...terms.map((t) => ['defined_by', t] as const),
    ] as const) {
      await api.post('/ontology/links', { link_type, source_id: object.id, target_id: target.id });
    }

    await page.reload();
    await expect(panel).toContainText('One line per invoice, VAT excluded.');
    await expect(panel.getByRole('link', { name: 'Jo', exact: true })).toBeVisible();
    await capture('table-catalog', { caption: 'What a Table means and who answers for it' });
    expect(await mobileLayoutIssues(page)).toEqual([]);
    await page.setViewportSize({ width: 360, height: 780 });
    expect(await mobileLayoutIssues(page)).toEqual([]);
    const size = await panel.evaluate((e) => [e.scrollWidth, e.clientWidth]);
    expect(size[0]).toBeLessThanOrEqual(size[1]);
    await capture('table-catalog-phone');

    // The access team names the unit it stands for; the two stay apart.
    await page.setViewportSize({ width: 1440, height: 900 });
    await app.goto('/access');
    await page.getByRole('tab', { name: app.t('access-tab-teams') }).click();
    const row = page.getByRole('row').filter({ hasText: team.name });
    await row.getByRole('button', { name: app.t('access-edit') }).click();
    const dialog = page.getByRole('dialog');
    await dialog.getByTestId('ref-search').fill(`${prefix} ${id}`);
    // The list opens on every unit: name the one to click, the search may not have answered yet.
    await dialog.getByTestId('ref-option').filter({ hasText: steward.title }).click();
    await expect(dialog.getByTestId('ref-chosen')).toBeVisible();
    await capture('team-unit', { caption: 'An access team and the unit of the company it stands for' });
    await dialog.getByRole('button', { name: app.t('common-save') }).click();
    await expect
      .poll(async () => (await api.get(`/iam/teams/${team.id}`)).unit_id)
      .toBe(steward.id);

    await app.goto('/');
    await page.getByPlaceholder(app.t('search-placeholder')).first().fill(name);
    const hit = page.getByRole('button', { name: new RegExp(`^${escapeRe(name)}`) });
    await expect(hit).toBeVisible();
    await capture('table-search');
    await hit.click();
    await expect(page).toHaveURL(new RegExp(`/pipelines/tables/${table.id}`));
  });

  test('a definition written in the type editor helps whoever fills the object', async ({
    app,
    page,
    api,
    prefix,
    capture,
  }) => {
    const key = `e2e_def_${Date.now().toString(36)}`;
    const text = { kind: 'text' };
    await api.post('/ontology/types', {
      def: {
        key,
        name: `${prefix} invoice`,
        icon: 'cube',
        properties: [
          { key: 'amount', name: 'Amount', kind: 'number', unit: 'EUR' },
          { key: 'note', name: fit(`${WORD} `, 100).trim(), ...text },
        ],
      },
    });

    await app.goto(`/ontology/types/${key}`);
    const long = fit(`Total of the invoice, VAT excluded. ${WORD}${WORD}${WORD} `, 600);
    await page.getByTestId('onto-type-description').fill('A line counts once it is paid.');
    await page.getByTestId('onto-prop-description').first().fill(long);
    await capture('type-definitions', { caption: 'The definition of a type and of its properties' });
    expect(await mobileLayoutIssues(page)).toEqual([]);
    await page.getByRole('button', { name: app.t('common-save'), exact: true }).first().click();
    await expect
      .poll(async () => {
        const types = await api.list('/ontology/types');
        const def = types.find((t) => t.def.key === key).def;
        return [def.description, def.properties[0].description];
      })
      .toEqual(['A line counts once it is paid.', long.trim()]);

    const object = await api.post('/ontology/objects', {
      type_key: key,
      title: `${prefix} F-1`,
      properties: { amount: 12 },
    });
    await page.setViewportSize({ width: 360, height: 780 });
    await app.goto(`/ontology/object/${object.id}`);
    await expect(page.locator('[data-prop="amount"] dt')).toHaveAttribute('title', long.trim());
    await page.getByRole('button', { name: app.t('onto-edit'), exact: true }).first().click();
    const form = page.getByRole('dialog');
    await expect(form.locator('[data-prop="amount"]')).toContainText('VAT excluded');
    const size = await form.locator('[data-prop="amount"]').evaluate((e) => [e.scrollWidth, e.clientWidth]);
    expect(size[0]).toBeLessThanOrEqual(size[1]);
    await capture('object-form-definitions');
  });
});
