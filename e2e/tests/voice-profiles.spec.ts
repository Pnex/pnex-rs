// Voice profiles (media.md §3.12): the list says what each profile needs next,
// a row opens its steps in the drawer. The answers are served here: an
// enrolment needs a speaker embedding model, which the test org has not.
// Worst case (break-ui): unbreakable long name, non-Latin name, failed
// generations of both kinds, a hundred clips.
import { expect, test } from '../src/fixtures.ts';

const LONG = 'Bartholomew-Maximilian_van-der-Westhuizen-Featherstonehaugh@verylongsubdomain.example.com';
const at = '2026-12-18T10:00:00Z';

function clip(id: string, windows: number, over = {}) {
  return {
    id, media_asset_id: id, name: `${id}.wav`, duration_ms: 42_000, speech_ms: 30_000,
    windows, status: 'pending', created_at: at, ...over,
  };
}

function profile(id: string, person: string, status: string, samples: object[], over = {}) {
  return {
    id, object_id: id, person, status, windows_used: 0, consent_at: '2026-12-18T00:00:00Z',
    consent_scope: 'Internal meetings, two years', consent_proof: 'Signed form, cabinet 4',
    consent_recorded_by: 'admin', samples, created_at: at, updated_at: at, ...over,
  };
}

const PROFILES = [
  profile('11111111-1111-4111-8111-111111111111', 'Ann Lee', 'ready', [clip('a', 4, { status: 'used', score: 0.91 })], {
    threshold: 0.6, intra_mean: 0.88, intra_std: 0.04, windows_used: 4, model_name: 'Speaker model',
  }),
  profile('22222222-2222-4222-8222-222222222222', LONG, 'failed', [clip('b', 1)], { last_error: 'NotEnough { usable: 1 }' }),
  profile('33333333-3333-4333-8333-333333333333', '李小龙 🎙️', 'failed',
    Array.from({ length: 100 }, (_, i) => clip(`c${i}-${'x'.repeat(i === 0 ? 180 : 4)}`, 2)), { last_error: 'NotOneVoice' }),
  profile('44444444-4444-4444-8444-444444444444', 'B', 'draft', []),
];

test.describe('voice profiles', { tag: ['@media', '@i18n'] }, () => {
  test.beforeEach(async ({ page }) => {
    await page.route('**/api/v1/voice-id/profiles?*', (r) => r.fulfill({ json: { count: PROFILES.length, next: null, previous: null, results: PROFILES } }));
    await page.route('**/api/v1/voice-id/by-object/*', (r) =>
      r.fulfill({ json: PROFILES.find((p) => r.request().url().includes(p.object_id)) ?? null }));
  });

  test('the list says what to do, a row opens the steps', async ({ app, page }) => {
    await app.goto('/voice-id');
    const row = (name: string) => page.getByRole('row').filter({ hasText: name });
    await expect(row('Ann Lee')).toContainText(app.t('voice-next-use'));
    await expect(row(LONG)).toContainText(app.t('voice-next-more-speech'));
    await expect(row('李小龙')).toContainText(app.t('voice-next-one-voice'));
    await expect(page.getByText(app.t('voice-next-first-clip'))).toBeVisible();

    await row(LONG).click();
    const drawer = page.getByRole('dialog');
    await expect(drawer).toContainText(app.t('voice-last-failed'));
    // The reason is in words, never the server's own error.
    await expect(drawer).not.toContainText('NotEnough');
    await expect(drawer.getByTestId('voice-generate')).toHaveCount(0);
    await page.keyboard.press('Escape');
    await expect(drawer).toHaveCount(0);

    await row('李小龙').click();
    await expect(drawer).toContainText(app.t('voice-fix-one-voice'));
    await expect(drawer.getByTestId('voice-generate')).toBeEnabled();
    expect(await drawer.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
    await page.keyboard.press('Escape');

    await page.getByRole('button', { name: app.t('voice-identify-title') }).click();
    await expect(drawer).toContainText(app.t('voice-identify-help'));
  });
});
