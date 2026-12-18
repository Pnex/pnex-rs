// AI assistant drawer: the sent message and a thinking bubble show at once,
// while the answer is still being produced (LLM API mocked, slow answer).
import { expect, test } from '../src/fixtures.ts';

const CONVERSATION = {
  id: '6f1c7a52-6a7e-4d0a-9d55-2a8d3c1b9e01',
  title: 'e2e',
  created_at: '2026-10-08T10:00:00Z',
  last_message_at: '2026-10-08T10:00:00Z',
};

test('a sent message shows before the answer arrives', { tag: '@assistant' }, async ({ app, page, prefix }) => {
  await page.route('**/api/v1/ai/status', (route) =>
    route.fulfill({ json: { enabled: true, configured: true, provider_name: 'mock' } }),
  );
  await page.route('**/api/v1/ai/conversations', (route) =>
    route.request().method() === 'POST' ? route.fulfill({ json: CONVERSATION }) : route.fallback(),
  );
  // The server history of a just-created conversation is still empty.
  await page.route(`**/api/v1/ai/conversations/${CONVERSATION.id}`, (route) =>
    route.fulfill({ json: { conversation: CONVERSATION, messages: [] } }),
  );
  let answer!: () => void;
  const answered = new Promise<void>((r) => (answer = r));
  await page.route(`**/api/v1/ai/conversations/${CONVERSATION.id}/messages`, async (route) => {
    await answered;
    await route.fulfill({ json: { answer: `${prefix} answer`, tool_trace: [], conversation: CONVERSATION } });
  });

  await app.goto('/devices');
  await page.getByRole('button', { name: app.t('ai-title') }).click();
  const question = `${prefix} question`;
  await page.getByPlaceholder(app.t('ai-placeholder')).fill(question);
  await page.getByRole('button', { name: app.t('ai-send'), exact: true }).click();

  // Before the answer: the question and the thinking bubble are visible.
  await expect(page.getByText(question)).toBeVisible();
  await expect(page.getByRole('status').filter({ hasText: app.t('ai-thinking') })).toBeVisible();
  // The conversation id published by the send must not wipe the question.
  await page.waitForTimeout(1500);
  await expect(page.getByText(question)).toBeVisible();

  answer();
  await expect(page.getByText(`${prefix} answer`)).toBeVisible();
  await expect(page.getByText(question)).toBeVisible();
  await expect(page.getByRole('status').filter({ hasText: app.t('ai-thinking') })).toHaveCount(0);
});

test('closing the drawer keeps the turn in flight', { tag: '@assistant' }, async ({ app, page, prefix }) => {
  await page.route('**/api/v1/ai/status', (route) =>
    route.fulfill({ json: { enabled: true, configured: true, provider_name: 'mock' } }),
  );
  await page.route('**/api/v1/ai/conversations', (route) =>
    route.request().method() === 'POST' ? route.fulfill({ json: CONVERSATION }) : route.fallback(),
  );
  await page.route(`**/api/v1/ai/conversations/${CONVERSATION.id}`, (route) =>
    route.fulfill({ json: { conversation: CONVERSATION, messages: [] } }),
  );
  let answer!: () => void;
  const answered = new Promise<void>((r) => (answer = r));
  let sends = 0;
  await page.route(`**/api/v1/ai/conversations/${CONVERSATION.id}/messages`, async (route) => {
    sends += 1;
    await answered;
    await route.fulfill({ json: { answer: `${prefix} answer`, tool_trace: [], conversation: CONVERSATION } });
  });

  await app.goto('/devices');
  const openDrawer = () => page.getByRole('button', { name: app.t('ai-title') }).click();
  const thinking = page.getByRole('status').filter({ hasText: app.t('ai-thinking') });
  await openDrawer();
  const question = `${prefix} question`;
  await page.getByPlaceholder(app.t('ai-placeholder')).fill(question);
  await page.getByRole('button', { name: app.t('ai-send'), exact: true }).click();
  await expect(thinking).toBeVisible();

  // Close then reopen while the answer is pending: question and thinking stay.
  await page.getByRole('button', { name: app.t('eshell-close'), exact: true }).click();
  await expect(page.getByPlaceholder(app.t('ai-placeholder'))).toHaveCount(0);
  await openDrawer();
  await expect(page.getByText(question)).toBeVisible();
  await expect(thinking).toBeVisible();
  await expect(page.getByRole('button', { name: app.t('ai-send'), exact: true })).toBeDisabled();

  // The answer lands while the drawer is closed: one bubble on reopen.
  await page.getByRole('button', { name: app.t('eshell-close'), exact: true }).click();
  answer();
  await page.waitForTimeout(500);
  await openDrawer();
  await expect(page.getByText(`${prefix} answer`)).toHaveCount(1);
  await expect(page.getByText(question)).toHaveCount(1);
  await expect(thinking).toHaveCount(0);
  expect(sends).toBe(1);
});

test('Escape closes the drawer and keeps the message being typed', { tag: '@assistant' }, async ({ app, page }) => {
  await page.route('**/api/v1/ai/status', (route) =>
    route.fulfill({ json: { enabled: true, configured: true, provider_name: 'mock' } }),
  );
  await app.goto('/devices');
  const open = page.getByRole('button', { name: app.t('ai-title') });
  const input = page.getByPlaceholder(app.t('ai-placeholder'));
  await open.click();
  await input.fill('a draft');
  await input.press('Escape');
  await expect(input).toHaveCount(0);
  await open.click();
  await expect(input).toHaveValue('a draft');
});
