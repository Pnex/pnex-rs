// A customer operates sites (ontology.md annex C, D1129): the customer's page
// lists its sites, a site names its customer, in the UI language.
import { expect, test } from '../src/fixtures.ts';

test('a customer shows the sites it operates', { tag: ['@maintenance', '@i18n'] }, async ({ app, page, api, prefix, uiLocale }) => {
  await api.post('/ontology/packs/maintenance_partners/install', {});
  const customer = await api.post('/ontology/objects', { type_key: 'organization', title: `${prefix} shop`, properties: {} });
  const sites = [];
  for (const name of ['cold room', 'warehouse']) {
    const site = await api.post('/ontology/objects', { type_key: 'site', title: `${prefix} ${name}`, properties: {} });
    await api.post('/ontology/links', { link_type: 'operates', source_id: customer.id, target_id: site.id });
    sites.push(site);
  }

  await app.goto(`/ontology/object/${customer.id}`);
  await page.getByRole('tab', { name: app.t('onto-tab-links') }).click();
  const operated = page.locator('li[data-link="operates"]');
  await expect(operated).toHaveCount(2);
  await expect(operated.first()).toContainText(uiLocale === 'fr-FR' ? 'exploite' : 'operates');  // english-guard: allow (French label of the pack)
  await expect(operated.filter({ hasText: `${prefix} cold room` })).toHaveCount(1);

  await app.goto(`/ontology/object/${sites[0].id}`);
  await page.getByRole('tab', { name: app.t('onto-tab-links') }).click();
  const by = page.locator('li[data-link="operates"]');
  await expect(by).toContainText(uiLocale === 'fr-FR' ? 'est exploité par' : 'is operated by');  // english-guard: allow (French label of the pack)
  await expect(by).toContainText(`${prefix} shop`);
});
