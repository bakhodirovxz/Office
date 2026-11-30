import { test, expect, chromium, type Browser, type Page, type Frame } from '@playwright/test';

// WP17 mobile embed (owner, 2026-11-30): the generic host (generic-host/host.mjs) on a phone-sized touch viewport against a fresh docker run
// of the document server (packaging/docserver/rehearse-generic.sh with CONFIG=playwright.mobile-embed.config.ts). Checks the two things
// the wrapper does for mobile apps: (1) the DocsAPI `type: "mobile"` gets the desktop UI like any other type (owner 2026-11-30: the phone
// layout only when the user picks it; until then this spec asserted `phone=on` and the phone layout), signed or not, and changes nothing else; (2) an export from the editor reaches the host as a link (onRequestSaveAs, onDownloadAs, else a plain download), never as a
// save and never as a blob: link (which a WebView drops). The Android WebView run of the same is ci/mobile-host/run.mjs.
const HOST = process.env.HOST_URL ?? 'http://localhost:3000';
const PAGE_HOST = process.env.PAGE_HOST_URL ?? HOST;
const DS = process.env.DS_URL!;
const PIN = process.env.PIN ?? '';
const PLAIN = DS.startsWith('http://');
type State = { received: { doc: string; status: number }[]; rejected: string[] };
const state = async () => (await fetch(`${HOST}/state`)).json() as Promise<State>;
const ARGS = [PLAIN ? '--host-resolver-rules=MAP *.hoshiya.test 127.0.0.1' : `--ignore-certificate-errors-spki-list=${PIN}`, '--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist', '--enable-webgl'];
// GET `url` from Node at 127.0.0.1 with the URL's own Host header (the names exist only inside Chromium; the server checks the host)
function get(url: string): Promise<{ status: number; headers: Record<string, string | string[] | undefined>; body: Buffer }> {
  const u = new URL(url);
  const mod = u.protocol === 'https:' ? require('node:https') : require('node:http');
  return new Promise((ok, bad) => mod.get({ host: '127.0.0.1', port: u.port, path: u.pathname + u.search, headers: { host: u.host }, servername: u.hostname, rejectUnauthorized: false }, (res: any) => {
    const c: Buffer[] = []; res.on('data', (d: Buffer) => c.push(d)); res.on('end', () => ok({ status: res.statusCode, headers: res.headers, body: Buffer.concat(c) }));
  }).on('error', bad));
}
let browser: Browser;
test.beforeAll(async () => { browser = await chromium.launch({ args: ARGS }); });
test.afterAll(async () => { await browser?.close(); });

// A phone: 412 x 915 CSS px, touch, mobile viewport. DPR 1: headless Chromium maps touches at the wrong scale above 1 (phone-layout.md 6.3).
async function open(query: string) {
  const ctx = await browser.newContext({ viewport: { width: 412, height: 915 }, isMobile: true, hasTouch: true, deviceScaleFactor: 1, acceptDownloads: true });
  // every frame: remember what the Docs editor tells its parent about the phone layout (wordcraft:phone, docs-office phone.rs)
  await ctx.addInitScript(() => addEventListener('message', (e) => { if (e.data && e.data.type === 'wordcraft:phone') (window as any).__phone = e.data.on; }));
  const page = await ctx.newPage();
  const errors: string[] = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await page.goto(`${PAGE_HOST}/host?${query}`);
  await expect.poll(() => page.locator('body').getAttribute('data-state'), { timeout: 120_000 }).toMatch(/ready|error/);
  expect(`${await page.locator('body').getAttribute('data-state')}|${await page.locator('#detail').textContent()}`).toBe('ready|');
  const editor = () => page.frames().find((f) => /\/docs\/\?host=parent/.test(f.url()));
  const wrapper = () => page.frames().find((f) => f.url().includes('/ds/editor'))!;
  await expect.poll(() => !!editor(), { timeout: 30_000 }).toBe(true);
  return { page, errors, editor: editor()!, wrapper: wrapper() };
}
const phoneOf = (wrapper: Frame) => wrapper.evaluate(() => (window as any).__phone ?? null);

for (const [label, query] of [
  ['signed type:"mobile"', 'type=mobile'],
  ['unsigned type:"mobile" set by the page', 'utype=mobile'],
  ['no type', ''],
] as const) {
  test(`docx ${label}: no phone parameter, the desktop UI shows on a 412 px touch viewport`, async () => {
    const { page, errors, editor, wrapper } = await open(`doc=sample.docx&${query}`);
    expect(new URL(editor.url()).searchParams.get('phone')).toBe(null);
    // the editor reports the phone layout only when it turns on (wordcraft:phone); give it the time it took to turn on before 2026-11-30
    await page.waitForTimeout(5000);
    expect(await phoneOf(wrapper)).not.toBe(true);
    await page.screenshot({ path: `${process.env.SHOTS ?? 'test-results'}/mobile-embed-${query || 'auto'}.png` });
    expect(errors).toEqual([]);
    await page.evaluate(() => (window as any).__editor.close());
    await expect.poll(() => page.locator('body').getAttribute('data-state'), { timeout: 30_000 }).toBe('closed');
    await page.context().close();
  });
}

test('type:"mobile" changes no right: a view config stays view-only', async () => {
  const { page, editor } = await open('doc=sample.docx&mode=view&type=mobile');
  expect(new URL(editor.url()).searchParams.get('phone')).toBe(null);
  const before = (await state()).received.length;
  // a view session refuses saves on the server whatever the page does
  await editor.locator('canvas').first().tap({ position: { x: 200, y: 400 } });
  await page.keyboard.type('XYZ');
  await page.evaluate(() => (window as any).__editor.requestSave());
  await page.waitForTimeout(3000);
  expect((await state()).received.length).toBe(before);
  await page.context().close();
});

// Export PDF as the desktop layout's File > Export runs it: the command through the editor's own bridge (wordcraft:run), from the wrapper.
const exportPdf = (wrapper: Frame) => wrapper.evaluate(() => document.querySelector('iframe')!.contentWindow!.postMessage({ type: 'wordcraft:run', id: 'file.exportPdf' }, location.origin));

for (const [label, query, event] of [
  ['no event handler: a plain download of the link', '', null],
  ['onRequestSaveAs', '&saveas=1', 'onRequestSaveAs'],
  ['onDownloadAs', '&downloadas=1', 'onDownloadAs'],
] as const) {
  test(`docx export PDF, ${label}`, async () => {
    const { page, errors, wrapper } = await open(`doc=sample.docx${query}`);
    const before = (await state()).received.length;
    let pdf: Buffer;
    if (!event) {
      const dl = page.waitForEvent('download', { timeout: 60_000 });
      await exportPdf(wrapper);
      const d = await dl;
      expect(d.suggestedFilename()).toMatch(/\.pdf$/);
      expect(d.url()).toMatch(new RegExp('^' + DS.replace(/[.:/]/g, '\\$&') + '/ds/exports/'));
      pdf = require('node:fs').readFileSync(await d.path());
    } else {
      await exportPdf(wrapper);
      await expect.poll(() => page.evaluate(() => (window as any).__files.length), { timeout: 60_000 }).toBe(1);
      const f = (await page.evaluate(() => (window as any).__files[0])) as { event: string; fileType: string; title?: string; url: string };
      expect([f.event, f.fileType]).toEqual([event, 'pdf']);
      if (event === 'onRequestSaveAs') expect(f.title).toMatch(/\.pdf$/);
      // the link is what an app or a back end downloads (no Origin header): an attachment, no session token needed. The test's host names
      // exist only inside Chromium, so Node asks 127.0.0.1 with the same path and token.
      const r = await get(f.url);
      expect([r.status, r.headers['content-type'], /^attachment;/.test(String(r.headers['content-disposition']))]).toEqual([200, 'application/pdf', true]);
      pdf = r.body;
      // a script of the host page (another origin) cannot read it: the server refuses cross-origin requests
      expect(await page.evaluate((u) => fetch(u).then(() => 'read', () => 'refused'), f.url)).toBe('refused');
    }
    expect(pdf.subarray(0, 5).toString()).toBe('%PDF-');
    // an export is not a save: no callback, no error, the document state untouched
    await page.waitForTimeout(1500);
    expect((await state()).received.length).toBe(before);
    expect(await page.locator('body').getAttribute('data-state')).toBe('ready');
    expect(errors).toEqual([]);
    console.log(`MEASURED export ${label}: ${pdf.length} B PDF`);
    await page.context().close();
  });
}
