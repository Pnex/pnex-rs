// Notebooks (notebooks.md, analysis.md D825–D828): cells sent to the worker, answered
// under their code; a refused one says why. Running needs a pipeline worker on the stack
// (`task pipeline-worker:up`, PNEX_E2E_PIPELINE_WORKER=1).
import { expect, test } from '../src/fixtures.ts';

const WORKER = process.env.PNEX_E2E_PIPELINE_WORKER === '1';

const document = (key: string, cells: object[]) =>
  JSON.stringify({ apiVersion: 'pnex.io/v1', kind: 'Notebook', metadata: { name: key }, spec: { name: key, cells } });

test.describe('notebooks', { tag: '@pipelines' }, () => {
  // One calculation at a time per person.
  test.describe.configure({ mode: 'serial' });
  test('a cell answers with its rows', async ({ app, page, api }) => {
    test.skip(!WORKER, 'needs a pipeline worker (PNEX_E2E_PIPELINE_WORKER=1)');
    const name = `q${Date.now().toString(36)}`;
    const table = await api.post<any>('/datasets', { name });
    await api.upload(`/datasets/${table.id}/transactions/csv`, Buffer.from('name,salary\nAda,5000\nBob,4000\n'), 'text/csv');
    const main = page.getByRole('main');
    await app.goto('/notebooks');
    await main.getByRole('button', { name: app.t('nb-add') }).first().click();
    await page.getByLabel(app.t('pipe-col-name'), { exact: true }).fill(name);
    await page.getByRole('button', { name: app.t('common-create'), exact: true }).click();
    await main.getByRole('button', { name: app.t('nb-kind-sql'), exact: true }).click();
    const editor = main.getByRole('textbox', { name: 'cell_1', exact: true });

    await editor.fill(`SELECT name FROM ${name} WHERE salary = '5000'`);
    await editor.press('Control+Enter');
    const result = main.getByTestId('cell-result');
    await expect(result).toContainText('Ada', { timeout: 30_000 });
    await expect(result).not.toContainText('Bob');

    const download = page.waitForEvent('download');
    await result.getByRole('button', { name: app.t('nb-export') }).click();
    expect((await download).suggestedFilename()).toBe('query.csv');

    // A column of the named table completes; Enter takes it.
    await editor.fill('');
    await editor.pressSequentially(`SELECT count(*) FROM ${name} WHERE sal`);
    await expect(main.getByRole('option', { name: 'salary' })).toBeVisible();
    await editor.press('Enter');
    await expect(editor).toHaveValue(`SELECT count(*) FROM ${name} WHERE "salary"`);

    // Tab indents at the caret, not at the start.
    await editor.press('Tab');
    await expect(editor).toHaveValue(/^SELECT.*"salary" +$/);

    // A table that does not exist: the code, in words.
    await editor.fill('SELECT * FROM no_such_table_here');
    await main.getByRole('button', { name: app.t('nb-run-all'), exact: true }).click();
    await expect(main.getByText(app.t('err-analysis-table-unknown'))).toBeVisible({ timeout: 30_000 });

    // Starlark: a profile, then an error at its line.
    await main.getByRole('button', { name: app.t('nb-kind-starlark'), exact: true }).last().click();
    const starlark = main.getByRole('textbox', { name: 'cell_2', exact: true });
    await starlark.fill(`t = table("${name}")\nprofile(t)`);
    await starlark.press('Control+Enter');
    await expect(main.getByText(app.t('nb-profile-distinct'), { exact: true })).toBeVisible({ timeout: 30_000 });
    await starlark.fill(`t = table("${name}")\nt.nothing()`);
    await starlark.press('Control+Enter');
    await expect(main.getByText(app.tr('nb-error-at'))).toContainText('cell_2');
    await expect(main.getByText(/nothing/).last()).toBeVisible();

    // The history puts an earlier query in a new cell.
    await main.getByRole('button', { name: app.t('nb-queries'), exact: true }).click();
    const past = page.getByTestId('query-history').getByRole('article').filter({ hasText: `FROM ${name} WHERE salary = '5000'` });
    await past.getByRole('button', { name: app.t('nb-query-insert') }).click();
    await expect(main.getByRole('textbox', { name: 'cell_3', exact: true })).toHaveValue(/salary = '5000'/);

    for (const n of (await api.get<any>(`/notebooks?search=${name}`)).results) await api.delete(`/notebooks/${n.id}`);
    await api.delete(`/datasets/${table.id}`);
  });

  test('a chart cell draws a saved chart', async ({ app, page, api }) => {
    test.skip(!WORKER, 'needs a pipeline worker (PNEX_E2E_PIPELINE_WORKER=1)');
    const key = `c${Date.now().toString(36)}`;
    const table = await api.post<any>('/datasets', { name: key });
    await api.upload(`/datasets/${table.id}/transactions/csv`, Buffer.from('name,salary\nAda,5000\nBob,4000\n'), 'text/csv');
    const chart = {
      apiVersion: 'pnex.io/v1',
      kind: 'Chart',
      metadata: { name: key },
      spec: {
        name: `Chart ${key}`,
        data: { query: { sql: `SELECT name, CAST(salary AS DOUBLE) AS salary FROM ${key}` } },
        echarts: { xAxis: { type: 'category' }, yAxis: {}, series: [{ type: 'bar', encode: { x: 'name', y: 'salary' } }] },
      },
    };
    const saved = await api.post<any>('/charts', { document: JSON.stringify(chart) });
    const { id } = await api.post<any>('/notebooks', { document: document(key, []) });
    const main = page.getByRole('main');
    await app.goto(`/notebooks?id=${id}`);
    await main.getByRole('button', { name: app.t('nb-kind-chart'), exact: true }).last().click();
    await main.getByRole('combobox', { name: app.t('chart-label') }).selectOption(saved.key);
    await expect(main.getByTestId('chart-widget').locator('canvas, svg').first()).toBeVisible({ timeout: 30_000 });

    await api.delete(`/notebooks/${id}`);
    await api.delete(`/charts/${saved.id}`);
    await api.delete(`/datasets/${table.id}`);
  });

  test('cells and text are the same document', async ({ app, page, api }) => {
    const key = `n${Date.now().toString(36)}`;
    const cells = [{ name: 'intro', type: 'text', text: '# Cold rooms' }, { name: 'one', type: 'sql', code: 'SELECT 1' }];
    const { id } = await api.post<any>('/notebooks', { document: document(key, cells) });
    const main = page.getByRole('main');
    await app.goto(`/notebooks?id=${id}`);
    await expect(main.getByRole('heading', { name: 'Cold rooms' })).toBeVisible();

    await main.getByRole('button', { name: 'YAML', exact: true }).click();
    const text = main.getByRole('textbox', { name: app.t('nb-document') });
    await expect(text).toHaveValue(/kind: Notebook/);
    await text.fill((await text.inputValue()).replace('SELECT 1', 'SELECT 2'));
    await main.getByRole('button', { name: app.t('nb-mode-cells'), exact: true }).click();
    await expect(main.getByRole('textbox', { name: 'one', exact: true })).toHaveValue('SELECT 2');

    // Two cells cannot share a name.
    const names = main.getByLabel(app.t('nb-cell-name'));
    await names.last().fill('intro');
    await main.getByRole('button', { name: app.t('common-save'), exact: true }).click();
    await expect(main.getByRole('alert')).toBeVisible();
    await names.last().fill('two');
    await main.getByRole('button', { name: app.t('common-save'), exact: true }).click();
    await expect.poll(async () => (await api.get<any>(`/notebooks/${id}`)).current_version_number).toBe(2);
    await api.delete(`/notebooks/${id}`);
  });

  test('the Data panel describes the columns of a table', async ({ app, page, api }) => {
    test.skip(!WORKER, 'needs a pipeline worker (PNEX_E2E_PIPELINE_WORKER=1)');
    const key = `p${Date.now().toString(36)}`;
    const table = await api.post<any>('/datasets', { name: key });
    await api.upload(`/datasets/${table.id}/transactions/csv`, Buffer.from('name,salary\nAda,5000\n'), 'text/csv');
    const { id } = await api.post<any>('/notebooks', { document: document(key, [{ name: 'one', type: 'sql', code: 'SELECT 1' }]) });
    await app.goto(`/notebooks?id=${id}`);
    await page.getByRole('button', { name: app.t('nb-explorer'), exact: true }).click();
    await page.getByRole('searchbox', { name: app.t('common-search-name') }).last().fill(key);
    await page.getByRole('button', { name: /columns$/ }).first().click();
    await page.getByRole('button', { name: app.t('nb-explorer-profile') }).click();
    await expect(page.getByRole('main').getByTestId('cell-result')).toContainText('salary', { timeout: 30_000 });
    await api.delete(`/notebooks/${id}`);
    await api.delete(`/datasets/${table.id}`);
  });
});
