// Geo providers (geo-layers.md phase F): nothing until the org adds a
// basemap, the org page form + Test, the map on the default basemap and its
// switcher; with a live Photon + GraphHopper (PNEX_E2E_GEO_BASE), geocode,
// reverse and route through the server proxy, the address search of the map
// and the address prefilled in a new POI.
import { expect, test } from '../src/fixtures.ts';
import { BASEMAP_DARK_URL, BASEMAP_URL, GEO_BASE } from '../src/env.ts';
import { MapPage } from '../src/pages/map.ts';
import { dialog, fieldAfterLabel } from '../src/pages/shell.ts';

interface Provider {
  id: string;
  name: string;
  kind: string;
}

interface Basemap {
  id: string;
  name: string;
  style_url: string;
  is_default: boolean;
}

// One org-wide default basemap: the tests of this file must not interleave.
test.describe.configure({ mode: 'serial' });

test.describe('geo providers', { tag: '@geo' }, () => {
  test('basemap: notice without provider, added from the org page, switcher', async ({
    app,
    api,
    prefix,
    capture,
  }) => {
    // The suite owns the E2E org: start from no basemap at all.
    for (const p of await api.list<Provider>('/geo/providers')) {
      if (p.kind === 'basemap') await api.delete(`/geo/providers/${p.id}`);
    }
    const map = new MapPage(app);
    await map.open();
    await expect(app.page.getByText(app.t('geo-basemap-none'))).toBeVisible();
    await capture('geo-no-basemap', { caption: 'Map without a basemap provider' });

    // Org page: add a basemap through the form, then Test it.
    const light = `${prefix} light`;
    await app.goto('/orgs/current');
    await app.page.getByRole('button', { name: app.t('geo-add'), exact: true }).click();
    await app.page.locator('#geo-providers-name').fill(light);
    await app.page.locator('#geo-providers-kind').selectOption('basemap');
    await app.page.locator('#geo-providers-url').fill(BASEMAP_URL);
    await capture('geo-provider-form', { caption: 'Adding a basemap provider' });
    await app.page.getByRole('button', { name: app.t('geo-save'), exact: true }).click();
    await app.expectToast(app.t('geo-saved'));

    const row = app.page.getByRole('row').filter({ hasText: light });
    await expect(row).toBeVisible();
    await row.getByRole('button', { name: app.t('geo-test'), exact: true }).click();
    await app.expectToast(app.tr('geo-test-ok'));

    const maps = await api.list<Basemap>('/geo/basemaps');
    const created = maps.find((m) => m.name === light);
    expect(created?.is_default, 'first basemap becomes the default').toBe(true);
    expect(created?.style_url).toBe(BASEMAP_URL);

    // A second basemap: the map opens on the default, the switcher swaps.
    const dark = `${prefix} dark`;
    await api.post('/geo/providers', {
      name: dark,
      kind: 'basemap',
      capabilities: ['basemap'],
      base_url: BASEMAP_DARK_URL,
    });
    await map.open();
    await expect(app.page.getByText(app.t('geo-basemap-none'))).toHaveCount(0);
    const switcher = app.page.getByRole('combobox', { name: app.t('geo-basemap-label') });
    await expect(switcher).toBeVisible();
    await expect(switcher.locator('option:checked')).toHaveText(light);
    await switcher.selectOption({ label: dark });
    await app.page.waitForTimeout(1500);
    await capture('geo-basemap-switcher', { caption: 'Switching basemaps on the map' });
    // The choice is remembered on this device.
    await map.open();
    await expect(switcher.locator('option:checked')).toHaveText(dark);
    await expect(app.page.getByText(app.t('viz-map-unavailable'))).toHaveCount(0);
  });

  test('basemap: the dark variant follows the dark theme', async ({ app, api, prefix }) => {
    const name = `${prefix} themed`;
    const provider = await api.post('/geo/providers', {
      name,
      kind: 'basemap',
      capabilities: ['basemap'],
      base_url: BASEMAP_URL,
      params: { style_url_dark: BASEMAP_DARK_URL },
    });
    try {
      // This page sees a dark profile; the shared test user is left untouched.
      await app.page.route('**/api/v1/user-info', async (route) => {
        const res = await route.fetch();
        const body = await res.json();
        await route.fulfill({ response: res, json: { ...body, profile: { ...body.profile, theme: 'dark' } } });
      });
      const map = new MapPage(app);
      const darkStyle = app.page.waitForRequest((r) => r.url().startsWith(BASEMAP_DARK_URL));
      await map.open();
      const switcher = app.page.getByRole('combobox', { name: app.t('geo-basemap-label') });
      await switcher.selectOption({ label: name });
      await darkStyle;
      await expect(app.page.locator('html')).toHaveAttribute('data-theme', 'dark');
    } finally {
      await api.delete(`/geo/providers/${provider.id}`);
    }
  });

  test('relief: declared on a private S3 bucket from the org page', async ({ app, api, prefix, capture }) => {
    const name = `${prefix} relief`;
    await app.goto('/orgs/current');
    await app.page.getByRole('button', { name: app.t('geo-add'), exact: true }).click();
    await app.page.locator('#geo-providers-name').fill(name);
    await app.page.locator('#geo-providers-kind').selectOption('terrain');
    await app.page.locator('#geo-providers-url').fill('https://s3.example.com/geo/planet.pmtiles');
    await app.page.locator('#geo-providers-auth').selectOption('s3');
    await app.page.locator('#geo-providers-username').fill('access-key');
    await app.page.locator('#geo-providers-region').fill('eu-west-3');
    await capture('geo-relief-form', { caption: 'Declaring a relief on S3' });
    await app.page.getByRole('button', { name: app.t('geo-save'), exact: true }).click();
    await app.expectToast(app.t('geo-saved'));
    const saved = (await api.list<Provider & Record<string, unknown>>('/geo/providers')).find((p) => p.name === name);
    expect(saved).toMatchObject({
      kind: 'terrain',
      auth: 's3',
      username: 'access-key',
      params: { region: 'eu-west-3' },
    });
    await api.delete(`/geo/providers/${saved!.id}`);
  });

  test('3D globe: same map, same site detail, remembered', async ({ app, api, prefix, capture }) => {
    const provider = await api.post('/geo/providers', {
      name: `${prefix} globe`,
      kind: 'basemap',
      capabilities: ['basemap'],
      default_for: ['basemap'],
      base_url: BASEMAP_URL,
    });
    const label = `${prefix} site`;
    const poi = await api.post<{ id: string }>('/pois', { label, latitude: 46.6, longitude: 2.4 });
    try {
      const map = new MapPage(app);
      await map.open();
      const globe = app.page.getByRole('button', { name: app.t('map-globe'), exact: true });
      const pin = app.page.locator('.maplibregl-marker').filter({ hasText: label });
      const projection = () =>
        app.page.evaluate(() => (document.getElementById('pnex-map-host') as any)._pnexMap.getProjection()?.type);
      for (const view of ['mercator', 'globe']) {
        await expect.poll(async () => (await projection()) ?? 'mercator').toBe(view);
        await pin.click();
        await expect(map.drawer.getByText(label).first()).toBeVisible();
        await map.open();
        if (view === 'mercator') await globe.click();
      }
      // Remembered on this device after the reload above.
      await expect(globe).toHaveAttribute('aria-pressed', 'true');
      await capture('map-globe', { caption: 'The map as a 3D globe' });
      await globe.click();
      await expect.poll(projection).toBe('mercator');
    } finally {
      await api.delete(`/pois/${poi.id}`);
      await api.delete(`/geo/providers/${provider.id}`);
    }
  });

  test('geocode, reverse, route, address search and POI prefill', { tag: '@geo-live' }, async ({
    app,
    api,
    prefix,
    capture,
  }) => {
    test.skip(!GEO_BASE, 'PNEX_E2E_GEO_BASE not set (live Photon + GraphHopper)');
    const photon = await api.post<Provider>('/geo/providers', {
      name: `${prefix} photon`,
      kind: 'photon',
      capabilities: ['geocode', 'reverse'],
      default_for: ['geocode', 'reverse'],
      base_url: `${GEO_BASE}/photon`,
      params: { lang: 'fr' },
      rate_limit_per_s: 10,
    });
    const router = await api.post<Provider>('/geo/providers', {
      name: `${prefix} graphhopper`,
      kind: 'graphhopper',
      capabilities: ['route'],
      default_for: ['route'],
      base_url: `${GEO_BASE}/graphhopper`,
      params: { language: 'fr' },
      rate_limit_per_s: 10,
    });

    const { results: hits } = await api.get<{ results: { label: string; lat: number; lon: number }[] }>(
      '/geo/geocode?q=place%20bellecour%20lyon&limit=2',
    );
    expect(hits[0].label).toContain('Bellecour');
    expect(hits[0].lat).toBeCloseTo(45.757, 2);
    expect(hits[0].lon).toBeCloseTo(4.832, 2);

    const { results: near } = await api.get<{ results: { label: string }[] }>('/geo/reverse?lat=45.7578&lon=4.8320');
    expect(near[0].label).toContain('Lyon');

    const route = await api.get<{ distance_m: number; duration_s: number; steps: unknown[]; geometry: any }>(
      '/geo/route?points=45.7578,4.832;45.7606,4.8597',
    );
    expect(route.distance_m).toBeGreaterThan(2_000);
    expect(route.distance_m).toBeLessThan(6_000);
    expect(route.steps.length).toBeGreaterThan(2);
    expect(route.geometry.type).toBe('LineString');

    // The Test button of each provider, from the org page.
    await app.goto('/orgs/current');
    for (const p of [photon, router]) {
      const row = app.page.getByRole('row').filter({ hasText: p.name });
      await row.getByRole('button', { name: app.t('geo-test'), exact: true }).click();
      await app.expectToast(app.tr('geo-test-ok'));
      await app.clearToasts();
    }

    // Map: route between two addresses, drawn, then erased with the panel.
    const map = new MapPage(app);
    await map.open();
    const routeButton = app.page.getByRole('button', { name: app.t('map-route'), exact: true });
    await routeButton.click();
    for (const [field, address] of [
      ['map-route-from', 'place bellecour lyon'],
      ['map-route-to', 'gare de lyon part-dieu'],
    ] as const) {
      const box = app.page.getByRole('searchbox', { name: app.t(field) });
      await box.fill(address);
      await app.page.getByRole('button', { name: /Lyon/ }).first().click();
      await expect(box).toHaveValue(/Lyon/);
    }
    await expect(app.page.getByTestId('map-route-result')).toHaveText(/^\d+ km · \d+ min$/);
    const drawn = () =>
      app.page.evaluate(
        () => (document.getElementById('pnex-map-host') as any)._pnexTracks?.tracks?.[0]?.segments[0].length ?? 0,
      );
    expect(await drawn()).toBeGreaterThan(10);
    await capture('map-route', { caption: 'A route between two addresses' });
    await routeButton.click();
    await expect.poll(drawn).toBe(0);

    // Address search → « + POI » → form prefilled with the address.
    const search = app.page.getByRole('searchbox', { name: app.t('geo-search-placeholder') });
    await search.fill('place bellecour lyon');
    await search.press('Enter');
    const addHere = app.page.getByRole('button', { name: app.t('geo-search-add-poi'), exact: true }).first();
    await expect(addHere).toBeVisible();
    await capture('geo-address-search', { caption: 'Address search on the map' });
    await addHere.click();
    const form = dialog(app.page, app.t('poi-add-title'));
    await expect(fieldAfterLabel(form, app.t('poi-field-label'))).toHaveValue(/Bellecour/);
    await expect(fieldAfterLabel(form, app.t('poi-field-location'))).toHaveValue(/Lyon/);
    const label = `${prefix} bellecour`;
    await fieldAfterLabel(form, app.t('poi-field-label')).fill(label);
    await form.getByRole('button', { name: app.t('poi-save'), exact: true }).click();
    await expect(form).toBeHidden();
    const poi = (await api.list<{ id: string; label: string; latitude: number }>('/pois')).find(
      (p) => p.label === label,
    );
    expect(poi?.latitude).toBeCloseTo(45.757, 2);
    await api.delete(`/pois/${poi!.id}`);

    // Add mode: a click on the map prefills the location by reverse geocoding.
    await app.page.getByRole('button', { name: app.t('poi-add') }).click();
    const box = (await map.map.boundingBox())!;
    await app.page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
    const created = dialog(app.page, app.t('poi-add-title'));
    await expect(fieldAfterLabel(created, app.t('poi-field-location'))).not.toHaveValue('');
    await created.getByRole('button', { name: app.t('common-close') }).click();
    await expect(created).toBeHidden();
  });
});
