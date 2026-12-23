// Ontology (ontology.md D176–D191): the maintenance pack, typed objects
// created from the explorer, temporal links (open, close, history), the
// local graph, the type editor (a new version), the packs tab and the
// global search. Objects are titled with the test prefix: the ontology is
// not swept between runs, a type cannot be deleted while it has objects.
import { expect, test } from '../src/fixtures.ts';
import { dialog } from '../src/pages/shell.ts';
import { escapeRe } from '../src/pages/notifications.ts';

test.describe('ontology', { tag: ['@ontology', '@i18n'] }, () => {
  test.beforeEach(async ({ api }) => {
    // Idempotent at the same version; two workers installing at once may
    // collide on the first install (409): the second attempt finds it done.
    await api.post('/ontology/packs/maintenance/install', {}).catch(() =>
      api.post('/ontology/packs/maintenance/install', {}),
    );
  });

  test('creates a pump, links it, closes the link and reads its history', async ({
    app,
    page,
    api,
    prefix,
    capture,
  }) => {
    const line = await api.post('/ontology/objects', {
      type_key: 'line',
      title: `${prefix} line`,
      properties: { code: 'L2' },
    });

    // Explorer: pick the Pump type, create one through the typed form.
    await app.goto('/ontology');
    await page.getByTestId('onto-type-filter').selectOption('pump');
    await page.getByRole('button', { name: app.t('onto-new-object') }).click();
    const form = dialog(page, app.tr('onto-new-typed'));
    await expect(form).toBeVisible();
    await form.getByTestId('onto-object-title').fill(`${prefix} pump`);
    // Required property missing: refused locally with the field token.
    await form.getByRole('button', { name: app.t('common-save') }).click();
    await expect(form.getByText(app.t('err-required'))).toBeVisible();
    await form.locator('[data-prop="serial"] input').fill('S-12');
    await form.locator('[data-prop="status"] select').selectOption('running');
    await capture('ontology-new-pump', { caption: 'A pump created from the typed form' });
    await form.getByRole('button', { name: app.t('common-save') }).click();

    // Object page.
    await expect(page).toHaveURL(/\/ontology\/object\//);
    await expect(page.getByRole('heading', { name: `${prefix} pump` })).toBeVisible();
    await expect(page.getByTestId('onto-overview').locator('[data-prop="serial"]')).toContainText('S-12');
    await expect(page.getByTestId('onto-overview')).toContainText(app.t('onto-no-links'));
    // The overview shows what is filled; the Properties tab unfolds the rest.
    await page.getByRole('tab', { name: app.t('onto-tab-properties') }).click();
    const all = page.locator('[data-prop]');
    const filled = await all.count();
    await page.getByTestId('onto-empty-fields').click();
    expect(await all.count()).toBeGreaterThan(filled);

    // Links: open "feeds" towards the line.
    await page.getByRole('tab', { name: app.t('onto-tab-links') }).click();
    await page.getByTestId('onto-add-link').click();
    const linkForm = dialog(page, app.t('onto-add-link'));
    await linkForm.getByTestId('onto-link-type').selectOption('feeds:out');
    await linkForm.getByTestId('ref-search').fill(line.title);
    await linkForm.getByTestId('ref-option').filter({ hasText: line.title }).click();
    await linkForm.getByRole('button', { name: app.t('onto-open-link') }).click();
    const row = page.locator('[data-link="feeds"]');
    await expect(row).toContainText(`${prefix} line`);
    await capture('ontology-links', { caption: 'A typed link, valid since now' });

    // Graph: the pump and the line.
    await page.getByRole('tab', { name: app.t('onto-tab-graph') }).click();
    const graph = page.getByTestId('ontology-graph');
    await expect(graph).toBeVisible();
    await expect(graph).toContainText(`${prefix} line`);
    await capture('ontology-graph', { caption: 'Local graph of the object' });

    // Close the link: gone from "now", kept in the history.
    await page.getByRole('tab', { name: app.t('onto-tab-links') }).click();
    await row.getByTestId('onto-close-link').click();
    await app.expectToast(app.t('onto-link-closed'));
    await expect(page.locator('[data-link="feeds"]')).toHaveCount(0);
    await page.getByLabel(app.t('onto-history')).check();
    await expect(page.locator('[data-link="feeds"]')).toHaveCount(1);
    await expect(page.locator('[data-link="feeds"]')).toContainText('→');

    // Both ends see the closed link in their history (API side).
    const hist = await api.list(`/ontology/objects/${line.id}/links?history=true`);
    expect(hist.some((l: any) => l.link_type === 'feeds' && l.valid_to)).toBe(true);
  });

  test('edits a type and lists the packs', async ({ app, page, api, prefix }) => {
    // The schema list is paginated: open the type by its URL.
    await app.goto('/ontology/types/machine');
    await expect(page).toHaveURL(/\/ontology\/types\/machine/);
    const before = await api.get('/ontology/types/machine');

    // A new property appended, saved as a new version.
    await page.getByTestId('onto-add-property').click();
    const rows = page.locator('[data-property-row]');
    const last = rows.last();
    // Unique per run: the type is not swept, a reused key is a duplicate.
    const key = `p_${Date.now().toString(36)}${prefix.endsWith('fr') ? 'f' : 'e'}`;
    await last.getByTestId('onto-prop-key').fill(key);
    await last.getByTestId('onto-prop-kind').selectOption('number');
    await page.getByTestId('onto-save-type').click();
    await app.expectToast(app.t('onto-type-saved'));
    const after = await api.get('/ontology/types/machine');
    expect(after.version).toBe(before.version + 1);
    expect(after.def.properties.some((p: any) => p.key === key)).toBe(true);

    // Packs: the maintenance pack is installed.
    await app.goto('/ontology?tab=packs');
    const card = page.locator('[data-pack="maintenance"]');
    await expect(card).toBeVisible();
    await expect(card.getByText(app.tr('onto-pack-installed'))).toBeVisible();
  });

  test('global search finds an object', async ({ app, page, api, prefix }) => {
    // Unique per run: objects are not swept between runs.
    const title = `${prefix} plant ${Date.now().toString(36)}`;
    const site = await api.post('/ontology/objects', {
      type_key: 'site',
      title,
      properties: {},
    });
    await app.goto('/');
    const search = page.getByPlaceholder(app.t('search-placeholder')).first();
    await search.fill(title);
    await expect(page.getByText(app.t('search-group-object'), { exact: true }).first()).toBeVisible();
    await page.getByRole('button', { name: new RegExp(`^${escapeRe(title)}`) }).click();
    await expect(page).toHaveURL(new RegExp(`/ontology/object/${site.id}`));
  });

  test('the provenance tab lists the external identities of an object', async ({ app, page, api, prefix }) => {
    const site = await api.post('/ontology/objects', {
      type_key: 'site',
      title: `${prefix} site ${Date.now().toString(36)}`,
      properties: {},
    });
    // An identity names one live object: unique per object, the projects run side by side.
    await api.put(`/ontology/objects/${site.id}/external-ids/erp`, { external_id: `S-${site.id}`, direction: 'in' });
    await app.goto(`/ontology/object/${site.id}`);
    await page.locator('[data-tab="provenance"]').click();
    const ids = page.getByTestId('onto-external-ids');
    await expect(ids).toContainText('erp');
    await expect(ids).toContainText(`S-${site.id}`);
    // Removed by hand after a confirmation: the panel goes with its last identity.
    await ids.getByTestId('onto-external-id-remove').click();
    await page.getByRole('alertdialog').getByRole('button', { name: app.t('onto-external-id-remove') }).click();
    await expect(ids).toHaveCount(0);
    const back = await api.get(`/ontology/objects/${site.id}/external-ids`);
    expect(back.results).toHaveLength(0);
  });

  test('a link row unfolds to its external identities', async ({ app, page, api, prefix }) => {
    const stamp = Date.now().toString(36);
    const a = await api.post('/ontology/objects', { type_key: 'site', title: `${prefix} a ${stamp}`, properties: {} });
    const b = await api.post('/ontology/objects', { type_key: 'site', title: `${prefix} b ${stamp}`, properties: {} });
    // A link type of its own: the projects run side by side, each with its key.
    const key = `e2e_feeds_${stamp}_${prefix}`.toLowerCase().replace(/[^a-z0-9_]/g, '_').slice(0, 60);
    await api.post('/ontology/link-types', { key, name: 'feeds', from_types: ['site'], to_types: ['site'] });
    const link = await api.post('/ontology/links', { link_type: key, source_id: a.id, target_id: b.id, attributes: {} });
    await api.put(`/ontology/links/${link.id}/external-ids/erp`, { external_id: `L-${link.id}`, direction: 'in' });
    await app.goto(`/ontology/object/${a.id}`);
    await page.locator('[data-tab="links"]').click();
    const toggle = page.getByTestId('onto-link-external-ids-toggle').first();
    await expect(toggle).toHaveAttribute('aria-expanded', 'false');
    await toggle.click();
    await expect(toggle).toHaveAttribute('aria-expanded', 'true');
    await expect(page.getByTestId('onto-link-external-ids')).toContainText(`L-${link.id}`);
  });

  test('following a link shows the linked object', async ({ app, page, api, prefix }) => {
    const stamp = Date.now().toString(36);
    const a = await api.post('/ontology/objects', { type_key: 'site', title: `${prefix} from ${stamp}`, properties: {} });
    const b = await api.post('/ontology/objects', { type_key: 'site', title: `${prefix} to ${stamp}`, properties: {} });
    const key = `e2e_follows_${stamp}_${prefix}`.toLowerCase().replace(/[^a-z0-9_]/g, '_').slice(0, 60);
    await api.post('/ontology/link-types', { key, name: 'follows', from_types: ['site'], to_types: ['site'] });
    await api.post('/ontology/links', { link_type: key, source_id: a.id, target_id: b.id, attributes: {} });
    await app.goto(`/ontology/object/${a.id}`);
    await expect(page.getByRole('heading', { name: a.title, exact: true })).toBeVisible();
    await page.locator('[data-tab="links"]').click();
    await page.getByRole('link', { name: b.title }).first().click();
    await expect(page).toHaveURL(new RegExp(`/ontology/object/${b.id}`));
    await expect(page.getByRole('heading', { name: b.title, exact: true })).toBeVisible();
    await expect(page.getByRole('heading', { name: a.title, exact: true })).toHaveCount(0);
  });
});

test.describe('same entity', { tag: ['@ontology', '@i18n'] }, () => {
  test('the records of one person are read together, then parted', async ({
    app,
    page,
    api,
    prefix,
    capture,
  }) => {
    const install = () => api.post('/ontology/packs/investigation/install', {});
    await install().catch(install);
    const make = (type_key: string, title: string, properties = {}) =>
      api.post('/ontology/objects', { type_key, title: `${prefix} ${title}`, properties });
    const jean = await make('person', 'Jean Dupont', { notes: 'Seen in Lyon' });
    const john = await make('person', 'John Martin', { notes: 'Seen in Lille' });
    const phone = await make('identifier', 'phone', { kind: 'phone', value: `+336${String(Date.now()).slice(-8)}` });
    const link = (link_type: string, source_id: string, target_id: string, attributes = {}) =>
      api.post('/ontology/links', { link_type, source_id, target_id, attributes });
    await link('uses_identifier', john.id, phone.id);

    // Alone: no tab.
    await app.goto(`/ontology/object/${jean.id}`);
    await expect(page.getByRole('tab', { name: app.t('onto-tab-links') })).toBeVisible();
    const tab = page.locator('[data-tab="identity"]');
    await expect(tab).toHaveCount(0);

    await link('same_as', jean.id, john.id, { reason: 'Same fingerprints' });
    await page.reload();
    await tab.click();
    const panel = page.getByTestId('onto-identity');
    await expect(panel).toContainText('Same fingerprints');
    // Both values, each with the record that gives it; the phone of the other record.
    const notes = panel.locator('[data-prop="notes"]');
    await expect(notes).toContainText('Seen in Lyon');
    await expect(notes).toContainText('Seen in Lille');
    await expect(notes).toContainText(john.title);
    await expect(page.getByTestId('onto-identity-links')).toContainText(phone.title);
    await capture('same-entity', { caption: 'Two records of one person, read together' });

    await panel.getByTestId('onto-identity-undo').click();
    await expect(tab).toHaveCount(0);
    await expect(page.getByTestId('onto-overview')).toBeVisible();
  });
});

test.describe('matching', { tag: ['@ontology', '@flows', '@i18n'] }, () => {
  test('the flow a pack ships compares the type that declares clues', async ({ app, page, api }) => {
    const install = () => api.post('/ontology/packs/investigation/install', {});
    await install().catch(install);
    const flows = await api.get<any>('/flows?limit=100&search=same%20person');
    const flow = flows.results.find((f: any) => f.name === 'Investigation · same person');
    await app.goto(`/flows?id=${flow.id}`);
    // The canvas cuts a long name; the whole one is in the <title> of the node.
    const name = page.locator('title').getByText(app.t('flows-palette-identity-match'), { exact: true });
    await page.locator('g').filter({ has: name }).last().click({ force: true });
    await expect(page.getByTestId('identity-match-type')).toHaveValue('person');
    await expect(page.getByTestId('identity-match-automatic')).not.toBeChecked();
  });
});

test.describe('type dashboards', { tag: ['@ontology', '@dashboards'] }, () => {
  test('a pump dashboard is drawn for the pump picked by the viewer', async ({ app, page, api, prefix }) => {
    await api.post('/ontology/packs/maintenance/install', {}).catch(() =>
      api.post('/ontology/packs/maintenance/install', {}),
    );
    const title = `${prefix} pump ${Date.now().toString(36)}`;
    const pump = await api.post('/ontology/objects', { type_key: 'pump', title, properties: { serial: 'S' } });
    const dash = await api.post('/dashboards', { name: `${prefix} pump dashboard` });
    await api.patch(`/dashboards/${dash.id}`, {
      expected_version_number: dash.current_version_number,
      layout: {
        canvas: { width: 800, height: 600 },
        object_type: 'pump',
        widgets: [
          {
            id: 'w1',
            type: 'gauge',
            title: 'Temperature',
            x: 20,
            y: 20,
            w: 200,
            h: 200,
            source: [{ metric: '', device_id: '', window: '1h', object_property: 'temperature' }],
          },
        ],
      },
    });
    await app.goto(`/dashboards?id=${dash.id}`);
    const picker = page.getByTestId('dashboard-object-picker');
    await expect(picker).toBeVisible();
    await picker.getByRole('button').click();
    await picker.getByTestId('ref-search').fill(pump.title);
    await picker.getByTestId('ref-option').filter({ hasText: pump.title }).click();
    await expect(picker).toContainText(pump.title);
    await expect(page.getByText('Temperature').first()).toBeVisible();
    await api.delete(`/dashboards/${dash.id}`).catch(() => {});
  });
});
