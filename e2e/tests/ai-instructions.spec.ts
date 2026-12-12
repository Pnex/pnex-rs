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

  test('a draft is tried, its uses are listed, and the chat takes it', async ({ app, page, api, prefix, capture, pageErrors }) => {
    const name = `${slug(prefix)}-${Date.now().toString(36)}`;
    const made = await api.post('/instructions', {
      kind: 'prompt', name, body: 'Write to {{client}}.', params: [{ name: 'client', type: 'text' }],
    });
    const flow = await api.post('/flows', {
      name: `${prefix} cites`,
      graph: {
        nodes: [
          { id: 'tick', kind: 'inject', config: { once_delay_secs: 1 }, outputs: [{ port: 0, targets: ['ai'] }] },
          { id: 'ai', kind: 'llm_text', config: { prompt_ref: name, params: { client: 'ACME' } } },
        ],
      },
    });
    // The LLM alone is mocked: its answer carries markup that must show as text.
    const tried: any[] = [];
    await page.route(`**/api/v1/instructions/${made.id}/test`, (route) => {
      tried.push(route.request().postDataJSON());
      return route.fulfill({ json: { text: 'Dear <b>ACME</b>,\n' + 'a long answer '.repeat(200), model: 'mock', took_ms: 12 } });
    });
    await app.goto(`/prompts?id=${made.id}`);
    const uses = page.getByTestId('instruction-uses');
    await expect(uses.getByRole('link', { name: flow.name })).toBeVisible();
    await page.getByRole('button', { name: app.t('instructions-test'), exact: true }).click();
    const dialog = page.getByRole('dialog');
    const run = dialog.getByRole('button', { name: app.t('instructions-test-run') });
    await expect(run).toBeDisabled();
    await dialog.getByLabel('client').fill('ACME');
    await run.click();
    await expect(dialog.getByTestId('instruction-test-result')).toContainText('Dear <b>ACME</b>,');
    expect(tried).toEqual([{ number: 1, params: { client: 'ACME' }, task: '', data: '' }]);
    await capture('prompts-test', { caption: 'Prompts: a version tried before it is activated' });
    await dialog.getByRole('button', { name: app.t('common-cancel') }).click();
    // An unsaved change is never what plays.
    await page.getByRole('textbox', { name: app.t('agents-skill-field-body') }).fill('Write to {{client}} now.');
    await expect(page.getByRole('button', { name: app.t('instructions-test'), exact: true })).toBeDisabled();

    await api.post(`/instructions/${made.id}/activate`, { number: 1, expected_version: 1 });
    const conversation = { id: '6f1c7a52-6a7e-4d0a-9d55-2a8d3c1b9e02', title: 'e2e', created_at: '2026-10-08T10:00:00Z', last_message_at: '2026-10-08T10:00:00Z' };
    await page.route('**/api/v1/ai/status', (r) => r.fulfill({ json: { enabled: true, configured: true, provider_name: 'mock' } }));
    await page.route('**/api/v1/ai/conversations', (r) => (r.request().method() === 'POST' ? r.fulfill({ json: conversation }) : r.fallback()));
    await page.route(`**/api/v1/ai/conversations/${conversation.id}`, (r) => r.fulfill({ json: { conversation, messages: [] } }));
    const sent: any[] = [];
    await page.route(`**/api/v1/ai/conversations/${conversation.id}/messages`, (r) => {
      sent.push(r.request().postDataJSON());
      return r.fulfill({ json: { answer: 'done', tool_trace: [], conversation } });
    });
    await app.goto('/devices');
    await page.getByRole('button', { name: app.t('ai-title') }).click();
    await page.getByTestId('ai-prompt').selectOption(name);
    const send = page.getByRole('button', { name: app.t('ai-send'), exact: true });
    await expect(send).toBeDisabled();
    await page.getByLabel('client').fill('ACME');
    await capture('assistant-prompt', { caption: 'Assistant: a prompt and its values make the message' });
    await send.click();
    await expect(page.getByText('done', { exact: true })).toBeVisible();
    expect(sent.map((m) => [m.prompt_id, m.params, m.content])).toEqual([[made.id, { client: 'ACME' }, '']]);
    // One message only: the next one starts clean.
    await expect(page.getByTestId('ai-prompt')).toHaveValue('');
    expect(pageErrors).toEqual([]);
  });

  test('a pin leaves a value open: the launch and the flow node give it', async ({ app, page, api, prefix, capture, pageErrors }) => {
    const name = `${slug(prefix)}-${Date.now().toString(36)}`;
    const main = page.getByRole('main');
    const made = await api.post('/instructions', {
      kind: 'prompt', name, body: 'Write to {{client}} in a {{tone}} tone.',
      params: [{ name: 'client', type: 'text' }, { name: 'tone', type: 'text' }],
    });
    await api.post(`/instructions/${made.id}/activate`, { number: 1, expected_version: 1 });
    const agent = await api.post('/agents', {
      name: `${prefix} writer`,
      spec: { level: 'internal', timeout_secs: 60, llm_calls_max: 5, max_steps: 5, tools: ['list_flows'] },
    });

    // Pinned from the prompt page: the tone is fixed, the client stays open.
    await app.goto(`/prompts?id=${made.id}`);
    await page.getByRole('button', { name: app.t('agents-skill-pin'), exact: true }).click();
    let dialog = page.getByRole('dialog');
    await dialog.getByLabel(app.t('agents-skill-pin-agent')).selectOption(agent.id);
    await dialog.getByLabel('tone').fill('calm');
    await capture('prompts-pin', { caption: 'Prompts: a value left empty is asked at each launch' });
    await dialog.getByRole('button', { name: app.t('agents-skill-pin'), exact: true }).click();
    await expect(dialog).toHaveCount(0);
    const pinned = (await api.get(`/agents/${agent.id}`)).spec.prompts;
    expect(pinned).toEqual([{ prompt_id: made.id, version: 1, params: { tone: 'calm' } }]);

    // The launch asks the open one only, and waits for it.
    await page.route(`**/api/v1/agents/${agent.id}/readiness`, (r) => r.fulfill({ json: { items: [] } }));
    const sent: any[] = [];
    await page.route(`**/api/v1/agents/${agent.id}/runs`, (r) => {
      sent.push(r.request().postDataJSON());
      return r.fulfill({ status: 400, json: { code: 'field-invalid', error: 'mock' } });
    });
    await app.goto('/agents');
    await main.locator('tr').filter({ hasText: `${prefix} writer` }).getByRole('button', { name: app.t('agents-start') }).click();
    dialog = page.getByRole('dialog');
    const run = dialog.getByRole('button', { name: app.t('agents-start'), exact: true });
    await expect(dialog.getByLabel('client')).toBeVisible();
    await expect(dialog.getByLabel('tone')).toHaveCount(0);
    await expect(run).toBeDisabled();
    await dialog.getByLabel('client').fill('ACME');
    await capture('agents-launch-prompt', { caption: 'Agents: the launch gives the value the pin left open' });
    await run.click();
    await expect.poll(() => sent.length).toBe(1);
    expect(sent[0].prompts).toEqual([{ prompt_id: made.id, params: { client: 'ACME' } }]);

    // In a flow: the agent node maps the open value, the image node takes the same prompt.
    const flow = await api.post('/flows', {
      name: `${prefix} launch`,
      graph: {
        nodes: [
          { id: 'tick', kind: 'inject', config: { once_delay_secs: 1 }, outputs: [{ port: 0, targets: ['run', 'cap'] }] },
          { id: 'run', kind: 'agent_run', position: { x: 400, y: 100 }, config: { agent_id: agent.id } },
          { id: 'cap', kind: 'vision_caption', position: { x: 400, y: 300 }, config: { prompt: 'Any smoke?' } },
        ],
      },
    });
    await app.goto(`/flows?id=${flow.id}`);
    await page.getByText(app.t('flows-palette-agent-run'), { exact: true }).last().click({ force: true });
    await page.getByPlaceholder('$msg.payload.client').fill('$msg.payload.who');
    await expect(page.getByPlaceholder('$msg.payload.tone')).toHaveCount(0);
    await capture('flow-agent-prompt', { caption: 'Flow: the message gives the open value of a prompt' });
    await page.getByText(app.t('flows-palette-vision-caption'), { exact: true }).last().click({ force: true });
    const source = page.getByTestId('llm-prompt-source');
    await expect(source).toHaveValue('');
    await source.selectOption(name);
    await page.getByPlaceholder('$msg.payload.client').fill('dock 3');
    await capture('flow-caption-prompt', { caption: 'Flow: an image description asks an organization prompt' });
    await source.selectOption('');
    await expect(page.getByLabel(app.t('flows-caption-prompt')).last()).toHaveValue('Any smoke?');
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
