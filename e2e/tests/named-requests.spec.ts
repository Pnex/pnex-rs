// Named requests on an outside system (connectors.md D1160–D1239, D1290–D1293): written in a
// collection with a variable, tried, found in the journal of outside calls, then searched in
// the box of a flow node.
import { expect, test } from '../src/fixtures.ts';
import { FlowsPage } from '../src/pages/flows.ts';
import { dialog } from '../src/pages/shell.ts';

test.describe('named requests', { tag: '@flows' }, () => {
  test('a request is written, tried, journaled and played by a flow', async ({ app, page, api, prefix, capture }) => {
    const system = `${prefix}-forge`;
    const name = `${prefix} list jobs`;
    const collection = await api.post<{ id: string }>('/named-request-collections', { name: `${prefix} forge` });
    await api.post('/connectors', {
      collection: collection.id,
      name: system,
      kind: 'rest',
      host: 'api.example.invalid',
      port: 443,
      rest: { base_path: '/api', auth: 'header', header_name: 'PRIVATE-TOKEN' },
      password: { value: `key-${prefix}` },
    });
    const main = page.getByRole('main');
    await app.goto('/named-requests');
    await main.getByRole('row').filter({ hasText: `${prefix} forge` }).click();
    await main.getByRole('button', { name: app.t('nr-add') }).click();
    const form = dialog(page, app.t('nr-add'));
    const save = form.getByRole('button', { name: app.t('common-create'), exact: true });
    await form.getByLabel(app.t('pipe-col-name'), { exact: true }).fill(name);
    await form.getByLabel(app.t('nr-folder'), { exact: true }).fill('v4');
    await form.getByLabel(app.t('nr-node-system'), { exact: true }).selectOption(system);
    await form.getByLabel(app.t('nr-path'), { exact: true }).fill('/v4/projects/{{project}}/jobs');
    // A variable that is not declared is said, and added in one click.
    await expect(save).toBeDisabled();
    await form.getByRole('button', { name: /project/ }).click();
    await expect(save).toBeEnabled();
    await capture('editor');
    await save.click();
    await expect(form).toBeHidden();

    // Saved in its collection, open in the panel, and tried: the host does not exist.
    const detail = main.getByTestId('nr-detail');
    await expect(detail.getByRole('heading', { name, exact: true })).toBeVisible();
    const run = detail.getByTestId('nr-run');
    await expect(run).toBeDisabled();
    await detail.getByLabel(/^project/).fill('a/b');
    await run.click();
    await expect(detail.getByRole('alert')).toBeVisible();
    await capture('detail');

    // The journal of this request says who called and how it ended, never the value.
    await detail.getByRole('button', { name: app.t('nr-calls-of-request') }).click();
    const line = main.locator('tr').filter({ hasText: system });
    await expect(line).toContainText(name);
    await expect(main).not.toContainText('a/b');
    await capture('calls');

    // The same request in a flow: searched in the box, its value taken from the message.
    const flows = new FlowsPage(app);
    await flows.open();
    const editor = await flows.create(`${prefix} flow`);
    await editor.addNode('flows-palette-named-request');
    const panel = editor.inspector;
    await panel.getByRole('combobox', { name: app.t('nr-node-search') }).fill(name);
    await panel.getByRole('option', { name: new RegExp(name) }).click();
    await expect(panel.getByRole('button', { name: app.t('nr-node-change') })).toBeVisible();
    await panel.getByLabel(/^project/).fill('$msg.payload.project');
    await capture('node');
    // Written in the node instead: an address of its own, no connector.
    await panel.getByLabel(app.t('nr-node-written')).check();
    await expect(panel.getByLabel(app.t('nr-target-url'), { exact: true })).toBeVisible();
    await capture('node-written');
  });
});
