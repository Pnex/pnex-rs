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
    `title: ${title}\nauthor: Ada Example\nreferences: [https://example.com/${'long-'.repeat(12)}page]\n` +
      `logsource: { product: windows, service: security }\n` +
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
  // On a phone, a long word wraps: the page never scrolls sideways.
  const size = page.viewportSize()!;
  await page.setViewportSize({ width: 390, height: 844 });
  await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(391);
  await page.setViewportSize(size);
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
  const pipes = await scoped.list<{ id: string; name: string }>('/pipelines');
  const pipe = pipes.find((p) => /Sigma/.test(p.name))!;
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

// The ATT&CK coverage (D1470): techniques written as the pack's import writes them, offline.
test('the coverage tells which techniques the rules watch @detection', async ({ app, api, page, prefix, capture }) => {
  test.setTimeout(120_000);
  const org = await api.post<{ id: number }>('/orgs', { name: `${prefix} attack ${Date.now().toString(36)}` });
  const scoped = api.forOrg(org.id);
  await scoped.post('/ontology/packs/detection/install', {});
  const object = (type_key: string, title: string, properties: Record<string, unknown>) =>
    scoped.post<{ id: string }>('/ontology/objects', { type_key, title, properties });
  const tactic = await object('attack_tactic', 'Defense Impairment', { attack_id: 'TA0112' });
  const techniques = [
    ['T1685', 'Disable or Modify Tools', ''],
    ['T1685.005', 'Clear Windows Event Logs', 'T1070.001'],
    ['T1562', 'Impair Defenses', ''],
  ];
  for (const [attack_id, title, replaces] of techniques) {
    const t = await object('attack_technique', title, { attack_id, replaces, subtechnique: attack_id.includes('.') });
    await scoped.post('/ontology/links', { link_type: 'in_tactic', source_id: t.id, target_id: tactic.id });
  }
  // On, under the id ATT&CK withdrew, with no stream: blind. Off: available.
  const rule = (name: string, enabled: boolean, tag: string) =>
    scoped.post('/detection-rules', {
      document:
        `apiVersion: pnex.io/v1\nkind: DetectionRule\nmetadata: { name: ${name} }\nspec:\n  enabled: ${enabled}\n` +
        `  rule: |\n    title: ${prefix} ${name}\n    logsource: { product: windows }\n    detection:\n` +
        `      s: { EventID: 1102 }\n      condition: s\n    tags: [${tag}]\n`,
    });
  await rule('cleared', true, 'attack.t1070.001');
  await rule('impaired', false, 'attack.t1562');
  await rule('unknown', false, 'attack.t9999');

  await app.goto('/detection-rules');
  await page.evaluate((id) => localStorage.setItem('pnex.org', String(id)), org.id);
  await app.goto('/detection-rules');
  await page.getByRole('link', { name: app.t('detect-coverage') }).click();
  const matrix = page.getByTestId('detection-coverage');
  const column = matrix.getByRole('region', { name: 'Defense Impairment' });
  await expect(column.getByRole('button', { name: /Disable or Modify Tools/ })).toContainText(app.t('detect-coverage-blind'), {
    timeout: 30_000,
  });
  await expect(column.getByRole('button', { name: /Impair Defenses/ })).toContainText(app.t('detect-coverage-available'));
  await expect(page.getByText('T9999')).toBeVisible();
  await capture('detection-coverage', { caption: 'The ATT&CK techniques by tactic, and what watches them' });

  // One state at a time, then the rules of a technique.
  await page.getByRole('button', { name: new RegExp(app.t('detect-coverage-blind')) }).first().click();
  await expect(column.getByRole('button', { name: /Impair Defenses/ })).toHaveCount(0);
  await column.getByRole('button', { name: /Disable or Modify Tools/ }).click();
  await expect(page.getByTestId('detection-coverage-rules')).toContainText(`${prefix} cleared`);
});
