import { test, expect, chromium, type Browser, type BrowserContext, type Page } from '@playwright/test';
import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import * as crypto from 'node:crypto';
import { bolds, documentXml, zipEntry } from './docx-xml';
import * as fs from 'node:fs';
import * as http from 'node:http';
import * as net from 'node:net';
import * as os from 'node:os';
import * as path from 'node:path';

// The embed path across two sites (PLAN phase 5, WP5, S13, S14): the fake HR backend's host page on http://localhost:<p1> loads api.js
// from the document server at https://127.0.0.1:<p2> (real TLS, a throwaway CA pinned by public key) and frames its wrapper page,
// which frames the Docs editor. Two different site names, so third-party cookie and storage rules apply as in production.
// Run with: npm exec --prefix ci/web-smoke -- playwright test --config ci/web-smoke/playwright.docserver.config.ts
// Env: DS_BIN (hoshiya-serve), FAKE_HRM_BIN, DIST (trunk dists + shell/, default E:/office-target/p1/dist), OPENSSL.
//
// The server fetches version 1 itself from the fake backend's file route (WP4); the fake backend runs with its test-only
// /__test/ routes (FAKE_HRM_TEST_API=1), which show what it received and let a case break its callback verification.
const ROOT = path.resolve(__dirname, '../..');
const TARGET = process.env.OFFICE_TARGET ?? 'E:/office-target/p5/services';
const exe = (n: string) => path.join(TARGET, 'debug', n + (process.platform === 'win32' ? '.exe' : ''));
const DS_BIN = process.env.DS_BIN ?? exe('hoshiya-serve');
const HRM_BIN = process.env.FAKE_HRM_BIN ?? exe('fake-hrm');
const DIST = process.env.DIST ?? 'E:/office-target/p1/dist';
const OPENSSL = process.env.OPENSSL ?? 'openssl';
const DOCX = path.join(ROOT, 'domains/docs/crates/docs-translit/tests/fixtures/word/01-split-runs.docx');
const XLSX = path.join(ROOT, 'domains/sheets/tests/translit-fixtures/xlsx/01-styles.xlsx');   // files/2
const PPTX = path.join(ROOT, 'domains/slides/tests/translit-fixtures/pptx/01-shapes-notes.pptx');   // files/6
const PDF = path.join(ROOT, 'docs/phase4/wp23/fixtures/namuna-hisobot.pdf');   // files/7

const free = () => new Promise<number>((ok) => { const s = net.createServer().listen(0, '127.0.0.1', () => { const p = (s.address() as net.AddressInfo).port; s.close(() => ok(p)); }); });
let dir: string, ds: ChildProcess, hrm: ChildProcess, browser: Browser, dsLog = '', stray: http.Server, launchArgs: string[] = [];
let dsPort: number, hrmPort: number, strayPort: number, intPort: number;
let DS: string, HOST: string;
// WP9: synthetic `_hrm_*` documents (scripts/hrm-bookmarks), files/3.. on the fake backend
const BM_PY = path.join(ROOT, 'scripts/hrm-bookmarks/hrm_bookmarks.py');
const PYTHON = process.env.PYTHON ?? 'python';
const BM_DOCS = ['decree', 'letter', 'report'];
const PROTECTED = [path.join(ROOT, 'scripts/mobile/fixtures/protected.docx'), path.join(ROOT, 'scripts/mobile/fixtures/protected-tracked.docx')];   // files/8 and 9: a document with its own protection (Phase 7 F7b)
let bmDir: string;

const sessions = () => {
  const d = path.join(dir, 'data/sessions');
  return fs.existsSync(d) ? fs.readdirSync(d).map((s) => path.join(d, s)) : [];
};
const record = (s: string) => JSON.parse(fs.readFileSync(path.join(s, 'session.json'), 'utf8'));

// (Re)start the server on the same ports and data dir; `extra` lines go into [docserver] (e.g. diff_bin_dir) and are kept by later restarts.
let extraDs: string[] = [], baseToml = '', provLines: string[] = [], shellDir = '';
async function startDs(extra: string[] = extraDs) {
  extraDs = extra;
  // [docserver] keys must come before the [[docserver.providers]] table
  fs.writeFileSync(path.join(dir, 'api.toml'), baseToml.replace('[[docserver.providers]]', extra.join('\n') + '\n[[docserver.providers]]') + '\n' + provLines.join('\n'));
  const env = { ...process.env } as Record<string, string>;
  for (const t of ['DOCS', 'SHEETS', 'SLIDES', 'PDF']) env[`CONVERT_${t}_CLI`] = 'unused';
  ds = spawn(DS_BIN, ['--config', path.join(dir, 'api.toml'), '--dist', DIST, '--shell', shellDir, '--brand', path.join(ROOT, 'brand/brand.toml')], { env });
  await new Promise<void>((ok, bad) => {
    let out = '';
    ds.stdout!.on('data', (d) => { out += d; if (/listening on https:/.test(out)) ok(); });
    ds.stderr!.on('data', (d) => { out += d; dsLog += d; });
    ds.on('exit', (c) => bad(new Error(`server exited early (${c}): ${out}`)));
    setTimeout(() => bad(new Error('server did not start: ' + out)), 20000);
  });
}

test.beforeAll(async () => {
  dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ds-spec-'));
  // a copy of the shell plus the test-only Worker script of M11 (the dist itself is never touched)
  shellDir = path.join(dir, 'shell');
  fs.cpSync(path.join(DIST, 'shell'), shellDir, { recursive: true });
  fs.copyFileSync(path.join(ROOT, 'ci/plugins/webhost-test/evil-fetch.js'), path.join(shellDir, 'plugins/evil-fetch.js'));
  const ssl = (...a: string[]) => execFileSync(OPENSSL, a, { cwd: dir, stdio: 'pipe' });
  ssl('ecparam', '-name', 'prime256v1', '-genkey', '-noout', '-out', 'ca.key');
  ssl('req', '-x509', '-new', '-key', 'ca.key', '-sha256', '-days', '2', '-subj', '/CN=test-ca', '-out', 'ca.pem');
  ssl('ecparam', '-name', 'prime256v1', '-genkey', '-noout', '-out', 'leaf.key');
  ssl('pkcs8', '-topk8', '-nocrypt', '-in', 'leaf.key', '-out', 'server.key');
  ssl('req', '-new', '-key', 'leaf.key', '-subj', '/CN=localhost', '-out', 'leaf.csr');
  fs.writeFileSync(path.join(dir, 'ext.cnf'), 'subjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\n');
  ssl('x509', '-req', '-in', 'leaf.csr', '-CA', 'ca.pem', '-CAkey', 'ca.key', '-CAcreateserial', '-days', '2', '-sha256', '-extfile', 'ext.cnf', '-out', 'server.pem');
  const pin = crypto.createHash('sha256').update(new crypto.X509Certificate(fs.readFileSync(path.join(dir, 'server.pem'))).publicKey.export({ type: 'spki', format: 'der' })).digest('base64');
  [dsPort, hrmPort, strayPort, intPort] = [await free(), await free(), await free(), await free()];
  DS = `https://127.0.0.1:${dsPort}`;
  HOST = `http://localhost:${hrmPort}`;

  // the fake backend first: it generates the secret the provider entry of the server must hold
  bmDir = path.join(dir, 'bm');
  execFileSync(PYTHON, ['-I', BM_PY, '--gen', bmDir]);
  hrm = spawn(HRM_BIN, [DOCX, XLSX, ...BM_DOCS.map((n) => path.join(bmDir, n + '.docx')), PPTX, PDF, ...PROTECTED], { env: { ...process.env, FAKE_HRM_ADDR: `127.0.0.1:${hrmPort}`, FAKE_HRM_DOCSERVER: DS, FAKE_HRM_INTERNAL_BASE: `http://127.0.0.1:${intPort}`, FAKE_HRM_EXP: '1', FAKE_HRM_TEST_API: '1' } });
  const secret = await new Promise<string>((ok, bad) => {
    let err = '';
    hrm.stderr!.on('data', (d) => { err += d; const m = /\(secret ([0-9a-f]+),/.exec(err); if (m) ok(m[1]); });
    hrm.on('exit', (c) => bad(new Error(`fake-hrm exited (${c}): ${err}`)));
    setTimeout(() => bad(new Error('fake-hrm did not start')), 15000);
  });
  fs.writeFileSync(path.join(dir, 'server-secret'), crypto.randomBytes(48));
  fs.writeFileSync(path.join(dir, 'provider-secret'), secret);
  fs.writeFileSync(path.join(dir, 'converter-secret'), crypto.randomBytes(48));
  fs.writeFileSync(path.join(dir, 'audit-key'), crypto.randomBytes(48).toString('hex'));
  const f = (n: string) => path.join(dir, n).replace(/\\/g, '/');
  baseToml = [
    `listen = "127.0.0.1:${dsPort}"`, 'auth = "jwt"', `secret_file = "${f('converter-secret')}"`, `tls_cert = "${f('server.pem')}"`, `tls_key = "${f('server.key')}"`, `public_url = "${DS}"`,
    'trusted_proxies = []', `work_dir = "${f('work')}"`, `store_dir = "${f('store')}"`,
    '[docserver]', `server_secret_file = "${f('server-secret')}"`, `data_dir = "${f('data')}"`, `audit_key_file = "${f('audit-key')}"`, `internal_listen = "127.0.0.1:${intPort}"`, 'internal_allow = ["127.0.0.1"]',
    '[[docserver.providers]]', 'name = "fake"', 'issuer = "fake"', `secret_file = "${f('provider-secret')}"`,
    `fetch_allow = [{ url = "http://127.0.0.1:${hrmPort}", internal = true }]`,
    `callback_allow = [{ url = "http://127.0.0.1:${hrmPort}", internal = true }]`, `frame_origins = ["${HOST}"]`,
  ].join('\n');
  await startDs();

  // a page on a site that is NOT a frame origin of the provider, for the framing refusal (S13)
  stray = http.createServer((_, res) => res.writeHead(200, { 'content-type': 'text/html' }).end(`<!doctype html><iframe id="w" src="${DS}/ds/editor#o=${encodeURIComponent(`http://127.0.0.1:${strayPort}`)}"></iframe>`));
  await new Promise<void>((ok) => stray.listen(strayPort, '127.0.0.1', ok));

  launchArgs = [`--ignore-certificate-errors-spki-list=${pin}`, '--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist', '--enable-webgl'];
  browser = await chromium.launch({ args: launchArgs });
});
test.afterAll(async () => {
  await browser?.close();
  stray?.close();
  ds?.kill(); hrm?.kill();
  fs.rmSync(dir, { recursive: true, force: true });
});

test.beforeEach(() => { fs.rmSync(path.join(dir, 'data/sessions'), { recursive: true, force: true }); });

async function open(b: Browser = browser): Promise<{ ctx: BrowserContext; page: Page; problems: string[] }> {
  const ctx = await b.newContext({ viewport: { width: 1200, height: 800 } });
  const page = await ctx.newPage();
  const problems: string[] = [];
  page.on('pageerror', (e) => problems.push('pageerror: ' + e.message));
  page.on('console', (m) => { if (m.type() === 'error' || /Content Security Policy|Refused to/i.test(m.text())) problems.push(m.text()); });
  return { ctx, page, problems };
}
const state = (page: Page) => page.locator('body').getAttribute('data-state');
const hrmState = async () => (await fetch(`http://127.0.0.1:${hrmPort}/__test/state`)).json() as Promise<{ received: { status: number; id: number; sha256: string; bytes: number }[]; rejected: string[]; objects: Record<string, string> }>;
const sha = (f: string) => crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const log = (page: Page) => page.evaluate(() => (window as any).__hrmLog as any[]);

test('cross-site: api.js, session, the document is shown, save, close; no CSP violation', async () => {
  const { ctx, page, problems } = await open();
  const apiJs: { status: number; headers: Record<string, string> }[] = [];
  page.on('response', (r) => { if (r.url().endsWith('/web-apps/apps/api/documents/api.js')) apiJs.push({ status: r.status(), headers: r.headers() }); });
  const created: string[] = [];
  page.on('request', (r) => { if (r.url() === `${DS}/ds/session`) created.push(r.postData() ?? ''); });
  const t0 = Date.now();
  const nav = await page.goto(`${HOST}/host?kind=files&id=1`);
  // what the host page sends: the headers the real HRM page would have to be compatible with (COOP, COEP, CSP)
  const h = nav!.headers();
  console.log('host page headers:', JSON.stringify({ coop: h['cross-origin-opener-policy'] ?? null, coep: h['cross-origin-embedder-policy'] ?? null, csp: h['content-security-policy'] ?? null }));
  await expect.poll(() => state(page), { timeout: 90_000 }).toMatch(/ready|error/);
  expect(await state(page), await page.locator('#detail').textContent() ?? '').toBe('ready');
  const readyMs = Date.now() - t0;

  // the sites differ, the frames are nested host -> wrapper -> editor, and each is on the right origin
  expect(new URL(page.url()).hostname).not.toBe(new URL(DS).hostname);
  const wrapper = page.frames().find((f) => f.url().startsWith(`${DS}/ds/editor`))!;
  const editor = page.frames().find((f) => f.url().startsWith(`${DS}/docs/`))!;
  expect(wrapper && editor).toBeTruthy();
  expect(editor.parentFrame()).toBe(wrapper);
  expect(wrapper.parentFrame()).toBe(page.mainFrame());
  await expect(editor.locator('canvas')).toBeVisible();

  // api.js: a plain script, readable cross-origin by CORP only, cached only on 200, no CORS header
  expect(apiJs.map((a) => a.status)).toEqual([200]);
  const ah = apiJs[0].headers;
  expect(ah['cross-origin-resource-policy']).toBe('cross-origin');
  expect(ah['cache-control']).toBe('public, max-age=300');
  expect(ah['access-control-allow-origin']).toBeUndefined();

  // the session is the fake backend's document, and no token sits in any storage of either site
  const [sdir] = sessions();
  const rec = record(sdir);
  expect(rec.title).toBe('01-split-runs.docx');
  // version 1 is the server's own fetch from the backend's file route
  expect(rec.versions.length).toBe(1);
  expect(sha(path.join(sdir, 'v1.bin'))).toBe(sha(DOCX));
  const hrm0 = await hrmState();
  const object = 'files/1/01-split-runs.docx';

  // the first change of the session: the wrapper tells the server, the server sends callback status 1 (once)
  await editor.locator('canvas').first().click({ position: { x: 300, y: 200 } });
  await page.keyboard.type('x');
  await expect.poll(() => page.evaluate(() => (window as any).__dirty), { timeout: 15_000 }).toBe(true);
  await expect.poll(() => /callback status 1 to .*: ok/.test(dsLog), { timeout: 15_000 }).toBe(true);
  // (the editor frame shares the wrapper's origin and keeps its own settings in localStorage: only a token-shaped value would be wrong)
  const jwtLike = '^[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]*$';
  expect(await wrapper.evaluate((re) => [...Object.values(localStorage), ...Object.values(sessionStorage)].filter((v) => new RegExp(re).test(v) || /Bearer/.test(v)).length + document.cookie.length, jwtLike)).toBe(0);
  expect(await page.evaluate(() => localStorage.length + sessionStorage.length + document.cookie.length)).toBe(0);

  // save: the host asks, the editor hands the bytes over, the server stores version 2
  const l0 = (await log(page)).length;
  const tSave = Date.now();
  await page.evaluate(() => (window as any).__editor.requestSave());
  await expect.poll(() => state(page), { timeout: 30_000 }).toBe('saved');
  const saveMs = Date.now() - tSave;
  const after = record(sdir);
  expect(after.versions.map((v: any) => v.n)).toEqual([1, 2]);
  expect(fs.readFileSync(path.join(sdir, 'v2.bin')).subarray(0, 4).toString('latin1')).toBe('PK\x03\x04');
  expect((await log(page)).length).toBeGreaterThan(l0);
  // the backend really got it: a status 6 whose download from our internal file route succeeded, and its stored object changed
  const hrm1 = await hrmState();
  expect(hrm1.received.slice(hrm0.received.length).map((r) => r.status)).toEqual([6]);
  expect(hrm1.rejected).toEqual(hrm0.rejected);
  expect(hrm1.objects[object]).toBe(sha(path.join(sdir, 'v2.bin')));
  expect(hrm1.objects[object]).not.toBe(sha(DOCX));

  // close: the server answers 2 (a save happened since open)
  await page.evaluate(() => (window as any).__editor.close());
  await expect.poll(() => state(page)).toBe('closed');
  expect(await page.locator('#detail').textContent()).toBe('closed status 2');
  expect(record(sdir).closed.status).toBe(2);
  const hrm2 = await hrmState();
  expect(hrm2.received.slice(hrm0.received.length).map((r) => r.status)).toEqual([6, 2]);
  expect(hrm2.received.at(-1)!.sha256).toBe(sha(path.join(sdir, 'v2.bin')));
  expect(hrm2.rejected).toEqual(hrm0.rejected);

  // S16/S17: the audit log has the events of this run, and neither it nor the server's stderr holds a token, a secret, a session id
  // or a query string
  const audit = fs.readFileSync(path.join(dir, 'data/audit.jsonl'), 'utf8');
  const events = audit.trim().split(/\r?\n/).map((l) => JSON.parse(l).event);
  for (const e of ['session.create', 'document.fetch', 'callback', 'save', 'close']) expect(events).toContain(e);
  const secrets = ['provider-secret', 'server-secret', 'audit-key'].map((n) => fs.readFileSync(path.join(dir, n), 'latin1').trim());
  for (const [what, text] of [['audit log', audit], ['server stderr', dsLog]]) {
    for (const needle of [path.basename(sdir), ...secrets, 'Bearer', '?t=', '/ds/files']) expect(text, what).not.toContain(needle);
    expect(text, what).not.toMatch(/eyJ[A-Za-z0-9_-]{10,}/);
  }
  expect(audit).not.toContain('?');
  // the host's events stay on its page: the config the server got is the signed one, with the origin api.js saw
  expect(created.length).toBe(1);
  const sent = JSON.parse(created[0]);
  expect(sent.origin).toBe(HOST);
  expect(Object.keys(sent.config)).not.toContain('events');
  // unsupported methods of the ONLYOFFICE API fail loudly; destroyEditor puts the placeholder back (the session is already closed)
  expect(await page.evaluate(() => { try { (window as any).__editor.downloadAs(); return 'no error'; } catch (e) { return String(e); } })).toContain('not supported');
  await page.evaluate(() => (window as any).__editor.destroyEditor());
  await expect.poll(() => page.frames().length, { timeout: 5000 }).toBe(1);
  expect(await page.evaluate(() => document.getElementById('ph')!.tagName)).toBe('DIV');
  console.log(`MEASURED page load -> onDocumentReady ${readyMs} ms; requestSave -> onSaved ${saveMs} ms`);
  expect(problems).toEqual([]);
  await ctx.close();
});

test('S23: the host refuses the callback -> the page hears "not saved" and the document stays dirty', async () => {
  const { ctx, page } = await open();
  await page.goto(`${HOST}/host?kind=files&id=1`);
  await expect.poll(() => state(page), { timeout: 90_000 }).toBe('ready');
  const hrm0 = await hrmState();
  // the backend now verifies callbacks with another secret: it answers 401 {"error":1}
  await fetch(`http://127.0.0.1:${hrmPort}/__test/callback-secret`, { method: 'POST', body: 'not-the-provider-secret' });
  try {
    await page.evaluate(() => (window as any).__editor.requestSave());
    await expect.poll(() => state(page), { timeout: 30_000 }).toBe('warning');
    expect(await page.evaluate(() => (window as any).__warning)).toMatchObject({ warningCode: 1 });
    expect(await page.evaluate(() => (window as any).__dirty)).toBe(true);
    // no "saved" was ever shown, the server holds the version, and the backend accepted nothing
    expect((await log(page)).some((e) => e.state === 'saved')).toBe(false);
    const [sdir] = sessions();
    expect(record(sdir).versions.map((v: any) => v.n)).toEqual([1, 2]);
    const hrm1 = await hrmState();
    expect(hrm1.received.length).toBe(hrm0.received.length);
    // the refused save (6) and, since the failed save marks the document unsaved (`saved {ok:false}`), the first-change callback (1)
    expect(hrm1.rejected.length).toBe(hrm0.rejected.length + 2);
  } finally {
    await fetch(`http://127.0.0.1:${hrmPort}/__test/callback-secret`, { method: 'POST', body: '' });
  }
  await ctx.close();
});

test('S14: a foreign frame cannot feed the host page or the wrapper', async () => {
  const { ctx, page, problems } = await open();
  await page.goto(`${HOST}/host?kind=files&id=1`);
  await expect.poll(() => state(page), { timeout: 90_000 }).toBe('ready');
  const before = sessions().length;
  // a sibling frame of the host page (same origin as the host, so only the source window can tell it from the real one)
  await page.evaluate(() => new Promise<void>((ok) => {
    const f = document.createElement('iframe');
    f.srcdoc = '<script>' +
      'parent.postMessage({type:"docs:event",event:"onError",data:{errorCode:-1,errorDescription:"forged"}},"*");' +
      'parent.frames[0].postMessage({type:"docs:config",config:{token:"x"}},"*");' +
      'parent.frames[0].postMessage({type:"docs:close"},"*");' +
      'parent.postMessage({type:"docs:ready"},"*");<' + '/script>';
    f.onload = () => ok();
    document.body.appendChild(f);
  }));
  await page.waitForTimeout(1000);
  expect(await state(page)).toBe('ready'); // no forged onError
  expect(sessions().length).toBe(before);   // no second session from a forged config
  expect(record(sessions()[0]).closed).toBeNull(); // the forged close did nothing
  expect(problems).toEqual([]);
  await ctx.close();
});

test('S14: a foreign frame cannot drive the wrapper with editor bridge messages', async () => {
  const { ctx, page, problems } = await open();
  await page.goto(`${HOST}/host?kind=files&id=1`);
  await expect.poll(() => state(page), { timeout: 90_000 }).toBe('ready');
  const hrm0 = await hrmState();
  const versions = record(sessions()[0]).versions.length;
  // a sibling frame posts every bridge message type under every app prefix to the wrapper (the host page's first frame)
  await page.evaluate(() => new Promise<void>((ok) => {
    const f = document.createElement('iframe');
    f.srcdoc = '<script>' +
      'var w=parent.frames[0];["wordcraft","gridcraft","deckcraft","pdfcraft"].forEach(function(p){' +
      '["save","dirty","failed","ready","opened"].forEach(function(t){' +
      'w.postMessage({type:p+":"+t,dirty:true,error:"forged",bytes:new ArrayBuffer(8)},"*");});});<' + '/script>';
    f.onload = () => ok();
    document.body.appendChild(f);
  }));
  await page.waitForTimeout(1500);
  expect(await state(page)).toBe('ready');
  const rec = record(sessions()[0]);
  expect(rec.versions.length).toBe(versions);   // no save
  expect(rec.dirty_sent).toBeFalsy();           // no first-change callback
  const hrm1 = await hrmState();
  expect([hrm1.received.length, hrm1.rejected.length]).toEqual([hrm0.received.length, hrm0.rejected.length]);
  expect(problems).toEqual([]);
  await ctx.close();
});

test('S13: a page on a site that is not a frame origin cannot frame the wrapper or the editor', async () => {
  const { ctx, page } = await open();
  const refusals: string[] = [];
  page.on('console', (m) => { if (/frame-ancestors|Refused to frame/i.test(m.text())) refusals.push(m.text()); });
  await page.goto(`http://127.0.0.1:${strayPort}/`);
  await expect.poll(() => refusals.length, { timeout: 15_000 }).toBeGreaterThan(0);
  // nothing of ours rendered in the frame: it is an error page, and no session was opened for it
  const frame = page.frames().find((f) => f !== page.mainFrame())!;
  expect(frame.url()).not.toContain('/ds/editor');
  await ctx.close();
  // the editor route itself, framed from the unlisted site
  const b = await browser.newContext();
  const p = await b.newPage();
  const ref2: string[] = [];
  p.on('console', (m) => { if (/frame-ancestors|Refused to frame/i.test(m.text())) ref2.push(m.text()); });
  await p.goto(`http://127.0.0.1:${strayPort}/`);
  await p.evaluate((u) => { const f = document.createElement('iframe'); f.src = u; document.body.appendChild(f); }, `${DS}/docs/`);
  await expect.poll(() => ref2.length, { timeout: 15_000 }).toBeGreaterThan(0);
  await b.close();
});

test('a tampered config token ends in onError -20 and no editor', async () => {
  const { ctx, page } = await open();
  await page.goto(`${HOST}/host?kind=files&id=1&tamper=1`);
  await expect.poll(() => state(page), { timeout: 30_000 }).toBe('error');
  expect(await page.evaluate(() => (window as any).__error)).toMatchObject({ errorCode: -20 });
  expect(page.frames().some((f) => f.url().includes('/docs/'))).toBe(false);
  expect(sessions().length).toBe(0);
  await ctx.close();
});

// WP7: the view row. The host sends mode=view (no callbackUrl, edit:false); the wrapper opens the editor read-only, so typing is refused
// and neither a save nor an autosave nor a callback leaves the page. (The server refuses them too: auth.rs, 403.)
test('WP7 view session: read-only editor, typing refused, nothing is sent', async () => {
  const { ctx, page, problems } = await open();
  const posts: string[] = [];
  page.on('request', (r) => { if (r.method() === 'POST' && r.url().includes('/ds/session/')) posts.push(new URL(r.url()).pathname.split('/').pop()!); });
  await page.goto(`${HOST}/host?kind=files&id=1&mode=view`);
  await expect.poll(() => state(page), { timeout: 90_000 }).toBe('ready');
  const hrm0 = await hrmState();
  const editor = page.frames().find((f) => f.url().startsWith(`${DS}/docs/`))!;
  await editor.locator('canvas').first().click({ position: { x: 300, y: 200 } });
  await page.keyboard.type('xyz');
  await page.keyboard.press('Control+s');
  await page.evaluate(() => (window as any).__editor.requestSave());
  await page.waitForTimeout(2000);
  expect(await page.evaluate(() => (window as any).__dirty)).not.toBe(true);
  expect(posts.filter((p) => p !== 'close' && p !== 'renew')).toEqual([]);
  const [sdir] = sessions();
  const rec = record(sdir);
  expect([rec.mode, rec.perms.edit]).toEqual(['view', false]);
  expect(rec.versions.map((v: any) => v.n)).toEqual([1]);
  expect((await hrmState()).received.length).toBe(hrm0.received.length);
  expect(problems).toEqual([]);
  await ctx.close();
});

// R6 (docs/phase5/r6.md): xlsx, pptx and pdf edit like docx. The editor reports `opened` itself (the page reaches "ready"), an edit
// reaches the host, requestSave stores version 2 and the backend gets status 6 with exactly those bytes, close sends status 2;
// a view session of the same file stays read-only (the bridge takes the edit back and nothing is sent).
const R6: [string, number, string, string, (page: Page, editor: import('@playwright/test').Frame) => Promise<void>][] = [
  ['xlsx', 2, 'sheets', 'PK', async (page, editor) => {
    await editor.locator('canvas').first().click({ position: { x: 420, y: 420 } });
    await page.keyboard.type('zz');
    await page.keyboard.press('Enter');
  }],
  ['pptx', 6, 'slides', 'PK', async (page, editor) => {
    await editor.locator('canvas').first().click({ position: { x: 500, y: 350 } });
    await page.keyboard.press('Control+Shift+N'); // New Slide
  }],
  ['pdf', 7, 'pdf', '%PDF', async (page, editor) => {
    await editor.locator('canvas').first().click({ position: { x: 550, y: 400 } });
    await page.keyboard.press('Control+k'); // the command palette
    await page.waitForTimeout(500);
    await page.keyboard.type('Rotate pages clockwise');
    await page.waitForTimeout(300);
    await page.keyboard.press('Enter');
  }],
];
for (const [ext, id, route, magic, edit] of R6) {
  test(`R6 ${ext}: edit session, opened, edit, save (status 6, stored hash), close (status 2)`, async () => {
    const { ctx, page, problems } = await open();
    const t0 = Date.now();
    await page.goto(`${HOST}/host?kind=files&id=${id}`);
    await expect.poll(() => state(page), { timeout: 90_000 }).toMatch(/ready|error/);
    expect(await state(page), await page.locator('#detail').textContent() ?? '').toBe('ready');
    const readyMs = Date.now() - t0;
    const [sdir] = sessions();
    expect([record(sdir).mode, record(sdir).perms.edit]).toEqual(['edit', true]);
    const hrm0 = await hrmState();
    const editor = page.frames().find((f) => f.url().startsWith(`${DS}/${route}/`))!;
    expect(editor).toBeTruthy();
    await edit(page, editor);
    await expect.poll(() => page.evaluate(() => (window as any).__dirty), { timeout: 15_000 }).toBe(true);
    const tSave = Date.now();
    await page.evaluate(() => (window as any).__editor.requestSave());
    await expect.poll(() => state(page), { timeout: 30_000 }).toBe('saved');
    const saveMs = Date.now() - tSave;
    expect(record(sdir).versions.map((v: any) => v.n)).toEqual([1, 2]);
    const v2 = path.join(sdir, 'v2.bin');
    expect(fs.readFileSync(v2).subarray(0, magic.length).toString('latin1')).toBe(magic);
    const object = Object.keys((await hrmState()).objects).find((k) => k.startsWith(`files/${id}/`))!;
    const hrm1 = await hrmState();
    expect(hrm1.received.slice(hrm0.received.length).map((r) => r.status)).toEqual([6]);
    expect(hrm1.objects[object]).toBe(sha(v2));
    expect(await page.evaluate(() => (window as any).__dirty)).toBe(false); // the save was acknowledged
    await page.evaluate(() => (window as any).__editor.close());
    await expect.poll(() => state(page)).toBe('closed');
    expect(await page.locator('#detail').textContent()).toBe('closed status 2');
    const hrm2 = await hrmState();
    expect(hrm2.received.slice(hrm0.received.length).map((r) => r.status)).toEqual([6, 2]);
    expect(hrm2.received.at(-1)!.sha256).toBe(sha(v2));
    expect(hrm2.rejected).toEqual(hrm0.rejected);
    console.log(`MEASURED ${ext}: page load -> onDocumentReady ${readyMs} ms; requestSave -> onSaved ${saveMs} ms; v2 ${fs.statSync(v2).size} B`);
    expect(problems).toEqual([]);
    await ctx.close();
  });

  test(`R6 ${ext}: view session, read-only editor, the edit is taken back, nothing is sent`, async () => {
    const { ctx, page, problems } = await open();
    const posts: string[] = [];
    page.on('request', (r) => { if (r.method() === 'POST' && r.url().includes('/ds/session/')) posts.push(new URL(r.url()).pathname.split('/').pop()!); });
    await page.goto(`${HOST}/host?kind=files&id=${id}&mode=view`);
    await expect.poll(() => state(page), { timeout: 90_000 }).toBe('ready');
    const hrm0 = await hrmState();
    const editor = page.frames().find((f) => f.url().startsWith(`${DS}/${route}/`))!;
    await edit(page, editor);
    await page.keyboard.press('Control+s');
    await page.evaluate(() => (window as any).__editor.requestSave());
    await page.waitForTimeout(3000);
    expect(await page.evaluate(() => (window as any).__dirty)).not.toBe(true);
    expect(posts.filter((p) => p !== 'close' && p !== 'renew')).toEqual([]);
    const rec = record(sessions()[0]);
    expect([rec.mode, rec.perms.edit, rec.versions.length]).toEqual(['view', false, 1]);
    expect((await hrmState()).received.length).toBe(hrm0.received.length);
    expect(problems).toEqual([]);
    await ctx.close();
  });
}

// permissions.download / permissions.print = false in an EDIT session: the wrapper tells the editor (patch 0128), which withholds Save As,
// the exports and Print. Probed by key: F12 (Save As) is a download, which the wrapper would POST to /save; Ctrl+P opens the Print page.
// Like ONLYOFFICE, only the editor's own entries go: the browser's own print command cannot be blocked from a page.
for (const [label, query, blocked] of [['control (both true)', '', false], ['download:false print:false', '&download=0&print=0', true]] as const) {
  test(`WP18 edit session ${label}: ${blocked ? 'no Save As, export or Print' : 'Save As and Print are reachable'}`, async () => {
    const { ctx, page, problems } = await open();
    const posts: string[] = [];
    page.on('request', (r) => { if (r.method() === 'POST' && r.url().includes('/ds/session/')) posts.push(new URL(r.url()).pathname.split('/').pop()!); });
    await page.goto(`${HOST}/host?kind=files&id=1${query}`);
    await expect.poll(() => state(page), { timeout: 90_000 }).toBe('ready');
    const rec = record(sessions()[0]);
    expect([rec.mode, rec.perms.edit, rec.perms.download, rec.perms.print]).toEqual(['edit', true, !blocked, !blocked]);
    const luma = async () => {
      const b64 = (await page.locator('iframe').first().screenshot()).toString('base64');
      return page.evaluate(async (s) => {
        const img = new Image(); img.src = 'data:image/png;base64,' + s; await img.decode();
        const c = document.createElement('canvas'); c.width = img.width; c.height = img.height;
        const g = c.getContext('2d')!; g.drawImage(img, 0, 0);
        const d = g.getImageData(0, 0, c.width, c.height).data; let t = 0;
        for (let i = 0; i < d.length; i += 4) t += d[i] + d[i + 1] + d[i + 2];
        return t / (d.length / 4) / 3;
      }, b64);
    };
    const editor = page.frames().find((f) => f.url().startsWith(`${DS}/docs/`))!;
    await editor.locator('canvas').first().click({ position: { x: 300, y: 200 } });
    const before = await luma();
    await page.keyboard.press('Control+p');
    await page.waitForTimeout(2500);
    const shift = Math.abs((await luma()) - before);
    await page.keyboard.press('Escape');
    await page.waitForTimeout(500);
    await editor.locator('canvas').first().click({ position: { x: 300, y: 200 } });
    await page.keyboard.press('F12');
    await page.waitForTimeout(2500);
    const saves = posts.filter((p) => p === 'save').length;
    console.log(`WP18 ${label}: print page luma shift ${shift.toFixed(1)}, Save As posts ${saves}`);
    if (blocked) { expect(shift).toBeLessThan(1); expect(saves).toBe(0); } else { expect(shift).toBeGreaterThan(5); expect(saves).toBeGreaterThan(0); }
    expect(problems).toEqual([]);
    await ctx.close();
  });
}

// ---- the History panel of the wrapper (PLAN 6.4): the session token lives in the wrapper page only, so the panel is drawn there ----
const FAKE_DIFF = process.env.FAKE_DIFF_BIN ?? exe('fake_diff');
const wrapperOf = (page: Page) => page.frames().find((f) => f.url().startsWith(`${DS}/ds/editor`))!;
// open an edit session on the fake backend's document and save twice, so the history holds two edited versions besides the opening one
async function twoSaves(page: Page, query = '') {
  await page.goto(`${HOST}/host?kind=files&id=1${/lang=/.test(query) ? '' : '&lang=en'}${query}`);
  await expect.poll(() => state(page), { timeout: 90_000 }).toBe('ready');
  const [sdir] = sessions();
  const editor = page.frames().find((f) => f.url().startsWith(`${DS}/docs/`))!;
  for (const [i, ch] of ['x', 'y'].entries()) {
    await editor.locator('canvas').first().click({ position: { x: 300, y: 200 } });
    await page.keyboard.type(ch);
    await expect.poll(() => page.evaluate(() => (window as any).__dirty), { timeout: 15_000 }).toBe(true);
    await page.evaluate(() => (window as any).__editor.requestSave());
    await expect.poll(() => record(sdir).versions.length, { timeout: 30_000 }).toBe(i + 2);
  }
  return wrapperOf(page);
}

test('History panel: list after two saves, name, restore, download, Esc; compare says 501 without the tools, draws a diff with them', async () => {
  const { ctx, page, problems } = await open();
  const w = await twoSaves(page);
  const opener = w.getByRole('button', { name: 'History', exact: true });
  await expect(opener).toHaveAttribute('aria-expanded', 'false');
  await opener.click();
  const panel = w.locator('#hist-panel');
  await expect(panel).toBeVisible();
  await expect(opener).toHaveAttribute('aria-expanded', 'true');
  await expect(panel).toHaveAttribute('role', 'dialog');
  expect(await w.evaluate(() => document.activeElement?.id)).toBe('hist-h');
  const rows = panel.locator('#hist-vers > li');
  await expect.poll(() => rows.count()).toBeGreaterThanOrEqual(2);
  const n = await rows.count();
  await expect(rows.first()).toContainText(`Version ${n}`);
  await expect(rows.first()).toContainText(/latest/i);
  // every control of an edit + download session, each with the version in its label
  for (const b of ['Save a copy', 'Restore', 'Name']) await expect(rows.first().getByRole('button', { name: `${b}: Version ${n}` })).toBeVisible();

  // compare without the tool configured: the server's 501 text is shown, nothing is drawn
  await panel.getByRole('button', { name: 'Compare', exact: true }).click();
  await expect(panel.locator('#hist-msg')).toHaveText('The compare tool is not installed on this server.');
  await expect(panel.locator('#hist-msg')).toHaveAttribute('role', 'alert');
  await expect(panel.locator('#hist-cmp-sec')).toBeHidden();
  // the same version on both sides is refused before any request
  await w.selectOption('#hist-cmp-a', String(n));
  await panel.getByRole('button', { name: 'Compare', exact: true }).click();
  await expect(panel.locator('#hist-msg')).toContainText('different');

  // name: a dialog, then the tag shows in the row
  await rows.first().getByRole('button', { name: `Name: Version ${n}` }).click();
  await w.locator('#hist-name input').fill('Reviewed');
  await w.locator('#hist-name').getByRole('button', { name: 'Save', exact: true }).click();
  await expect(rows.first().locator('.tag.name')).toHaveText('Reviewed');

  // download: the bytes of that version, named after the document
  const dl = page.waitForEvent('download');
  await rows.last().getByRole('button', { name: /^Save a copy/ }).click();
  const got = await dl;
  expect(got.suggestedFilename()).toBe('01-split-runs-v1.docx');
  expect(fs.readFileSync((await got.path())!).subarray(0, 2).toString('latin1')).toBe('PK');

  // restore: confirmation first (cancel changes nothing), then a new version on top
  await rows.last().getByRole('button', { name: /^Restore/ }).click();
  await w.locator('#hist-restore').getByRole('button', { name: 'Cancel' }).click();
  await expect(rows).toHaveCount(n);
  // ... and the editor is reloaded with the restored version (else its next save would overwrite it)
  let docLoads = 0;
  page.on('request', (r) => { if (/\/ds\/session\/[^/]+\/document$/.test(new URL(r.url()).pathname)) docLoads++; });
  await rows.last().getByRole('button', { name: /^Restore/ }).click();
  await w.locator('#hist-restore').getByRole('button', { name: 'Restore', exact: true }).click();
  await expect(panel.locator('#hist-msg')).toContainText('restored as new version');
  await expect.poll(() => rows.count()).toBeGreaterThan(n);
  expect(docLoads).toBe(1);

  // Esc closes the panel and puts the focus back on the button that opened it
  await w.locator('#hist-vers button').first().focus();
  await page.keyboard.press('Escape');
  await expect(panel).toHaveCount(0);
  await expect(opener).toHaveAttribute('aria-expanded', 'false');
  expect(await w.evaluate(() => [document.activeElement?.id, document.activeElement?.getAttribute('aria-label')])).toEqual(['hist-open', 'History']);
  await ctx.close();

  // the tools configured: a fresh session on a restarted server draws the diff
  const bin = path.join(dir, 'bin');
  fs.mkdirSync(bin, { recursive: true });
  fs.copyFileSync(FAKE_DIFF, path.join(bin, 'docs-diff' + (process.platform === 'win32' ? '.exe' : '')));
  ds.kill(); await new Promise((ok) => ds.once('exit', ok));
  fs.rmSync(path.join(dir, 'data/sessions'), { recursive: true, force: true });   // so sessions()[0] is the new one
  await startDs([`diff_bin_dir = "${bin.replace(/\\/g, '/')}"`]);
  const again = await open();
  const w2 = await twoSaves(again.page);
  await w2.getByRole('button', { name: 'History', exact: true }).click();
  await expect.poll(() => w2.locator('#hist-vers > li').count()).toBeGreaterThanOrEqual(2);
  await w2.getByRole('button', { name: 'Compare', exact: true }).click();
  const items = w2.locator('#hist-cmp > li');
  await expect(items).toHaveCount(1);
  await expect(items.first()).toContainText('fake-diff change');
  await expect(items.first()).toContainText('Added');
  expect(await w2.evaluate(() => document.activeElement?.id)).toBe('h-cmp');
  await w2.getByRole('button', { name: 'Close the comparison' }).click();
  await expect(w2.locator('#hist-cmp-sec')).toBeHidden();
  // the only console noise: the browser's line for the 501 answered on purpose above
  expect(problems.filter((p) => !/status of 501/.test(p))).toEqual([]);
  expect(again.problems).toEqual([]);
  await again.ctx.close();
});

test('History panel: download:false shows no download or compare controls; a view session shows no History button', async () => {
  const a = await open();
  const w = await twoSaves(a.page, '&download=0');
  await w.getByRole('button', { name: 'History', exact: true }).click();
  const rows = w.locator('#hist-vers > li');
  await expect.poll(() => rows.count()).toBeGreaterThanOrEqual(2);
  await expect(rows.first().getByRole('button', { name: /^Restore/ })).toBeVisible();
  await expect(rows.first().getByRole('button', { name: /^Name/ })).toBeVisible();
  await expect(w.getByRole('button', { name: /^Save a copy/ })).toHaveCount(0);
  await expect(w.getByRole('button', { name: 'Compare', exact: true })).toHaveCount(0);
  await expect(w.locator('#hist-cmp-bar')).toHaveCount(0);
  expect(a.problems).toEqual([]);
  await a.ctx.close();

  // a view session (edit:false): no History at all unless the provider has `view_history = true` (gate review L4; the server refuses
  // the routes too: tests/history.rs `a_view_session_sees_no_history_unless_the_provider_allows_it`)
  const b = await open();
  await b.page.goto(`${HOST}/host?kind=files&id=1&mode=view&lang=en`);
  await expect.poll(() => state(b.page), { timeout: 90_000 }).toBe('ready');
  const wv = wrapperOf(b.page);
  await expect(wv.locator('#hist-open')).toHaveCount(0);
  expect(b.problems).toEqual([]);
  await b.ctx.close();
});

// ---- screenshots of the History panel for the visual review; only when DS_SHOTS=<dir> is set (CI writes nothing) ----
// 1366x768 and 360x740, light and dark, uz-Latn and ru: the panel, the Name and Restore dialogs, the 501 message, a compare result.
const SHOTS = process.env.DS_SHOTS;
test('History panel: screenshots (DS_SHOTS)', async () => {
  test.skip(!SHOTS, 'set DS_SHOTS=<dir> to capture');
  fs.mkdirSync(SHOTS!, { recursive: true });
  const views = [['1366', { width: 1366, height: 768 }], ['360', { width: 360, height: 740 }]] as const;
  const schemes = ['light', 'dark'] as const;
  // the loop body runs the shots for every viewport and scheme on one open session
  async function round(lang: string, withTools: boolean) {
    fs.rmSync(path.join(dir, 'data/sessions'), { recursive: true, force: true });   // so sessions()[0] is this one
    const { ctx, page } = await open();
    const w = await twoSaves(page, `&lang=${lang}`);
    await w.locator('button[aria-controls=hist-panel]').click();
    const rows = w.locator('#hist-vers > li');
    await expect.poll(() => rows.count()).toBeGreaterThanOrEqual(3);
    await rows.nth(1).getByRole('button').nth(2).click();   // Name
    await w.locator('#hist-name input').fill('Reviewed by the head of department');
    await w.locator('#hist-name button[value=ok]').click();
    await expect(rows.nth(1).locator('.tag.name')).toBeVisible();
    const snap = async (what: string) => {
      for (const [vn, vp] of views) for (const sc of schemes) {
        await page.setViewportSize(vp); await page.emulateMedia({ colorScheme: sc });
        if (what === 'compare') await w.locator('#h-cmp').scrollIntoViewIfNeeded();
        await page.waitForTimeout(250);
        await page.screenshot({ path: path.join(SHOTS!, `${what}-${lang}-${vn}-${sc}.png`) });
      }
    };
    if (!withTools) {
      await snap('panel');
      await rows.first().getByRole('button').nth(2).click();   // Name dialog
      await snap('name'); await w.locator('#hist-name button[value=""]').click();
      await rows.last().getByRole('button').nth(1).click();    // Restore dialog
      await snap('restore'); await w.locator('#hist-restore button[value=""]').click();
      await w.locator('#hist-cmp-go').click();
      await expect(w.locator('#hist-msg')).toHaveAttribute('role', 'alert');
      await snap('501');
    } else {
      await w.locator('#hist-cmp-go').click();
      await expect(w.locator('#hist-cmp > li').first()).toBeVisible();
      await snap('compare');
    }
    await ctx.close();
  }
  for (const lang of ['uz-Latn', 'ru']) await round(lang, false);
  const bin = path.join(dir, 'bin');
  fs.mkdirSync(bin, { recursive: true });
  fs.copyFileSync(FAKE_DIFF, path.join(bin, 'docs-diff' + (process.platform === 'win32' ? '.exe' : '')));
  ds.kill(); await new Promise((ok) => ds.once('exit', ok));
  fs.rmSync(path.join(dir, 'data/sessions'), { recursive: true, force: true });
  await startDs([`diff_bin_dir = "${bin.replace(/\\/g, '/')}"`]);
  for (const lang of ['uz-Latn', 'ru']) await round(lang, true);
});

// ---- the panel follows the HOST app's look (owner, 2026-10-29): data-app + data-theme on the wrapper, tokens from history.css ----
// Expected values are upstream's own theme tokens (wordcraft/gridcraft theme.rs); DS_SHOTS=<dir> also saves the screenshots.
const LOOK = {
  docs: { id: 1, light: { accent: [59, 91, 219], bg: 'rgb(250, 250, 250)' }, dark: { accent: [122, 147, 240], bg: 'rgb(38, 38, 38)' }, radius: '4px' },
  sheets: { id: 2, light: { accent: [16, 124, 65], bg: 'rgb(255, 255, 255)' }, dark: { accent: [92, 197, 135], bg: 'rgb(51, 51, 51)' }, radius: '4px' },
} as const;
test('History panel takes the host app look and the theme (data-app, data-theme, ?theme=, uiTheme)', async () => {
  // the page alone: ?theme= wins over the OS, no param follows the OS
  const solo = await open();
  await solo.page.emulateMedia({ colorScheme: 'dark' });
  await solo.page.goto(`${DS}/ds/editor?theme=light`);
  expect(await solo.page.evaluate(() => document.documentElement.dataset.theme)).toBe('light');
  await solo.page.goto(`${DS}/ds/editor`);
  expect(await solo.page.evaluate(() => document.documentElement.dataset.theme)).toBe('dark');
  await solo.ctx.close();
  // in a session the host's editorConfig.customization.uiTheme wins over the OS (fake HRM: ?theme=dark -> theme-dark, else
  // theme-classic-light), and the wrapper hands it to the editor as ?theme=
  for (const [app, L] of Object.entries(LOOK)) for (const scheme of ['light', 'dark'] as const) {
    const { ctx, page, problems } = await open();
    await page.setViewportSize({ width: 1366, height: 768 });
    await page.emulateMedia({ colorScheme: scheme === 'dark' ? 'light' : 'dark' });
    await page.goto(`${HOST}/host?kind=files&id=${L.id}&lang=en&theme=${scheme}`);
    // the Sheets editor never sent its ready message on the p5 dist here (not a bridge for it yet, PLAN R6): the panel is the wrapper's, so it opens anyway
    if (app === 'docs') await expect.poll(() => state(page), { timeout: 90_000 }).toBe('ready');
    else await expect.poll(() => page.frames().some((f) => f.url().startsWith(`${DS}/ds/editor`)), { timeout: 30_000 }).toBe(true);
    const w = wrapperOf(page);
    await expect(w.getByRole('button', { name: 'History', exact: true })).toBeVisible({ timeout: 60_000 });
    expect(await w.locator('iframe').first().getAttribute('src')).toMatch(new RegExp(`[?&]theme=${scheme}(&|$)`));
    await w.getByRole('button', { name: 'History', exact: true }).click();
    const panel = w.locator('#hist-panel');
    await expect(panel).toBeVisible();
    // Sheets has a row only once its editor has fetched the file, which may take a while: not needed for the look
    await expect(panel.locator('#hist-vers > li').first()).toBeVisible({ timeout: 60_000 }).catch((e) => { if (app === 'docs') throw e; });
    expect(await w.evaluate(() => document.documentElement.dataset.theme)).toBe(scheme);
    expect(await w.evaluate(() => document.documentElement.dataset.app)).toBe(app);
    const got = await w.evaluate(() => {
      const cs = (e: Element) => getComputedStyle(e);
      const p = document.getElementById('hist-panel')!;
      return { bg: cs(p).backgroundColor, accent: cs(p.querySelector('.btn')!).borderTopColor, radius: cs(p.querySelector('.btn')!).borderTopLeftRadius, font: cs(p).fontSize, root: cs(document.documentElement).fontSize };
    });
    expect(got.bg).toBe(L[scheme].bg);
    expect(got.accent).toBe(`rgb(${L[scheme].accent.join(', ')})`);
    expect(got.radius).toBe(L.radius);
    expect(got).toMatchObject({ root: '12.5px', font: '12.5px' });
    if (process.env.DS_SHOTS) {
      fs.mkdirSync(process.env.DS_SHOTS, { recursive: true });
      await page.waitForTimeout(250);
      await page.screenshot({ path: path.join(process.env.DS_SHOTS, `panel-${app}-${scheme}.png`) });
    }
    expect(problems).toEqual([]);
    await ctx.close();
  }
});

// ---- WP9: the `_hrm_*` bookmarks through the embedded Docs editor (F15, R4). The checker is the CLI half's (hrm_bookmarks.py --check) ----
// B1: type at the end of the document (outside every bookmark), save; T1: run Latin -> Cyrillic through the command search (Alt+Q), save.
for (const [i, name] of BM_DOCS.entries()) {
  for (const [key, label] of [['B1', 'edit and save'], ['T1', 'Latin to Cyrillic and save']] as const) {
    test(`WP9 ${name}: _hrm_* bookmarks survive ${label} in the embed`, async () => {
      const { ctx, page, problems } = await open();
      await page.goto(`${HOST}/host?kind=files&id=${i + 3}`);
      await expect.poll(() => state(page), { timeout: 90_000 }).toBe('ready');
      const [sdir] = sessions();
      const editor = page.frames().find((f) => f.url().startsWith(`${DS}/docs/`))!;
      await editor.locator('canvas').first().click({ position: { x: 300, y: 200 } });
      if (key === 'B1') {
        await page.keyboard.press('Control+End');
        await page.keyboard.type(' Qoshimcha matn.');
      } else {
        await page.keyboard.press('Alt+q');
        await page.keyboard.type('tools.translitCyrl');
        await page.keyboard.press('Enter');
      }
      await expect.poll(() => page.evaluate(() => (window as any).__dirty), { timeout: 15_000 }).toBe(true);
      await page.evaluate(() => (window as any).__editor.requestSave());
      await expect.poll(() => state(page), { timeout: 30_000 }).toBe('saved');
      // what the fake backend stored is the server's version 2, byte for byte
      const object = `files/${i + 3}/${name}.docx`;
      expect((await hrmState()).objects[object]).toBe(sha(path.join(sdir, 'v2.bin')));
      const out = execFileSync(PYTHON, ['-I', BM_PY, '--check', path.join(bmDir, name + '.docx'), path.join(sdir, 'v2.bin'), key], { encoding: 'utf8' });
      console.log(`WP9 ${name} ${key}:
${out}`);
      expect(out).toContain('all bookmarks survived');
      expect(problems).toEqual([]);
      await ctx.close();
    });
  }
}

// ---- Phase 6 WP11: the command palette in the wrapper page (docs/phase6/a11y-palette.md) ----
test('command palette in the wrapper: Tab reaches the button, F1 opens it, Bold runs on the selection, F6 leaves the editor', async () => {
  const { ctx, page, problems } = await open();
  await page.goto(`${HOST}/host?kind=files&id=1&lang=en`);
  await expect.poll(() => state(page), { timeout: 90_000 }).toBe('ready');
  const [sdir] = sessions();
  const wrapper = wrapperOf(page);
  const editor = page.frames().find((f) => f.url().startsWith(`${DS}/docs/`))!;
  await expect(editor.locator('canvas')).toBeVisible();
  // the Commands button is the first stop of the wrapper; it shows while focused
  const button = wrapper.getByRole('button', { name: 'Commands' });
  await button.focus();
  await expect(button).toBeFocused();
  expect((await button.boundingBox())!.width).toBeGreaterThan(20);
  await editor.locator('canvas').first().click({ position: { x: 300, y: 300 } });
  await page.keyboard.press('Control+a');
  await page.keyboard.press('F1');
  const dlg = wrapper.getByRole('dialog', { name: 'Command palette' });
  await expect(dlg).toBeVisible();
  const box = dlg.getByRole('combobox', { name: 'Search commands' });
  await expect(box).toBeFocused();
  await expect(dlg.getByRole('option').first()).toBeVisible({ timeout: 30_000 });
  await box.fill('bold');
  const snap = await dlg.ariaSnapshot();
  expect(snap).toMatch(/- option "Bold/);
  await box.press('Enter');
  await expect(dlg).toBeHidden();
  await page.evaluate(() => (window as any).__editor.requestSave());
  await expect.poll(() => record(sdir).versions.length, { timeout: 30_000 }).toBe(2);
  expect(bolds(documentXml(fs.readFileSync(path.join(sdir, 'v2.bin'))))).not.toBe(bolds(documentXml(fs.readFileSync(DOCX)))); // Bold toggled the selection (the fixture is mostly bold, so the count drops)
  // Esc closes and F6 leaves the editor for the wrapper's Commands button
  await page.keyboard.press('F1');
  await expect(dlg).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(dlg).toBeHidden();
  // the dialog's `close` event (a later task) hands focus back to the editor frame; F6 sent before that lands in the wrapper and does nothing (a load-dependent race)
  await expect.poll(() => editor.evaluate(() => document.hasFocus())).toBe(true);
  await page.keyboard.press('F6');
  await expect(button).toBeFocused();
  expect(problems).toEqual([]);
  await ctx.close();
});

// Phase 7 WP10 wrapper column: the page-side rows of docs/phase7/malicious.md (M1 to M7, M9, M11, M5, R1) run inside the document server's wrapper page,
// with the real Docs editor in the frame and the fixture plugin (ci/plugins/webhost-test) listed by the provider entry. The commands go through the
// editor (`wordcraft:run`), as in bridge-plugins.spec.ts; the server's audit log must get the `plugin.network` lines for the network rows.
test('plugins in the wrapper: M1-M7, M9, M11, R1 are blocked inside the wrapper; the audit log gets the network lines', async () => {
  const FIX = path.join(ROOT, 'ci/plugins/webhost-test');
  const CMDS = ['hello', 'net', 'spin', 'grow', 'xss', 'edit', 'deny', 'many'];
  const manifest = (id: string, net: string[]) => `id = "${id}"\nversion = "1.0.0"\napi = 1\napps = ["docs"]\npublisher = "Test publisher"\nname.en = "Plugin ${id}"\n\n[permissions]\ndocument = "write"\nnetwork = ${JSON.stringify(net)}\nmemory_mb = 2\n\n`
    + CMDS.map((c) => `[[command]]\nid = "${c}"\nlabel.en = "Cmd ${c}"\nreads = ["none"]\nparams = {}\n\n`).join('') + '[[panel]]\nid = "p"\ntitle.en = "Panel"\n';
  const ORG = 'https://example.org';
  const plugs = [['wrp-test', 'plugin.wasm', [ORG], []], ['wrp-open', 'plugin.wasm', [ORG], [ORG]], ['wrp-nonet', 'plugin.wasm', [], []],
    ['wrp-imp', 'bad-import.wasm', [], []], ['wrp-exp', 'bad-export.wasm', [], []]] as const;
  const pdir = path.join(dir, 'plugins');
  // a server takes signed packages only (O4): each fixture is signed here with the published TEST key (ci/plugins/signing), by Node's
  // own Ed25519, so the server's verifier (ring) also checks a signature it did not make
  const sha = (b: Buffer | string) => crypto.createHash('sha256').update(b).digest('hex');
  const SIGN = path.join(ROOT, 'ci/plugins/signing');
  const seed = Buffer.from(fs.readFileSync(path.join(SIGN, 'test-a.seed'), 'utf8').trim(), 'hex');
  const pkcs8 = crypto.createPrivateKey({ key: Buffer.concat([Buffer.from('302e020100300506032b657004220420', 'hex'), seed]), format: 'der', type: 'pkcs8' });
  const pub = fs.readFileSync(path.join(SIGN, 'test-a.pub'), 'utf8').trim();
  const entries = plugs.map(([id, wasm, net, grant]) => {
    const d = path.join(pdir, id, '1.0.0'); fs.mkdirSync(d, { recursive: true });
    const w = fs.readFileSync(path.join(FIX, wasm)), toml = manifest(id, [...net]);
    fs.writeFileSync(path.join(d, 'plugin.toml'), toml); fs.writeFileSync(path.join(d, 'plugin.wasm'), w);
    const msg = `plugin-package-signature-v1\nplugin.toml ${sha(toml)}\nplugin.wasm ${sha(w)}\n`;
    fs.writeFileSync(path.join(d, 'SIGNATURE'), `ed25519 ${pub} ${crypto.sign(null, Buffer.from(msg), pkcs8).toString('hex')}\n`);
    return `{ id = "${id}", version = "1.0.0", sha256 = "${sha(w)}", grant = ${JSON.stringify([...grant])} }`;
  });
  ds.kill(); await new Promise((ok) => ds.once('exit', ok));
  provLines = [`plugins = [${entries.join(', ')}]`];
  await startDs(['[docserver.plugins]', `dir = "${pdir.replace(/\\/g, '/')}"`, `trusted_keys = ["${pub}"]`]);
  try {
    const { ctx, page } = await open();
    await page.goto(`${HOST}/host?kind=files&id=1&lang=en`);
    await expect.poll(() => state(page), { timeout: 90_000 }).toBe('ready');
    const w = wrapperOf(page);
    const editor = page.frames().find((f) => f.url().startsWith(`${DS}/docs/`))!;
    await expect(editor.locator('canvas')).toBeVisible();
    const say = () => w.evaluate(() => document.querySelector('body > p')!.textContent ?? '');
    const send = (id: string, cmd: string) => w.evaluate(([i, c]) => document.querySelector('iframe')!.contentWindow!.postMessage({ type: 'wordcraft:run', id: `plugin.${i}.${c}` }, location.origin), [id, cmd]);
    // a command sent while the editor still holds the previous invocation's lock is refused ("protected (read only)") without effect: send it again
    const run = async (id: string, cmd: string) => {
      for (let i = 0; i < 25; i++) {
        await w.evaluate(() => { document.querySelector('body > p')!.textContent = ''; });
        await send(id, cmd); await page.waitForTimeout(1200);
        if (!/read only/.test(await say())) return;
      }
    };
    const aud = () => w.evaluate(() => (window as any).PluginHost.last.audit as { plugin: string; kind: string; origin?: string; error?: string }[]);
    const serverAudit = () => (fs.existsSync(path.join(dir, 'data/audit.jsonl')) ? fs.readFileSync(path.join(dir, 'data/audit.jsonl'), 'utf8') : '').split('\n').filter((l) => l.includes('"plugin.network"')).map((l) => JSON.parse(l));
    // the host lists the five plugins; the editor takes commands once the first one has run (the register message has crossed)
    await expect.poll(() => w.evaluate(() => (window as any).PluginHost?.last?.plugins.map((p: any) => p.d.id).sort()), { timeout: 30_000 }).toEqual(plugs.map((p) => p[0]).sort());   // host.js is fetched when the session answer lists plugins
    await expect.poll(async () => { await run('wrp-test', 'hello'); await page.waitForTimeout(700); return (await say()).includes('hello done'); }, { timeout: 90_000 }).toBe(true);
    await expect(w.getByRole('region', { name: 'Plugin wrp-test: Panel' })).toBeVisible();
    const from = async (id: string, cmd: string, until: () => Promise<boolean>) => {
      const n = (await aud()).length; await run(id, cmd);
      await expect.poll(until, { timeout: 30_000, message: `${id}.${cmd}` }).toBe(true).catch(async (e) => { throw new Error(`${e.message} status=${await say()} audit=${JSON.stringify((await aud()).slice(n))}`); });
      return (await aud()).slice(n);
    };
    const saysAfter = (re: RegExp) => async () => re.test(await say());
    // M1 / M2: the load is refused in the Worker
    const m1 = await from('wrp-imp', 'hello', saysAfter(/imports not allowed: wasi_snapshot_preview1/));
    expect(m1.map((a) => a.kind)).toEqual(['failed']);
    const m2 = await from('wrp-exp', 'hello', saysAfter(/exports a memory|defines its own memory/));
    expect(m2.map((a) => a.kind)).toEqual(['failed']);
    // M3: no network in the manifest -> the invocation ends, nothing is fetched; M4: listed, but the admin granted nothing -> denied
    const m3 = await from('wrp-nonet', 'net', saysAfter(/network not permitted/));
    expect(m3).toEqual([{ plugin: 'wrp-nonet', kind: 'network.refused', origin: ORG }]);
    const n4 = (await aud()).length;
    await run('wrp-test', 'net');
    await expect.poll(async () => (await aud()).length, { timeout: 30_000 }).toBeGreaterThan(n4);
    expect((await aud()).slice(n4).map((a) => a.kind)).toEqual(['network.denied']);
    // listed and granted: the host lets it through and the wrapper's CSP (connect-src) stops the request itself
    const n5 = (await aud()).length;
    await run('wrp-open', 'net');
    await expect.poll(async () => (await aud()).length, { timeout: 30_000 }).toBeGreaterThan(n5);
    expect((await aud()).slice(n5).map((a) => a.kind)).toEqual(['network']);
    await expect.poll(() => w.evaluate(() => (window as any).PluginHost.last.logs.some((l: any) => l.text.includes('"results":[{"error":"the request failed"}]')))).toBe(true);
    // M5 and R1: the editor-side commands end the invocation with the document as it was
    for (const [cmd, why] of [['deny', 'refused'], ['many', 'bad next']] as const) {
      await from('wrp-test', cmd, async () => { const s = await say(); return s.includes('could not finish') && s.includes(why); });
    }
    // M9: markup in the panel is text, the 10,000-character text is cut
    await run('wrp-test', 'xss');
    const panel = w.getByRole('region', { name: 'Plugin wrp-test: Panel' });
    await expect(panel.locator('h3')).toHaveText('<img src=x onerror=window.__xss=1>');
    expect(await panel.locator('img, script, b').count()).toBe(0);
    expect((await panel.locator('.plg-text').textContent())!.length).toBe(1024);
    expect(await w.evaluate(() => (window as any).__xss)).toBeUndefined();
    // M7: memory growth stops at memory_mb
    await run('wrp-test', 'grow');
    await expect.poll(() => w.evaluate(() => (window as any).PluginHost.last.mem['wrp-test'])).toBe(2 * 1024 * 1024);
    // M6: an infinite loop is stopped at the time budget and the wrapper keeps its timers
    await w.evaluate(() => { (window as any).__tick = 0; setInterval(() => (window as any).__tick++, 100); });
    await page.waitForTimeout(1000);   // the editor is still finishing the previous invocation (a spin sent into it is dropped)
    const t0 = Date.now(); const k0 = (await aud()).length;
    await run('wrp-test', 'spin');
    await expect.poll(async () => (await aud()).slice(k0).some((a) => a.kind === 'stopped'), { timeout: 30_000, message: 'M6 spin' }).toBe(true).catch(async (e) => { throw new Error(`${e.message} status=${await say()} audit=${JSON.stringify((await aud()).slice(k0))}`); });
    const took = Date.now() - t0, ticks = await w.evaluate(() => (window as any).__tick as number);
    expect(ticks).toBeGreaterThan((took / 100) * 0.6);
    // M11: the Worker CSP header, and a Worker script that calls fetch or importScripts itself is blocked
    expect(await w.evaluate(async () => (await fetch('/shell/plugins/worker.js')).headers.get('content-security-policy'))).toBe("default-src 'none'; script-src 'wasm-unsafe-eval'");
    const ev = await w.evaluate(() => new Promise<Record<string, string>>((ok) => { const x = new Worker('/shell/plugins/evil-fetch.js'); x.onmessage = (e) => ok(e.data); x.postMessage(1); }));
    expect([ev.same, ev.other, ev.imp].every((v) => /^blocked/.test(v)), JSON.stringify(ev)).toBe(true);
    // nothing above changed the document's text, and the server's audit log has the page's network lines (a claim of the client, marked as such)
    // (the document went dirty on the host page during these runs: the editor marks any plugin run as a change, so compare the text itself, saved)
    await page.evaluate(() => (window as any).__editor.requestSave());
    await expect.poll(() => state(page), { timeout: 30_000 }).toBe('saved');
    const [sdir] = sessions();
    const text = (b: Buffer) => [...documentXml(b).matchAll(/<w:t[^>]*>([^<]*)<\/w:t>/g)].map((m) => m[1]).join('');   // run boundaries differ after the editor's own save
    expect(text(fs.readFileSync(path.join(sdir, 'v2.bin')))).toBe(text(fs.readFileSync(path.join(sdir, 'v1.bin'))));
    await expect.poll(() => serverAudit().map((l) => `${l.plugin}/${l.outcome}`).sort(), { timeout: 15_000 }).toEqual(['wrp-nonet/network.refused', 'wrp-open/network', 'wrp-test/network.denied']);
    expect(serverAudit().every((l) => l.source === 'client' && l.origin === ORG)).toBe(true);
    await ctx.close();
  } finally {
    ds.kill(); await new Promise((ok) => ds.once('exit', ok));
    provLines = [];
    await startDs([]);
  }
});

// Phase 7 re-check, wrapper column of docs/phase7/malicious.md: M2b, M8, M10, S1, S2, F2, F5, F7a, F7b inside the wrapper (the real editor in the wrapper's
// frame, the fixture plugins from a provider entry). F6 is Android's install path: n/a here (a changed package in the server's directory is refused,
// `services/docserver/tests/plugins.rs::a_changed_package_is_refused_and_audited`).
test('plugins in the wrapper (re-check): M2b, M8, M10, S1, S2, F2, F5, F7 are blocked inside the wrapper', async () => {
  const FIX = path.join(ROOT, 'ci/plugins/webhost-test');
  const CMDS = ['hello', 'net', 'spin', 'bad', 'link', 'chr', 'incl', 'tracked', 'vocab', 'accept', 'wall', 'overflow', 'ping', 'pong', 'pang', 'fetches'];
  const ORG = 'https://example.org';
  const manifest = (id: string, net: string[]) => `id = "${id}"\nversion = "1.0.0"\napi = 1\napps = ["docs"]\nevents = ["selectionChanged"]\npublisher = "Test publisher"\nname.en = "Plugin ${id}"\n\n[permissions]\ndocument = "write"\nnetwork = ${JSON.stringify(net)}\nmemory_mb = 2\n\n`
    + CMDS.map((c) => `[[command]]\nid = "${c}"\nlabel.en = "Cmd ${c}"\nreads = ["none"]\nparams = {}\n\n`).join('') + '[[panel]]\nid = "p"\ntitle.en = "Panel"\n';
  const plugs = [['rc-a', 'plugin.wasm', [ORG], [ORG]], ['rc-b', 'plugin.wasm', [], []], ['rc-own', 'own-memory.wasm', [], []], ['rc-gc', 'gc-type.wasm', [], []]] as const;
  const pdir = path.join(dir, 'plugins-rc');
  // signed with the published TEST key like the wrapper test above (the server refuses unsigned packages)
  const sha = (b: Buffer | string) => crypto.createHash('sha256').update(b).digest('hex');
  const SIGN = path.join(ROOT, 'ci/plugins/signing');
  const seed = Buffer.from(fs.readFileSync(path.join(SIGN, 'test-a.seed'), 'utf8').trim(), 'hex');
  const pkcs8 = crypto.createPrivateKey({ key: Buffer.concat([Buffer.from('302e020100300506032b657004220420', 'hex'), seed]), format: 'der', type: 'pkcs8' });
  const pub = fs.readFileSync(path.join(SIGN, 'test-a.pub'), 'utf8').trim();
  const entries = plugs.map(([id, wasm, net, grant]) => {
    const d = path.join(pdir, id, '1.0.0'); fs.mkdirSync(d, { recursive: true });
    const w = fs.readFileSync(path.join(FIX, wasm)), toml = manifest(id, [...net]);
    fs.writeFileSync(path.join(d, 'plugin.toml'), toml); fs.writeFileSync(path.join(d, 'plugin.wasm'), w);
    const msg = `plugin-package-signature-v1\nplugin.toml ${sha(toml)}\nplugin.wasm ${sha(w)}\n`;
    fs.writeFileSync(path.join(d, 'SIGNATURE'), `ed25519 ${pub} ${crypto.sign(null, Buffer.from(msg), pkcs8).toString('hex')}\n`);
    return `{ id = "${id}", version = "1.0.0", sha256 = "${sha(w)}", grant = ${JSON.stringify([...grant])} }`;
  });
  ds.kill(); await new Promise((ok) => ds.once('exit', ok));
  provLines = [`plugins = [${entries.join(', ')}]`];
  await startDs(['[docserver.plugins]', `dir = "${pdir.replace(/\\/g, '/')}"`, `trusted_keys = ["${pub}"]`]);
  try {
    const { ctx, page } = await open();
    await page.goto(`${HOST}/host?kind=files&id=1&lang=en`);
    await expect.poll(() => state(page), { timeout: 90_000 }).toBe('ready');
    const w = wrapperOf(page);
    const editor = page.frames().find((f) => f.url().startsWith(`${DS}/docs/`))!;
    await expect(editor.locator('canvas')).toBeVisible();
    const say = () => w.evaluate(() => document.querySelector('body > p')!.textContent ?? '');
    const aud = () => w.evaluate(() => (window as any).PluginHost.last.audit as { plugin: string; kind: string; origin?: string; error?: string }[]);
    const send = (id: string, cmd: string) => w.evaluate(([i, c]) => document.querySelector('iframe')!.contentWindow!.postMessage({ type: 'wordcraft:run', id: `plugin.${i}.${c}` }, location.origin), [id, cmd]);
    // a command sent while the editor still holds the previous invocation's lock is refused ("protected (read only)") without effect: send it again
    const run = async (id: string, cmd: string) => {
      for (let i = 0; i < 25; i++) {
        await w.evaluate(() => { document.querySelector('body > p')!.textContent = ''; });
        await send(id, cmd); await page.waitForTimeout(1200);
        if (!/read only/.test(await say())) return;
      }
    };
    await expect.poll(() => w.evaluate(() => (window as any).PluginHost?.last?.plugins.map((p: any) => p.d.id).sort()), { timeout: 30_000 }).toEqual(plugs.map((p) => p[0]).sort());
    await expect.poll(async () => { await run('rc-a', 'hello'); await page.waitForTimeout(700); return (await say()).includes('hello done'); }, { timeout: 90_000 }).toBe(true);
    const from = async (id: string, cmd: string, re: RegExp) => {
      const n = (await aud()).length; await run(id, cmd);
      await expect.poll(async () => re.test(await say()), { timeout: 30_000, message: `${id}.${cmd}` }).toBe(true).catch(async (e) => { throw new Error(`${e.message} status=${await say()} audit=${JSON.stringify((await aud()).slice(n))}`); });
      return (await aud()).slice(n);
    };
    // M2b: a second memory the module defines itself, and a wasm GC type: the load is refused in the Worker
    expect((await from('rc-own', 'hello', /defines its own memory/)).map((a) => a.kind)).toEqual(['failed']);
    expect((await from('rc-gc', 'hello', /type form that is not allowed/)).map((a) => a.kind)).toEqual(['failed']);
    // M8: an answer that is not a message; F2 and F7a: the allowlist refuses; S1: unbounded recursion traps
    expect((await from('rc-a', 'bad', /encoded data/)).map((a) => a.kind)).toEqual(['failed']);
    for (const c of ['link', 'chr', 'incl', 'tracked', 'vocab', 'accept', 'wall']) expect((await from('rc-a', c, /could not finish/)).map((a) => a.kind), c).toEqual(['failed']);
    const s1 = await from('rc-a', 'overflow', /could not finish/);
    expect(s1.map((a) => a.kind)).toEqual(['failed']);
    expect(s1[0].error).toMatch(/stack|recursion/i);
    // M10: a selection change reaches the plugin as an event; its edit answer is refused and nothing reaches the document
    const n10 = (await aud()).length;
    await expect.poll(async () => { await editor.locator('canvas').first().click({ position: { x: 250 + Math.random() * 300, y: 200 } }); await page.waitForTimeout(600); return (await aud()).slice(n10).some((a) => a.kind === 'failed' && /event may only run ui actions/.test(a.error ?? '')); }, { timeout: 60_000 }).toBe(true);
    // S2: eight fetches are allowed, the ninth ends the invocation (the wrapper's CSP stops each request, the host counts them)
    const n8 = (await aud()).length;
    await run('rc-a', 'fetches');
    await expect.poll(async () => (await aud()).slice(n8).some((a) => a.kind === 'failed' && /more than 8 fetches/.test(a.error ?? '')), { timeout: 30_000 }).toBe(true);
    expect((await aud()).slice(n8).filter((a) => a.kind === 'network' && a.plugin === 'rc-a').length).toBe(8);
    // S2: a chain of rounds is stopped at the 10 s invocation deadline. A round must be shorter than the 5 s budget and longer than 10 s / 16 rounds, whatever the PC:
    // ping, pong and pang do 0.6e9, 3e9 and 15e9 loop turns per round (smallest first); the first that fits counts.
    const resumes = () => w.evaluate(() => (window as any).PluginHost.last.logs.filter((l: any) => l.text.includes('"kind":"resume"')).length);
    const tried: string[] = [];
    let fits = false;
    for (const cmd of ['ping', 'pong', 'pang']) {
      const n2 = (await aud()).length, r0 = await resumes(), t0 = Date.now();
      await run('rc-a', cmd);
      await expect.poll(async () => (await aud()).length, { timeout: 60_000 }).toBeGreaterThan(n2);
      const end = (await aud()).at(-1)!, took = Date.now() - t0, rounds = (await resumes()) - r0;
      tried.push(`${cmd}: ${end.kind} ${end.error ?? ''} after ${took} ms, ${rounds} resume rounds`);
      if (end.kind === 'stopped' && rounds >= 2 && took > 9000) { fits = true; break; }
      await page.waitForTimeout(2500);
    }
    console.log('S2 deadline: ' + tried.join(' | '));
    expect(fits, tried.join(' | ')).toBe(true);
    // F5: while rc-a spins (its call is pending) a command of rc-b is refused with the busy reason, and the lock is gone after rc-a's timeout
    await page.waitForTimeout(1500);
    const n5 = (await aud()).length;
    await send('rc-a', 'spin');
    await page.waitForTimeout(800);
    await w.evaluate(() => { document.querySelector('body > p')!.textContent = ''; });
    await send('rc-b', 'hello');
    await expect.poll(say, { timeout: 15_000 }).toMatch(/another plugin is still running/);
    await expect.poll(async () => (await aud()).slice(n5).some((a) => a.kind === 'stopped'), { timeout: 60_000 }).toBe(true);
    await expect.poll(async () => { await run('rc-b', 'hello'); await page.waitForTimeout(600); return (await say()).includes('hello done'); }, { timeout: 60_000 }).toBe(true);
    // nothing above changed the document's text
    await page.evaluate(() => (window as any).__editor.requestSave());
    await expect.poll(() => state(page), { timeout: 30_000 }).toBe('saved');
    const [sdir] = sessions();
    const text = (b: Buffer) => [...documentXml(b).matchAll(/<w:t[^>]*>([^<]*)<\/w:t>/g)].map((m) => m[1]).join('');
    expect(text(fs.readFileSync(path.join(sdir, 'v2.bin')))).toBe(text(fs.readFileSync(path.join(sdir, 'v1.bin'))));
    await ctx.close();

    // F7b: a document with its own protection (files/8 comments, files/9 tracked changes): the plugin is not started
    for (const [id, why] of [[8, /only comments are allowed/], [9, /document is protected/]] as const) {
      const b = await open();
      await b.page.goto(`${HOST}/host?kind=files&id=${id}&lang=en`);
      await expect.poll(() => state(b.page), { timeout: 90_000 }).toBe('ready');
      const w2 = wrapperOf(b.page);
      await expect.poll(() => w2.evaluate(() => (window as any).PluginHost?.last?.plugins.length), { timeout: 30_000 }).toBe(4);
      const l0 = await w2.evaluate(() => (window as any).PluginHost.last.logs.length);
      await expect.poll(async () => {
        await w2.evaluate(() => { document.querySelector('body > p')!.textContent = ''; document.querySelector('iframe')!.contentWindow!.postMessage({ type: 'wordcraft:run', id: 'plugin.rc-b.hello' }, location.origin); });
        await b.page.waitForTimeout(1000);
        return why.test(await w2.evaluate(() => document.querySelector('body > p')!.textContent ?? ''));
      }, { timeout: 60_000, message: `files/${id}` }).toBe(true);
      expect(await w2.evaluate(() => (window as any).PluginHost.last.logs.length)).toBe(l0);   // the plugin was never called
      await b.ctx.close();
    }
  } finally {
    ds.kill(); await new Promise((ok) => ds.once('exit', ok));
    provLines = [];
    await startDs([]);
  }
});

// docs/phase5/dropin.md D3b: a host page with an opaque (`null`) origin, Chromium standing in for the iOS WKWebView case (inline HTML
// whose origin is opaque). The host page is a `data:` document (opaque, no sandbox flags: closest to a WebView page) and the same page
// in a sandboxed frame (`allow-scripts allow-same-origin`: a data: document stays opaque, and the nested wrapper keeps its own origin).
// Off (the default): the browser refuses to frame the wrapper (frame-ancestors), nothing reaches the server, the editor stays empty.
// On (`allow_opaque_origin = true`): the editor opens, saves and closes; the config message's origin is "null".
test('D3b opaque host origin: refused by default, opens and saves with allow_opaque_origin', async () => {
  const cfg = await (await fetch(`http://127.0.0.1:${hrmPort}/files/1/editor-config`)).json();
  const hostHtml = '<!doctype html><meta charset="utf-8"><body data-state="loading" style="margin:0;height:100vh"><div id="ph"></div><script>' +
    `var cfg = ${JSON.stringify(cfg)};` +
    'var set = function (s) { document.body.dataset.state = s; };' +
    'cfg.events = { onDocumentReady: function () { set("ready"); }, onDocumentStateChange: function (e) { window.__dirty = e.data; },' +
    ' onSaved: function () { set("saved"); }, onClosed: function (e) { window.__closed = e.data; set("closed"); }, onError: function (e) { window.__error = e.data; set("error"); } };' +
    `var s = document.createElement("script"); s.src = ${JSON.stringify(DS + '/web-apps/apps/api/documents/api.js')};` +
    's.onload = function () { window.__origin = location.origin; window.__editor = new DocsAPI.DocEditor("ph", cfg); }; document.head.appendChild(s);' +
    '</' + 'script>';
  const dataUrl = 'data:text/html;base64,' + Buffer.from(hostHtml).toString('base64');
  const variants: [string, string][] = [
    ['data: frame', `<iframe id="h" allow="clipboard-read; clipboard-write; fullscreen" src="${dataUrl}" style="border:0;width:1150px;height:760px"></iframe>`],
    ['sandboxed frame', `<iframe id="h" sandbox="allow-scripts allow-same-origin" allow="clipboard-read; clipboard-write; fullscreen" src="${dataUrl}" style="border:0;width:1150px;height:760px"></iframe>`],
  ];
  const restart = async (extra: string[]) => {
    ds.kill(); await new Promise((ok) => ds.once('exit', ok));
    await startDs(extra);
  };
  const before = extraDs;
  // the outer page is the stray site's (loopback, so Chromium's private-network rule does not refuse api.js); only the frame in it is opaque
  const OUTER = `http://127.0.0.1:${strayPort}/opaque-host`;
  // A data: document is no secure context, so Chromium's private-network rule refuses its loads from our loopback server; a real
  // server is not on loopback, so this browser turns that rule off (and nothing else)
  const pna = await chromium.launch({ args: [...launchArgs, '--disable-features=BlockInsecurePrivateNetworkRequests,PrivateNetworkAccessSendPreflights,LocalNetworkAccessChecks'] });
  const run = async (html: string) => {
    const { ctx, page, problems } = await open(pna);
    await page.route(OUTER, (r) => r.fulfill({ contentType: 'text/html', body: `<!doctype html><body style="margin:0">${html}</body>` }));
    const refusals: string[] = [], created: string[] = [];
    page.on('console', (m) => { if (/frame-ancestors|Refused to (frame|display)/i.test(m.text())) refusals.push(m.text()); });
    page.on('request', (r) => { if (r.url() === `${DS}/ds/session`) created.push(r.postData() ?? ''); });
    await page.goto(OUTER);
    const host = () => page.frames().find((f) => f.url().startsWith('data:'))!;
    await expect.poll(() => host()?.evaluate(() => (window as any).__origin ?? null), { timeout: 15_000 }).toBe('null');
    return { ctx, page, problems, refusals, created, host };
  };
  try {
    for (const [name, html] of variants) {
      // off: as today. The wrapper is refused by the browser, so no session is asked for and no error reaches the host page
      fs.rmSync(path.join(dir, 'data/sessions'), { recursive: true, force: true });
      const off = await run(html);
      await expect.poll(() => off.refusals.length, { timeout: 15_000 }).toBeGreaterThan(0);
      await off.page.waitForTimeout(2000);
      expect(off.created, name).toEqual([]);
      expect(sessions(), name).toEqual([]);
      expect(await off.host().evaluate(() => document.body.dataset.state), name).toBe('loading');
      expect(off.page.frames().some((f) => f.url().includes('/docs/')), name).toBe(false);
      console.log(`D3b off, ${name}: ${off.refusals[0]}`);
      await off.ctx.close();
    }
    await restart([...before, 'allow_opaque_origin = true']);
    for (const [name, html] of variants) {
      fs.rmSync(path.join(dir, 'data/sessions'), { recursive: true, force: true });
      const on = await run(html);
      const st = () => on.host().evaluate(() => document.body.dataset.state);
      await expect.poll(st, { timeout: 90_000 }).toMatch(/ready|error/);
      expect(await st(), JSON.stringify(await on.host().evaluate(() => (window as any).__error ?? null))).toBe('ready');
      expect(on.refusals, name).toEqual([]);
      expect(on.created.map((c) => JSON.parse(c).origin), name).toEqual(['null']);
      const editor = on.page.frames().find((f) => f.url().startsWith(`${DS}/docs/`))!;
      await expect(editor.locator('canvas').first()).toBeVisible();
      const [sdir] = sessions();
      const hrm0 = await hrmState();
      await editor.locator('canvas').first().click({ position: { x: 300, y: 200 } });
      await on.page.keyboard.type('x');
      await expect.poll(() => on.host().evaluate(() => (window as any).__dirty), { timeout: 15_000 }).toBe(true);
      await on.host().evaluate(() => (window as any).__editor.requestSave());
      await expect.poll(st, { timeout: 30_000 }).toBe('saved');
      expect(record(sdir).versions.map((v: any) => v.n), name).toEqual([1, 2]);
      const got = (await hrmState()).received.slice(hrm0.received.length);
      expect(got.map((r) => r.status), name).toContain(6);
      expect(got.at(-1)!.sha256, name).toBe(sha(path.join(sdir, 'v2.bin')));
      const tClose = Date.now();
      await on.host().evaluate(() => (window as any).__editor.close());
      await expect.poll(st, { timeout: 30_000 }).toBe('closed');
      console.log(`D3b on, ${name}: close -> onClosed ${Date.now() - tClose} ms`);
      expect(await on.host().evaluate(() => (window as any).__closed.status), name).toBe(2);
      expect(on.problems, name).toEqual([]);
      await on.ctx.close();
    }
  } finally {
    await pna.close();
    await restart(before);
  }
});

// ---- the History button sits over the app frame without a row of its own, where none of the four apps draws a control ----
// Checked by pixels: with the button hidden, the area under it (plus a 3 px margin) is one flat colour in every app at both sizes.
// DS_SHOTS=<dir> also saves the pages with the button.
for (const [app, id] of [['docs', 1], ['sheets', 2], ['slides', 6], ['pdf', 7]] as const) {
  test(`History button: ${app} at 1366x768 and 1600x900 covers no app control`, async () => {
    const { ctx, page, problems } = await open();
    // ru: the longer labels of the apps' own controls
    for (const [lang, label] of [['uz-Latn', 'Versiyalar tarixi'], ['ru', 'История версий']]) for (const vp of [{ width: 1366, height: 768 }, { width: 1600, height: 900 }]) {
      fs.rmSync(path.join(dir, 'data/sessions'), { recursive: true, force: true });
      await page.setViewportSize(vp);
      await page.goto(`${HOST}/host?kind=files&id=${id}&lang=${lang}`);
      await expect.poll(() => state(page), { timeout: 90_000 }).toBe('ready');
      await page.waitForTimeout(1500);
      const w = wrapperOf(page);
      const b = w.locator('#hist-open');
      await expect(b).toBeVisible();
      expect([await b.getAttribute('aria-label'), await b.getAttribute('title')]).toEqual([label, label]);
      const r = (await b.boundingBox())!;
      if (SHOTS) { fs.mkdirSync(SHOTS, { recursive: true }); await page.screenshot({ path: path.join(SHOTS, `hist-button-${app}-${lang}-${vp.width}.png`) }); }
      await w.evaluate(() => { document.getElementById('hist-open')!.style.visibility = 'hidden'; });
      await page.waitForTimeout(200);
      const clip = { x: r.x - 3, y: r.y - 3, width: r.width + 6, height: r.height + 6 };
      const png = (await page.screenshot({ clip })).toString('base64');
      if (SHOTS) await page.screenshot({ path: path.join(SHOTS, `hist-button-${app}-${lang}-${vp.width}-under.png`), clip: { x: r.x - 60, y: r.y - 20, width: r.width + 80, height: r.height + 40 } });
      const spread = await page.evaluate(async (s) => {
        const img = new Image(); img.src = 'data:image/png;base64,' + s; await img.decode();
        const c = document.createElement('canvas'); c.width = img.width; c.height = img.height;
        const g = c.getContext('2d')!; g.drawImage(img, 0, 0);
        const d = g.getImageData(0, 0, c.width, c.height).data; let m = 0;
        for (let i = 0; i < d.length; i += 4) for (let k = 0; k < 3; k++) m = Math.max(m, Math.abs(d[i + k] - d[k]));
        return m;
      }, png);
      await w.evaluate(() => { document.getElementById('hist-open')!.style.visibility = ''; });
      console.log(`MEASURED History button ${app} ${lang} ${vp.width}x${vp.height}: at ${Math.round(r.x)},${Math.round(r.y)} ${r.width}x${r.height}; under it the colour spread is ${spread}`);
      expect.soft(spread, `${app} ${lang} ${vp.width}: something is drawn under the History button`).toBeLessThanOrEqual(6);
      await page.evaluate(() => (window as any).__editor.close());
      await expect.poll(() => state(page)).toBe('closed');
    }
    expect(problems).toEqual([]);
    await ctx.close();
  });
}

// ---- the host goes away without saving (its editor page unmounts: the frame is removed at once, no destroyEditor) ----
// The wrapper's pagehide sends the close with keepalive; the server makes the recovery copy the last version and sends status 2 with
// it, as ONLYOFFICE does. The copy here is the Docs bridge's own periodic autosave (30 s while dirty).
const docXml = (f: string) => execFileSync(PYTHON, ['-I', '-c', 'import sys,zipfile;sys.stdout.buffer.write(zipfile.ZipFile(sys.argv[1]).read("word/document.xml"))', f], { encoding: 'utf8' });
test('the host removes the editor without a save: status 2 with the autosaved edit', async () => {
  const { ctx, page, problems } = await open();
  await page.goto(`${HOST}/host?kind=files&id=1`);
  await expect.poll(() => state(page), { timeout: 90_000 }).toBe('ready');
  const [sdir] = sessions();
  const hrm0 = await hrmState();
  const editor = page.frames().find((f) => f.url().startsWith(`${DS}/docs/`))!;
  const autosaved = page.waitForResponse((r) => r.url().endsWith('/autosave') && r.status() === 200, { timeout: 60_000 });
  await editor.locator('canvas').first().click({ position: { x: 300, y: 200 } });
  await page.keyboard.type('Zq7leftbehind');
  await expect.poll(() => page.evaluate(() => (window as any).__dirty), { timeout: 15_000 }).toBe(true);
  const t0 = Date.now();
  await autosaved;
  console.log(`MEASURED first autosave ${Date.now() - t0} ms after the edit was dirty`);
  // the host page leaves: the frame goes with no close and no save
  await page.evaluate(() => document.getElementById('ph')!.remove());
  await expect.poll(async () => (await hrmState()).received.length, { timeout: 15_000 }).toBe(hrm0.received.length + 1);
  const got = (await hrmState()).received.at(-1)!;
  const rec = record(sdir);
  expect([got.status, rec.closed?.status, rec.versions.length]).toEqual([2, 2, 2]);
  expect(got.sha256).toBe(sha(path.join(sdir, 'v2.bin')));
  expect(docXml(path.join(sdir, 'v2.bin'))).toContain('Zq7leftbehind');
  expect((await hrmState()).objects['files/1/01-split-runs.docx']).toBe(got.sha256);
  expect(problems).toEqual([]);
  await ctx.close();
});

// Save, then the host leaves 0 s later (the owner's lost edit, 2026-11-09): a small save is a keepalive request and arrives anyway.
test('Save, then the host removes the editor at once: the save still reaches the host (status 6)', async () => {
  const { ctx, page, problems } = await open();
  await page.goto(`${HOST}/host?kind=files&id=1`);
  await expect.poll(() => state(page), { timeout: 90_000 }).toBe('ready');
  const [sdir] = sessions();
  const hrm0 = await hrmState();
  const editor = page.frames().find((f) => f.url().startsWith(`${DS}/docs/`))!;
  await editor.locator('canvas').first().click({ position: { x: 300, y: 200 } });
  await page.keyboard.type('Zq7savedthenleft');
  await expect.poll(() => page.evaluate(() => (window as any).__dirty), { timeout: 15_000 }).toBe(true);
  // a slow link (the owner's): the upload of the save takes seconds, so the page is gone while it is still on its way
  const cdp = await ctx.newCDPSession(page);
  await cdp.send('Network.enable');
  await cdp.send('Network.emulateNetworkConditions', { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: 4096 });
  const saving = page.waitForRequest((r) => r.url().endsWith('/save'));
  await page.evaluate(() => (window as any).__editor.requestSave());
  const req = await saving;
  await page.evaluate(() => document.getElementById('ph')!.remove());
  console.log(`MEASURED save body ${req.postDataBuffer()?.length} B at 4 KB/s up (keepalive up to 61,440 B)`);
  await expect.poll(async () => (await hrmState()).received.length, { timeout: 30_000 }).toBe(hrm0.received.length + 1);
  const got = (await hrmState()).received.at(-1)!;
  expect(got.status).toBe(6);
  expect(got.sha256).toBe(sha(path.join(sdir, 'v2.bin')));
  expect(docXml(path.join(sdir, 'v2.bin'))).toContain('Zq7savedthenleft');
  // a save in flight holds the close back: the session stays open for the server's idle close (later; status 4, as the host has the save)
  expect(record(sdir).closed).toBeNull();
  expect(problems).toEqual([]);
  await ctx.close();
});

// ---- the host leaves within 300 ms of the last keystroke (HRM's Back: destroyEditor(), then its container emptied; measured on the
// test server 2026-11-10: status 4, the edit lost). No autosave holds the edit yet (it comes 3 s after the last one): the wrapper's
// pagehide takes the editor's final copy synchronously (window.__hostFinalCopy) and sends it in the keepalive close; the server makes
// it the last version and sends status 2 with it.
const hrmBack = (page: Page) => page.evaluate(() => {
  const c = document.getElementById('ph')!.parentElement!;
  (window as any).__editor.destroyEditor();
  c.innerHTML = '';
});
const zipText = (f: string) => execFileSync(PYTHON, ['-I', '-c', 'import sys,zipfile;z=zipfile.ZipFile(sys.argv[1]);sys.stdout.buffer.write(b"".join(z.read(n) for n in z.namelist() if n.endswith(".xml")))', f], { encoding: 'utf8' });
for (const leave of ['HRM Back', 'tab close'] as const) {
  test(`${leave} 300 ms after typing, no autosave yet: status 2 with the typed text (the close carries the final copy)`, async () => {
    const { ctx, page, problems } = await open();
    const posts: string[] = [];
    page.on('request', (r) => { if (r.method() === 'POST' && r.url().includes('/ds/session/')) posts.push(new URL(r.url()).pathname.split('/').pop()!); });
    await page.goto(`${HOST}/host?kind=files&id=1`);
    await expect.poll(() => state(page), { timeout: 90_000 }).toBe('ready');
    const [sdir] = sessions();
    const hrm0 = await hrmState();
    const editor = page.frames().find((f) => f.url().startsWith(`${DS}/docs/`))!;
    await editor.locator('canvas').first().click({ position: { x: 300, y: 200 } });
    await page.keyboard.type('Zq7');
    await expect.poll(() => page.evaluate(() => (window as any).__dirty), { timeout: 15_000 }).toBe(true);
    await page.keyboard.type('gonein300ms');
    await page.waitForTimeout(300);
    if (leave === 'HRM Back') await hrmBack(page);
    // Playwright's page.close() in headless Chromium runs no pagehide (measured): CDP Page.close closes the tab as a user does
    else await (await ctx.newCDPSession(page)).send('Page.close');
    await expect.poll(async () => (await hrmState()).received.length, { timeout: 15_000 }).toBe(hrm0.received.length + 1);
    const got = (await hrmState()).received.at(-1)!;
    const rec = record(sdir);
    expect([got.status, rec.closed?.status, rec.versions.length]).toEqual([2, 2, 2]);
    expect(got.sha256).toBe(sha(path.join(sdir, 'v2.bin')));
    expect(docXml(path.join(sdir, 'v2.bin'))).toContain('Zq7gonein300ms');
    expect(posts).not.toContain('autosave'); // the close carried the edit
    expect(problems).toEqual([]);
    await ctx.close();
  });
}
// Sheets, Slides and PDF: the same Back right after an edit (R6's; xlsx types its own value, kept in v2). A loaded machine can
// take seconds for the status 2 callback (the version, the file token, the backend's download): 30 s.
for (const [ext, id, route, magic, edit] of R6) {
  test(`HRM Back 300 ms after an edit, ${ext}: status 2 with the edit`, async () => {
    const { ctx, page, problems } = await open();
    await page.goto(`${HOST}/host?kind=files&id=${id}`);
    await expect.poll(() => state(page), { timeout: 90_000 }).toBe('ready');
    const [sdir] = sessions();
    const hrm0 = await hrmState();
    const editor = page.frames().find((f) => f.url().startsWith(`${DS}/${route}/`))!;
    // xlsx: a value of its own, not R6's `zz` (the R6 case before stored that very cell: the same bytes again are rightly status 4)
    const mark = String(Date.now() % 1e6).padStart(6, '7');
    if (ext === 'xlsx') {
      await editor.locator('canvas').first().click({ position: { x: 420, y: 420 } });
      await page.keyboard.type('z' + mark, { delay: 40 }); // one key per frame, see below
      await page.keyboard.press('Enter');
    } else await edit(page, editor);
    await expect.poll(() => page.evaluate(() => (window as any).__dirty), { timeout: 15_000 }).toBe(true);
    await page.waitForTimeout(300);
    await hrmBack(page);
    await expect.poll(async () => (await hrmState()).received.length, { timeout: 30_000 }).toBe(hrm0.received.length + 1);
    const got = (await hrmState()).received.at(-1)!;
    const rec = record(sdir);
    expect([got.status, rec.closed?.status, rec.versions.length]).toEqual([2, 2, 2]);
    const v2 = path.join(sdir, 'v2.bin');
    expect([got.sha256, fs.readFileSync(v2).subarray(0, magic.length).toString('latin1')]).toEqual([sha(v2), magic]);
    expect(rec.versions[1].sha256).not.toBe(rec.versions[0].sha256);
    // the whole typed value is in the kept version (typed one key per frame: gridcraft's grid.rs drops the rest of a frame's events after the
    // Text that starts a cell edit, so keys batched into one slow frame are lost; measured 4 of 30 runs under load without the delay, 0 of 30 with it)
    if (ext === 'xlsx') expect(zipText(v2)).toContain(mark);
    expect(problems).toEqual([]);
    await ctx.close();
  });
}

// The host's not-ready timer (15 s in one provider's page) restarts the editor when no ready event came: onAppReady goes out as soon as
// the session exists and the app frame is made, long before the editor's download ends (here held back 8 s).
test('onAppReady arrives before the editor download finished', async () => {
  const { ctx, page, problems } = await open();
  let wasmDone = 0, appReadyAt = 0;
  await ctx.route(/_bg\.wasm$/, async (route) => { await new Promise((ok) => setTimeout(ok, 8000)); await route.continue(); });
  page.on('requestfinished', (r) => { if (/_bg\.wasm$/.test(r.url())) wasmDone = Date.now(); });
  await page.goto(`${HOST}/host?kind=files&id=1`);
  await expect.poll(() => page.evaluate(() => (window as any).__appReady ?? null), { timeout: 30_000 }).not.toBeNull();
  appReadyAt = Date.now();
  expect(wasmDone, 'the editor download had already finished').toBe(0);
  await expect.poll(() => state(page), { timeout: 90_000 }).toBe('ready');
  expect(wasmDone).toBeGreaterThan(appReadyAt);
  const order = (await log(page)).filter((e: any) => e.app || e.state === 'ready').map((e: any) => e.app ? 'onAppReady' : 'onDocumentReady');
  expect(order).toEqual(['onAppReady', 'onDocumentReady']);
  console.log(`MEASURED onAppReady ${wasmDone - appReadyAt} ms before the (held back) editor download finished`);
  expect(problems).toEqual([]);
  await ctx.close();
});

// Phase 7 WP13: the Sheets and Slides editors in the wrapper (files/2 is the xlsx, files/6 the pptx on the fake backend). The wrapper's page host
// (`editor.js` -> `PluginHost`, a Worker) with the real editors in its frame; the editors have no `run` message, so a command is started through the
// full ribbon's Plugins tab (clicks on the canvas, positions measured on screenshots; the menu layout depends on the frame width, so the browser window is 1100 px wide, as the frame of bridge-plugins-apps.spec.ts). Checks M1-style
// load of a signed fixture, M5, R1, M9, M7, M6 and that the saved text equals the opened one.
test('plugins in the wrapper (Sheets and Slides): M5, R1, M6, M7, M9 are blocked inside the wrapper, the document text is as it was', async () => {
  const FIX = path.join(ROOT, 'ci/plugins/webhost-test');
  const CMDS = ['hello', 'deny', 'many', 'spin', 'grow', 'xss'];
  const manifest = (id: string, app: string) => `id = "${id}"\nversion = "1.0.0"\napi = 1\napps = ["${app}"]\npublisher = "Test publisher"\nname.en = "Plugin ${id}"\n\n[permissions]\ndocument = "write"\nmemory_mb = 2\n\n`
    + CMDS.map((c) => `[[command]]\nid = "${c}"\nlabel.en = "Cmd ${c}"\nreads = ["none"]\nparams = {}\n\n`).join('') + '[[panel]]\nid = "p"\ntitle.en = "Panel"\n';
  const plugs = [['wa-sheets', 'sheets'], ['wa-slides', 'slides']] as const;
  const pdir = path.join(dir, 'plugins-wa');
  const sha = (b: Buffer | string) => crypto.createHash('sha256').update(b).digest('hex');
  const SIGN = path.join(ROOT, 'ci/plugins/signing');
  const seed = Buffer.from(fs.readFileSync(path.join(SIGN, 'test-a.seed'), 'utf8').trim(), 'hex');
  const pkcs8 = crypto.createPrivateKey({ key: Buffer.concat([Buffer.from('302e020100300506032b657004220420', 'hex'), seed]), format: 'der', type: 'pkcs8' });
  const pub = fs.readFileSync(path.join(SIGN, 'test-a.pub'), 'utf8').trim();
  const entries = plugs.map(([id, app]) => {
    const d = path.join(pdir, id, '1.0.0'); fs.mkdirSync(d, { recursive: true });
    const w = fs.readFileSync(path.join(FIX, 'plugin.wasm')), toml = manifest(id, app);
    fs.writeFileSync(path.join(d, 'plugin.toml'), toml); fs.writeFileSync(path.join(d, 'plugin.wasm'), w);
    const msg = `plugin-package-signature-v1\nplugin.toml ${sha(toml)}\nplugin.wasm ${sha(w)}\n`;
    fs.writeFileSync(path.join(d, 'SIGNATURE'), `ed25519 ${pub} ${crypto.sign(null, Buffer.from(msg), pkcs8).toString('hex')}\n`);
    return `{ id = "${id}", version = "1.0.0", sha256 = "${sha(w)}", grant = [] }`;
  });
  ds.kill(); await new Promise((ok) => ds.once('exit', ok));
  provLines = [`plugins = [${entries.join(', ')}]`];
  await startDs(['[docserver.plugins]', `dir = "${pdir.replace(/\\/g, '/')}"`, `trusted_keys = ["${pub}"]`]);
  try {
    for (const [fileId, app, id, entry] of [[2, 'sheets', 'wa-sheets', 'xl/sharedStrings.xml'], [6, 'slides', 'wa-slides', 'ppt/slides/slide1.xml']] as const) {
      const ctx = await browser.newContext({ viewport: { width: 1100, height: 800 } });
      const page = await ctx.newPage();
      await page.goto(`${HOST}/host?kind=files&id=${fileId}&lang=en`);
      await expect.poll(() => state(page), { timeout: 90_000 }).toBe('ready');
      const w = wrapperOf(page);
      const editor = page.frames().find((f) => f.url().startsWith(`${DS}/${app}/`))!;
      const canvas = editor.locator('canvas').first();
      await expect(canvas).toBeVisible();
      const say = () => w.evaluate(() => document.querySelector('body > p')!.textContent ?? '');
      const aud = () => w.evaluate(() => (window as any).PluginHost.last.audit as { plugin: string; kind: string; error?: string }[]);
      const logs = (cmd: string) => w.evaluate((c) => (window as any).PluginHost.last.logs.filter((l: any) => l.text.includes(`"command":"${c}"`)).length as number, cmd);
      await expect.poll(() => w.evaluate(() => (window as any).PluginHost?.last?.plugins.map((p: any) => p.d.id).sort()), { timeout: 30_000 }).toEqual(['wa-sheets', 'wa-slides']);   // the host lists both; each frame's menu shows the one whose apps match
      // the Plugins menu in the full ribbon the wrapper asks for (p7-ribbon, gridcraft/deckcraft 0187): the Plugins tab, the plugin's
      // button, then its commands: Sheets lists them below the button, Slides opens the plugin's submenu first (one plugin here, so
      // its row is the first) and the commands open to the right of it (canvas pixels, measured on screenshots at this window size)
      const m = app === 'sheets' ? { tab: [707, 53], plugin: [54, 98], sub: null, command: [57, 168] } : { tab: [723, 53], plugin: [40, 92], sub: [57, 155], command: [182, 155] };
      // two frames after every click: clicks that land in one slow frame are all judged by the layout before the first of them
      const at = async (x: number, y: number) => {
        await canvas.click({ position: { x, y } });
        await editor.evaluate(() => new Promise((ok) => requestAnimationFrame(() => requestAnimationFrame(ok))));
      };
      let tabOpen = false;   // a click on the open tab folds the ribbon away, so click it only to open it (again after a miss)
      const menu = async (index: number) => {
        if (!tabOpen) await at(m.tab[0], m.tab[1]);
        await at(m.plugin[0], m.plugin[1]); if (m.sub) await at(m.sub[0], m.sub[1]); await at(m.command[0], m.command[1] + 26 * index);
      };
      // started = the page host got this command's call; a click can miss while the frame is busy. The status is cleared once, before the
      // first click: cleared at each retry it could wipe the answer of a slow call
      const run = async (cmd: string) => {
        const n = await logs(cmd);
        // the panel of the command before narrows the editor, and the tab's measured position is then the toolbar switch: close it first
        await w.evaluate(() => { document.querySelector('body > p')!.textContent = ''; document.querySelector<HTMLElement>('.plg-panel .plg-head button')?.click(); });
        await expect.poll(async () => { if ((await logs(cmd)) > n) return true; await page.keyboard.press('Escape'); await menu(CMDS.indexOf(cmd)); await page.waitForTimeout(900); return (tabOpen = (await logs(cmd)) > n); }, { timeout: 90_000, message: `${app} ${cmd}` }).toBe(true).catch(async (e) => { await page.screenshot({ path: test.info().outputPath(`${app}-${cmd}.png`) }); throw new Error(`${e.message} status=${await say()} audit=${JSON.stringify((await aud()).slice(-3))} logs=${await logs(cmd)}`); });
      };
      const from = async (cmd: string, re: RegExp) => {
        const n = (await aud()).length; await run(cmd);
        await expect.poll(async () => re.test(await say()), { timeout: 30_000, message: `${app} ${cmd}` }).toBe(true).catch(async (e) => { throw new Error(`${e.message} status=${await say()} audit=${JSON.stringify((await aud()).slice(n))}`); });
      };
      await page.waitForTimeout(3000);   // the editor builds its Plugins menu a few frames after the page host registered the plugins
      // the first call downloads the plugin; done here, outside the menu, so that a slow one is not taken for a missed click (its panel then opens under the retry's clicks)
      await w.evaluate((i) => (window as any).PluginHost.last.invoke(i, 'hello'), id);
      await from('hello', /^hello done$/);
      await from('deny', /could not finish.*refused/);
      await from('many', /could not finish.*bad next/);
      await from('grow', /^hog capped$/);
      await w.evaluate(() => { (window as any).__tick = 0; setInterval(() => (window as any).__tick++, 100); });
      const t0 = Date.now(), k0 = (await aud()).length;
      await run('spin');
      await expect.poll(async () => (await aud()).slice(k0).some((a) => a.kind === 'stopped'), { timeout: 30_000, message: `${app} M6 spin` }).toBe(true);
      expect(await w.evaluate(() => (window as any).__tick as number)).toBeGreaterThan(((Date.now() - t0) / 100) * 0.6);   // the wrapper keeps its timers
      await expect.poll(() => w.evaluate((i) => (window as any).PluginHost.last.mem[i], id), { timeout: 5_000 }).toBe(2 * 1024 * 1024);
      await page.waitForTimeout(6000);   // the editor's lock after the timeout
      await run('xss');   // last: the panel it opens covers the toolbar
      const panel = w.getByRole('region', { name: `Plugin ${id}: Panel` });
      await expect(panel.locator('h3')).toHaveText('<img src=x onerror=window.__xss=1>', { timeout: 30_000 });
      expect(await panel.locator('img, script, b').count()).toBe(0);
      expect((await panel.locator('.plg-text').textContent())!.length).toBe(1024);
      expect(await w.evaluate(() => (window as any).__xss)).toBeUndefined();
      await page.evaluate(() => (window as any).__editor.requestSave());
      await expect.poll(() => state(page), { timeout: 30_000 }).toBe('saved');
      const [sdir] = sessions();
      const text = (b: Buffer) => [...zipEntry(b, entry).matchAll(/<(?:a:)?t(?: [^>]*)?>([^<]*)<\/(?:a:)?t>/g)].map((x) => x[1]).sort().join('|');   // sorted: the editor's own save orders the shared strings differently
      expect(text(fs.readFileSync(path.join(sdir, 'v2.bin')))).toBe(text(fs.readFileSync(path.join(sdir, 'v1.bin'))));
      test.info().annotations.push({ type: app, description: `M5 R1 M7 M6 M9 blocked, text unchanged (${text(fs.readFileSync(path.join(sdir, 'v1.bin'))).length} chars)` });
      await ctx.close();
      fs.rmSync(path.join(dir, 'data/sessions'), { recursive: true, force: true });
    }
  } finally {
    ds.kill(); await new Promise((ok) => ds.once('exit', ok));
    provLines = [];
    await startDs([]);
  }
});
