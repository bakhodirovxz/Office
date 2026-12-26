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
  // one fresh copy per review test: the host keeps the saved file of an earlier test under its name
  for (const n of ['review-a', 'review-b', 'review-c', 'review-d', 'review-e']) fs.copyFileSync(DOCX, path.join(dir, `docs/${n}.docx`));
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

type Probe = { commentList: { id: number; author: string; date: string; parent: number | null; resolved: boolean; text: string; anchored: boolean }[];
  revisions: { id: number; kind: string; author: string; date: string }[]; tracked: number; room: boolean; seq: number; pending: number; online: boolean; slot: number; text: string; hash: string; comments: number; tables: number;
  carets: { name: string; line: number[] | null; rects: number }[]; stats: Record<string, number>; lastRun: { id: string; ok: boolean; error: string | null; n: number } | null;
  peers: Record<string, unknown>; focus: unknown; sentGroups: number; n: number };
type Tab = { ctx: BrowserContext; page: Page; ed: Frame; wr: Frame; name: string; problems: string[] };

let roomN = 0;
const newKey = () => `coedit_${Date.now().toString(36)}_${roomN++}`;
// the co-edit build's test seams exist only when the page's storage asks for them (docs-coedit-web web.rs)
async function context(skewDays = 0) {
  const ctx = await browser.newContext({ viewport: { width: 1200, height: 800 } });
  await ctx.addInitScript(() => { try { localStorage.setItem('wordcraft.coeditTest', '1'); } catch { /* no storage */ } });
  // a browser clock that is wrong: the server's time, not this one, is what a comment or a revision carries (WP8)
  if (skewDays) await ctx.addInitScript((d) => { const now = Date.now.bind(Date); Date.now = () => now() + d * 86_400_000; }, skewDays);
  return ctx;
}
async function open(key: string, user: string, name: string, mode = 'edit', doc = 'sample.docx', skewDays = 0): Promise<Tab> {
  const ctx = await context(skewDays);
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

// WP10 F10 (seed 2, 86 groups): what Bob typed into a header he had made while offline was dropped at the merge, though nobody had touched it
test('text typed offline into a header and a footnote made offline stays when another user typed meanwhile (WP10 F10)', async () => {
  const key = newKey();
  const a = await open(key, 'ua', 'Alice');
  const b = await open(key, 'ub', 'Bob');
  await converged([a, b]);
  await b.ctx.setOffline(true);
  await expect(b.wr.locator('#co-net')).toHaveText(/Offline/, { timeout: 30_000 });
  await focus(b);
  for (const id of ['references.footnote', 'insert.createHeader']) {
    expect((await run(b, id)).ok, id).toBe(true);
    for (const text of ['kept', ' ', 'words']) expect((await run(b, 'text.insert', { text })).ok).toBe(true);
  }
  expect((await probe(b)).pending).toBeGreaterThan(6);
  await focus(a); await run(a, 'caret.docEnd'); await typeIn(a, ' meanwhile', 20);
  await expect.poll(async () => (await probe(a)).pending, { timeout: 15_000 }).toBe(0);
  await b.ctx.setOffline(false);
  const p = await converged([a, b]);
  expect(p.text).toContain('meanwhile');
  expect((await probe(b)).stats.dropped, 'steps dropped at the merge').toBe(0);
  await expect(b.wr.locator('#co-notice textarea')).toHaveCount(0);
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

// WP10 F3 (docs/phase9/wp10.md): a long-poll member that comes back after the room's snapshot moved the records it lacks to the archive is
// refused at its hello (`resync`) and must reload the document, as a socket member does. Before the fix the poll path took the 409 for a
// network failure and asked again every 10 s for good: the phone of WP10 run 2 stayed offline to the end. The room snapshots at an eighth
// of `coedit_max_log_mb` (1 here: 128 KiB), built by the engine tool, so this needs DOCS_CLI.
test('long poll: back after a snapshot moved what it lacks to the archive, the member reloads instead of asking forever (WP10 F3)', async () => {
  test.skip(!process.env.DOCS_CLI, 'the room makes snapshots only with the engine tool (DOCS_CLI)');
  test.setTimeout(300_000);
  const plain = toml;
  await stopDs();
  fs.writeFileSync(path.join(dir, 'api.toml'), plain.replace('coedit = true', 'coedit = true\ncoedit_max_log_mb = 1'));
  await startDs();
  try {
    const key = newKey();
    const a = await open(key, 'ua', 'Alice');
    const ctx = await context();
    await ctx.routeWebSocket(/\/live$/, (ws) => ws.close());
    const page = await ctx.newPage();
    await page.goto(`${HOST}/host?doc=sample.docx&mode=edit&key=${key}&user=up&uname=Poll`);
    await expect.poll(() => page.locator('body').getAttribute('data-state'), { timeout: 120_000 }).toBe('ready');
    const p: Tab = { ctx, page, ed: page.frames().find((f) => f.url().startsWith(`${DS}/docs-coedit/`))!, wr: page.frames().find((f) => f.url().startsWith(`${DS}/ds/editor`))!, name: 'Poll', problems: [] };
    await expect(p.wr.locator('body')).toHaveAttribute('data-coedit-transport', 'poll', { timeout: 60_000 });
    await converged([a, p]);
    const pSeq = (await probe(p)).seq;
    await ctx.setOffline(true);
    await expect(p.wr.locator('#co-net')).toHaveText(/Offline/, { timeout: 30_000 });
    // Alice pastes 12 x 12 KiB (one group each, under coedit_max_step_kb = 16): the log passes 128 KiB and the room snapshots past pSeq
    const n0 = auditLines().length;
    await focus(a); await run(a, 'caret.docEnd');
    for (let i = 0; i < 12; i++) await a.page.keyboard.insertText(` PASTE${i} ` + 'y'.repeat(12 * 1024));
    await expect.poll(async () => (await probe(a)).pending, { timeout: 60_000 }).toBe(0);
    await expect.poll(() => auditLines().slice(n0).map((l) => JSON.parse(l)).some((l) => l.event === 'coedit.snapshot' && l.stored && l.seq > pSeq), { timeout: 120_000 }).toBe(true);
    await ctx.setOffline(false);
    const q = await converged([a, p], 120_000);
    expect(q.text).toContain('PASTE11');
    record('wp10F3', { pSeqBeforeTheCut: pSeq, head: q.seq });
    await closeAll([a, p]);
  } finally {
    await stopDs();
    fs.writeFileSync(path.join(dir, 'api.toml'), plain);
    await startDs();
  }
});

// WP10 F2 (docs/phase9/wp10.md): back from more than 20 s offline with unsent groups, the answer watchdog (no ack for 20 s while groups are
// pending: the socket is taken as dead) must time the new socket from its welcome, not from the last ack before the cut. Bob's socket goes
// through a route that refuses it during the cut and then holds every server message 7 s (a slow link: longer than the watchdog's 5 s tick).
// WP10 F3b (docs/phase9/wp10.md): right after the browser's `online` event sockets fail while the network comes up, and `/ping` a moment
// later answers: that is not a proxy without Upgrade. Before the fix two such failures switched the member to the long poll for the rest of
// the session; now failures in the first seconds after `online` are not counted, and the member is back on a socket.
test('back online: sockets that fail while the network comes up do not switch to the long poll (WP10 F3b)', async () => {
  const key = newKey();
  const ctx = await context();
  let block = false, blocked = 0;
  await ctx.routeWebSocket(/\/live$/, (ws) => { if (block) { blocked++; ws.close(); } else ws.connectToServer(); });
  const page = await ctx.newPage();
  await page.goto(`${HOST}/host?doc=sample.docx&mode=edit&key=${key}&user=uf&uname=Flaky`);
  await expect.poll(() => page.locator('body').getAttribute('data-state'), { timeout: 120_000 }).toBe('ready');
  const ed = page.frames().find((f) => f.url().startsWith(`${DS}/docs-coedit/`))!;
  const wr = page.frames().find((f) => f.url().startsWith(`${DS}/ds/editor`))!;
  const f: Tab = { ctx, page, ed, wr, name: 'Flaky', problems: [] };
  await expect(wr.locator('body')).toHaveAttribute('data-coedit', 'online', { timeout: 60_000 });
  block = true;
  await ctx.setOffline(true);
  await expect(wr.locator('body')).toHaveAttribute('data-coedit', 'offline', { timeout: 20_000 });
  await ctx.setOffline(false);
  // the network is coming up: the first sockets after the `online` event never open
  await expect.poll(() => blocked, { timeout: 20_000 }).toBeGreaterThanOrEqual(2);
  block = false;
  await expect(wr.locator('body')).toHaveAttribute('data-coedit', 'online', { timeout: 30_000 });
  expect(await wr.locator('body').getAttribute('data-coedit-transport'), `still the socket after ${blocked} failed sockets`).toBe('socket');
  await focus(f); await run(f, 'caret.docEnd'); await typeIn(f, ' back', 30);
  await expect.poll(async () => (await probe(f)).pending, { timeout: 30_000 }).toBe(0);
  await ctx.close();
});

test('back after a long cut with unsent edits, a slow first answer does not drop the new socket (WP10 F2)', async () => {
  test.setTimeout(240_000);
  const key = newKey();
  const a = await open(key, 'ua', 'Alice');
  let cut = false, slow = false, after = 0;
  const live = new Set<{ close: () => Promise<void> }>();
  const ctx = await context();
  await ctx.routeWebSocket(/\/live$/, (ws) => {
    if (cut) { void ws.close(); return; }
    if (slow) after++;
    const srv = ws.connectToServer();
    ws.onMessage((m) => srv.send(m));
    // held in order (records are seq-ordered): each message 7 s after it came while `slow`
    let last = 0;
    srv.onMessage((m) => { if (!slow) return ws.send(m); last = Math.max(last, Date.now() + 7000); setTimeout(() => { try { ws.send(m); } catch { /* closed */ } }, last - Date.now()); });
    ws.onClose(() => { void srv.close(); live.delete(ws); });
    srv.onClose(() => { void ws.close(); });
    live.add(ws);
  });
  const page = await ctx.newPage();
  await page.goto(`${HOST}/host?doc=sample.docx&mode=edit&key=${key}&user=ub&uname=Bob`);
  await expect.poll(() => page.locator('body').getAttribute('data-state'), { timeout: 120_000 }).toBe('ready');
  const b: Tab = { ctx, page, ed: page.frames().find((f) => f.url().startsWith(`${DS}/docs-coedit/`))!, wr: page.frames().find((f) => f.url().startsWith(`${DS}/ds/editor`))!, name: 'Bob', problems: [] };
  await expect.poll(async () => (await probe(b)).room, { timeout: 60_000 }).toBe(true);
  await converged([a, b]);
  // the cut: sockets refused, plain requests fail; Bob types while it lasts
  cut = true;
  await ctx.setOffline(true);
  for (const w of [...live]) await w.close();
  await expect(b.wr.locator('#co-net')).toHaveText(/Offline/, { timeout: 30_000 });
  await focus(b); await run(b, 'caret.docEnd'); await typeIn(b, ' unsent', 30);
  expect((await probe(b)).pending).toBeGreaterThan(0);
  await new Promise((r) => setTimeout(r, 25_000));
  slow = true; cut = false;
  await ctx.setOffline(false);
  // one socket carries it home: the 7 s answer comes long before the 20 s watchdog of the new socket (before the fix the watchdog's next
  // 5 s tick dropped it, timed from the last ack before the cut, and a second socket was needed: 2)
  const p = await converged([a, b], 90_000);
  expect(p.text.toLowerCase()).toContain('unsent');
  record('wp10F2', { socketsAfterTheCut: after });
  expect(after, 'sockets opened after the cut').toBe(1);
  await closeAll([a, b]);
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

// ---- WP8 (docs/phase9/wp8.md): comments and tracked changes under co-editing; the server stamps author and date and enforces the level

const isoNow = (d: string) => Math.abs(Date.parse(d) - Date.now()) < 10 * 60_000;
const selectWord = async (t: Tab, edge: 'docStart' | 'docEnd') => {
  await focus(t); await run(t, `caret.${edge}`);
  await t.page.keyboard.press(edge === 'docStart' ? 'Shift+Control+ArrowRight' : 'Shift+Control+ArrowLeft');
};

test('two users: comment, reply, resolve, delete under the anchor, delete the comment; the server stamps author and date (WP8)', async () => {
  const key = newKey();
  // Alice's clock is a year fast: the date on her comment must be the server's
  const a = await open(key, 'ua', 'Alice', 'edit', 'review-a.docx', 365);
  const b = await open(key, 'ub', 'Bob', 'edit', 'review-a.docx');
  await selectWord(a, 'docStart');
  expect((await run(a, 'review.newComment', { text: 'Alice asks' })).ok).toBe(true);
  let p = await converged([a, b]);
  let pb = await probe(b);
  expect(pb.commentList.length).toBe(1);
  const [c1] = pb.commentList;
  expect([c1.author, c1.text.trim(), c1.anchored, c1.resolved]).toEqual(['Alice', 'Alice asks', true, false]);
  expect(isoNow(c1.date), `server time, not Alice's fast clock: ${c1.date}`).toBe(true);
  expect(c1.id >>> 21, 'an id from Alice\'s own range').toBe((await probe(a)).slot);
  // a reply from Bob (his range, his name, the parent's id)
  expect((await run(b, 'review.reply', { id: c1.id, text: 'Bob answers' })).ok).toBe(true);
  p = await converged([a, b]);
  const reply = (await probe(a)).commentList.find((c) => c.parent === c1.id)!;
  expect([reply.author, reply.text.trim()]).toEqual(['Bob', 'Bob answers']);
  expect(reply.id >>> 21).toBe((await probe(b)).slot);
  // Alice resolves her thread; Bob resolves nothing of hers by accident: author and date stay what the server stamped
  expect((await run(a, 'review.resolveComment', { id: c1.id })).ok).toBe(true);
  await converged([a, b]);
  const resolved = (await probe(b)).commentList.find((c) => c.id === c1.id)!;
  expect([resolved.resolved, resolved.author, resolved.date]).toEqual([true, 'Alice', c1.date]);
  // Bob, an editor, reopens it: the author and date of Alice's comment do not change
  expect((await run(b, 'review.resolveComment', { id: c1.id, value: false })).ok).toBe(true);
  await converged([a, b]);
  const reopened = (await probe(a)).commentList.find((c) => c.id === c1.id)!;
  expect([reopened.resolved, reopened.author, reopened.date]).toEqual([false, 'Alice', c1.date]);
  // delete under the anchor: Bob deletes the commented word while Alice holds the comment; both converge on the same model
  await selectWord(b, 'docStart');
  await b.page.keyboard.press('Delete');
  p = await converged([a, b]);
  console.log('after the delete under the anchor:', JSON.stringify((await probe(a)).commentList.map((c) => [c.id, c.anchored])), JSON.stringify(p.text.slice(0, 40)));
  // Alice deletes the whole thread
  expect((await run(a, 'review.deleteComment', { id: c1.id })).ok).toBe(true);
  p = await converged([a, b]);
  expect(p.comments).toBe(0);
  expect(a.problems.concat(b.problems)).toEqual([]);
  await a.page.screenshot({ path: path.join(SHOTS, 'wp8-comments-a.png') });
  await closeAll([a, b]);
});

test('tracked typing by two users, accept by a third, reject by the third; revisions carry the server\'s author and date (WP8)', async () => {
  const key = newKey();
  const [a, b, c] = [await open(key, 'ua', 'Alice', 'edit', 'review-b.docx', 365), await open(key, 'ub', 'Bob', 'edit', 'review-b.docx'), await open(key, 'uc', 'Carol', 'edit', 'review-b.docx')];
  expect((await run(a, 'review.trackChanges', { value: true })).ok).toBe(true);
  await converged([a, b, c]);
  await focus(a); await run(a, 'caret.docStart'); await typeIn(a, 'ALPHA ', 30);
  await focus(b); await run(b, 'caret.docEnd'); await typeIn(b, ' OMEGA', 30);
  let p = await converged([a, b, c]);
  expect(p.text).toContain('ALPHA');
  expect(p.text).toContain('OMEGA');
  expect((await probe(c)).tracked, 'the typed runs are marked').toBeGreaterThan(0);
  const revs = (await probe(c)).revisions;
  expect(new Set(revs.map((r) => r.author))).toEqual(new Set(['Alice', 'Bob']));
  for (const r of revs) expect(isoNow(r.date), `${r.author} ${r.date}`).toBe(true);
  // the ids come from each author's own range
  const slots = { Alice: (await probe(a)).slot, Bob: (await probe(b)).slot };
  for (const r of revs) expect(r.id >>> 21, r.author).toBe(slots[r.author as 'Alice' | 'Bob']);
  await c.page.screenshot({ path: path.join(SHOTS, 'wp8-tracked-c.png') });
  // Carol accepts Alice's insertion (the words at the start) and rejects Bob's (the words at the end)
  // (two words each way: a selection over text nobody tracked changes nothing, and a word edge may leave a tracked space out)
  await selectWord(c, 'docStart'); await c.page.keyboard.press('Shift+Control+ArrowRight');
  expect((await run(c, 'review.accept')).ok).toBe(true);
  await selectWord(c, 'docEnd'); await c.page.keyboard.press('Shift+Control+ArrowLeft');
  expect((await run(c, 'review.reject')).ok).toBe(true);
  p = await converged([a, b, c]);
  expect(p.text, 'Alice\'s accepted text stays').toContain('ALPHA');
  expect(p.text, 'Bob\'s rejected text is gone').not.toContain('OMEGA');
  // no run is marked as a tracked insertion or deletion any more (the engine keeps the revision records until a save)
  const after = await probe(a);
  console.log('after accept and reject:', JSON.stringify({ text: after.text.slice(0, 60), tracked: after.tracked, revisions: after.revisions }));
  expect(after.tracked, 'no tracked run is left').toBe(0);
  expect(a.problems.concat(b.problems, c.problems)).toEqual([]);
  await closeAll([a, b, c]);
});

/// a session of a given level, joined over the live socket by this test (no editor): what a modified client could send
async function rawSession(key: string, user: string, name: string, perm: 'comment' | 'review') {
  const cfg = await (await fetch(`${HOST}/config?doc=review-c.docx&key=${key}&user=${user}&uname=${name}&perm=${perm}`)).json();
  const r = await fetch(`${DS}/ds/session`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ origin: HOST, config: cfg }) });
  expect(r.status, await r.clone().text()).toBe(200);
  const s = await r.json();
  // the document is read once before the room is joined (the session's first version, as the editor does)
  expect((await fetch(`${DS}/ds/session/${s.sid}/document`, { headers: { Authorization: `Bearer ${s.token}` } })).status).toBe(200);
  const msgs: any[] = [];
  let closed = false;
  const ws = new WebSocket(`ws://127.0.0.1:${dsPort}/ds/session/${s.sid}/live`);
  ws.onmessage = (e) => msgs.push(JSON.parse(String(e.data)));
  ws.onclose = () => { closed = true; };
  await new Promise<void>((ok, bad) => { ws.onopen = () => ok(); ws.onerror = () => bad(new Error('socket')); });
  ws.send(JSON.stringify({ t: 'hello', token: s.token, seq: 0 }));
  const wait = async (t: string) => { await expect.poll(() => msgs.some((m) => m.t === t), { timeout: 20_000 }).toBe(true); return msgs.splice(msgs.findIndex((m) => m.t === t), 1)[0]; };
  const welcome = await wait('welcome');
  const send = (cseq: number, steps: object[], base = 0, prev = 0) => ws.send(JSON.stringify({ t: 'steps', base, cseq, prev, steps: { v: 1, steps } }));
  return { s, ws, msgs, wait, welcome, send, closed: () => closed };
}
const auditLines = () => { try { return fs.readFileSync(path.join(dir, 'data/audit.jsonl'), 'utf8').split('\n').filter(Boolean); } catch { return []; } };

test('a comment session sends its own comments only; a forged author and a text step are refused, audited, and end its socket (WP8)', async () => {
  const key = newKey();
  const a = await open(key, 'ua', 'Alice', 'edit', 'review-c.docx');
  const k = await rawSession(key, 'uk', 'Carol', 'comment');
  expect([k.welcome.edit, k.welcome.level, k.welcome.name]).toEqual([true, 'comment', 'Carol']);
  const id = (k.welcome.client * 2 ** 21) + 1;
  const comment = (author: string, date: string) => ({ commentSet: { id, c: { author, initials: 'C', date, parent: null, resolved: false, part: id + 1 } } });
  const part = { partSet: { id: id + 1, part: { kind: 'comment', blocks: [] } } };
  const anchor = { textIns: { s: 'body', p: [0], off: 0, text: '\u{FFFC}', runs: [{ len: 3 }], objs: [{ type: 'commentStart', id }] } };
  // a valid comment: accepted; the ack carries the logged form with the server's date; Alice's editor shows it
  k.send(1, [part, comment('Carol', '1999-01-01T00:00:00Z'), anchor]);
  const ack = await k.wait('ack');
  const logged = ack.steps.steps.find((s: any) => s.commentSet).commentSet.c;
  expect([logged.author, isoNow(logged.date)]).toEqual(['Carol', true]);
  await expect.poll(async () => (await probe(a)).commentList.map((c) => c.author), { timeout: 30_000 }).toEqual(['Carol']);
  // a forged author: refused, audited, the socket ends
  const n0 = auditLines().length;
  k.send(2, [comment('Alice', '2000-01-01T00:00:00Z')], ack.seq, 1);
  expect((await k.wait('refused')).reason).toBe('forged');
  await expect.poll(() => k.closed(), { timeout: 20_000 }).toBe(true);
  await expect.poll(() => auditLines().slice(n0).filter((l) => /coedit\.refused/.test(l) && /forged/.test(l)).length, { timeout: 20_000 }).toBeGreaterThan(0);
  expect((await probe(a)).commentList.length, 'nothing of the forgery was logged').toBe(1);
  // the same session, a new socket: typing is not a comment
  const k2 = await rawSession(key, 'uk', 'Carol', 'comment');
  k2.send(1, [{ textIns: { s: 'body', p: [0], off: 0, text: 'x', runs: [{ len: 1 }] } }], k2.welcome.head);
  expect((await k2.wait('refused')).reason).toBe('forbidden');
  await expect.poll(() => k2.closed(), { timeout: 20_000 }).toBe(true);
  expect(auditLines().slice(n0).filter((l) => /forbidden/.test(l)).length).toBeGreaterThan(0);
  expect((await probe(a)).text).not.toContain('x\u{FFFC}');
  // a review session: tracked text is allowed, untracked text is not
  const r = await rawSession(key, 'ur', 'Rita', 'review');
  const rid = (r.welcome.client * 2 ** 21) + 1;
  const rev = { revSet: { id: rid, rev: { kind: 'insert', author: 'Rita', date: 'x' } } };
  r.send(1, [rev, { textIns: { s: 'body', p: [0], off: 0, text: 'rev ', runs: [{ len: 4, props: { ins: rid } }] } }], r.welcome.head);
  const rack = await r.wait('ack');
  expect(isoNow(rack.steps.steps[0].revSet.rev.date)).toBe(true);
  await expect.poll(async () => (await probe(a)).text, { timeout: 30_000 }).toContain('rev ');
  expect((await probe(a)).revisions.map((v) => v.author)).toContain('Rita');
  r.send(2, [{ textIns: { s: 'body', p: [0], off: 0, text: 'plain', runs: [{ len: 5 }] } }], rack.seq, 1);
  expect((await r.wait('refused')).reason).toBe('forbidden');
  await expect.poll(() => r.closed(), { timeout: 20_000 }).toBe(true);
  expect(a.problems).toEqual([]);
  await closeAll([a]);
});

// wp8.md limit 1 (Phase 9 follow-up): the editor of a comment or review session opens editable with the commands its level may send, so a
// browser user comments or suggests changes; nothing it does is refused by the server (no `coedit.refused`, the socket stays).
const strip = (x: string) => x.replace(/\u{FFFC}/gu, '');
const refusedSince = (n0: number) => auditLines().slice(n0).filter((l) => /coedit\.refused/.test(l));

test('a comment-only browser session adds a comment the editor sees and cannot type text (wp8.md limit 1)', async () => {
  const key = newKey();
  const n0 = auditLines().length;
  const a = await open(key, 'ua', 'Alice', 'edit', 'review-d.docx');
  const k = await open(key, 'uk', 'Carol', 'edit&perm=comment', 'review-d.docx');
  const notes = await k.wr.evaluate(() => (window as any).__notes as string[]);
  expect(notes.some((n) => /only comment/i.test(n)), `the notice: ${JSON.stringify(notes)}`).toBe(true);
  const before = strip((await probe(a)).text);
  await focus(k); await run(k, 'caret.docEnd'); await k.page.keyboard.type('nope', { delay: 30 });
  await selectWord(k, 'docStart');
  expect((await run(k, 'review.newComment', { text: 'Carol notes' })).ok).toBe(true);
  await expect.poll(async () => (await probe(a)).commentList.map((c) => [c.author, c.text.trim(), c.anchored]), { timeout: 30_000 })
    .toEqual([['Carol', 'Carol notes', true]]);
  const [c1] = (await probe(a)).commentList;
  expect([c1.id >>> 21, isoNow(c1.date)]).toEqual([(await probe(k)).slot, true]);
  expect((await run(k, 'review.reply', { id: c1.id, text: 'and more' })).ok).toBe(true);
  expect((await run(k, 'review.resolveComment', { id: c1.id })).ok).toBe(true);
  await expect.poll(async () => { const l = (await probe(a)).commentList; return [l.length, l.every((c) => c.author === 'Carol'), l.find((c) => c.id === c1.id)?.resolved]; }, { timeout: 30_000 })
    .toEqual([2, true, true]);
  // the keys a user tries: typing, Backspace, Undo; none changes the text, none reaches the wire as a refused group
  await focus(k); await k.page.keyboard.type('more', { delay: 30 }); await k.page.keyboard.press('Backspace'); await k.page.keyboard.press('Control+z');
  await expect.poll(async () => (await probe(k)).pending, { timeout: 30_000 }).toBe(0);
  const pk = await probe(k), pa = await probe(a);
  expect([strip(pk.text), strip(pa.text)]).toEqual([before, before]);
  expect([pk.online, pk.stats.refused, pk.commentList.length]).toEqual([true, 0, 2]);
  expect(refusedSince(n0), 'the server refused nothing and ended no socket').toEqual([]);
  expect(a.problems.concat(k.problems)).toEqual([]);
  await k.page.screenshot({ path: path.join(SHOTS, 'p9-follow-comment-only.png') });
  await closeAll([a, k]);
});

test('a review-only browser session: typing arrives tracked, Backspace over it is blocked with no socket drop, accept and reject unavailable (wp8.md limits 1, 2)', async () => {
  const key = newKey();
  const n0 = auditLines().length;
  const a = await open(key, 'ua', 'Alice', 'edit', 'review-e.docx');
  const r = await open(key, 'ur', 'Rita', 'edit&perm=review', 'review-e.docx');
  const notes = await r.wr.evaluate(() => (window as any).__notes as string[]);
  expect(notes.some((n) => /suggest changes/i.test(n)), `the notice: ${JSON.stringify(notes)}`).toBe(true);
  await focus(r); await run(r, 'caret.docEnd'); await typeIn(r, ' REV', 30);
  await expect.poll(async () => (await probe(a)).text, { timeout: 30_000 }).toContain('REV');
  let pa = await probe(a);
  expect(pa.tracked, 'the typed run is a tracked insertion').toBeGreaterThan(0);
  // one record per typing burst: a pause between keys may start a second one
  expect(pa.revisions.length).toBeGreaterThan(0);
  expect(new Set(pa.revisions.map((v) => v.author))).toEqual(new Set(['Rita']));
  const rs = (await probe(r)).slot;
  expect(pa.revisions.every((v) => isoNow(v.date) && v.id >>> 21 === rs), "server dates, ids in Rita's range").toBe(true);
  // Backspace over its own tracked text: the engine would delete it for real, which the server refuses; the editor takes it back
  await r.page.keyboard.press('Backspace'); await r.page.keyboard.press('Backspace');
  await expect.poll(async () => (await r.wr.evaluate(() => (window as any).__notes as string[])).some((n) => /not allowed/i.test(n)), { timeout: 10_000 }).toBe(true);
  for (const id of ['review.accept', 'review.reject', 'review.acceptAll', 'review.rejectAll']) expect((await run(r, id)).ok, id).toBe(false);
  expect((await run(r, 'review.trackChanges', { value: false })).ok, 'the switch stays on').toBe(false);
  await r.page.keyboard.press('Control+z');
  await expect.poll(async () => (await probe(r)).pending, { timeout: 30_000 }).toBe(0);
  const pr = await probe(r); pa = await probe(a);
  expect(pr.text).toContain('REV');
  expect(pa.text).toBe(pr.text);
  expect([pr.online, pr.stats.refused]).toEqual([true, 0]);
  expect(refusedSince(n0), 'the server refused nothing and ended no socket').toEqual([]);
  expect(a.problems.concat(r.problems)).toEqual([]);
  await r.page.screenshot({ path: path.join(SHOTS, 'p9-follow-review-only.png') });
  await closeAll([a, r]);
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
