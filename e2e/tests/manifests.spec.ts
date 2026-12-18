// YAML files sent by a machine (api.md D1355): who decides is set on the service account,
// the request shows what changes, and accepting takes only the differences on screen.
import { expect, test } from '../src/fixtures.ts';
import { BASE_URL } from '../src/env.ts';

test.describe('manifests of a machine', { tag: '@access' }, () => {
  test('one setting per account, then a launch accepted from its differences', async ({
    app,
    page,
    api,
    prefix,
    capture,
    request,
  }) => {
    const run = `${prefix}-${Date.now()}`.replace(/[^a-z0-9-]/gi, '-').toLowerCase();
    const account = await api.post<{ id: string }>('/iam/service-accounts', { name: run });
    const expires = new Date(Date.now() + 86_400_000).toISOString();
    const key = await api.post<{ secret: string }>(`/iam/service-accounts/${account.id}/keys`, { expires_at: expires });
    await api.post('/iam/assignments', { service_account_id: account.id, managed_role: 'member' });

    // The button of the row opens the setting of this account.
    await app.goto('/access');
    const main = page.getByRole('main');
    await main.getByRole('tab', { name: app.t('access-tab-service-accounts') }).click();
    const row = main.locator('tr').filter({ hasText: run });
    const setting = async (automatic: boolean, shot = false) => {
      await row.getByTestId('machine-approval').click();
      const dlg = page.getByRole('dialog');
      await expect(dlg).toContainText(run);
      if (shot) await capture('yaml-approval', { caption: 'Who decides for one service account' });
      await dlg.getByRole('checkbox').first().setChecked(automatic);
      await dlg.getByRole('button', { name: app.t('common-save'), exact: true }).click();
      await expect(dlg).toBeHidden();
    };
    await setting(true, true);
    await expect(row).toContainText(app.t('machine-approval-alone'));
    await setting(false);
    await expect(row).not.toContainText(app.t('machine-approval-alone'));

    const doc = (name: string, text: string) =>
      `apiVersion: pnex.io/v1\nkind: Taxonomy\nmetadata: { name: ${name} }\nspec: { description: ${text} }\n`;
    const res = await request.post(`${BASE_URL}/api/v1/manifests/apply`, {
      headers: { Authorization: `Bearer ${key.secret}` },
      data: { document: `${doc(`${run}-a`, 'Surface defects')}---\n${doc(`${run}-b`, 'Dimensions')}`, reason: run },
    });
    expect(res.ok(), await res.text()).toBe(true);
    const launch = (await res.json()) as { proposal_id: string; state: string };
    expect(launch.state).toBe('waiting');

    await app.goto('/proposals');
    await page.getByRole('row').filter({ hasText: `${run}-a` }).first().click();
    const panel = page.getByTestId('proposal-detail');
    const changes = panel.getByTestId('manifest-launch-changes');
    await expect(changes).toContainText('Surface defects');
    await expect(changes).toContainText('Dimensions');
    await capture('yaml-launch', { caption: 'Files sent by a machine, with what changes' });

    // Someone else writes the object meanwhile: the differences are read again first.
    await api.post('/taxonomies', { name: `${run}-a`, description: 'By hand' });
    const accept = panel.getByRole('button', { name: app.t('proposals-accept') });
    await accept.click();
    await expect(changes).toContainText('By hand');
    await accept.click();
    await expect
      .poll(async () => (await api.get<{ state: string }>(`/manifests/launches/${launch.proposal_id}`)).state)
      .toBe('applied');

    for (const t of await api.list<{ id: string; name: string }>('/taxonomies')) {
      if (t.name.startsWith(run)) await api.delete(`/taxonomies/${t.id}`);
    }
    await api.delete(`/iam/service-accounts/${account.id}`);
  });
});
