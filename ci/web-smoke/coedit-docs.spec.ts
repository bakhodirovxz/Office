import { test, expect, chromium, type Browser, type BrowserContext, type Page, type Frame } from '@playwright/test';
import { spawn, type ChildProcess } from 'node:child_process';
import * as crypto from 'node:crypto';
import * as fs from 'node:fs';
import * as net from 'node:net';
import * as os from 'node:os';
import * as path from 'node:path';
import { documentXml } from './docx-xml';

// PLAN phase 9 WP6/WP7 (docs/phase9/wp6-wp7.md): Docs co-editing in two and three browser tabs through a real document server room.
// The generic ONLYOFFICE-API host (ci/web-smoke/generic-host/host.mjs, `?key=` = the same document key = the same room, `?user=`)
// frames the docserver wrapper on plain http (O11), which loads the co-edit build of Docs (/docs-coedit/) and /ds/coedit.js.
// Each tab is its own browser context (its own session). The editor's test seams `__coeditProbe()` (room state, model hash, text) and
// `__coeditRun(id, params)` (a command with parameters) are the co-edit build's (docs-coedit-web web.rs).
// Env: DS_BIN (hoshiya-serve, debug), DIST (dists: docs-web-coedit, shell), DOCS_CLI (optional: the server's headless apply),
// COEDIT_CUT_S (the network cut, default 300 s = C14 live), SHOTS (screenshots, default docs/phase9/evidence/wp6), METRICS (a JSON file).
const ROOT = path.resolve(__dirname, '../..');
const TARGET = process.env.OFFICE_TARGET ?? 'E:/office-target/p9-web';
const DS_BIN = process.env.DS_BIN ?? path.join(TARGET, 'services/debug/hoshiya-serve' + (process.platform === 'win32' ? '.exe' : ''));
const DIST = process.env.DIST ?? path.join(TARGET, 'dist');
const DOCX = path.join(ROOT, 'domains/docs/crates/docs-translit/tests/fixtures/word/01-split-runs.docx');
// a synthetic document whose saved copy is over the keepalive budget (60 KiB): the close goes through /autosave?seq= and a bodiless close
const LARGE = path.join(__dirname, 'fixtures/coedit-large.docx');
// the sample with Restrict Editing on (`w:documentProtection` tracked changes, enforced): WP9, a protected document has one editor
const PROTECTED = path.join(__dirname, 'fixtures/coedit-protected.docx');
// WP9: the built uz-translit plugin module (`cargo xt plugin build uz-translit`) and the published TEST signing key (ci/plugins/signing)
const PLUGIN_WASM = process.env.UZ_TRANSLIT_PLUGIN_WASM ?? 'E:/office-target/p7-translit-keep/uz_translit_plugin.wasm';
const CUT_S = Number(process.env.COEDIT_CUT_S ?? 300);
const SHOTS = process.env.SHOTS ?? path.join(ROOT, 'docs/phase9/evidence/wp6');
const METRICS = process.env.METRICS ?? path.join(TARGET, 'coedit-metrics.json');
// a failed test restarts the worker (and this module): the numbers go to the file as they come
const record = (k: string, v: unknown) => {
  let m: Record<string, unknown> = {};
  try { m = JSON.parse(fs.readFileSync(METRICS, 'utf8')); } catch { /* first */ }
  m[k] = v;
  fs.mkdirSync(path.dirname(METRICS), { recursive: true });
  fs.writeFileSync(METRICS, JSON.stringify(m, null, 2));
};

const free = () => new Promise<number>((ok) => { const s = net.createServer().listen(0, '127.0.0.1', () => { const p = (s.address() as net.AddressInfo).port; s.close(() => ok(p)); }); });
let dir: string, ds: ChildProcess | null = null, host: ChildProcess, browser: Browser, dsLog = '';
let dsPort: number, hostPort: number, intPort: number, DS: string, HOST: string, toml = '';

async function startDs(waitMs = 30_000) {
  const env = { ...process.env } as Record<string, string>;
  for (const t of ['DOCS', 'SHEETS', 'SLIDES', 'PDF']) env[`CONVERT_${t}_CLI`] = 'unused';
  ds = spawn(DS_BIN, ['--config', path.join(dir, 'api.toml'), '--dist', DIST, '--shell', path.join(DIST, 'shell'), '--brand', path.join(ROOT, 'brand/brand.toml')], { env });
  await new Promise<void>((ok, bad) => {
    let out = '';
    ds!.stdout!.on('data', (d) => { out += d; if (/listening on http:/.test(out)) ok(); });
    ds!.stderr!.on('data', (d) => { out += d; dsLog += d; });
    ds!.on('exit', (c) => bad(new Error(`server exited early (${c}): ${out}`)));
    setTimeout(() => bad(new Error('server did not start: ' + out)), waitMs);
  });
}
async function stopDs() {
  if (!ds) return;
  const p = ds; ds = null;
  await new Promise<void>((ok) => { p.on('exit', () => ok()); p.kill(); setTimeout(ok, 5000); });
}

test.beforeAll(async () => {
  dir = fs.mkdtempSync(path.join(os.tmpdir(), 'coedit-spec-'));
  fs.mkdirSync(path.join(dir, 'docs'));
  fs.copyFileSync(DOCX, path.join(dir, 'docs/sample.docx'));
  fs.copyFileSync(LARGE, path.join(dir, 'docs/large.docx'));
  fs.copyFileSync(PROTECTED, path.join(dir, 'docs/protected.docx'));
  [dsPort, hostPort, intPort] = [await free(), await free(), await free()];
  DS = `http://127.0.0.1:${dsPort}`;
  HOST = `http://localhost:${hostPort}`;
  const secret = crypto.randomBytes(32).toString('hex');
  host = spawn(process.execPath, [path.join(__dirname, 'generic-host/host.mjs')], {
    env: { ...process.env, PORT: String(hostPort), DS_URL: DS, SELF_URL: `http://127.0.0.1:${hostPort}`, JWT_SECRET: secret, DOCS_DIR: path.join(dir, 'docs') },
  });
  host.stderr!.on('data', (d) => { dsLog += '[host] ' + d; });
  fs.writeFileSync(path.join(dir, 'server-secret'), crypto.randomBytes(48));
  fs.writeFileSync(path.join(dir, 'provider-secret'), secret);
  fs.writeFileSync(path.join(dir, 'converter-secret'), crypto.randomBytes(48));
  const f = (n: string) => path.join(dir, n).replace(/\\/g, '/');
  toml = [
    `listen = "127.0.0.1:${dsPort}"`, 'auth = "jwt"', `secret_file = "${f('converter-secret')}"`, 'tls = "none"', `public_url = "${DS}"`,
    `work_dir = "${f('work')}"`, `store_dir = "${f('store')}"`,
    '[docserver]', `server_secret_file = "${f('server-secret')}"`, `data_dir = "${f('data')}"`, `internal_listen = "127.0.0.1:${intPort}"`,
    'internal_allow = ["127.0.0.1"]', `internal_url = "http://127.0.0.1:${intPort}"`,
    // a 5-minute network cut must not end the session (the default idle close is 5 minutes: docs/phase9/wp6-wp7.md, findings)
    'close_idle_minutes = 15',
    'coedit = true', 'coedit_max_step_kb = 16', 'coedit_grace_s = 3', 'coedit_fsync_ms = 20',
    ...(process.env.DOCS_CLI ? [`coedit_cli = "${process.env.DOCS_CLI.replace(/\\/g, '/')}"`] : []),
    '[[docserver.providers]]', 'name = "docsapi"', 'issuer = "docsapi"', 'compat = "docsapi"', `secret_file = "${f('provider-secret')}"`,
    `fetch_allow = [{ url = "http://127.0.0.1:${hostPort}", internal = true }]`, `callback_allow = [{ url = "http://127.0.0.1:${hostPort}", internal = true }]`,
    `frame_origins = ["${HOST}"]`, 'edit_types = ["docx"]', 'history = "session"',
  ].join('\n');
  fs.writeFileSync(path.join(dir, 'api.toml'), toml);
  await startDs();
  browser = await chromium.launch({ args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist', '--enable-webgl'] });
  fs.mkdirSync(SHOTS, { recursive: true });
});
test.afterAll(async () => {
  await browser?.close();
  await stopDs();
  host?.kill();
  fs.rmSync(dir, { recursive: true, force: true });
});

type Probe = { room: boolean; seq: number; pending: number; online: boolean; slot: number; text: string; hash: string; comments: number; tables: number;
  carets: { name: string; line: number[] | null; rects: number }[]; stats: Record<string, number>; lastRun: { id: string; ok: boolean; error: string | null; n: number } | null;
  peers: Record<string, unknown>; focus: unknown; sentGroups: number; n: number };
type Tab = { ctx: BrowserContext; page: Page; ed: Frame; wr: Frame; name: string; problems: string[] };

let roomN = 0;
const newKey = () => `coedit_${Date.now().toString(36)}_${roomN++}`;
// the co-edit build's test seams exist only when the page's storage asks for them (docs-coedit-web web.rs)
async function context() {
  const ctx = await browser.newContext({ viewport: { width: 1200, height: 800 } });
  await ctx.addInitScript(() => { try { localStorage.setItem('wordcraft.coeditTest', '1'); } catch { /* no storage */ } });
  return ctx;
}
async function open(key: string, user: string, name: string, mode = 'edit', doc = 'sample.docx'): Promise<Tab> {
  const ctx = await context();
  const page = await ctx.newPage();
  const problems: string[] = [];
  page.on('pageerror', (e) => problems.push('pageerror: ' + e.message));
  page.on('console', (m) => { if (m.type() === 'error' || /Content Security Policy|Refused to/i.test(m.text())) problems.push(m.text()); });
  page.on('response', (r) => { if (r.status() >= 400) console.log(`[${name}] ${r.status()} ${r.request().method()} ${r.url().replace(/\?.*$/, '')}${r.url().includes('seq=') ? ' (seq)' : ''}`); });
  // WP9: every text the wrapper's status line shows (a notice is shown for a few seconds only)
  await page.addInitScript(() => {
    const w = window as any; w.__notes = [];
    new MutationObserver(() => { const s = document.querySelector('body > p')?.textContent; if (s && w.__notes[w.__notes.length - 1] !== s) w.__notes.push(s); })
      .observe(document, { subtree: true, childList: true, characterData: true });
  });
  await page.goto(`${HOST}/host?doc=${doc}&mode=${mode}&key=${key}&user=${user}&uname=${encodeURIComponent(name)}`);
  await expect.poll(() => page.locator('body').getAttribute('data-state'), { timeout: 120_000 }).toMatch(/ready|error/);
  expect(`${await page.locator('body').getAttribute('data-state')}|${await page.locator('#detail').textContent()}`).toBe('ready|');
  const ed = page.frames().find((f) => f.url().startsWith(`${DS}/docs-coedit/`))!;
  const wr = page.frames().find((f) => f.url().startsWith(`${DS}/ds/editor`))!;
  expect(ed, 'the co-edit build of the editor is loaded').toBeTruthy();
  await expect.poll(async () => (await probe({ ed } as Tab)).room, { timeout: 60_000 }).toBe(true);
  return { ctx, page, ed, wr, name, problems };
}
/// a fresh answer: one made by a frame after this call (the seam answers with the last frame's and asks the next one for a new one)
async function probe(t: Pick<Tab, 'ed'>): Promise<Probe> {
  const n0 = JSON.parse(await t.ed.evaluate(() => (window as any).__coeditProbe())).n ?? -1;
  for (let i = 0; i < 200; i++) {
    const p = JSON.parse(await t.ed.evaluate(() => (window as any).__coeditProbe()));
    if ((p.n ?? -1) > n0) return p;
    await new Promise((r) => setTimeout(r, 10));
  }
  throw new Error('no fresh probe answer');
}
/// a command with parameters; waits for this run's own answer (the run counter), not an earlier one of the same id
const run = async (t: Tab, id: string, params: object = {}) => {
  const before = (await probe(t)).lastRun?.n ?? 0;
  await t.ed.evaluate(([i, p]) => (window as any).__coeditRun(i, p), [id, JSON.stringify(params)] as const);
  await expect.poll(async () => (await probe(t)).lastRun?.n ?? 0, { timeout: 15_000 }).toBeGreaterThan(before);
  return (await probe(t)).lastRun!;
};
const focus = async (t: Tab) => { await t.ed.locator('canvas').first().click({ position: { x: 600, y: 300 } }); await t.page.waitForTimeout(250); };
/// type into the editor that has the focus; a first keystroke lost to focus is typed again (the canvas takes keys only once focused)
async function typeIn(t: Tab, text: string, delay = 30) {
  const before = (await probe(t)).text;
  await t.page.keyboard.type(text, { delay });
  const changed = async () => (await probe(t)).text !== before;
  for (let i = 0; i < 20 && !(await changed()); i++) await t.page.waitForTimeout(100);
  if (!(await changed())) { await t.ed.locator('canvas').first().focus(); await t.page.keyboard.type(text, { delay }); }
}
/// every tab holds the same model and nothing is pending
async function converged(tabs: Tab[], timeout = 60_000) {
  await expect.poll(async () => {
    const ps = await Promise.all(tabs.map(probe));
    return ps.every((p) => p.pending === 0 && p.hash === ps[0].hash && p.seq === ps[0].seq) ? 'same' : JSON.stringify(ps.map((p) => [p.seq, p.pending, p.hash, p.online]));
  }, { timeout, intervals: [200, 500, 1000] }).toBe('same');
  return probe(tabs[0]);
}
const closeAll = async (tabs: Tab[]) => { for (const t of tabs) await t.ctx.close(); };
const pct = (a: number[], q: number) => { const s = [...a].sort((x, y) => x - y); return s[Math.min(s.length - 1, Math.floor(q * s.length))]; };

test('two tabs: typing at once, formatting, a table and a comment converge; presence, users strip, latency', async () => {
  const key = newKey();
  const a = await open(key, 'ua', 'Alice');
  const b = await open(key, 'ub', 'Bob');
  await a.page.screenshot({ path: path.join(SHOTS, 'before-a.png') });
  // typing at once: Alice at the start, Bob at the end
  await focus(a); await run(a, 'caret.docStart');
  await focus(b); await run(b, 'caret.docEnd');
  await Promise.all([typeIn(a, 'Alpha one ', 40), typeIn(b, ' bravo two', 40)]);
  let p = await converged([a, b]);
  expect(p.text.startsWith('Alpha one '), p.text).toBe(true);
  // (the editor's autocorrect capitalises a sentence start: compared without case)
  expect(p.text.toLowerCase(), 'both bursts whole (no interleaving)').toContain(' bravo two');

  // presence: each sees the other's caret with the name; the users strip names the other
  await expect.poll(async () => (await probe(a)).carets.map((c) => c.name + (c.line ? ':line' : '')), { timeout: 15_000 }).toEqual(['Bob:line']);
  // where Alice holds Bob's caret is where Bob's caret is (review M4: not moved twice through his own typing)
  const bobSlot = String((await probe(b)).slot);
  const pa = await probe(a), pb = await probe(b);
  console.log('carets:', JSON.stringify({ alice: (pa as any).caretState, aliceHoldsBob: pa.peers[bobSlot], bob: (pb as any).caretState, bobFocus: pb.focus }));
  await expect.poll(async () => JSON.stringify((await probe(a)).peers[bobSlot]), { timeout: 15_000 }).toBe(JSON.stringify((await probe(b)).focus));
  await expect.poll(async () => (await probe(b)).carets.map((c) => c.name), { timeout: 15_000 }).toEqual(['Alice']);
  await expect(a.wr.locator('#co-strip li')).toHaveText(['Bob']);
  await expect(a.wr.locator('#co-net')).toHaveText('Connected');

  // remote apply latency: Alice types one character, Bob's model has it (the probe polls every frame request)
  const lat: number[] = [], ack: number[] = [];
  await focus(a); await run(a, 'caret.docEnd');
  for (let i = 0; i < 20; i++) {
    const before = (await probe(b)).text.length;
    const t0 = Date.now();
    await a.page.keyboard.type(String.fromCharCode(97 + (i % 26)));
    await expect.poll(async () => (await probe(b)).text.length, { timeout: 10_000, intervals: [5] }).toBeGreaterThan(before);
    lat.push(Date.now() - t0);
    await expect.poll(async () => (await probe(a)).pending, { timeout: 10_000, intervals: [5] }).toBe(0);
    ack.push(Date.now() - t0);
  }
  const remote = { p50: pct(lat, 0.5), p95: pct(lat, 0.95), max: Math.max(...lat), n: lat.length };
  const acked = { p50: pct(ack, 0.5), p95: pct(ack, 0.95), max: Math.max(...ack), n: ack.length };
  record('remoteVisibleMs', remote); record('ackMs', acked);
  console.log('latency (this PC, loopback, swiftshader):', JSON.stringify({ remote, ack: acked }));

  // formatting: Alice bolds the first word while Bob types in the second paragraph
  await focus(a); await run(a, 'caret.docStart'); await a.page.keyboard.press('Shift+Control+ArrowRight');
  await Promise.all([run(a, 'format.bold'), (async () => { await focus(b); await run(b, 'caret.docEnd'); await typeIn(b, ' plus', 30); })()]);
  p = await converged([a, b]);
  expect(p.text.toLowerCase()).toContain('plus');
  // a table (Bob) and a comment on a selection (Alice), at once
  await focus(b); await run(b, 'caret.docEnd');
  await focus(a); await run(a, 'caret.docStart'); await a.page.keyboard.press('Shift+Control+ArrowRight');
  const [tb, cm] = await Promise.all([run(b, 'insert.table', { rows: 2, cols: 3 }), run(a, 'review.newComment', { text: 'Alice notes this' })]);
  expect([tb.ok, cm.ok], JSON.stringify([tb, cm])).toEqual([true, true]);
  // Bob types in the first cell of the table he just made; Alice's comment travels at the same time
  await typeIn(b, 'cell', 30);
  p = await converged([a, b]);
  expect([p.tables, p.comments]).toEqual([1, 1]);
  // Bob's caret in the cell he typed in, as Alice holds it, equals his own
  await expect.poll(async () => JSON.stringify((await probe(a)).peers[bobSlot]), { timeout: 15_000 }).toBe(JSON.stringify((await probe(b)).focus));
  expect(p.text.toLowerCase()).toContain('cell');
  await a.page.screenshot({ path: path.join(SHOTS, 'after-a-presence.png') });
  await b.page.screenshot({ path: path.join(SHOTS, 'after-b-presence.png') });

  // Open and New are refused in a room
  const nw = await run(a, 'file.new');
  expect(nw.ok).toBe(false);
  expect(nw.error).toContain('not available');

  // a save in the room: callback 6; then both close and the host gets the final file (status 2) with both users' text
  const s0 = await (await fetch(`http://127.0.0.1:${hostPort}/state`)).json();
  await a.page.evaluate(() => (window as any).__editor.requestSave());
  // with the engine tool the server builds the saved file itself (a subprocess): slower on a loaded machine
  await expect.poll(() => a.page.locator('body').getAttribute('data-state'), { timeout: 90_000 }).toBe('saved');
  for (const t of [a, b]) {
    await t.page.evaluate(() => (window as any).__editor.close());
    await expect.poll(() => t.page.locator('body').getAttribute('data-state'), { timeout: 30_000 }).toBe('closed');
  }
  await expect.poll(async () => (await (await fetch(`http://127.0.0.1:${hostPort}/state`)).json()).received.slice(s0.received.length).map((r: any) => r.status).includes(2), { timeout: 60_000 }).toBe(true);
  const final = Buffer.from(await (await fetch(`http://127.0.0.1:${hostPort}/download?doc=sample.docx`)).arrayBuffer());
  const xml = documentXml(final);
  const st = await (await fetch(`http://127.0.0.1:${hostPort}/state`)).json();
  console.log('callbacks:', JSON.stringify(st.received.slice(s0.received.length)), 'final text:', (xml.match(/<w:t[^>]*>[^<]*/g) ?? []).map((x) => x.replace(/<w:t[^>]*>/, '')).join('').slice(0, 300));
  for (const w of ['Alpha', 'ravo', 'plus', 'ell']) expect(xml, w).toContain(w);
  expect(xml).toContain('<w:tbl>');
  expect(a.problems.concat(b.problems)).toEqual([]);
  await closeAll([a, b]);
});

test('IME: remote typing waits while a composition is open and lands after the commit', async () => {
  const key = newKey();
  const a = await open(key, 'ua', 'Alice');
  const b = await open(key, 'ub', 'Bob');
  await focus(a); await run(a, 'caret.docStart');
  const cdp = await a.ctx.newCDPSession(a.page);
  await cdp.send('Input.imeSetComposition', { text: 'кам', selectionStart: 3, selectionEnd: 3 });
  const held = await probe(a);   // fresh: made after the composition opened
  await focus(b); await run(b, 'caret.docEnd');
  await typeIn(b, ' remote', 30);
  await expect.poll(async () => (await probe(b)).pending, { timeout: 15_000 }).toBe(0);
  await new Promise((r) => setTimeout(r, 1000));
  const during = await probe(a);
  record('ime', { heldWhileComposing: during.seq === held.seq, seqBefore: held.seq, seqDuring: during.seq });
  await cdp.send('Input.insertText', { text: 'камера' });
  const p = await converged([a, b]);
  expect(p.text).toContain('remote');
  expect(p.text).toContain('камера');
  expect(during.seq, 'no remote group applied during the composition').toBe(held.seq);
  await closeAll([a, b]);
});

test(`three tabs: one is offline for ${CUT_S} s while all type (C14 live); offline status; converge on reconnect`, async () => {
  test.setTimeout((CUT_S + 400) * 1000);
  const key = newKey();
  const [a, b, c] = [await open(key, 'ua', 'Alice'), await open(key, 'ub', 'Bob'), await open(key, 'uc', 'Carol')];
  await focus(c); await run(c, 'caret.docEnd'); await typeIn(c, ' [C:', 20);
  await converged([a, b, c]);
  await c.ctx.setOffline(true);
  await expect(c.wr.locator('#co-net')).toHaveText(/Offline/, { timeout: 30_000 });
  await c.page.screenshot({ path: path.join(SHOTS, 'offline-c.png') });
  const words: string[] = [];
  const t0 = Date.now();
  let i = 0;
  while (Date.now() - t0 < CUT_S * 1000) {
    const w = `w${i}`;
    words.push(w);
    await focus(c); await run(c, 'caret.docEnd'); await typeIn(c, w + ' ', 15);
    await focus(a); await run(a, 'caret.docStart'); await typeIn(a, `a${i} `, 15);
    if (i % 3 === 0) { await focus(b); await run(b, 'caret.docStart'); await b.page.keyboard.press('Delete'); }
    i++;
    await new Promise((r) => setTimeout(r, Math.max(0, Math.min(5000, CUT_S * 1000 - (Date.now() - t0)))));
  }
  const pend = (await probe(c)).pending;
  await c.ctx.setOffline(false);
  const p = await converged([a, b, c], 180_000);
  const cs = await probe(c);
  const lost = words.filter((w) => !new RegExp(`\\b${w}\\b`).test(p.text.toLowerCase()));
  const c14 = { cutS: CUT_S, offlineGroups: pend, wordsTyped: words.length, wordsMissing: lost.length, dropped: cs.stats.dropped, notices: cs.stats.notices, rebases: cs.stats.rebases, failed: cs.stats.failed };
  record('c14', c14);
  console.log('C14 live:', JSON.stringify(c14));
  // nothing lost silently: every word Carol typed offline is there, or was told in her notice panel
  const told = await c.wr.locator('#co-notice textarea').evaluateAll((els) => els.map((e) => (e as HTMLTextAreaElement).value).join(' '));
  expect(lost.filter((w) => !new RegExp(`\\b${w}\\b`, 'i').test(told))).toEqual([]);
  await expect(c.wr.locator('#co-net')).toHaveText('Connected');
  await c.page.screenshot({ path: path.join(SHOTS, 'reconnected-c.png') });
  await closeAll([a, b, c]);
});

test('server restart mid-session: both tabs reconnect, the edits made while it was down converge', async () => {
  const key = newKey();
  const a = await open(key, 'ua', 'Alice');
  const b = await open(key, 'ub', 'Bob');
  await focus(a); await run(a, 'caret.docEnd'); await typeIn(a, ' before', 20);
  await converged([a, b]);
  await stopDs();
  await expect(a.wr.locator('#co-net')).toHaveText(/Offline/, { timeout: 30_000 });
  await typeIn(a, ' during', 20);
  await focus(b); await run(b, 'caret.docStart'); await typeIn(b, 'Bob-down ', 20);
  const t0 = Date.now();
  await startDs();
  const p = await converged([a, b], 120_000);
  record('restart', { reconvergeMs: Date.now() - t0 });
  for (const w of ['before', 'during', 'bob-down']) expect(p.text.toLowerCase()).toContain(w);
  await closeAll([a, b]);
});

test('drops are reported: text typed into a paragraph another user deleted (C6), and a refused large paste', async () => {
  const key = newKey();
  const a = await open(key, 'ua', 'Alice');
  const b = await open(key, 'ub', 'Bob');
  // a second paragraph to delete
  await focus(a); await run(a, 'caret.docEnd'); await a.page.keyboard.press('Enter'); await typeIn(a, 'doomed paragraph', 20);
  await converged([a, b]);
  await b.ctx.setOffline(true);
  await expect(b.wr.locator('#co-net')).toHaveText(/Offline/, { timeout: 30_000 });
  await focus(b); await run(b, 'caret.docEnd'); await typeIn(b, ' LOSTWORDS', 20);
  // Alice deletes the whole paragraph meanwhile
  await focus(a); await run(a, 'caret.docEnd'); await a.page.keyboard.press('Shift+Home'); await a.page.keyboard.press('Delete'); await a.page.keyboard.press('Backspace');
  await expect.poll(async () => (await probe(a)).pending, { timeout: 15_000 }).toBe(0);
  await b.ctx.setOffline(false);
  const p = await converged([a, b]);
  expect(p.text).not.toContain('LOSTWORDS');
  await expect(b.wr.locator('#co-notice')).toBeVisible({ timeout: 15_000 });
  // the drops of one merge (one group per keystroke) are one text in the panel
  await expect.poll(() => b.wr.locator('#co-notice textarea').evaluateAll((els) => els.map((e) => (e as HTMLTextAreaElement).value).join('|')), { timeout: 15_000 }).toContain('LOSTWORDS');
  await b.page.screenshot({ path: path.join(SHOTS, 'dropped-b.png') });

  // a paste over the server's limit (coedit_max_step_kb = 16 here): refused, taken back out, its text shown to the paster
  const big = 'BIGPASTE ' + 'x'.repeat(24 * 1024);
  await focus(a); await run(a, 'caret.docEnd');
  await a.page.keyboard.insertText(big);
  await expect(a.wr.locator('#co-notice textarea').first()).toHaveValue(/^BIGPASTE/, { timeout: 30_000 });
  const q = await converged([a, b]);
  expect(q.text).not.toContain('BIGPASTE');
  await a.page.screenshot({ path: path.join(SHOTS, 'refused-paste-a.png') });
  await closeAll([a, b]);
});

test('long poll: a tab whose WebSocket never gets through (a proxy without Upgrade) co-edits over the long poll', async () => {
  const key = newKey();
  const a = await open(key, 'ua', 'Alice');
  // the second tab's sockets are closed before any server message, as by a proxy that refuses the upgrade
  const ctx = await context();
  await ctx.routeWebSocket(/\/live$/, (ws) => ws.close());
  const page = await ctx.newPage();
  await page.goto(`${HOST}/host?doc=sample.docx&mode=edit&key=${key}&user=up&uname=Poll`);
  await expect.poll(() => page.locator('body').getAttribute('data-state'), { timeout: 120_000 }).toBe('ready');
  const ed = page.frames().find((f) => f.url().startsWith(`${DS}/docs-coedit/`))!;
  const wr = page.frames().find((f) => f.url().startsWith(`${DS}/ds/editor`))!;
  const p: Tab = { ctx, page, ed, wr, name: 'Poll', problems: [] };
  await expect(wr.locator('body')).toHaveAttribute('data-coedit-transport', 'poll', { timeout: 60_000 });
  await focus(p); await run(p, 'caret.docEnd'); await typeIn(p, ' polled', 30);
  await focus(a); await run(a, 'caret.docStart'); await typeIn(a, 'socket ', 30);
  const q = await converged([a, p]);
  expect(q.text.toLowerCase()).toContain('polled');
  expect(q.text.toLowerCase()).toContain('socket');
  await closeAll([a, p]);
});

test('closing: an editor that is not the last sends its edits first; the last one, with a copy over 60 KiB, closes through /autosave?seq= and the final file holds its last edit', async () => {
  const key = newKey();
  const a = await open(key, 'ua', 'Alice', 'edit', 'large.docx');
  const b = await open(key, 'ub', 'Bob', 'edit', 'large.docx');
  // Alice types a burst and closes at once: the wrapper waits for her groups (review H1), so Bob gets every letter
  await focus(a); await run(a, 'caret.docStart'); await typeIn(a, 'Q', 20);
  await a.page.keyboard.type('ALICELEAVES ', { delay: 5 });
  await a.page.evaluate(() => (window as any).__editor.close());
  await expect.poll(() => a.page.locator('body').getAttribute('data-state'), { timeout: 60_000 }).toBe('closed');
  await expect.poll(async () => (await probe(b)).text.toLowerCase(), { timeout: 30_000 }).toContain('aliceleaves');
  // Bob, the last editor, types and closes: his copy is over the keepalive budget, so it goes as /autosave?seq= and the close has no body
  const reqs: string[] = [];
  b.page.on('request', (r) => { if (/\/ds\/session\/[^/]+\/(autosave|close)/.test(r.url())) reqs.push(`${r.url().replace(/^.*\/(autosave|close)/, '$1')} ${r.postDataBuffer()?.length ?? 0}`); });
  await focus(b); await run(b, 'caret.docStart'); await typeIn(b, 'BOBFINALMARK ', 20);
  await expect.poll(async () => (await probe(b)).pending, { timeout: 30_000 }).toBe(0);
  const s0 = (await (await fetch(`http://127.0.0.1:${hostPort}/state`)).json()).received.length;
  await b.page.evaluate(() => (window as any).__editor.close());
  await expect.poll(() => b.page.locator('body').getAttribute('data-state'), { timeout: 60_000 }).toBe('closed');
  console.log('close requests (Bob):', JSON.stringify(reqs));
  expect(reqs.some((r) => /^autosave\?seq=\d+ \d{5,}/.test(r)), 'the copy went as a seq-tagged recovery copy').toBe(true);
  expect(reqs.some((r) => /^close(\?seq=\d+)? 0$/.test(r)), 'the close itself has no body').toBe(true);
  await expect.poll(async () => (await (await fetch(`http://127.0.0.1:${hostPort}/state`)).json()).received.slice(s0).map((r: any) => r.status).includes(2), { timeout: 60_000 }).toBe(true);
  const xml = documentXml(Buffer.from(await (await fetch(`http://127.0.0.1:${hostPort}/download?doc=large.docx`)).arrayBuffer()));
  expect(xml).toContain('ALICELEAVES');
  expect(xml).toContain('BOBFINALMARK');
  record(process.env.DOCS_CLI ? 'closeWithCli' : 'closeWithoutCli', { requests: reqs });
  await closeAll([a, b]);
});

test('a view-only member sees the edits live and sends nothing', async () => {
  const key = newKey();
  const a = await open(key, 'ua', 'Alice');
  const v = await open(key, 'uv', 'Viewer', 'view');
  await focus(a); await run(a, 'caret.docEnd'); await typeIn(a, ' live', 20);
  // the viewer's own copy is marked read only (a local setting the host bridge puts on it), so compare the text, not the model hash
  await expect.poll(async () => (await probe(v)).text, { timeout: 30_000 }).toBe((await probe(a)).text);
  await focus(v); await v.page.keyboard.type('nope');
  await new Promise((r) => setTimeout(r, 1500));
  const pv = await probe(v), pa = await probe(a);
  expect(pv.text).not.toContain('nope');
  expect(pv.text).toBe(pa.text);
  expect(pv.text).toContain('live');
  // nothing went out and nothing was refused: the viewer's typing never reached the wire
  expect([pv.sentGroups, pv.stats.refused]).toEqual([0, 0]);
  await closeAll([a, v]);
});

// WP9 (PLAN 10.3, O5): a protected document (Restrict Editing, `w:documentProtection` enforced) has one editor. The first holds the edit; a later
// joiner opens view-only with the notice, sees the first one's edits live, and its typing never reaches the wire. The server enforces it (the
// room refuses a later joiner's steps as `protected`: `room.rs` tests); the client part is what is checked here.
test('a protected document: the second editor opens view-only with the notice and sees the first editor live', async () => {
  const key = newKey();
  const a = await open(key, 'ua', 'Alice', 'edit', 'protected.docx');
  const b = await open(key, 'ub', 'Bob', 'edit', 'protected.docx');
  const notes = await b.wr.evaluate(() => (window as any).__notes as string[]);
  expect(notes.some((n) => /protected/i.test(n)), `the notice: ${JSON.stringify(notes)}`).toBe(true);
  expect((await a.wr.evaluate(() => (window as any).__notes as string[])).some((n) => /protected/i.test(n)), 'the first editor gets no notice').toBe(false);
  // the first editor types (tracked changes are what the protection allows) and the second sees it
  await focus(a); await run(a, 'caret.docEnd'); await typeIn(a, ' ALICEWRITES', 20);
  await expect.poll(async () => (await probe(b)).text, { timeout: 30_000 }).toContain('ALICEWRITES');
  await focus(b); await b.page.keyboard.type('BOBNOPE', { delay: 20 });
  await b.page.waitForTimeout(1500);
  const [pa, pb] = [await probe(a), await probe(b)];
  expect(pb.text).not.toContain('BOBNOPE');
  expect(pb.text).toBe(pa.text);
  expect([pb.sentGroups, pb.stats.refused]).toEqual([0, 0]);
  expect(pa.text).not.toContain('BOBNOPE');
  record('protected', { notes, sentGroupsBob: pb.sentGroups, seq: pa.seq });
  await closeAll([a, b]);
});

// WP9 (PLAN 10.4, F17): a plugin run by one user while another types. The invocation holds the remote groups until the page has answered, so the
// text-map apply is not refused as stale; the plugin's own steps then go out as the user's and the held ones are applied under them.
test('the uz-translit plugin run during remote typing applies once, correctly, on every replica and in the saved file', async () => {
  test.skip(!fs.existsSync(PLUGIN_WASM), `no plugin module at ${PLUGIN_WASM}`);
  const sha = (b: Buffer | string) => crypto.createHash('sha256').update(b).digest('hex');
  const SIGN = path.join(ROOT, 'ci/plugins/signing');
  const seed = Buffer.from(fs.readFileSync(path.join(SIGN, 'test-a.seed'), 'utf8').trim(), 'hex');
  const pkcs8 = crypto.createPrivateKey({ key: Buffer.concat([Buffer.from('302e020100300506032b657004220420', 'hex'), seed]), format: 'der', type: 'pkcs8' });
  const pub = fs.readFileSync(path.join(SIGN, 'test-a.pub'), 'utf8').trim();
  const pkg = path.join(dir, 'plugins/uz-translit/1.0.0');
  fs.mkdirSync(pkg, { recursive: true });
  const w = fs.readFileSync(PLUGIN_WASM), manifest = fs.readFileSync(path.join(ROOT, 'plugins/uz-translit/plugin.toml'), 'utf8');
  fs.writeFileSync(path.join(pkg, 'plugin.toml'), manifest); fs.writeFileSync(path.join(pkg, 'plugin.wasm'), w);
  const msg = `plugin-package-signature-v1\nplugin.toml ${sha(manifest)}\nplugin.wasm ${sha(w)}\n`;
  fs.writeFileSync(path.join(pkg, 'SIGNATURE'), `ed25519 ${pub} ${crypto.sign(null, Buffer.from(msg), pkcs8).toString('hex')}\n`);
  const plain = toml;
  await stopDs();
  // the provider's `plugins` key belongs to the [[docserver.providers]] table, which is the last one of the file
  fs.writeFileSync(path.join(dir, 'api.toml'), `${plain}\nplugins = [{ id = "uz-translit", version = "1.0.0", sha256 = "${sha(w)}" }]\n[docserver.plugins]\ndir = "${path.join(dir, 'plugins').replace(/\\/g, '/')}"\ntrusted_keys = ["${pub}"]\n`);
  await startDs();
  try {
    const key = newKey();
    const a = await open(key, 'ua', 'Alice');
    const b = await open(key, 'ub', 'Bob');
    expect((await probe(a)).text).toMatch(/Shahar/);
    await expect.poll(() => a.wr.evaluate(() => (window as any).PluginHost?.last?.plugins.map((p: any) => p.d.id)), { timeout: 60_000 }).toEqual(['uz-translit']);
    // the editor knows the plugin's commands once the page host's register message has crossed: a run before that is refused (`ok` false) and is sent again
    const cmd = async (t: Tab) => {
      for (let i = 0; i < 60; i++) {
        const r = await run(t, 'plugin.uz-translit.toCyrillic');
        if (r.ok) return;
        await t.page.waitForTimeout(500);
      }
      throw new Error('the plugin command was never accepted');
    };
    // Bob types digits (the plugin leaves them alone) all through the invocation: the Worker's load alone takes seconds
    await focus(b); await run(b, 'caret.docStart');
    const DIGITS = '0123456789'.repeat(5);
    const typing = b.page.keyboard.type(DIGITS, { delay: 120 });
    await b.page.waitForTimeout(600);
    await cmd(a);
    await typing;
    // the plugin ran (the document is Cyrillic on both) and the digits are all there once
    await expect.poll(async () => (await probe(a)).text, { timeout: 90_000 }).not.toMatch(/Shahar/);
    const p = await converged([a, b], 90_000);
    expect(p.text).toContain('Шаҳар');
    const [pa, pb] = [await probe(a), await probe(b)];
    expect(pb.hash).toBe(pa.hash);
    expect(pa.text.match(/\d/g)?.length, 'every digit once').toBe(DIGITS.length);
    // (sample.docx carries what the earlier specs saved into it: only the fixture's own Latin words are checked)
    expect(pa.text).not.toMatch(/Shahar|Chiroyli|Splitting|Chilonzor|Yoqub/i);
    const said = await a.wr.evaluate(() => (window as any).__notes as string[]);
    expect(said.some((n) => /Plugin stopped|could not finish/i.test(n)), `the plugin was not refused: ${JSON.stringify(said)}`).toBe(false);
    // the saved file (both close, the host keeps the last copy) holds the same
    await a.page.evaluate(() => (window as any).__editor.close());
    await expect.poll(() => a.page.locator('body').getAttribute('data-state'), { timeout: 60_000 }).toBe('closed');
    const s0 = (await (await fetch(`http://127.0.0.1:${hostPort}/state`)).json()).received.length;
    await b.page.evaluate(() => (window as any).__editor.close());
    await expect.poll(() => b.page.locator('body').getAttribute('data-state'), { timeout: 60_000 }).toBe('closed');
    await expect.poll(async () => (await (await fetch(`http://127.0.0.1:${hostPort}/state`)).json()).received.slice(s0).map((r: any) => r.status).includes(2), { timeout: 60_000 }).toBe(true);
    const xml = documentXml(Buffer.from(await (await fetch(`http://127.0.0.1:${hostPort}/download?doc=sample.docx`)).arrayBuffer()));
    expect(xml).toContain('Шаҳар');
    expect(xml.replace(/<[^>]+>/g, '').match(/\d/g)?.length).toBe(DIGITS.length);
    record('pluginDuringRemoteTyping', { digits: DIGITS.length, hash: pa.hash, seq: pa.seq, rebases: [pa.stats.rebases, pb.stats.rebases] });
    await closeAll([a, b]);
  } finally {
    await stopDs();
    fs.writeFileSync(path.join(dir, 'api.toml'), plain);
    await startDs();
  }
});
