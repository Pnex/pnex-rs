// Story view with bundles (cases.md §3.13, D1130–D1134): an organization
// gathers the threads of the people it employs while the link holds, a
// thread leaves it when the link ends, a band closes into one line, and the
// choices are saved with the case. Objects carry the test prefix.
import { expect, test } from '../src/fixtures.ts';

const instant = (t: string) => ({ from: t, to: t, precision: 'instant' });

test.describe('case story bundles', { tag: ['@cases'] }, () => {
  test.beforeEach(async ({ api }) => {
    await api.post('/ontology/packs/investigation/install', {}).catch(() =>
      api.post('/ontology/packs/investigation/install', {}),
    );
  });

  test('threads run in the bundle of their employer, a closed band is a line', async ({
    app,
    page,
    api,
    prefix,
    capture,
  }) => {
    const run = Date.now().toString(36);
    const obj = (type_key: string, title: string) =>
      api.post('/ontology/objects', { type_key, title: `${prefix} ${run} ${title}`, properties: {} });
    const [atelier, chaine, morel, diallo, ferrand] = await Promise.all([
      obj('organization', 'Atelier Vernet'),
      obj('organization', 'Terrain et industrie'),
      obj('person', 'Claire Morel'),
      obj('person', 'Lamine Diallo'),
      obj('person', 'Alice Ferrand'),
    ]);
    const employs = (org: any, who: any, valid_from: string, valid_to?: string) =>
      api.post('/ontology/links', {
        link_type: 'employs',
        source_id: org.id,
        target_id: who.id,
        valid_from,
        ...(valid_to ? { valid_to } : {}),
      });
    await employs(atelier, morel, '2025-01-01T00:00:00Z');
    await employs(atelier, diallo, '2025-01-01T00:00:00Z', '2025-03-28T00:00:00Z');
    await employs(chaine, diallo, '2025-03-28T00:00:00Z');

    const kase = await api.post('/ontology/objects', {
      type_key: 'case',
      title: `${prefix} ${run} press dispute`,
      properties: { status: 'open', legal_basis: 'contract' },
    });
    const at = (who: any[]) => who.map((o) => ({ object_id: o.id }));
    for (const [title, when, who] of [
      ['Contract signed', '2025-01-12T09:00:00Z', [morel, atelier]],
      ['Audit', '2025-03-10T09:00:00Z', [morel, diallo, ferrand]],
      ['Workshop video', '2025-04-15T09:00:00Z', [diallo, ferrand, chaine]],
      ['Dispute', '2025-05-20T09:00:00Z', [morel, ferrand, diallo]],
    ] as [string, string, any[]][]) {
      await api.post(`/cases/${kase.id}/events`, { title, occurred: instant(when), attach: at(who) });
    }

    await app.goto(`/cases/${kase.id}`);
    await page.getByTestId('case-view-story').click();
    const drawing = page.getByTestId('case-story-bundles');
    await expect(drawing).toBeVisible();
    // Titles are shortened in the drawing: the band buttons carry the full name.
    for (const name of ['Atelier Vernet', 'Terrain et industrie'])
      await expect(drawing.getByRole('button', { name: new RegExp(`${run} ${name}`) })).toBeVisible();
    // Lamine Diallo leaves the first bundle when the link ends.
    await expect(drawing).toContainText(`Leaves`);
    await capture('case-story-bundles', { caption: 'Threads run in the bundle of their employer' });

    // A band closes into one line; the choice is saved with the case.
    const toggle = drawing.getByRole('button', { name: new RegExp(`${run} Atelier Vernet`) });
    await toggle.click();
    await expect(toggle).toHaveAttribute('aria-expanded', 'false');
    await expect
      .poll(async () => (await api.get(`/cases/${kase.id}/layout`)).story.closed)
      .toEqual([atelier.id]);
    await capture('case-story-bundle-closed', { caption: 'A closed bundle is one line with a count' });

    // Bundles off: the threads come back as before.
    await page.getByTestId('case-story-bundles-choice').selectOption('flat');
    await expect(drawing).toBeHidden();
    await expect
      .poll(async () => (await api.get(`/cases/${kase.id}/layout`)).story.flat)
      .toBe(true);
  });
});
