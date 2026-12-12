// Prompts and skills of the org (ai-instructions.md D1171–D1178): a prompt written with its
// parameters, activated, then chosen by an AI text node.
import { expect, test } from '../src/fixtures.ts';

const slug = (prefix: string) => `p-${prefix.toLowerCase().replace(/[^a-z0-9]+/g, '-')}`.slice(0, 40);

test.describe('ai instructions', { tag: '@agents' }, () => {
  test('a prompt gets its parameters from its text, then gives a node its task', async ({ app, page, api, prefix, capture, pageErrors }) => {
    const name = `${slug(prefix)}-${Date.now().toString(36)}`;
    const main = page.getByRole('main');
    await app.goto('/prompts');
    await main.getByRole('button', { name: app.t('prompts-new') }).first().click();
    const dialog = page.getByRole('dialog');
    await dialog.locator('input[type=text], input:not([type])').first().fill(name);
    await dialog.locator('textarea').last().fill('Write to {{client}} in a {{tone}} tone.');
    await expect(dialog.getByTestId('prompt-params').getByText('client', { exact: true }).last()).toBeVisible();
    await capture('prompts-new', { caption: 'Prompts: a new prompt and the parameters its text names' });
    await dialog.getByRole('button', { name: app.t('common-create'), exact: true }).click();

    // The editor opens on the draft; a parameter follows the text.
    await expect(dialog).toHaveCount(0);
    const params = page.getByTestId('prompt-params');
    await expect(params.locator('fieldset')).toHaveCount(2);
    await params.locator('select').nth(1).selectOption('choice');
    await params.getByPlaceholder(app.t('prompts-param-values')).fill('formal, warm');
    await params.getByPlaceholder(app.t('prompts-param-values')).blur();
    await page.getByRole('button', { name: app.t('agents-skill-save') }).click();
    const row = (await api.get(`/instructions?kind=prompt&search=${name}&limit=5&offset=0`)).results[0];
    await expect.poll(async () => (await api.get(`/instructions/${row.id}`)).latest_number).toBe(2);
    const versions = (await api.get(`/instructions/${row.id}/versions?limit=5&offset=0`)).results;
    expect(versions[0].params.map((p: any) => [p.name, p.type])).toEqual([['client', 'text'], ['tone', 'choice']]);
    expect(versions[0].params[1].values).toEqual(['formal', 'warm']);
    await capture('prompts-editor', { caption: 'Prompts: the text beside its parameters' });
    await page.getByRole('button', { name: app.t('agents-skill-versions'), exact: true }).click();
    await page.getByRole('button', { name: app.t('agents-skill-activate'), exact: true }).first().click();
    await expect.poll(async () => (await api.get(`/instructions/${row.id}`)).active_number).toBe(2);

    const flow = await api.post('/flows', {
      name: `${prefix} prompt`,
      graph: {
        nodes: [
          { id: 'tick', kind: 'inject', config: { once_delay_secs: 1 },  outputs: [{ port: 0, targets: ['ai'] }] },
          { id: 'ai', kind: 'llm_text', config: { prompt: 'Summarize {{topic}} today.' } },
        ],
      },
    });
    await app.goto(`/flows?id=${flow.id}`);
    await page.getByText('Summarize', { exact: false }).first().click({ force: true });
    const source = page.getByTestId('llm-prompt-source');
    await expect(source).toHaveValue('');
    // The text of the node becomes a draft; the node keeps it.
    await page.getByRole('button', { name: app.t('flows-llm-extract'), exact: true }).click();
    await page.getByPlaceholder('weekly-report').fill(`${name}-x`);
    await page.getByRole('button', { name: app.t('flows-llm-extract-submit') }).click();
    await expect(page.getByRole('status').filter({ hasText: `${name}-x` })).toBeVisible();
    await source.selectOption(name);
    await page.getByPlaceholder('$msg.payload.client').fill('$msg.payload.who');
    await page.getByPlaceholder('$msg.payload.tone').fill('warm');
    await capture('flow-llm-prompt', { caption: 'Flow: an AI text node takes its task from a prompt' });
    // Back to the text of the node: nothing typed was lost.
    await source.selectOption('');
    await expect(page.locator('textarea').filter({ hasText: '' }).first()).toHaveValue('Summarize {{topic}} today.');
    expect(pageErrors).toEqual([]);
  });

  test('worst realistic values stay readable on a phone', async ({ app, page, api, prefix, capture, pageErrors }) => {
    const tag = Date.now().toString(36);
    const long = `${slug(prefix)}-${tag}-customer-follow-up-after-trade-show-visit`.slice(0, 60);
    const names = Array.from({ length: 8 }, (_, i) => `expected_delivery_date_of_the_replacement_part_number_${i}`);
    const made = await api.post('/instructions', {
      kind: 'prompt',
      name: long,
      description: 'Trả lời khách hàng về phụ tùng thay thế 🛠️ '.repeat(12).slice(0, 500),
      body: names.map((n) => `{{${n}}}`).join('\n') + '\nhttps://example.com/' + 'orders-'.repeat(40),
      params: names.map((n, i) => ({ name: n, type: i % 2 ? 'timestamp' : 'choice', values: i % 2 ? [] : ['waiting-for-the-supplier-confirmation', 'x'], description: 'Wiśniewska-Kowalczyk '.repeat(8).trim() })),
    });
    for (const [label, size] of [['phone', { width: 320, height: 700 }], ['desktop', { width: 1440, height: 900 }]] as const) {
      await page.setViewportSize(size);
      for (const [view, route] of [['list', `/prompts`], ['editor', `/prompts?id=${made.id}`]] as const) {
        await app.goto(route);
        await expect(page.getByText(long).first()).toBeVisible();
        await capture(`prompts-worst-${view}-${label}`, { caption: `Prompts: worst case, ${view}, ${label}` });
        const over = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
        expect(over, `${view} ${label} scrolls sideways`).toBeLessThanOrEqual(0);
      }
      // Every parameter is reachable, and stays inside its panel.
      const panel = page.getByTestId('prompt-params');
      await expect(panel.locator('fieldset')).toHaveCount(8);
      const spill = await panel.evaluate((el) => Math.max(...[...el.querySelectorAll('*')].filter((x) => !x.classList.contains('sr-only')).map((x) => x.getBoundingClientRect().right)) - el.getBoundingClientRect().right);
      expect(spill, `parameters ${label}`).toBeLessThanOrEqual(1);
    }
    expect(pageErrors).toEqual([]);
  });
});
