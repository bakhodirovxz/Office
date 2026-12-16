import { test, expect, type Frame, type Page } from '@playwright/test';
import { spawn, type ChildProcess } from 'node:child_process';
import * as fs from 'node:fs';
import * as net from 'node:net';
import * as os from 'node:os';
import * as path from 'node:path';

// The home shell (PLAN phase 4, WP7) against the real suite-serve binary: the home screen, lazy loading of the editors, the Docs
// round trip through the postMessage bridge, the converter reached from the shell, and the headers per route. Run with:
//   npm exec --prefix ci/web-smoke -- playwright test --config ci/web-smoke/playwright.shell.config.ts
// Env: SUITE_SERVE_BIN, CONVERT_API_FAKE_TOOL (default: the services release build), SHELL_DIST_ROOT (default: the build dists,
// with the assembled shell in <root>/shell: scripts/shell-dist.sh).
const ROOT = path.resolve(__dirname, '../..');
const SVC = process.env.CONVERT_SERVICES_DIR ?? 'E:/office-target/p1/services/release';
const BIN = process.env.SUITE_SERVE_BIN ?? path.join(SVC, 'hoshiya-serve.exe');
const FAKE = process.env.CONVERT_API_FAKE_TOOL ?? path.join(SVC, 'convert-api-fake-tool.exe');
const DIST = process.env.SHELL_DIST_ROOT ?? 'E:/office-target/p1/dist';
const DOCX = path.join(ROOT, 'domains/docs/crates/docs-translit/tests/fixtures/word/01-split-runs.docx');
const PPTX = path.join(ROOT, 'domains/slides/tests/translit-fixtures/pptx/01-shapes-notes.pptx');

// The product name and the app names come from the repo's own files, never hard-coded here.
const I18N = JSON.parse(fs.readFileSync(path.join(ROOT, 'web/shell/i18n.json'), 'utf8'));
const brandText = fs.readFileSync(path.join(ROOT, 'brand/brand.toml'), 'utf8');
const PRODUCT = /^\[product\][^[]*?\nname = "([^"]+)"/m.exec(brandText)![1];
const appName = (id: string, lang = 'en') =>
  new RegExp(`\\[apps\\.${id}\\][\\s\\S]*?names = \\{[^}]*?"?${lang}"? = "([^"]+)"`).exec(brandText)![1];
const txt = (lang: string, key: string) => I18N[lang][key];
// The shell's header (Home, file name, status) is visually hidden over every editor (owner 2026-12-15): the editor's own title bar is the only bar and its Home
// posts <prefix>:back. The header stays in the accessibility tree and shows while it has focus, so these tests reach Home the way a keyboard user does.
// The bar shows on :focus-visible only (QA 2026-12-16 M1), which a script focus gets after a key press, so a key goes first.
const focusBack = async (page: Page) => { await page.locator('#back').press('Home'); };   // focus + a key on the shell's own document
const goHome = async (page: Page) => { await focusBack(page); await page.click('#back'); };
const EDITORS = ['docs', 'sheets', 'slides', 'pdf'];
const have = (d: string) => fs.existsSync(path.join(DIST, `${d}-web`, 'index.html'));

let proc: ChildProcess;
let base: string;
let dir: string;

test.beforeAll(async () => {
  dir = fs.mkdtempSync(path.join(os.tmpdir(), 'shell-spec-'));
  const cfg = path.join(dir, 'api.toml');
  const port = await new Promise<number>((ok) => { const s = net.createServer().listen(0, '127.0.0.1', () => { const p = (s.address() as net.AddressInfo).port; s.close(() => ok(p)); }); });
  fs.writeFileSync(cfg, `listen = "127.0.0.1:${port}"\nwork_dir = "${path.join(dir, 'work').replace(/\\/g, '/')}"\nmax_file_mb = 1\n`);
  const env = { ...process.env } as Record<string, string>;
  for (const t of ['DOCS', 'SHEETS', 'SLIDES', 'PDF']) env[`CONVERT_${t}_CLI`] = FAKE;
  proc = spawn(BIN, ['--config', cfg, '--dist', DIST, '--shell', path.join(DIST, 'shell'), '--brand', path.join(ROOT, 'brand/brand.toml')], { env });
  base = await new Promise<string>((ok, bad) => {
    let out = '';
    proc.stdout!.on('data', (d) => { out += d; const m = /listening on (http:\/\/\S+)/.exec(out); if (m) ok(m[1]); });
    proc.on('exit', (c) => bad(new Error(`suite-serve exited early (${c}): ${out}`)));
    setTimeout(() => bad(new Error('suite-serve did not start')), 15000);
  });
});
test.afterAll(() => { proc?.kill(); fs.rmSync(dir, { recursive: true, force: true }); });

/** Records page errors, CSP violations and every request (frames included). */
function watch(page: Page) {
  const w = { problems: [] as string[], urls: [] as string[] };
  page.on('pageerror', (e) => w.problems.push(e.message));
  page.on('console', (m) => { if (m.type() === 'error' || /Content Security Policy/i.test(m.text())) w.problems.push(m.text()); });
  page.on('request', (r) => w.urls.push(new URL(r.url()).pathname));
  return w;
}
const wasm = (urls: string[]) => urls.filter((u) => u.endsWith('.wasm'));
// the iframe element can exist before its frame has navigated to the route (seen as `frame undefined` in two tests)
const frameAt = async (page: Page, part: string) => {
  let frame: Frame | undefined;
  await expect.poll(() => (frame = page.frames().find((f) => f.url().includes(part)))).toBeTruthy();
  return frame!;
};
// the editor's wasm is instantiated and its loading banner is gone (the canvas element exists from the first byte)
const editorUp = async (page: Page, route: string) => {
  await page.waitForFunction((r) => !!document.querySelector(`iframe[src^="${r}"]`), route);
  const frame = await frameAt(page, route);
  await frame.waitForFunction(() => !!(window as any).wasmBindings && !document.querySelector('[id$="_loading"]'), undefined, { timeout: 120_000 });
};

test('the home screen loads with no editor bundle', async ({ page }) => {
  const w = watch(page);
  await page.goto(base + '/');
  await expect(page).toHaveTitle(PRODUCT);
  await expect(page.locator('h1')).toHaveText(PRODUCT);
  const cards = page.locator('#cards li');
  await expect(cards).toHaveCount(4);
  for (const [i, id] of EDITORS.entries()) await expect(cards.nth(i).locator('.name')).toHaveText(appName(id));
  // a repeated button text still tells a screen reader which app it belongs to (WP18)
  for (const [i, id] of EDITORS.entries()) await expect(cards.nth(i).getByRole('button')).toHaveAttribute('aria-label', new RegExp(appName(id)));
  await expect(page.locator('#recent-empty')).toHaveText(txt('en', 'home.recent.empty'));
  await expect(page.locator('#convert')).toHaveText(appName('convert'));
  await page.waitForLoadState('networkidle');
  await expect(page.locator('iframe')).toHaveCount(0);
  expect(wasm(w.urls)).toEqual([]);
  expect(w.urls.filter((u) => EDITORS.some((e) => u.startsWith(`/${e}/`)))).toEqual([]);
  expect(w.problems).toEqual([]);
  // no sideways scroll on a phone
  await page.setViewportSize({ width: 360, height: 740 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
});

test('language switch: ru and uz-Cyrl texts, and the choice is kept', async ({ page }) => {
  await page.goto(base + '/');
  for (const lang of ['ru', 'uz-Cyrl', 'uz-Latn']) {
    await page.selectOption('#lang', lang);
    await expect(page.locator('#h-recent')).toHaveText(txt(lang, 'home.recent'));
    await expect(page.locator('#cards li').first().locator('.name')).toHaveText(appName('docs', lang));
    await expect(page.locator('html')).toHaveAttribute('lang', lang);
  }
  await page.reload();
  await expect(page.locator('#h-recent')).toHaveText(txt('uz-Latn', 'home.recent'));
});

// The editors take the shell's language: the frame gets ?lang= and the editor page answers navigator.language with it (a Slides
// editor has no browser detection of its own, the others read navigator.language).
for (const [i, e] of EDITORS.entries()) {
  if (e === 'pdf') continue; // PDF has no blank document: its card asks for a file, so its page is checked on its own below
  test(`${e}: the editor frame follows the shell language`, async ({ page }) => {
    test.skip(!have(e), `${e}-web is not built`);
    await page.goto(base + '/');
    await page.selectOption('#lang', 'uz-Latn');
    await page.locator('#cards li').nth(i).getByRole('button').click();
    await expect(page.locator('iframe')).toHaveAttribute('src', /[?&]lang=uz-Latn(&|$)/);
    const frame = await frameAt(page, `/${e}/`);
    await frame.waitForLoadState('domcontentloaded');
    expect(await frame.evaluate(() => [navigator.language, navigator.languages[0]])).toEqual(['uz-Latn', 'uz-Latn']);
    // changing the language drops the idle frame, so the next open starts in the new one
    await goHome(page);
    await page.selectOption('#lang', 'ru');
    await expect(page.locator('iframe')).toHaveCount(0);
    await page.locator('#cards li').nth(i).getByRole('button').click();
    await expect(page.locator('iframe')).toHaveAttribute('src', /[?&]lang=ru(&|$)/);
  });
}

// The editors take the shell's theme: the frame gets &theme=, and a change drops the idle frame so the next open starts in it.
test('the editor frame follows the shell theme', async ({ page }) => {
  const i = EDITORS.findIndex((e) => e !== 'pdf' && have(e));
  test.skip(i < 0, 'no editor is built');
  await page.goto(base + '/');
  await page.selectOption('#theme', 'dark');
  await page.locator('#cards li').nth(i).getByRole('button').click();
  await expect(page.locator('iframe')).toHaveAttribute('src', /[?&]theme=dark(&|$)/);
  await goHome(page);
  await page.selectOption('#theme', 'light');
  await expect(page.locator('iframe')).toHaveCount(0);
  await page.locator('#cards li').nth(i).getByRole('button').click();
  await expect(page.locator('iframe')).toHaveAttribute('src', /[?&]theme=light(&|$)/);
});

test('pdf: the editor page answers navigator.language with ?lang=', async ({ page }) => {
  test.skip(!have('pdf'), 'pdf-web is not built');
  await page.goto(`${base}/pdf/?host=parent&lang=uz-Cyrl`);
  expect(await page.evaluate(() => [navigator.language, navigator.languages[0]])).toEqual(['uz-Cyrl', 'uz-Cyrl']);
});

test('headers per route: strict on the shell and the converter, wasm only on an editor', async ({ page }) => {
  const csp = async (p: string) => (await page.request.get(base + p)).headers()['content-security-policy'];
  const strict = await csp('/');
  expect(strict).toContain("script-src 'self';");
  expect(strict).not.toContain('wasm-unsafe-eval');
  expect(strict).toContain("frame-ancestors 'none'");
  expect(await csp('/convert/')).toBe(strict);
  for (const e of EDITORS.filter(have)) {
    const c = await csp(`/${e}/`);
    expect(c).toMatch(/script-src 'self' 'wasm-unsafe-eval' 'sha256-[A-Za-z0-9+/=]+'/);
    expect(c).toContain("frame-ancestors 'self'");
    expect(c).not.toContain('unsafe-inline');
  }
});

test('opening Docs fetches only the Docs bundle, under its own CSP', async ({ page }) => {
  test.skip(!have('docs'), 'docs-web is not built');
  const w = watch(page);
  await page.goto(base + '/');
  await page.locator('#cards li').first().getByRole('button').click();
  await expect(page.locator('#editor')).toBeVisible();
  await expect(page.locator('#back')).toBeFocused(); // the focused card is hidden: the keyboard user keeps a place (WP18)
  await editorUp(page, '/docs/');
  const w2 = wasm(w.urls);
  expect(w2).toHaveLength(1);
  expect(w2[0]).toMatch(/^\/docs\/docs-web-[0-9a-f]+_bg\.wasm$/);
  expect(w.urls.filter((u) => /^\/(sheets|slides|pdf)\//.test(u))).toEqual([]);
  expect(w.problems).toEqual([]);
  // back to the home screen keeps the editor; a second New restarts it from the HTTP cache, still only the Docs wasm
  await goHome(page);
  await expect(page.locator('#home')).toBeVisible();
  await expect(page.locator('#cards li').first().getByRole('button')).toBeFocused();
  await page.locator('#cards li').first().getByRole('button').click();
  await editorUp(page, '/docs/');
  expect(wasm(w.urls).every((u) => u === w2[0])).toBe(true);
});

// QA 2026-12-16 M1/L2: a tap that opens a document (a template here, the picker and "Continue editing" take the same reveal()) hands the script focus to Home, which
// must not pop the hidden shell row over the editor's top bar; a key press does show it. At 360 x 800, the phone the bug was found on.
test('Docs on 360 x 800: opening a template leaves no shell row over the editor until a key is pressed', async ({ browser }) => {
  test.skip(!have('docs'), 'docs-web is not built');
  const ctx = await browser.newContext({ viewport: { width: 360, height: 800 }, hasTouch: true, isMobile: true });
  const page = await ctx.newPage();
  await page.goto(base + '/');
  await page.locator('#templates li', { hasText: /\S/ }).first().getByRole('button').tap();
  await expect(page.locator('#editor')).toBeVisible();
  await expect(page.locator('#editor')).toHaveClass(/bare/);
  expect((await page.locator('#editor > .bar').boundingBox())!.height).toBeLessThanOrEqual(2);
  await focusBack(page);
  expect((await page.locator('#editor > .bar').boundingBox())!.y).toBe(0);
  await ctx.close();
});

// QA 2026-12-16 M2: a host without a converter (the APK's shell-config.json has no "convert") shows no Converter card, not a link to a page it does not serve.
test('no converter in the shell config: the Converter section is hidden', async ({ page }) => {
  await page.route('**/shell-config.json', async (route) => {
    const j = await (await route.fetch()).json();
    delete j.convert;
    await route.fulfill({ json: j });
  });
  await page.goto(base + '/');
  await expect(page.locator('#cards li')).toHaveCount(4);
  await expect(page.locator('#sec-convert')).toBeHidden();
  await expect(page.locator('#convert')).toBeHidden();
});

// QA 2026-12-16 L13: at 360 dp the template cards are two to a row, a row's cards are equally tall and their Use buttons line up.
test('template cards at 360 dp: equal heights and aligned buttons in a row', async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 800 });
  await page.goto(base + '/');
  const li = page.locator('#templates li');
  await expect(li).toHaveCount(5);
  const b = async (i: number) => (await li.nth(i).boundingBox())!;
  const btn = async (i: number) => (await li.nth(i).getByRole('button').boundingBox())!;
  expect((await b(0)).y).toBe((await b(1)).y);
  expect((await b(0)).height).toBe((await b(1)).height);
  expect((await btn(0)).y).toBe((await btn(1)).y);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
});

// A file the editor cannot open (owner report 2026-12-01, Android app: "Opening…" for good): on a phone in the desktop UI the cover
// goes away and the shell says which file and why (wordcraft/0192 answers every open with opened or failed).
test('Docs on a phone: a file the editor refuses lifts the Opening cover and names the file', async ({ browser }) => {
  test.skip(!have('docs'), 'docs-web is not built');
  const ctx = await browser.newContext({ viewport: { width: 412, height: 915 }, hasTouch: true, isMobile: true });
  const page = await ctx.newPage();
  await page.goto(base + '/');
  await page.setInputFiles('#file', { name: 'old.docx', mimeType: 'application/vnd.openxmlformats-officedocument.wordprocessingml.document', buffer: Buffer.from('PK\x03\x04 not a Word document') });
  await expect(page.locator('#ed-cover')).toHaveText(txt('en', 'ed.opening').replace('{name}', 'old.docx'));
  await expect(page.locator('#ed-cover')).toBeHidden({ timeout: 120_000 });
  await expect(page.locator('#error')).toContainText(txt('en', 'err.open').replace('{name}', 'old.docx').split('{error}')[0]);
  await ctx.close();
});

// F9/F10 (checklist 2026-12-01): a refused open keeps the name of the document that stays on screen (Save writes that one), and the
// error is read in full on a phone: the status line wraps instead of ending in an ellipsis.
const BAD = { name: 'bad-garbage.docx', mimeType: 'application/vnd.openxmlformats-officedocument.wordprocessingml.document', buffer: Buffer.from('PK not a Word document') };
for (const [label, vp, touch] of [['phone 412x915', { width: 412, height: 915 }, true], ['desktop 1280x800', { width: 1280, height: 800 }, false], ['narrow 360x740', { width: 360, height: 740 }, true]] as const) {
  test(`Docs ${label}: a refused open keeps the shown document's name and Save writes it (F9)`, async ({ browser }) => {
    test.skip(!have('docs'), 'docs-web is not built');
    const ctx = await browser.newContext({ viewport: vp, hasTouch: touch, isMobile: touch });
    const page = await ctx.newPage();
    await page.goto(base + '/');
    const good = path.basename(DOCX);
    await page.setInputFiles('#file', DOCX);
    await expect(page.locator('#ed-cover')).toBeHidden({ timeout: 120_000 });
    await editorUp(page, '/docs/');
    await expect(page.locator('#ed-title')).toHaveText(good);
    await page.setInputFiles('#file', BAD);
    await expect(page.locator('#error')).toContainText(txt('en', 'err.open').replace('{name}', BAD.name).split('{error}')[0], { timeout: 120_000 });
    await expect(page.locator('#ed-title')).toHaveText(good);
    // F10: the whole message is on screen, not cut by the line's ellipsis
    const st = page.locator('#ed-status');
    await expect(st).toContainText(BAD.name);
    const box = (await st.boundingBox())!;
    expect(box.x + box.width).toBeLessThanOrEqual(vp.width);
    expect(await st.evaluate((e) => e.scrollWidth <= e.clientWidth + 1 && e.scrollHeight <= e.clientHeight + 1)).toBe(true);
    await page.frameLocator('iframe[src^="/docs/"]').locator('canvas').click({ position: { x: 200, y: 300 } });
    const [dl] = await Promise.all([page.waitForEvent('download', { timeout: 60_000 }), page.keyboard.press('Control+s')]);
    expect(dl.suggestedFilename()).toBe(good);
    await ctx.close();
  });
}

test('Docs: a refused first open shows the blank state, not the bad file name (F9)', async ({ page }) => {
  test.skip(!have('docs'), 'docs-web is not built');
  await page.goto(base + '/');
  await page.setInputFiles('#file', BAD);
  await expect(page.locator('#error')).toContainText(BAD.name, { timeout: 120_000 });
  await expect(page.locator('#ed-title')).toHaveText(appName('docs'));
});

// A panic in the editor (wordcraft/0193) also lifts the cover and says what happened; the dead editor is replaced at the next open, and a
// panic later on (no file opening) reads "The editor stopped working".
test('Docs on a phone: an editor panic lifts the Opening cover with its message, the next open starts a fresh editor', async ({ browser }) => {
  test.skip(!have('docs'), 'docs-web is not built');
  const ctx = await browser.newContext({ viewport: { width: 412, height: 915 }, hasTouch: true, isMobile: true });
  const page = await ctx.newPage();
  await page.goto(base + '/');
  await page.evaluate(() => localStorage.setItem('wordcraft.testPanic', 'open'));
  const name = path.basename(DOCX);
  await page.setInputFiles('#file', DOCX);
  await expect(page.locator('#ed-cover')).toHaveText(txt('en', 'ed.opening').replace('{name}', name));
  await expect(page.locator('#ed-cover')).toBeHidden({ timeout: 120_000 });
  await expect(page.locator('#error')).toContainText(txt('en', 'err.open').replace('{name}', name).split('{error}')[0]);
  await expect(page.locator('#error')).toContainText('test panic');
  await page.evaluate(() => localStorage.removeItem('wordcraft.testPanic'));
  await goHome(page);
  // another file: the same one again does not fire the input's change event
  const next = path.join(path.dirname(DOCX), '04-tables.docx');
  await page.setInputFiles('#file', next);
  await expect(page.locator('#ed-title')).toHaveText(path.basename(next));
  await expect(page.locator('#ed-cover')).toBeHidden({ timeout: 120_000 });
  await expect(page.locator('#error')).toBeHidden();
  await expect(page.locator('#frames iframe')).toHaveCount(1);
  // a panic report while no file is opening
  const frame = page.frames().find((f) => f.url().includes('/docs/'))!;
  await frame.evaluate(() => parent.postMessage({ type: 'wordcraft:failed', error: 'panicked at x.rs:1:1', panic: true }, location.origin));
  await expect(page.locator('#error')).toHaveText(txt('en', 'err.crash').replace('{error}', 'panicked at x.rs:1:1'));
  await ctx.close();
});

// The editors' own Home control posts <prefix>:back (gridcraft/0198, deckcraft/0194, pdfcraft/0137, wordcraft/0143); the iframe is asked for it with &back=1.
for (const [i, e] of EDITORS.entries()) {
  test(`${e}: the frame is opened with back=1 and <prefix>:back returns to the home screen`, async ({ page }) => {
    test.skip(!have(e), `${e}-web is not built`);
    await page.goto(base + '/');
    // the PDF card asks for a file, the others start a blank document
    if (e === 'pdf') await page.setInputFiles('#file', path.join(ROOT, 'scripts/mobile/fixtures/survey.pdf'));
    else await page.locator('#cards li').nth(i).getByRole('button').click();
    await expect(page.locator('iframe')).toHaveAttribute('src', /[?&]back=1(&|$)/);
    await editorUp(page, `/${e}/`);
    const frame = await frameAt(page, `/${e}/`);
    await frame.evaluate((p) => parent.postMessage({ type: p + ':back' }, location.origin), { docs: 'wordcraft', sheets: 'gridcraft', slides: 'deckcraft', pdf: 'pdfcraft' }[e]);
    await expect(page.locator('#home')).toBeVisible();
  });
}

test('Docs round trip: open a file from the shell, save it, find it in Recent, reopen it', async ({ page }) => {
  test.skip(!have('docs'), 'docs-web is not built');
  const w = watch(page);
  await page.addInitScript(() => {
    (window as any).__msgs = [];
    addEventListener('message', (e) => (window as any).__msgs.push(e.data?.type));
    // the toast clears after 2.4 s, which a slow disk can outlast before the assertion: record every text it shows (top page only; the editor frame has no toast)
    (window as any).__toasts = [];
    addEventListener('DOMContentLoaded', () => {
      const t = document.getElementById('toast');
      if (t) new MutationObserver(() => t.textContent && (window as any).__toasts.push(t.textContent)).observe(t, { childList: true, characterData: true, subtree: true });
    });
  });
  await page.goto(base + '/');
  await page.setInputFiles('#file', DOCX);
  const name = path.basename(DOCX);
  await expect(page.locator('#ed-title')).toHaveText(name);
  // phase 6 M3: the editor is covered, the file named, until it says opened
  await expect(page.locator('#ed-cover')).toHaveText(txt('en', 'ed.opening').replace('{name}', name));
  await editorUp(page, '/docs/');
  await expect.poll(() => page.evaluate(() => (window as any).__msgs), { timeout: 60_000 }).toContain('wordcraft:opened');
  await expect(page.locator('#ed-cover')).toBeHidden();
  // Ctrl+S in the editor hands the bytes to the shell, which downloads them and keeps a copy
  const frame = page.frameLocator('iframe[src^="/docs/"]').locator('canvas');
  await frame.click({ position: { x: 300, y: 300 } });
  const [dl] = await Promise.all([page.waitForEvent('download', { timeout: 60_000 }), page.keyboard.press('Control+s')]);
  expect(dl.suggestedFilename()).toBe(name);
  expect(fs.readFileSync((await dl.path())!).subarray(0, 2).toString()).toBe('PK');
  await expect(page.locator('#ed-status')).toHaveText(txt('en', 'ed.saved').replace('{name}', name));
  // owner 2026-12-15: no shell row over the editor; "Saved" is a toast, and Tab brings the row back while it has the focus
  await expect(page.locator('#editor')).toHaveClass(/bare/);
  expect((await page.locator('#editor > .bar').boundingBox())!.height).toBeLessThanOrEqual(2);
  await expect.poll(() => page.evaluate(() => (window as any).__toasts)).toContain(txt('en', 'ed.saved').replace('{name}', name));
  await focusBack(page);
  expect((await page.locator('#back').boundingBox())!.width).toBeGreaterThan(20);
  expect((await page.locator('#editor > .bar').boundingBox())!.y).toBe(0);
  await page.click('#back');
  await expect(page.locator('#home')).toBeVisible();
  await expect(page.locator('#recent li')).toHaveCount(1);
  await expect(page.locator('#recent li .open')).toHaveText(name);
  // search narrows the list
  await page.fill('#search', 'zzz-no-such');
  await expect(page.locator('#recent-empty')).toHaveText(txt('en', 'home.search.none'));
  await page.fill('#search', name.slice(0, 4));
  await expect(page.locator('#recent li')).toHaveCount(1);
  // reopen from Recent: the editor is already loaded, so no second wasm
  const before = (await page.evaluate(() => (window as any).__msgs)).filter((m: string) => m === 'wordcraft:opened').length;
  await page.locator('#recent li .open').click();
  await expect(page.locator('#ed-title')).toHaveText(name);
  await expect.poll(async () => (await page.evaluate(() => (window as any).__msgs)).filter((m: string) => m === 'wordcraft:opened').length, { timeout: 60_000 }).toBe(before + 1);
  expect(wasm(w.urls)).toHaveLength(1);
  expect(w.problems).toEqual([]);
});

// phase 6 follow-ups (2026-12-10): Home keeps a way back to an editor holding unsaved work (narrow.md section 6 item 4), and the question that
// opening another file over it asks names that document (F12).
test('Docs: unsaved work shows as a "Continue editing" card on Home, and opening another file asks about it by name', async ({ page }) => {
  test.skip(!have('docs'), 'docs-web is not built');
  await page.addInitScript(() => {
    (window as any).__msgs = [];
    addEventListener('message', (e) => (window as any).__msgs.push(e.data?.type + (e.data?.type === 'wordcraft:dirty' ? ':' + e.data.dirty : '')));
  });
  await page.goto(base + '/');
  await page.setInputFiles('#file', DOCX);
  const name = path.basename(DOCX);
  await editorUp(page, '/docs/');
  await expect.poll(() => page.evaluate(() => (window as any).__msgs), { timeout: 60_000 }).toContain('wordcraft:opened');
  await page.frameLocator('iframe[src^="/docs/"]').locator('canvas').click({ position: { x: 300, y: 300 } });
  await page.keyboard.type('unsaved');
  await expect.poll(async () => ((await page.evaluate(() => (window as any).__msgs)) as string[]).filter((m) => m.startsWith('wordcraft:dirty')).at(-1), { timeout: 60_000 }).toBe('wordcraft:dirty:true');
  await goHome(page);
  const card = page.locator('#cards li.resume');
  await expect(card).toHaveCount(1);
  await expect(card.locator('.name')).toHaveText(`${name} (${txt('en', 'home.unsaved')})`);
  // the card goes back to the same editor, no question
  let asked = '';
  page.on('dialog', (d) => { asked = d.message(); void d.dismiss(); });
  await card.locator('button').click();
  await expect(page.locator('#editor')).toBeVisible();
  await expect(page.locator('#ed-title')).toHaveText(name);
  expect(asked).toBe('');
  await goHome(page);
  // New over the unsaved work: the question names the document
  await page.locator('#cards li:not(.resume)').first().locator('button').click();
  await expect.poll(() => asked).toContain(name);
  await expect(page.locator('#cards li.resume')).toHaveCount(1);
});

test('Slides round trip: open a pptx from the shell, edit it, save it, find it in Recent, reopen it', async ({ page }) => {
  test.skip(!have('slides'), 'slides-web is not built');
  const w = watch(page);
  await page.addInitScript(() => {
    (window as any).__msgs = [];
    addEventListener('message', (e) => (window as any).__msgs.push(e.data?.type + (e.data?.type === 'deckcraft:dirty' ? ':' + e.data.dirty : '')));
  });
  await page.goto(base + '/');
  await page.setInputFiles('#file', PPTX);
  const name = path.basename(PPTX);
  await expect(page.locator('#ed-title')).toHaveText(name);
  await editorUp(page, '/slides/');
  const msgs = () => page.evaluate(() => (window as any).__msgs as string[]);
  await expect.poll(msgs, { timeout: 60_000 }).toContain('deckcraft:opened');
  // an edit (New Slide) makes the editor dirty and the shell hears it
  const canvas = page.frameLocator('iframe[src^="/slides/"]').locator('canvas');
  await canvas.click({ position: { x: 500, y: 350 } });
  await page.keyboard.press('Control+Shift+N');
  await expect.poll(async () => (await msgs()).filter((m) => m.startsWith('deckcraft:dirty')).at(-1), { timeout: 60_000 }).toBe('deckcraft:dirty:true');
  // Ctrl+S hands a .pptx to the shell, which downloads it and keeps a copy
  const [dl] = await Promise.all([page.waitForEvent('download', { timeout: 60_000 }), page.keyboard.press('Control+s')]);
  expect(dl.suggestedFilename()).toBe(name);
  expect(fs.readFileSync((await dl.path())!).subarray(0, 2).toString()).toBe('PK');
  await expect(page.locator('#ed-status')).toHaveText(txt('en', 'ed.saved').replace('{name}', name));
  await expect.poll(async () => (await msgs()).filter((m) => m.startsWith('deckcraft:dirty')).at(-1), { timeout: 60_000 }).toBe('deckcraft:dirty:false');
  await goHome(page);
  await expect(page.locator('#recent li')).toHaveCount(1);
  await expect(page.locator('#recent li .open')).toHaveText(name);
  // reopen from Recent: the editor is already loaded, so no second wasm
  const before = (await msgs()).filter((m) => m === 'deckcraft:opened').length;
  await page.locator('#recent li .open').click();
  await expect(page.locator('#ed-title')).toHaveText(name);
  await expect.poll(async () => (await msgs()).filter((m) => m === 'deckcraft:opened').length, { timeout: 60_000 }).toBe(before + 1);
  expect(wasm(w.urls)).toHaveLength(1);
  expect(w.problems).toEqual([]);
});

test('a file the editors cannot open points to the converter', async ({ page }) => {
  await page.goto(base + '/');
  await page.setInputFiles('#file', { name: 'x.zip', mimeType: 'application/zip', buffer: Buffer.from('PK') });
  await expect(page.locator('#error')).toHaveText(txt('en', 'err.type'));
});

test('the converter is reached from the shell and converts', async ({ page }) => {
  const w = watch(page);
  await page.goto(base + '/');
  await page.click('#convert');
  await expect(page).toHaveURL(base + '/convert/');
  await expect(page.locator('#o-to')).toBeVisible();
  await page.setInputFiles('#pick', { name: 'note.txt', mimeType: 'text/plain', buffer: Buffer.from('Salom dunyo, bu oddiy matn.\n') });
  await page.selectOption('#o-to', 'pdf');
  await page.click('#go');
  await expect(page.locator('#results li', { hasText: 'note.txt' }).locator('.badge')).toHaveText(/./);
  await expect(page.locator('#results li', { hasText: 'note.txt' }).locator('a.btn')).toBeVisible({ timeout: 60_000 }); // shown when done; a slow disk can take more than 5 s
  expect(wasm(w.urls)).toEqual([]);
  expect(w.problems).toEqual([]);
});

for (const e of EDITORS) {
  test(`${e}: the editor starts under its own CSP, with no violation`, async ({ page }) => {
    test.skip(!have(e), `${e}-web is not built`);
    const w = watch(page);
    await page.goto(`${base}/${e}/?host=parent`);
    await page.waitForFunction(() => !!(window as any).wasmBindings && !document.querySelector('[id$="_loading"]'), undefined, { timeout: 120_000 });
    expect(w.problems).toEqual([]);
  });
}

// Review M2. The desktop host's IPC is stood in for by a script: the shell must take Recent and the language from the host and
// keep nothing of its own in the browser.
test('desktop mode: Recent and the language come from the host, nothing is stored in the browser', async ({ page }) => {
  await page.addInitScript(() => {
    const w = window as any;
    w.__sent = [];
    w.ipc = {
      postMessage(m: string) {
        const d = JSON.parse(m);
        w.__sent.push(d);
        const reply = d.type === 'recent'
          ? { type: 'recent', items: [{ path: 'C:/Users/u/Docs/Buyruq 1.docx', app: 'docs', ts: 1760000000 }] }
          : d.type === 'settings_get' ? { type: 'settings', values: { lang: 'ru' } }
          : d.type === 'settings_set' ? { type: 'settings', values: { lang: d.value } } : null;
        if (reply) setTimeout(() => dispatchEvent(new CustomEvent('suite-host', { detail: reply })), 0);
      },
    };
  });
  await page.goto(base + '/');
  await expect(page.locator('#recent li .open')).toHaveText('Buyruq 1.docx');
  await expect(page.locator('#lang')).toHaveValue('ru');
  await expect(page.locator('#recent-note')).toHaveText(txt('ru', 'home.recent.note.desktop'));
  await expect(page.locator('#recent li button.ghost')).toHaveCount(0); // the host's log cannot be edited from the page
  await page.locator('#recent li .open').click();
  expect((await page.evaluate(() => (window as any).__sent)).at(-1)).toEqual({ type: 'open', path: 'C:/Users/u/Docs/Buyruq 1.docx' });
  await page.selectOption('#lang', 'en');
  await expect.poll(() => page.evaluate(() => (window as any).__sent.at(-1))).toEqual({ type: 'settings_set', key: 'lang', value: 'en' });
  expect(await page.evaluate(() => localStorage.getItem('sh.lang'))).toBeNull();
  expect(await page.evaluate(async () => (await indexedDB.databases()).map((d) => d.name))).not.toContain('shell');
});

// WP5: the five Uzbek starters are listed on the home screen and every file is served from the shell route.
test('the template cards list the five starters and every file is served', async ({ page, request }) => {
  await page.goto(base + '/');
  await expect(page.locator('#templates li')).toHaveCount(5);
  const catalog = await (await request.get(`${base}/shell/templates.json`)).json();
  expect(catalog.map((t: any) => t.app)).toEqual(['docs', 'docs', 'sheets', 'sheets', 'slides']);
  for (const t of catalog) {
    const r = await request.get(`${base}/shell/${t.file}`);
    expect(r.status(), t.file).toBe(200);
    expect((await r.body()).subarray(0, 2).toString(), t.file).toBe('PK'); // an OOXML package is a zip
  }
});

// settings.toml `lang` (suite-core): 'auto' follows the browser, 'uz-Latn-2026' has no shell catalog yet and shows uz-Latn.
for (const [saved, shown] of [['auto', 'en'], ['uz-Latn-2026', 'uz-Latn']]) {
  test(`desktop mode: lang "${saved}" from settings.toml shows ${shown}`, async ({ page }) => {
    await page.addInitScript((lang) => {
      (window as any).ipc = {
        postMessage(m: string) {
          const d = JSON.parse(m);
          const reply = d.type === 'recent' ? { type: 'recent', items: [] } : d.type === 'settings_get' ? { type: 'settings', values: { lang, toolbar: 'simple', latin_alphabet: '1995' } } : null;
          if (reply) setTimeout(() => dispatchEvent(new CustomEvent('suite-host', { detail: reply })), 0);
        },
      };
    }, saved);
    await page.goto(base + '/');
    await expect(page.locator('#lang')).toHaveValue(shown);
    await expect(page.locator('html')).toHaveAttribute('lang', shown);
  });
}

// settings.toml `theme` (owner 2026-10-29): the shell applies it at once and the apps at their next start. Desktop: the host keeps it;
// web: the browser does. `system` follows the OS (prefers-color-scheme).
test('desktop mode: the theme from settings.toml is applied and a change goes to the host', async ({ page }) => {
  await page.emulateMedia({ colorScheme: 'light' });
  await page.addInitScript(() => {
    const w = window as any;
    w.__sent = [];
    w.ipc = {
      postMessage(m: string) {
        const d = JSON.parse(m);
        w.__sent.push(d);
        const reply = d.type === 'recent' ? { type: 'recent', items: [] }
          : d.type === 'settings_get' ? { type: 'settings', values: { lang: 'en', theme: 'dark' } }
          : d.type === 'settings_set' ? { type: 'settings', values: { [d.key]: d.value } } : null;
        if (reply) setTimeout(() => dispatchEvent(new CustomEvent('suite-host', { detail: reply })), 0);
      },
    };
  });
  await page.goto(base + '/');
  await expect(page.locator('#theme')).toHaveValue('dark');
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  await expect(page.locator('body')).toHaveCSS('background-color', 'rgb(20, 24, 28)');
  await page.selectOption('#theme', 'system');
  await expect.poll(() => page.evaluate(() => (window as any).__sent.at(-1))).toEqual({ type: 'settings_set', key: 'theme', value: 'system' });
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'light');
  await page.emulateMedia({ colorScheme: 'dark' });
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  expect(await page.evaluate(() => localStorage.getItem('sh.theme'))).toBeNull();
});

test('web mode: the theme is kept by the browser and light wins over a dark OS', async ({ page }) => {
  await page.emulateMedia({ colorScheme: 'dark' });
  await page.goto(base + '/');
  await expect(page.locator('#theme')).toHaveValue('system');
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
  await page.selectOption('#theme', 'light');
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'light');
  await expect(page.locator('body')).toHaveCSS('background-color', 'rgb(255, 255, 255)');
  await page.reload();
  await expect(page.locator('#theme')).toHaveValue('light');
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'light');
});

test('connected to a server: Recent keeps names only, no IndexedDB, and asks for the file again', async ({ page }) => {
  await page.addInitScript(() => {
    sessionStorage.setItem('cv.token', 'abc.def.ghi');
    if (!sessionStorage.getItem('sh.recent')) sessionStorage.setItem('sh.recent', JSON.stringify([{ app: 'docs', name: 'Hisobot.docx', ts: 1760000000000 }]));
  });
  await page.goto(base + '/');
  await expect(page.locator('#recent li .open')).toHaveText('Hisobot.docx');
  await expect(page.locator('#recent-note')).toHaveText(txt('en', 'home.recent.note.names'));
  expect(await page.evaluate(async () => (await indexedDB.databases()).map((d) => d.name))).not.toContain('shell');
  const [chooser] = await Promise.all([page.waitForEvent('filechooser'), page.locator('#recent li .open').click()]);
  expect(chooser).toBeTruthy(); // no copy to reopen: the file picker opens
  await page.locator('#recent li button.ghost').click();
  await expect(page.locator('#recent li')).toHaveCount(0);
});

// F18 / WP12: what the desktop host's pre-open guard reports is shown in the shell, translated, with an "Open in Excel" button when the
// host found Excel. The host is stood in for by a script; the guard itself is tested in services/suite-desktop (`guard.rs`, `lib.rs`).
for (const [guard, ok] of [['wall', false], ['links', true]] as const) {
  test(`desktop mode: the host's "${guard}" guard result is shown with an Open in Excel button`, async ({ page }) => {
    const file = 'C:/Users/u/Docs/Hisobot 2026.xlsx';
    await page.addInitScript(([g, okay, f]) => {
      const w = window as any;
      w.__sent = [];
      w.ipc = {
        postMessage(m: string) {
          const d = JSON.parse(m);
          w.__sent.push(d);
          const reply = d.type === 'recent' ? { type: 'recent', items: [{ path: f, app: 'sheets', ts: 1760000000 }] }
            : d.type === 'settings_get' ? { type: 'settings', values: { lang: 'uz-Latn' } }
            : d.type === 'open' ? { type: 'opened', ok: okay, guard: g, excel: true, app: 'sheets', name: 'Hisobot 2026.xlsx', path: f, error: 'x' }
            : d.type === 'open_in_excel' ? { type: 'excel', ok: true } : null;
          if (reply) setTimeout(() => dispatchEvent(new CustomEvent('suite-host', { detail: reply })), 0);
        },
      };
    }, [guard, ok, file] as const);
    await page.goto(base + '/');
    await page.locator('#recent li .open').click();
    const sheets = appName('sheets', 'uz-Latn');
    await expect(page.locator('#guard-text')).toHaveText(txt('uz-Latn', `guard.${guard}`).replace('{app}', sheets));
    await expect(page.locator('#guard-excel')).toHaveText(txt('uz-Latn', 'guard.excel'));
    await expect(page.locator('#error')).toBeHidden();
    if (process.env.GUARD_SHOT_DIR) await page.screenshot({ fullPage: true, path: path.join(process.env.GUARD_SHOT_DIR, `shell-guard-${guard}-uz-latn.png`) });
    await page.locator('#guard-excel').click();
    await expect.poll(() => page.evaluate(() => (window as any).__sent.at(-1))).toEqual({ type: 'open_in_excel', path: file });
  });
}

// WP10. The History panel against a scripted host: the document list, the versions with the chain mark, View, Restore after a confirm,
// Save a copy and Name; the panel opens from the route and from the host's show_history event. Without a host it only says so.
test('desktop mode: the History panel lists, views, restores after a confirm, copies and names', async ({ page }) => {
  const w = watch(page);
  await page.addInitScript(() => {
    const w = window as any;
    w.__sent = [];
    const user = 'C:\\Users\\u\\Hisobot.docx', kept = '\\\\?\\' + user; // the store keeps the canonical (verbatim) path
    const vers: any[] = [
      { v: 1, parent: null, sha256: 'a'.repeat(64), size: 2048, time: 1760000000, author: 'u', message: 'first', name: null, restored_from: null },
      { v: 2, parent: 1, sha256: 'b'.repeat(64), size: 4096, time: 1760003600, author: 'u', message: null, name: null, restored_from: null },
    ];
    w.ipc = {
      postMessage(m: string) {
        const d = JSON.parse(m);
        w.__sent.push(d);
        let r: any = null;
        if (d.type === 'settings_get') r = { type: 'settings', values: { lang: 'ru' } };
        else if (d.type === 'recent') r = { type: 'recent', items: [] };
        else if (d.type === 'history_forget') { w.__gone = true; r = { type: 'history_forget', ok: true, path: d.path }; }
        else if (d.type === 'history') r = { type: 'history', items: w.__gone ? [] : [{ path: kept, app: 'docs', versions: vers.length, ts: vers.at(-1).time, size: vers.at(-1).size }] };
        else if (d.type === 'history_versions') r = d.path === user || d.path === kept ? { type: 'history_versions', ok: true, path: d.path, items: vers, verified: !w.__damaged, problem: w.__damaged ? 'version 1: the stored bytes are missing' : null } : { type: 'rejected', error: 'this file has no saved versions' };
        else if (d.type === 'history_view') r = { type: 'history_view', ok: true, v: d.v, name: `Hisobot (v${d.v} view).docx`, copy: true };
        else if (d.type === 'history_copy') r = { type: 'history_copy', ok: true, v: d.v, path: `C:\\Users\\u\\Downloads\\Hisobot (v${d.v}).docx` };
        else if (d.type === 'history_name') { vers.find((x) => x.v === d.v).name = d.name || null; r = { type: 'history_name', ok: true, v: d.v }; }
        else if (d.type === 'history_restore') { const n = { ...vers.find((x) => x.v === d.v), v: vers.length + 1, parent: vers.length, restored_from: d.v, message: `Restored from version ${d.v}` }; vers.push(n); r = { type: 'history_restore', ok: true, version: n }; }
        if (r) setTimeout(() => dispatchEvent(new CustomEvent('suite-host', { detail: r })), 0);
      },
    };
  });
  const KEPT = '\\\\?\\C:\\Users\\u\\Hisobot.docx';
  await page.goto(base + '/#history=' + encodeURIComponent('C:\\Users\\u\\Hisobot.docx'));
  await expect(page.locator('#history')).toBeVisible();
  await expect(page.locator('#home')).toBeHidden();
  await expect(page.locator('#hist-title')).toHaveText(txt('ru', 'hist.title'));
  await expect(page.locator('#hist-docs li .open')).toHaveText('Hisobot.docx');
  await expect(page.locator('#hist-docs li .open')).toHaveAttribute('aria-current', 'true');
  const rows = page.locator('#hist-vers li');
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(0)).toContainText(txt('ru', 'hist.version').replace('{v}', '2')); // newest first
  await expect(rows.nth(0)).toContainText('bbbbbbbb');
  await expect(rows.nth(1)).toContainText('first');
  await expect(page.locator('#hist-chain')).toHaveText(txt('ru', 'hist.chain.ok'));
  const sent = () => page.evaluate(() => (window as any).__sent);
  const act = (key: string, v: number) => page.getByRole('button', { name: `${txt('ru', key)}: ${txt('ru', 'hist.version').replace('{v}', String(v))}` });

  // View: a read-only copy, said on screen
  await act('hist.view', 1).click();
  await expect(page.locator('#hist-msg')).toContainText('Hisobot (v1 view).docx');
  expect((await sent()).at(-1)).toEqual({ type: 'history_view', path: KEPT, v: 1 });

  // Restore: a confirm first; Cancel and Esc do nothing, the confirm sends the message and the list gains a version
  await act('hist.restore', 1).click();
  const dlg = page.locator('#hist-restore');
  await expect(dlg).toBeVisible();
  await expect(dlg).toContainText(txt('ru', 'hist.restore.body').replace('{v}', '1'));
  await dlg.getByRole('button', { name: txt('ru', 'hist.cancel') }).click();
  await expect(dlg).toBeHidden();
  await act('hist.restore', 1).click();
  await page.keyboard.press('Escape');
  await expect(dlg).toBeHidden();
  expect((await sent()).filter((m: any) => m.type === 'history_restore')).toHaveLength(0);
  await act('hist.restore', 1).click();
  await dlg.getByRole('button', { name: txt('ru', 'hist.restore.ok') }).click();
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(0)).toContainText(txt('ru', 'hist.restoredtag').replace('{v}', '1')); // the stored English message is shown in the page language
  await expect(page.locator('#hist-msg')).toHaveText(txt('ru', 'hist.restored').replace('{from}', '1').replace('{v}', '3'));
  expect((await sent()).filter((m: any) => m.type === 'history_restore')).toEqual([{ type: 'history_restore', path: KEPT, v: 1 }]);
  await expect(page.locator('#h-vers')).toBeFocused();

  // Save a copy
  await act('hist.copy', 2).click();
  await expect(page.locator('#hist-msg')).toContainText('Hisobot (v2).docx');

  // Name
  await act('hist.name', 2).click();
  const nd = page.locator('#hist-name');
  await expect(nd).toBeVisible();
  await nd.getByLabel(txt('ru', 'hist.name.label')).fill('Final');
  await nd.getByRole('button', { name: txt('ru', 'hist.name.ok') }).click();
  await expect(page.locator('#hist-vers .tag.name')).toHaveText('Final');
  expect((await sent()).filter((m: any) => m.type === 'history_name')).toEqual([{ type: 'history_name', path: KEPT, v: 2, name: 'Final' }]);

  // a damaged chain is marked, in the page's language
  await page.evaluate(() => { (window as any).__damaged = true; });
  await page.locator('#hist-docs li .open').click();
  const problem = 'version 1: the stored bytes are missing';
  await expect(page.locator('#hist-chain')).toHaveText(txt('ru', 'hist.chain.bad').replace('{problem}', problem));
  await page.evaluate(() => { const s = document.getElementById('lang') as HTMLSelectElement; s.value = 'en'; s.dispatchEvent(new Event('change')); }); // the selector is on the hidden home screen
  await expect(page.locator('#hist-chain')).toHaveText(txt('en', 'hist.chain.bad').replace('{problem}', problem));
  await expect(page.locator('#h-vers')).toHaveText(txt('en', 'hist.vers').replace('{name}', 'Hisobot.docx'));

  // back to the home screen; the nav entry and the host's show_history event open the panel again
  await page.locator('#hist-back').click();
  await expect(page.locator('#home')).toBeVisible();
  await expect(page.locator('#history')).toBeHidden();
  await page.locator('#nav-history').click();
  await expect(page.locator('#history')).toBeVisible();
  await page.locator('#hist-back').click();
  await page.evaluate(() => dispatchEvent(new CustomEvent('suite-host', { detail: { type: 'show_history', path: 'C:\\Users\\u\\Hisobot.docx' } })));
  await expect(page.locator('#hist-vers li')).toHaveCount(3);
  // a file without versions says so
  await page.evaluate(() => { location.hash = '#history=' + encodeURIComponent('C:\\Users\\u\\other.docx'); });
  await expect(page.locator('#hist-msg')).toContainText('other.docx');
  // Delete the history: Cancel sends nothing, the confirm sends history_forget, and the document leaves the list
  await page.evaluate(() => { location.hash = '#history=' + encodeURIComponent('C:\\Users\\u\\Hisobot.docx'); });
  await expect(page.locator('#hist-vers li')).toHaveCount(3);
  const fd = page.locator('#hist-forget-dlg');
  await page.locator('#hist-forget').click();
  await expect(fd).toBeVisible();
  await fd.getByRole('button', { name: txt('en', 'hist.cancel') }).click();
  expect((await sent()).filter((m: any) => m.type === 'history_forget')).toHaveLength(0);
  await page.locator('#hist-forget').click();
  await fd.getByRole('button', { name: txt('en', 'hist.forget.ok') }).click();
  await expect(page.locator('#hist-msg')).toHaveText(txt('en', 'hist.forgot').replace('{name}', 'Hisobot.docx'));
  expect((await sent()).filter((m: any) => m.type === 'history_forget')).toEqual([{ type: 'history_forget', path: KEPT }]);
  await expect(page.locator('#hist-ver-sec')).toBeHidden();
  await expect(page.locator('#hist-docs li')).toHaveCount(0);
  expect(w.problems).toEqual([]);
});

// QA 2026-12-16 M8: the Plugins page at 360 dp stacks each plugin as a card: Uninstall and Enabled are on screen, nothing scrolls sideways, and an unsigned plugin is a
// note, not a red error. The host's answer is stubbed (the page is the shell's; the real answer comes from the desktop host or the Android app).
test('Plugins page at 360 x 800: Uninstall and Enabled fit, no sideways scroll, unsigned is not red', async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 800 });
  await page.goto(base + '/');
  await page.evaluate(() => {
    const items = ['One', 'Two'].map((n, i) => ({ id: 'p' + i, name: { en: 'Sample plugin ' + n }, version: '1.0.0', publisher: 'First-party', document: 'read', enabled: false, verified: false, removable: true, network: [] }));
    (window as any).ipc = { postMessage: () => setTimeout(() => dispatchEvent(new CustomEvent('suite-host', { detail: { type: 'plugins', ok: true, items, policy: {} } })), 0) };
    document.getElementById('nav-plugins')!.hidden = false;
    const s = document.createElement('script'); s.src = 'shell/plugins/page.js'; document.head.append(s);
  });
  await expect(page.locator('#plg-list li')).toHaveCount(2);
  for (const sel of ['#plg-en-0', '#plg-rm-0', '#plg-rm-1']) {
    const b = (await page.locator(sel).boundingBox())!;
    expect(b.x, sel).toBeGreaterThanOrEqual(0);
    expect(b.x + b.width, sel).toBeLessThanOrEqual(360);
  }
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await expect(page.locator('#plg-list li').first().locator('p.error')).toHaveCount(0);
});

test('without the desktop host the History route only says it needs the app', async ({ page }) => {
  await page.goto(base + '/#history');
  await expect(page.locator('#history')).toBeVisible();
  await expect(page.locator('#hist-web')).toHaveText(txt('en', 'hist.web'));
  await expect(page.locator('#hist-body')).toBeHidden();
  await expect(page.locator('#nav-history')).toBeHidden();
});
