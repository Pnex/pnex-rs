// Named requests on an outside system (pipelines.md D1160–D1239): written on the page
// with a variable, tried, found in the journal of outside calls, then picked in a flow.
import { expect, test } from '../src/fixtures.ts';
import { FlowsPage } from '../src/pages/flows.ts';
import { dialog } from '../src/pages/shell.ts';

test.describe('named requests', { tag: '@flows' }, () => {
  test('a request is written, tried, journaled and played by a flow', async ({ app, page, api, prefix, capture }) => {
    const system = `${prefix}-forge`;
    const name = `${prefix} list jobs`;
    await api.post('/connectors', {
      name: system,
      kind: 'rest',
      host: 'api.example.invalid',
      port: 443,
      rest: { base_path: '/api', auth: 'header', header_name: 'PRIVATE-TOKEN' },
      password: { value: `key-${prefix}` },
    });
    const main = page.getByRole('main');
    await app.goto('/named-requests');
    await main.getByRole('button', { name: app.t('nr-add') }).click();
    const form = dialog(page, app.t('nr-add'));
    const save = form.getByRole('button', { name: app.t('common-create'), exact: true });
    await form.getByLabel(app.t('pipe-col-name'), { exact: true }).fill(name);
    await form.getByLabel(app.t('nr-folder'), { exact: true }).fill(`${prefix}/v4`);
    await form.getByLabel(app.t('nr-connector'), { exact: true }).selectOption(system);
    await form.getByLabel(app.t('nr-path'), { exact: true }).fill('/v4/projects/{{project}}/jobs');
    // A variable that is not declared is said, and added in one click.
    await expect(save).toBeDisabled();
    await form.getByRole('button', { name: /project/ }).click();
    await expect(save).toBeEnabled();
    await capture('editor');
    await save.click();
    await expect(form).toBeHidden();

    // Saved, shown in its folder, and tried: the host does not exist.
    await expect(main.getByRole('heading', { name, exact: true })).toBeVisible();
    const run = main.getByTestId('nr-run');
    await expect(run).toBeDisabled();
    await main.getByLabel(/^project/).fill('a/b');
    await run.click();
    await expect(main.getByRole('alert')).toBeVisible();
    await capture('detail');

    // The journal says who called and how it ended, never the value.
    await main.getByRole('tab', { name: app.t('nr-tab-calls') }).click();
    const line = main.locator('tr').filter({ hasText: system });
    await expect(line).toContainText(name);
    await expect(main).not.toContainText('a/b');
    await capture('calls');

    // The same request in a flow: picked in the tree, its value taken from the message.
    const flows = new FlowsPage(app);
    await flows.open();
    const editor = await flows.create(`${prefix} flow`);
    await editor.addNode('flows-palette-named-request');
    const panel = editor.inspector;
    await panel.getByRole('searchbox').fill(name);
    await panel.getByRole('button', { name: new RegExp(name) }).click();
    await panel.getByLabel(/^project/).fill('$msg.payload.project');
    await capture('node');
    // Written in the node instead: an address of its own, no connector.
    await panel.getByLabel(app.t('nr-node-written')).check();
    await expect(panel.getByLabel(app.t('nr-target-url'), { exact: true })).toBeVisible();
    await capture('node-written');
  });
});
