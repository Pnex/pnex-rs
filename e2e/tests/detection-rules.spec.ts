// The page of the detection rules (detection-rules.md D1460): a Sigma rule pasted, tried on an
// event, turned on, changed, and an earlier version found again.
import { expect, test } from '../src/fixtures.ts';

test('a Sigma rule is pasted, tried, turned on and versioned @detection', async ({ app, page, prefix, capture }) => {
  test.setTimeout(120_000);
  const title = `${prefix} log cleared`;
  await app.goto('/detection-rules');
  await page.getByRole('button', { name: app.t('detect-add') }).first().click();
  const sigma = page.locator('#detect-text');
  const create = page.getByRole('button', { name: app.t('common-create'), exact: true });

  // A rule that cannot be read says why, and keeps the text.
  await sigma.fill(`title: ${title}\nlogsource: { product: windows }\ndetection:\n    condition: nothing\n`);
  await create.click();
  await expect(page.getByRole('alert').first()).toContainText('spec.rule', { timeout: 30_000 });
  await sigma.fill(
    `title: ${title}\nauthor: Ada Example\nlogsource: { product: windows, service: security }\n` +
      `detection:\n    selection: { EventID: 1102 } # kept\n    condition: selection\nlevel: high\n`,
  );
  await create.click();

  const text = page.getByRole('textbox', { name: app.t('detect-document') });
  await expect(text).toHaveValue(/enabled: false[\s\S]*# kept/, { timeout: 30_000 });
  await expect(page.getByText('Ada Example').first()).toBeVisible();

  const event = page.locator('#detect-event');
  const tryIt = page.getByRole('button', { name: app.t('detect-try'), exact: true });
  await event.fill('{ "EventID": 1102 }');
  await tryIt.click();
  await expect(page.getByText(app.t('detect-matched'))).toBeVisible();
  await capture('detection-rule', { caption: 'A detection rule and its try on one event' });
  await event.fill('{ "event_id": 1102 }');
  await tryIt.click();
  await expect(page.getByText(app.t('detect-not-matched'))).toBeVisible();
  await expect(page.getByRole('status').filter({ hasText: 'EventID' })).toBeVisible();
  await event.fill('not json');
  await expect(tryIt).toBeDisabled();

  await page.getByRole('button', { name: app.t('detect-turn-on'), exact: true }).click();
  await expect(text).toHaveValue(/enabled: true/, { timeout: 30_000 });
  await expect(page.getByRole('button', { name: app.t('detect-turn-off'), exact: true })).toBeVisible();

  await text.fill((await text.inputValue()).replace('level: high', 'level: critical'));
  const save = page.getByRole('button', { name: app.t('common-save'), exact: true });
  await save.click();
  await expect(save).toBeDisabled({ timeout: 30_000 });
  await expect(page.getByText(app.t('detect-level-critical')).first()).toBeVisible();
  await page.getByRole('button', { name: app.t('functions-history') }).click();
  await expect(page.getByText(/v1\b/).first()).toBeVisible({ timeout: 30_000 });

  await app.goto('/detection-rules');
  await page.getByPlaceholder(app.t('detect-search')).fill(title);
  await page.getByPlaceholder(app.t('detect-search')).press('Enter');
  await expect(page.getByRole('row').filter({ hasText: title })).toContainText(app.t('detect-on'), { timeout: 30_000 });
});
