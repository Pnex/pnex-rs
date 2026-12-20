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

  // An exception comes into the text, and the try says that it leaves the event out.
  await page.getByRole('button', { name: app.t('detect-exception-add') }).click();
  await expect(text).toHaveValue(/exceptions:[\s\S]*svc-backup/);
  await event.fill('{ "EventID": 1102, "User": "svc-backup" }');
  await tryIt.click();
  await expect(page.getByText(app.t('detect-excepted'))).toBeVisible();
  await capture('detection-exception', { caption: 'An exception of a detection rule' });
  await save.click();
  await expect(save).toBeDisabled({ timeout: 30_000 });
  await page.getByRole('button', { name: app.t('functions-history') }).click();
  await expect(page.getByText(/v1\b/).first()).toBeVisible({ timeout: 30_000 });

  await app.goto('/detection-rules');
  await page.getByPlaceholder(app.t('detect-search')).fill(title);
  await page.getByPlaceholder(app.t('detect-search')).press('Enter');
  await expect(page.getByRole('row').filter({ hasText: title })).toContainText(app.t('detect-on'), { timeout: 30_000 });

  // A copy opens on its own text.
  await page.getByRole('link', { name: title }).or(page.getByRole('button', { name: title })).or(page.getByText(title)).first().click();
  await page.getByRole('button', { name: app.t('detect-copy') }).click();
  await expect(text).toHaveValue(/name: \w+_copy/, { timeout: 30_000 });
});

// The real repository, over the internet: run by hand, as it reads github.com.
test('the pack brings the public rules, off, and they turn on together @detection', async ({ app, api, page, prefix, capture }) => {
  test.skip(process.env.PNEX_E2E_PIPELINE_WORKER !== '1', 'needs a pipeline worker and github.com');
  test.setTimeout(300_000);
  const org = await api.post<{ id: number }>('/orgs', { name: `${prefix} sigma ${Date.now().toString(36)}` });
  const scoped = api.forOrg(org.id);
  await scoped.post('/ontology/packs/detection/install', {});
  const [pipe] = await scoped.list<{ id: string }>('/pipelines');
  const run = async () => {
    await scoped.post(`/pipelines/${pipe.id}/runs`, {});
    await expect
      .poll(async () => (await scoped.list<{ reason: string }>(`/pipelines/${pipe.id}/runs`))[0]?.reason, {
        timeout: 120_000,
        intervals: [2_000],
      })
      .toMatch(/^(done|empty|failed)$/);
    return (await scoped.list<Record<string, unknown>>(`/pipelines/${pipe.id}/runs`))[0];
  };
  expect((await run()).reason).toBe('done');
  const count = async (q: string) => (await scoped.get<{ count: number }>(`/detection-rules?limit=1&${q}`)).count;
  expect(await count('')).toBeGreaterThan(3000);
  expect(await count('enabled=true')).toBe(0);

  await app.goto('/detection-rules');
  await page.evaluate((id) => localStorage.setItem('pnex.org', String(id)), org.id);
  await app.goto('/detection-rules');
  const all = await count('tag=attack.t1070&enabled=false');
  await page.getByPlaceholder(app.t('detect-technique')).fill('attack.t1070');
  await page.getByRole('combobox').filter({ hasText: app.t('detect-any-state') }).selectOption('false');
  const turnOn = page.getByTestId('detection-switch-all');
  await expect(turnOn).toContainText(String(all), { timeout: 30_000 });
  await capture('detection-catalogue', { caption: 'The public rules of one technique' });
  await turnOn.click();
  await page.getByRole('alertdialog').getByRole('button', { name: app.t('detect-turn-on'), exact: true }).click();
  await expect(page.getByTestId('detection-switched')).toBeVisible({ timeout: 60_000 });
  await capture('detection-turned-on', { caption: 'What became of them' });
  expect(await count('enabled=true')).toBeGreaterThan(50);

  const [rule] = await scoped.list<{ id: string; upstream: { version: string } }>('/detection-rules?enabled=true');
  expect(rule.upstream.version).toMatch(/^r20/);
  await app.goto(`/detection-rules?id=${rule.id}`);
  await expect(page.getByTestId('detection-source')).toContainText('SigmaHQ/sigma');
});
