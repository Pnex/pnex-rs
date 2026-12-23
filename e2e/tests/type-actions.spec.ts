// The actions of a type (ontology-evolution.md D1438): declared on the type page, refused with the
// message of their condition, run by a person, or asked by a machine and accepted.
import { expect, test } from '../src/fixtures.ts';
import { BASE_URL } from '../src/env.ts';
import { mobileLayoutIssues } from '../src/mobile-layout.ts';

test.describe('actions of a type', { tag: ['@ontology', '@i18n'] }, () => {
  test('declared on the type, run by a person, asked by a machine', async ({
    app,
    page,
    api,
    prefix,
    capture,
    request,
  }) => {
    const run = `${prefix}-${Date.now()}`.replace(/[^a-z0-9-]/gi, '-').toLowerCase();
    const type = `t_${run.replace(/-/g, '_')}`.slice(0, 40);
    const status = { key: 'status', name: 'Status', kind: 'enum', values: ['open', 'done'] };
    const note = { key: 'note', name: 'Note', kind: 'text' };
    await api.post('/ontology/types', {
      def: { key: type, name: run, icon: 'cube', properties: [status, note] },
    });

    // The type page: a parameter, a condition with its message, two properties written.
    await app.goto(`/ontology/types/${type}`);
    const section = page.getByTestId('onto-actions');
    await section.getByTestId('onto-add-action').click();
    await section.getByTestId('onto-action-key').fill('close');
    await section.getByTestId('onto-action-name').fill('Close it');
    await section.getByTestId('onto-action-add-param').click();
    await section.getByTestId('onto-param-key').fill('why');
    await section.getByTestId('onto-action-add-condition').click();
    await section.getByTestId('onto-condition-message').fill('Already closed.');
    const all = section.locator('[data-condition-group="0"]');
    await all.getByRole('button', { name: app.t('onto-actions-add-filter') }).click();
    await all.locator('[data-filter="0"] input').fill('open');
    await all.getByRole('button', { name: app.t('onto-actions-add-filter') }).click();
    await all.locator('[data-filter="1"] select').first().selectOption('$me.role');
    await all.locator('[data-filter="1"]').getByLabel(app.t('role-owner')).check();
    await all.locator('[data-filter="1"]').getByLabel(app.t('role-member')).check();
    await section.getByTestId('onto-action-add-set').click();
    await section.getByTestId('onto-write-add-property').click();
    await section.locator('[data-write-property="status"]').getByTestId('onto-write-value').selectOption('done');
    await section.getByTestId('onto-write-add-property').click();
    await section.locator('[data-write-property="note"]').getByTestId('onto-write-from').selectOption('param');
    await capture('guide-type-actions', { caption: 'The actions of a type' });
    expect(await mobileLayoutIssues(page)).toEqual([]);
    await page.setViewportSize({ width: 360, height: 780 });
    expect(await mobileLayoutIssues(page)).toEqual([]);
    // A long name with no space keeps the page within the phone.
    await section.getByTestId('onto-action-name').fill('W'.repeat(80));
    expect(await mobileLayoutIssues(page)).toEqual([]);
    await section.scrollIntoViewIfNeeded();
    await capture('type-actions-phone');
    await section.getByTestId('onto-action-name').fill('Close it');
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.getByTestId('onto-save-type').click();
    await app.expectToast(app.t('onto-type-saved'));
    const saved = await api.get<any>(`/ontology/types/${type}`);
    const [action] = saved.def.actions;
    expect(action.conditions[0].all).toEqual([
      { key: 'status', op: 'eq', value: 'open' },
      { key: '$me.role', op: 'in', value: ['owner', 'member'] },
    ]);
    expect(action.writes).toEqual([{ set: { status: 'done', note: '$why' } }]);

    // A person: preview, run, undo.
    const make = (title: string, properties: object) =>
      api.post<any>('/ontology/objects', { type_key: type, title: `${run} ${title}`, properties });
    const one = await make('one', { status: 'open' });
    await app.goto(`/ontology/object/${one.id}`);
    await page.getByTestId('more-actions').click();
    await page.locator('[data-action="close"]').click();
    const dlg = page.getByRole('dialog');
    await dlg.locator('input').first().fill('fixed');
    await dlg.getByTestId('onto-action-check').click();
    await expect(dlg.getByTestId('onto-action-preview')).toContainText('done');
    await capture('guide-run-action', { caption: 'What the action would write' });
    await dlg.getByRole('button', { name: app.t('onto-action-run') }).click();
    await expect(dlg.getByTestId('onto-action-done')).toBeVisible();
    expect((await api.get<any>(`/ontology/objects/${one.id}`)).properties).toMatchObject({
      status: 'done',
      note: 'fixed',
    });
    await dlg.getByTestId('onto-action-undo').click();
    await expect
      .poll(async () => (await api.get<any>(`/ontology/objects/${one.id}`)).properties.status)
      .toBe('open');

    // The condition does not hold: its message, nothing written.
    const two = await make('two', { status: 'done' });
    await app.goto(`/ontology/object/${two.id}`);
    await page.getByTestId('more-actions').click();
    await page.locator('[data-action="close"]').click();
    await dlg.getByRole('button', { name: app.t('onto-action-run') }).click();
    await expect(dlg.getByTestId('onto-action-refused')).toContainText('Already closed.');

    // A machine asks: one proposal, which shows the writes and runs once accepted.
    const account = await api.post<{ id: string }>('/iam/service-accounts', { name: run });
    const expires = new Date(Date.now() + 86_400_000).toISOString();
    const key = await api.post<{ secret: string }>(`/iam/service-accounts/${account.id}/keys`, { expires_at: expires });
    await api.post('/iam/assignments', { service_account_id: account.id, managed_role: 'member' });
    const asked = await request.post(`${BASE_URL}/api/v1/ontology/objects/${one.id}/actions/close/ask`, {
      headers: { Authorization: `Bearer ${key.secret}` },
      data: { params: { why: 'by a machine' } },
    });
    expect(asked.status(), await asked.text()).toBe(202);
    expect((await asked.json()).proposed).toBe(true);
    await app.goto('/proposals');
    await page.getByRole('row').filter({ hasText: `${run} one` }).first().click();
    const panel = page.getByTestId('proposal-detail');
    await expect(panel.getByTestId('onto-action-preview')).toContainText('by a machine');
    await capture('action-proposal', { caption: 'An action a machine asked for' });
    await panel.getByRole('button', { name: app.t('proposals-accept') }).click();
    await expect
      .poll(async () => (await api.get<any>(`/ontology/objects/${one.id}`)).properties.note)
      .toBe('by a machine');

    await api.delete(`/iam/service-accounts/${account.id}`);
    for (const o of [one, two]) await api.delete(`/ontology/objects/${o.id}`);
  });
});
