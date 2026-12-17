// PLAN phase 9 WP10 (docs/phase9/wp10.md): the co-editing gate harness. Three editors on one document through one document server room for
// a fixed time: two Chromium browsers (Playwright) and Chrome on an Android emulator (CDP over `adb forward`, the soft keyboard driven
// through the emulator console), each driven by its own seeded random edit script (edits.mjs) over its own shaped and cut network
// (net.mjs); at the end every replica's model hash, the server's headless apply of the room log and the saved files are compared
// (check.mjs) and a JSON report is written. All three screens are recorded.
//
//   node ci/coedit/run.mjs --seed 1 [--minutes 10] [--out DIR] [--no-android] [--evidence DIR] [--no-shape] [--no-cut]
// Env: DS_BIN (hoshiya-serve, debug is fine), DIST (dists: docs-web-coedit, shell), DOCS_CLI (docs-cli with coedit-apply, release),
//      PLAYWRIGHT_DIR (a ci/web-smoke with node_modules), AVD_SERIAL (default emulator-5554), AVD_CONSOLE (default 5554),
//      RIG_CDP_PORT (default 9222), ANDROID_CUT (airplane | reset, default airplane).
import { spawn, spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { rng, nextAction, think } from './edits.mjs';
import { proxy } from './net.mjs';
import { fnv, snapshotDoc, readRoomLog, apply, reread, modelDiff, partDiff } from './check.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const args = process.argv.slice(2);
const opt = (n, d) => (args.includes(n) ? args[args.indexOf(n) + 1] : d);
const SEED = Number(opt('--seed', 1));
const MINUTES = Number(opt('--minutes', 10));
const ANDROID = !args.includes('--no-android');
const TARGET = process.env.OFFICE_TARGET ?? 'E:/office-target/p9-gate';
const OUT = path.resolve(opt('--out', path.join(TARGET, 'wp10', `run-s${SEED}-${new Date().toISOString().replace(/[:.]/g, '-')}`)));
const EVIDENCE = opt('--evidence', null);
const EXE = process.platform === 'win32' ? '.exe' : '';
const DS_BIN = process.env.DS_BIN ?? path.join(TARGET, `services/debug/hoshiya-serve${EXE}`);
const DIST = process.env.DIST ?? path.join(TARGET, 'dist');
const DOCS_CLI = process.env.DOCS_CLI ?? path.join(TARGET, `docs/release/docs-cli${EXE}`);
const FIXTURE = path.join(ROOT, 'domains/docs/crates/docs-translit/tests/fixtures/word/01-split-runs.docx');
const SER = process.env.AVD_SERIAL ?? 'emulator-5554';
const CONSOLE_PORT = Number(process.env.AVD_CONSOLE ?? 5554);
const CDP_PORT = Number(process.env.RIG_CDP_PORT ?? 9222);
const ANDROID_CUT = process.env.ANDROID_CUT ?? 'airplane';
const ALIAS = '10.0.2.2'; // the host as the emulator sees it; the desktop browsers map it to their own loopback address
const ADB = path.join(process.env.ANDROID_SDK_ROOT ?? path.join(process.env.LOCALAPPDATA ?? '', 'Android/Sdk'), `platform-tools/adb${EXE}`);
const pwDir = [path.join(ROOT, 'ci/web-smoke'), process.env.PLAYWRIGHT_DIR, 'E:/office-wt/phase-9/ci/web-smoke'].find((d) => d && fs.existsSync(path.join(d, 'node_modules/@playwright/test')));
const { chromium } = createRequire(pwDir + '/')('@playwright/test');

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const t00 = Date.now();
const log = (...a) => { const l = `[${((Date.now() - t00) / 1000).toFixed(1).padStart(7)}] ${a.join(' ')}`; console.log(l); fs.appendFileSync(path.join(OUT, 'run.log'), l + '\n'); };
fs.mkdirSync(OUT, { recursive: true });
for (const d of ['docs', 'saves', 'video', 'shots', 'headless']) fs.mkdirSync(path.join(OUT, d), { recursive: true });

const adb = (...a) => { const r = spawnSync(ADB, ['-s', SER, ...a], { encoding: 'utf8', maxBuffer: 1 << 26 }); if (r.status !== 0) throw new Error(`adb ${a.join(' ')}: ${r.stderr || r.stdout}`); return r.stdout; };
const ash = (cmd) => adb('shell', cmd).replace(/\r/g, '').trim();
const freePort = (host = '127.0.0.1') => new Promise((ok) => { const s = net.createServer().listen(0, host, () => { const p = s.address().port; s.close(() => ok(p)); }); });
/** a port free on every address the proxies listen on */
async function freeOn(hosts) {
  for (;;) {
    const p = await freePort();
    const ok = await Promise.all(hosts.map((h) => new Promise((r) => { const s = net.createServer(); s.once('error', () => r(false)); s.listen(p, h, () => s.close(() => r(true))); })));
    if (ok.every(Boolean)) return p;
  }
}

// ---------------------------------------------------------------- server, host, proxies
const procs = [];
const report = { wp: 'phase9-wp10', seed: SEED, minutes: MINUTES, started: new Date().toISOString(), machine: { cpus: os.cpus().length, ramGb: Math.round(os.totalmem() / 2 ** 30) }, clients: [], timeline: [], problems: [] };
const IPS = ['127.0.0.2', '127.0.0.3', '127.0.0.1'];
const dsReal = await freePort(), hostReal = await freePort(), intPort = await freePort();
const P = await freeOn(IPS), H = await freeOn(IPS);
const PUB_DS = `http://${ALIAS}:${P}`, PUB_HOST = `http://${ALIAS}:${H}`;
// --data: the server's data directory. The gate runs put it on the SSD (C:): an HDD data directory is unsupported (owner 2026-12-16, wp11.md 4;
// E: here stalls fsync for 30-60 s). It is copied into OUT at the end and removed.
const DATA = path.resolve(opt('--data', path.join(OUT, 'data')));
fs.copyFileSync(FIXTURE, path.join(OUT, 'docs/sample.docx'));
const secret = crypto.randomBytes(32).toString('hex');
for (const [f, v] of [['server-secret', crypto.randomBytes(48)], ['provider-secret', secret], ['converter-secret', crypto.randomBytes(48)]]) fs.writeFileSync(path.join(OUT, f), v);
const fwd = (n) => path.join(OUT, n).replace(/\\/g, '/');
fs.writeFileSync(path.join(OUT, 'api.toml'), [
  `listen = "127.0.0.1:${dsReal}"`, 'auth = "jwt"', `secret_file = "${fwd('converter-secret')}"`, 'tls = "none"', `public_url = "${PUB_DS}"`,
  `work_dir = "${fwd('work')}"`, `store_dir = "${fwd('store')}"`,
  '[docserver]', `server_secret_file = "${fwd('server-secret')}"`, `data_dir = "${DATA.replace(/\\/g, '/')}"`, `internal_listen = "127.0.0.1:${intPort}"`,
  'internal_allow = ["127.0.0.1"]', `internal_url = "http://127.0.0.1:${intPort}"`,
  'close_idle_minutes = 15', 'coedit = true', 'coedit_grace_s = 3', `coedit_cli = "${DOCS_CLI.replace(/\\/g, '/')}"`,
  '[[docserver.providers]]', 'name = "docsapi"', 'issuer = "docsapi"', 'compat = "docsapi"', `secret_file = "${fwd('provider-secret')}"`,
  `fetch_allow = [{ url = "http://127.0.0.1:${hostReal}", internal = true }]`, `callback_allow = [{ url = "http://127.0.0.1:${hostReal}", internal = true }]`,
  `frame_origins = ["${PUB_HOST}"]`, 'edit_types = ["docx"]', 'history = "session"',
].join('\n'));
const host = spawn(process.execPath, [path.join(ROOT, 'ci/web-smoke/generic-host/host.mjs')], {
  env: { ...process.env, PORT: String(hostReal), DS_URL: PUB_DS, SELF_URL: `http://127.0.0.1:${hostReal}`, JWT_SECRET: secret, DOCS_DIR: path.join(OUT, 'docs') },
});
procs.push(host);
host.stderr.on('data', (d) => log('[host]', String(d).trim()));
const dsLog = fs.createWriteStream(path.join(OUT, 'server.log'));
const env = { ...process.env };
for (const t of ['DOCS', 'SHEETS', 'SLIDES', 'PDF']) env[`CONVERT_${t}_CLI`] = 'unused';
const ds = spawn(DS_BIN, ['--config', path.join(OUT, 'api.toml'), '--dist', DIST, '--shell', path.join(DIST, 'shell'), '--brand', path.join(ROOT, 'brand/brand.toml')], { env });
procs.push(ds);
await new Promise((ok, bad) => {
  let o = '';
  ds.stdout.on('data', (d) => { o += d; dsLog.write(d); if (/listening on http:/.test(o)) ok(); });
  ds.stderr.on('data', (d) => dsLog.write(d));
  ds.on('exit', (c) => bad(new Error(`server exited (${c}): ${o}`)));
  setTimeout(() => bad(new Error('server did not start')), 60_000);
});
log('server', DS_BIN, 'pid', ds.pid, 'real', dsReal, 'public', PUB_DS, 'host', PUB_HOST);
const nets = IPS.map((ip) => ({ ds: proxy({ host: ip, port: P, to: { host: '127.0.0.1', port: dsReal } }), host: proxy({ host: ip, port: H, to: { host: '127.0.0.1', port: hostReal } }) }));
for (const n of nets) { await n.ds.listen(); await n.host.listen(); }

let stopping = false;
let androidPage = null;
async function cleanup() {
  stopping = true;
  // our tab on the device goes with the run, also after a failure
  await androidPage?.close().catch(() => {});
  for (const p of procs) { try { p.kill(); } catch { /* gone */ } }
  for (const n of nets) { await n.ds.close().catch(() => {}); await n.host.close().catch(() => {}); }
  // a data directory outside OUT (the SSD) is copied into OUT and removed
  if (!DATA.startsWith(path.resolve(OUT))) {
    await sleep(2000);
    try { fs.cpSync(DATA, path.join(OUT, 'data'), { recursive: true }); fs.rmSync(DATA, { recursive: true, force: true }); } catch (e) { log('data copy', e.message); }
  }
}
process.on('uncaughtException', async (e) => { log('FATAL', e.stack ?? e); await cleanup(); process.exit(2); });

// ---------------------------------------------------------------- editors
const KEY = `wp10_s${SEED}_${Date.now().toString(36)}`;
const url = (user, name) => `${PUB_HOST}/host?doc=sample.docx&mode=edit&key=${KEY}&user=${user}&uname=${encodeURIComponent(name)}`;
// in every frame: the co-edit seams on (the editor's storage asks for them), and a trace of what the wrapper hears that is not routine
// (the editor's events: dropped, notice, resync with its reason; the socket's welcome, refused, error, closed and close codes)
const seam = () => {
  try { localStorage.setItem('wordcraft.coeditTest', '1'); } catch { /* no storage */ }
  const w = window; w.__wp10 = [];
  const note = (x) => { if (w.__wp10.length < 2000) w.__wp10.push([Date.now(), x]); };
  addEventListener('message', (e) => { const d = e.data; if (d && typeof d === 'object' && /coeditEvent/.test(String(d.type))) note({ ev: d.kind ?? d.data?.kind, text: String(d.text ?? d.data?.text ?? '').slice(0, 300) }); });
  const WS = w.WebSocket;
  if (WS && !WS.__wp10) {
    w.WebSocket = function (u, p) {
      const ws = p === undefined ? new WS(u) : new WS(u, p);
      ws.addEventListener('message', (e) => { const m = /^\{"t":"(\w+)"/.exec(String(e.data)); if (m && !['remote', 'ack', 'presence', 'reject'].includes(m[1])) note({ ws: m[1], data: String(e.data).slice(0, 200) }); });
      ws.addEventListener('close', (e) => note({ ws: 'close', code: e.code }));
      return ws;
    };
    w.WebSocket.prototype = WS.prototype; Object.assign(w.WebSocket, { OPEN: 1, CLOSED: 3, CONNECTING: 0, CLOSING: 2, __wp10: true });
  }
};

async function attach(c, page) {
  c.page = page;
  page.on('pageerror', (e) => c.problems.push('pageerror: ' + e.message));
  page.on('console', (m) => { if (m.type() === 'error' || /Content Security Policy|Refused to/i.test(m.text())) c.problems.push(m.text().slice(0, 300)); });
  page.on('request', (r) => {
    if (r.method() === 'POST' && /\/ds\/session\/[^/]+\/save\?seq=/.test(r.url())) c.saves.push({ seq: Number(new URL(r.url()).searchParams.get('seq')), body: r.postDataBuffer(), at: Date.now() });
  });
  for (let tries = 1; ; tries++) {
    let why = null;
    try {
      await page.goto(c.url, { timeout: 300_000 });
      for (let i = 0; ; i++) {
        const st = await page.locator('body').getAttribute('data-state');
        if (st === 'ready') break;
        if (st === 'error') throw new Error(`${await page.locator('#detail').textContent()} (page problems: ${c.problems.join(' | ').slice(0, 1500)})`);
        // the editor frame never came (a network error page instead, or a load that never finished: wp10.md F12)
        if (i > 600) throw new Error('not ready in 5 minutes');
        await sleep(500);
      }
    } catch (e) { why = e.message; }
    c.loadTries = tries;
    if (!why) break;
    if (c.kind === 'chromium' || tries >= 3) throw new Error(`${c.name}: ${why}`);
    log(`${c.name}: load ${tries} failed (${why.slice(0, 200)}); again`);
    c.problems.length = 0;
  }
  c.ed = page.frames().find((f) => f.url().startsWith(`${PUB_DS}/docs-coedit/`));
  c.wr = page.frames().find((f) => f.url().startsWith(`${PUB_DS}/ds/editor`));
  if (!c.ed) throw new Error(`${c.name}: no co-edit editor frame`);
  for (let i = 0; !(await probe(c)).room; i++) { if (i > 300) throw new Error(`${c.name}: no room`); await sleep(500); }
}
async function desktop(i, name) {
  // the desktop editors draw on this PC's GPU (ANGLE on D3D11): two SwiftShader browsers kept 10+ cores busy each, and the emulator, starved,
  // could not load the editor at all (wp10.md 3.2). WP10_DESKTOP_GL=swiftshader brings the software renderer back.
  const gl = process.env.WP10_DESKTOP_GL ?? (process.platform === 'win32' ? 'd3d11' : 'swiftshader');
  const glArgs = gl === 'swiftshader' ? ['--use-angle=swiftshader', '--enable-unsafe-swiftshader'] : [`--use-angle=${gl}`, '--enable-gpu'];
  const browser = await chromium.launch({ args: [`--host-resolver-rules=MAP ${ALIAS} ${IPS[i]}`, ...glArgs, '--ignore-gpu-blocklist', '--enable-webgl'] });
  procs.push({ kill: () => browser.close().catch(() => {}) });
  const ctx = await browser.newContext({ viewport: { width: 1200, height: 800 }, recordVideo: { dir: path.join(OUT, 'video', name), size: { width: 1200, height: 800 } } });
  await ctx.addInitScript(seam);
  const c = { name, kind: 'chromium', gl, ip: IPS[i], net: nets[i], browser, ctx, url: url(`u${i}`, name), problems: [], saves: [], ops: {}, noop: {} };
  await attach(c, await ctx.newPage());
  return c;
}

// ---- the Android leg: Chrome over CDP; the soft keyboard through the emulator console (real touches on Gboard's keys)
// Gboard key centres in the 1080x2400 panel (scripts/mobile/lib.mjs, read at 360 dp; the AVD runs 540x1200 @ 240 = 360 dp, the same layout)
const GB = (() => {
  const m = {};
  [...'qwertyuiop'].forEach((c, i) => (m[c] = [58 + 107.1 * i, 1718]));
  [...'asdfghjkl'].forEach((c, i) => (m[c] = [111 + 107.1 * i, 1869]));
  [...'zxcvbnm'].forEach((c, i) => (m[c] = [218 + 107.1 * i, 2022]));
  return { ...m, ' ': [592, 2174], '\n': [994, 2174], '\b': [994, 2022] };
})();
let con = null;
async function consoleOpen() {
  const tok = fs.readFileSync(path.join(os.homedir(), '.emulator_console_auth_token'), 'utf8').trim();
  const s = net.createConnection(CONSOLE_PORT, '127.0.0.1');
  let buf = '', waiter = null;
  s.on('data', (d) => { buf += d; if (waiter && /(OK|KO[^\n]*)\r?\n/.test(buf)) { const w = waiter; waiter = null; buf = ''; w(); } });
  await new Promise((r, j) => { s.once('connect', r); s.once('error', j); });
  const cmd = (c) => new Promise((r) => { waiter = r; s.write(c + '\r\n'); setTimeout(() => { if (waiter === r) { waiter = null; r(); } }, 2000); });
  await sleep(300); buf = '';
  await cmd(`auth ${tok}`);
  return { cmd, close: () => s.destroy() };
}
let tid = 100;
async function touch(x, y) {
  const raw = (v, max) => Math.round((v / max) * 32767);
  const ev = (t, k, v) => con.cmd(`event send ${t}:${k}:${v}`);
  await ev(3, 47, 0); await ev(3, 57, tid++); await ev(3, 53, raw(x, 1080)); await ev(3, 54, raw(y, 2400)); await ev(3, 58, 80); await ev(1, 330, 1); await ev(0, 0, 0);
  await sleep(40);
  await ev(3, 57, -1); await ev(1, 330, 0); await ev(0, 0, 0);
}
const kbdShown = () => /mInputShown=true/.test(ash('dumpsys input_method | grep -m1 mInputShown'));
// The emulator's networks have no internet here (no DNS through this PC's proxy): Android keeps re-validating them and switches its default
// network every few minutes (wp10.md 3.3). A switch during the first load can fail the editor's page ("No internet"): the Android leg loads
// again then (`tries`). Switches during the run are extra disconnects of the phone, as on a real one.
async function android() {
  // Chrome up with its DevTools socket (a cold Chrome on this emulator can hit an ANR at start: started again, up to 4 times)
  const devtools = () => / @chrome_devtools_remote$/m.test(ash('cat /proc/net/unix'));
  for (let i = 0; !devtools(); i++) {
    if (i % 15 === 0) { if (i >= 60) throw new Error('Chrome on the emulator never opened its DevTools socket'); ash("am start -n com.android.chrome/com.google.android.apps.chrome.Main -a android.intent.action.VIEW -d 'about:blank'"); }
    await sleep(4000);
  }
  adb('forward', `tcp:${CDP_PORT}`, 'localabstract:chrome_devtools_remote');
  // a tab of an earlier run that did not end cleanly (only this harness opens 10.0.2.2) still runs its editor and its reconnects: on a
  // 4 GB, 4-core emulator that starved run 3 of the first gate series (wp10.md 6). Closed before anything else.
  const stale = (await (await fetch(`http://127.0.0.1:${CDP_PORT}/json/list`)).json()).filter((t) => t.type === 'page' && t.url.startsWith(`http://${ALIAS}:`));
  for (const t of stale) await fetch(`http://127.0.0.1:${CDP_PORT}/json/close/${t.id}`).catch(() => {});
  if (stale.length) { log(`closed ${stale.length} stale harness tab(s) on the device`); await sleep(3000); }
  const browser = await chromium.connectOverCDP(`http://127.0.0.1:${CDP_PORT}`);
  const ctx = browser.contexts()[0];
  await ctx.addInitScript(seam);
  const page = androidPage = await ctx.newPage();
  const c = { name: 'Android', kind: 'android-chrome', ip: '127.0.0.1 (emulator 10.0.2.2)', net: nets[2], browser, ctx, url: url('u2', 'Android'), problems: [], saves: [], ops: {}, noop: {}, fallbackTyping: 0 };
  // Chrome on Android shows one tab: bring ours to the front
  await page.bringToFront();
  con = await consoleOpen();
  await attach(c, page);
  return c;
}

// ---------------------------------------------------------------- the seams (co-edit build only: probe and commands)
// every call into a page has a deadline: a page that stops answering (Chrome sent to the background on the phone) must not stop the run
const within = (p, ms, what) => Promise.race([p, new Promise((_, bad) => setTimeout(() => bad(new Error(`${what}: no answer in ${ms} ms`)), ms))]);
const evalIn = (c, fn, arg) => within(c.ed.evaluate(fn, arg), 30_000, `${c.name} evaluate`);
async function probe(c) {
  const n0 = JSON.parse(await evalIn(c, () => window.__coeditProbe())).n ?? -1;
  for (let i = 0; i < 400; i++) {
    const p = JSON.parse(await evalIn(c, () => window.__coeditProbe()));
    if ((p.n ?? -1) > n0) return p;
    await sleep(15);
  }
  throw new Error(`${c.name}: no fresh probe answer`);
}
async function runCmd(c, id, params = {}) {
  const before = (await probe(c)).lastRun?.n ?? 0;
  await evalIn(c, ([i, p]) => window.__coeditRun(i, p), [id, JSON.stringify(params)]);
  for (let i = 0; i < 300; i++) { const p = await probe(c); if ((p.lastRun?.n ?? 0) > before) return p.lastRun; await sleep(50); }
  return { id, ok: false, error: 'no answer' };
}

// ---------------------------------------------------------------- input per client kind
async function canvasBox(c) { return c.ed.locator('canvas').first().boundingBox(); }
// the document page inside the canvas, as fractions (measured on screenshots: wp10.md 3.1): below the ribbon, inside the page margins
const AREA = { chromium: { x0: 0.25, x1: 0.75, yTop: 0.30, yBottom: 0.85 }, 'android-chrome': { x0: 0.12, x1: 0.88, yTop: 0.33, yBottom: 0.85 } };
async function point(c, fx, fy) {
  const b = await canvasBox(c), a = AREA[c.kind];
  return [b.x + b.width * (a.x0 + (a.x1 - a.x0) * fx), b.y + b.height * (a.yTop + (a.yBottom - a.yTop) * fy)];
}
async function click(c, fx, fy) {
  const [x, y] = await point(c, fx, fy);
  if (c.kind === 'chromium') return c.page.mouse.click(x, y);
  // Android: a touch through the browser's input pipeline (CDP), in page coordinates
  const s = c.cdp ??= await c.ctx.newCDPSession(c.page);
  await s.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x, y }] });
  await sleep(60);
  await s.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
}
async function typeText(c, text) {
  if (c.kind === 'chromium') return c.page.keyboard.type(text, { delay: 25 + Math.floor(Math.random() * 40) });
  if (!kbdShown()) { await click(c, 0.5, 0.5); await sleep(800); }
  if (!kbdShown()) { c.fallbackTyping++; return c.page.keyboard.insertText(text); }
  for (const ch of text) { const k = GB[ch]; if (k) { await touch(k[0], k[1]); await sleep(110); } }
}
async function key(c, k) {
  if (c.kind !== 'chromium' && (k === 'Enter' || k === 'Backspace') && kbdShown()) { const g = GB[k === 'Enter' ? '\n' : '\b']; await touch(g[0], g[1]); await sleep(150); return; }
  await c.page.keyboard.press(k); // Android: the hardware-keyboard path (Gboard has no Ctrl): wp10.md 2.2
}

async function act(c, a) {
  switch (a.kind) {
    case 'type': await typeText(c, a.text); break;
    case 'place': await click(c, a.fx, a.fy); break;
    case 'nav': for (let i = 0; i < a.times; i++) await key(c, a.key); break;
    case 'enter': await key(c, 'Enter'); await typeText(c, a.text); break;
    case 'backspace': for (let i = 0; i < a.times; i++) await key(c, 'Backspace'); break;
    case 'del': for (let i = 0; i < a.times; i++) await key(c, 'Delete'); break;
    case 'selDel': for (let i = 0; i < a.words; i++) await key(c, `Shift+Control+Arrow${a.dir}`); if (a.replace) await typeText(c, a.replace); else await key(c, 'Backspace'); break;
    case 'format':
      if (a.sel === 'toEnd') await key(c, 'Shift+End'); else await key(c, a.sel === 'wordLeft' ? 'Shift+Control+ArrowLeft' : 'Shift+Control+ArrowRight');
      await key(c, `Control+${a.mark}`); break;
    case 'undo': for (let i = 0; i < a.times; i++) await key(c, 'Control+z'); break;
    case 'redo': await key(c, 'Control+y'); break;
    case 'table': {
      const r = await runCmd(c, 'insert.table', { rows: a.rows, cols: a.cols });
      if (!r.ok) return false;
      await typeText(c, a.cells[0]); await key(c, 'Tab'); await typeText(c, a.cells[1]); break;
    }
    case 'comment': await key(c, 'Shift+Control+ArrowLeft'); return (await runCmd(c, 'review.newComment', { text: a.text })).ok;
    case 'reply': case 'resolve': {
      const list = (await probe(c)).commentList.filter((x) => x.parent === null);
      if (!list.length) return false;
      const t = list[Math.min(list.length - 1, Math.floor(a.pick * list.length))];
      return (await runCmd(c, a.kind === 'reply' ? 'review.reply' : 'review.resolveComment', a.kind === 'reply' ? { id: t.id, text: a.text } : { id: t.id, value: !t.resolved })).ok;
    }
  }
  return true;
}

// ---------------------------------------------------------------- the run
// --no-desktop: the Android leg alone (diagnosis only)
const clients = args.includes('--no-desktop') ? [] : [await desktop(0, 'Alice'), await desktop(1, 'Bob')];
log('desktop editors ready');
if (ANDROID) { clients.push(await android()); log('android editor ready'); }
for (const c of clients) { c.slot = (await probe(c)).slot; await c.page.screenshot({ path: path.join(OUT, 'shots', `start-${c.name}.png`) }); }
report.key = KEY;

// recordings: Playwright video for the desktop editors (since the context opened); screenrecord segments for the emulator (180 s cap each)
const rec = { segs: [], proc: null };
function recordNext() {
  if (stopping || rec.stop) return;
  const f = `/sdcard/wp10-s${SEED}-${String(rec.segs.length).padStart(2, '0')}.mp4`;
  rec.segs.push(f);
  rec.proc = spawn(ADB, ['-s', SER, 'shell', `screenrecord --size 540x1200 --bit-rate 2000000 --time-limit 180 ${f}`], { stdio: 'ignore' });
  rec.proc.once('exit', () => recordNext());
}
if (ANDROID) recordNext();

// network shaping (per client: a fast office link, a slow one, a 3G-like phone link)
const SHAPES = [{ latency: 20, jitter: 30, kbps: 20_000 }, { latency: 80, jitter: 120, kbps: 4_000 }, { latency: 150, jitter: 200, kbps: 1_000 }];
// --no-shape / --no-cut: diagnosis only (a gate run has both)
if (!args.includes('--no-shape')) clients.forEach((c, i) => { c.shape = SHAPES[i]; c.net.ds.shape(SHAPES[i]); c.net.host.shape(SHAPES[i]); });

// one 60 s disconnect per client, start drawn from the seed, spread over the run and ending a minute before it does
const DUR = MINUTES * 60_000, CUT = Math.min(60_000, DUR / 5);
const sched = rng(SEED * 7919 + 1);
const MODES = ['reset', 'blackhole', ANDROID_CUT];
clients.forEach((c, i) => {
  const lo = DUR * (0.1 + 0.25 * i), hi = Math.max(lo, Math.min(DUR * (0.3 + 0.25 * i), DUR - CUT - 60_000));
  c.cut = { mode: MODES[i], plannedAtS: Math.round((lo + sched.next() * (hi - lo)) / 1000), seconds: CUT / 1000 };
});
const T0 = Date.now();
async function cutter(c) {
  await sleep(Math.max(0, T0 + c.cut.plannedAtS * 1000 - Date.now()));
  const before = await probe(c).catch(() => null);
  c.cut.startS = Math.round((Date.now() - T0) / 1000);
  log(`cut ${c.name} (${c.cut.mode}) for ${CUT / 1000} s`);
  if (c.cut.mode === 'airplane') ash('cmd connectivity airplane-mode enable'); else { c.net.ds.cut(c.cut.mode); c.net.host.cut(c.cut.mode); }
  await sleep(CUT);
  const during = await probe(c).catch(() => null);
  if (c.cut.mode === 'airplane') ash('cmd connectivity airplane-mode disable'); else { c.net.ds.restore(); c.net.host.restore(); }
  c.cut.endS = Math.round((Date.now() - T0) / 1000);
  c.cut.pendingAtEnd = during?.pending; c.cut.seqBefore = before?.seq; c.cut.seqAtEnd = during?.seq; c.cut.onlineAtEnd = during?.online;
  // back: online again (reconnectMs); quiet: online with nothing unsent (quietMs; the script keeps typing, so this is an upper bound)
  const tr = Date.now();
  for (;;) {
    const p = await probe(c).catch(() => null);
    if (p?.online && c.cut.reconnectMs === undefined) c.cut.reconnectMs = Date.now() - tr;
    if (p?.online && p.pending === 0) break;
    if (Date.now() - tr > 300_000 || Date.now() - T0 > DUR) break;
    await sleep(250);
  }
  c.cut.quietMs = Date.now() - tr;
  log(`${c.name} back after ${c.cut.reconnectMs} ms, quiet after ${c.cut.quietMs} ms (unsent at the end of the cut: ${c.cut.pendingAtEnd})`);
}
async function driver(c, idx) {
  const r = rng(SEED * 1000 + idx), tr = rng(SEED * 1000 + idx + 500);
  const latinOnly = c.kind !== 'chromium';
  await click(c, 0.5, 1);
  while (Date.now() - T0 < DUR) {
    if (c.kind !== 'chromium') await foreground(c);
    const a = nextAction(r, { latinOnly });
    try {
      const ok = await act(c, a);
      c.ops[a.kind] = (c.ops[a.kind] ?? 0) + 1;
      if (ok === false) c.noop[a.kind] = (c.noop[a.kind] ?? 0) + 1;
    } catch (e) { c.problems.push(`action ${a.kind}: ${String(e.message ?? e).slice(0, 200)}`); }
    await sleep(think(tr, c.kind === 'chromium' ? 700 : 400));
  }
}
// a touch meant for a Gboard key can open something else (Gboard's settings did, run 2 of the second series): Chrome goes to the
// background, its page stops drawing and answering. Brought back before each phone action; each time counted and the screen kept.
async function foreground(c) {
  if (/topResumedActivity=\S+ \S+ com\.android\.chrome\//.test(ash('dumpsys activity activities | grep -m1 topResumedActivity'))) return;
  c.recoveries = (c.recoveries ?? 0) + 1;
  const shot = path.join(OUT, 'shots', `android-away-${c.recoveries}.png`);
  fs.writeFileSync(shot, spawnSync(ADB, ['-s', SER, 'exec-out', 'screencap', '-p'], { maxBuffer: 1 << 28 }).stdout);
  log(`Android: Chrome was not in front (${c.recoveries}; ${shot}); brought back`);
  ash('am start -n com.android.chrome/com.google.android.apps.chrome.Main');
  await sleep(2000);
  await c.page.bringToFront().catch(() => {});
}
async function watch() {
  while (Date.now() - T0 < DUR) {
    await sleep(Number(process.env.WP10_TIMELINE_MS ?? 30_000));
    const row = { s: Math.round((Date.now() - T0) / 1000) };
    for (const c of clients) { const p = await probe(c).catch(() => null); row[c.name] = p ? { seq: p.seq, pending: p.pending, online: p.online, len: p.text.length, rebases: p.stats?.rebases, rejects: p.stats?.rejects, transport: await c.wr.locator('body').getAttribute('data-coedit-transport').catch(() => null) } : null; }
    report.timeline.push(row);
    log('timeline', JSON.stringify(row));
  }
}
log(`editing for ${MINUTES} min; cuts:`, clients.map((c) => `${c.name} ${c.cut.mode} at ${c.cut.plannedAtS} s`).join(', '));
await Promise.all([...clients.map(driver), ...(args.includes('--no-cut') ? [] : clients.map(cutter)), watch()]);
log('editing over');

// ---------------------------------------------------------------- convergence and the comparison
// quiet = every editor online, nothing unsent, one seq and one hash, and the same again 5 s later: the phone's key touches can still be in
// the device's input queue when its script ends (a 1-minute check run logged 3 groups after a quiet that did not wait)
const tc = Date.now();
const probeAll = () => Promise.all(clients.map((c) => probe(c).catch(() => ({ online: false, pending: -1, hash: null, seq: -1, text: '', stats: {} }))));
const quiet = (q) => q.every((p) => p.online && p.pending === 0 && p.hash === q[0].hash && p.seq === q[0].seq);
let ps, last = null;
for (;;) {
  ps = await probeAll();
  if (quiet(ps) && last && last[0].seq === ps[0].seq && last[0].hash === ps[0].hash) break;
  last = quiet(ps) ? ps : null;
  if (Date.now() - tc > 600_000) { log('NOT CONVERGED', JSON.stringify(ps.map((p) => [p.seq, p.pending, p.online, p.hash]))); break; }
  await sleep(last ? 5000 : 1000);
}
report.convergeMs = Date.now() - tc;
log('quiet after', report.convergeMs, 'ms:', JSON.stringify(ps.map((p) => [p.seq, p.pending, p.hash])));
for (const c of clients) c.trace = [...(await within(c.wr.evaluate(() => window.__wp10 ?? []), 30_000, "trace").catch(() => [])), ...(await within(c.ed.evaluate(() => window.__wp10 ?? []), 30_000, "trace").catch(() => []))].map(([t, x]) => ({ s: Math.round((t - T0) / 1000), ...x })).sort((a, b) => a.s - b.s);
for (const c of clients) { if (c.kind === 'chromium') await c.page.screenshot({ path: path.join(OUT, 'shots', `end-${c.name}.png`) }); else fs.writeFileSync(path.join(OUT, 'shots', `end-${c.name}.png`), spawnSync(ADB, ['-s', SER, 'exec-out', 'screencap', '-p'], { maxBuffer: 1 << 28 }).stdout); }

// each replica saves (its own .docx bytes, taken off the wire)
for (const c of clients) {
  const n = c.saves.length;
  await within(c.page.evaluate(() => window.__editor.requestSave()), 30_000, "save").catch((e) => c.problems.push(e.message));
  for (let i = 0; c.saves.length === n && i < 600; i++) await sleep(500);
  const s = c.saves[n];
  if (s) { fs.writeFileSync(path.join(OUT, 'saves', `${c.name}.docx`), s.body); c.saved = { seq: s.seq, bytes: s.body.length }; } else c.saved = null;
  log(`${c.name} saved`, JSON.stringify(c.saved));
}

// the server's headless apply of the room's whole log, from the original file (steps.md 5), with the tool the server runs
const roomDir = path.join(DATA, 'rooms', fs.readdirSync(path.join(DATA, 'rooms'))[0]);
const recs = readRoomLog(roomDir);
fs.writeFileSync(path.join(OUT, 'headless/steps.jsonl'), recs.map((r) => r.rawSteps).join('\n') + '\n');
const hx = path.join(OUT, 'headless/headless.docx'), hm = path.join(OUT, 'headless/headless.json');
const hsum = apply(DOCS_CLI, FIXTURE, path.join(OUT, 'headless/steps.jsonl'), hx, hm);
const headlessHash = fnv(snapshotDoc(fs.readFileSync(hm)));
// the room's own snapshot, if the server made one (every 2,000 groups): its tail applied too
let serverSnap = null;
const sb = path.join(roomDir, 'snapshot.bin');
if (fs.existsSync(sb) && fs.readFileSync(sb).subarray(0, 6).toString() === '{"v":1') {
  const meta = JSON.parse(fs.readFileSync(path.join(roomDir, 'room.json'), 'utf8'));
  const snapSeq = meta.snap_seq ?? meta.snapSeq;
  fs.copyFileSync(sb, path.join(OUT, 'headless/snapshot.json'));
  fs.writeFileSync(path.join(OUT, 'headless/tail.jsonl'), recs.filter((r) => r.seq > snapSeq).map((r) => r.rawSteps).join('\n') + '\n');
  apply(DOCS_CLI, path.join(OUT, 'headless/snapshot.json'), path.join(OUT, 'headless/tail.jsonl'), path.join(OUT, 'headless/from-snapshot.json'));
  serverSnap = { snapSeq, hash: fnv(snapshotDoc(fs.readFileSync(path.join(OUT, 'headless/from-snapshot.json')))) };
}

// everyone closes: the host gets the room's final file (callback 2)
const s0 = (await (await fetch(`http://127.0.0.1:${hostReal}/state`)).json()).received.length;
for (const c of clients) {
  await within(c.page.evaluate(() => window.__editor.close()), 30_000, "close").catch((e) => c.problems.push(e.message));
  for (let i = 0; i < 240 && (await c.page.locator('body').getAttribute('data-state')) !== 'closed'; i++) await sleep(500);
}
let finalRec = null;
for (let i = 0; i < 240 && !finalRec; i++) { finalRec = (await (await fetch(`http://127.0.0.1:${hostReal}/state`)).json()).received.slice(s0).find((r) => r.status === 2); if (!finalRec) await sleep(500); }
const fx = path.join(OUT, 'saves/final-callback.docx');
if (finalRec) fs.writeFileSync(fx, Buffer.from(await (await fetch(`http://127.0.0.1:${hostReal}/download?doc=sample.docx`)).arrayBuffer()));
const audit = (() => { try { return fs.readFileSync(path.join(DATA, 'audit.jsonl'), 'utf8').split('\n').filter((l) => /coedit\.(final|refused|close)/.test(l)).map((l) => JSON.parse(l)); } catch { return []; } })();

const work = path.join(OUT, 'headless');
const files = { headless: hx, ...(finalRec ? { finalCallback: fx } : {}), ...Object.fromEntries(clients.filter((c) => c.saved).map((c) => [c.name, path.join(OUT, 'saves', `${c.name}.docx`)])) };
const models = Object.fromEntries(Object.entries(files).map(([k, f]) => [k, reread(DOCS_CLI, f, work)]));
const rereadH = Object.fromEntries(Object.entries(models).map(([k, m]) => [k, m.hash]));
const savedDiffs = Object.fromEntries(Object.entries(models).filter(([k, m]) => k !== 'headless' && m.hash !== models.headless.hash).map(([k, m]) => [k, modelDiff(models.headless.doc, m.doc)]));
const parts = Object.fromEntries(Object.entries(files).filter(([k]) => k !== 'headless').map(([k, f]) => [k, partDiff(fs.readFileSync(hx), fs.readFileSync(f))]));
const bySlot = {};
for (const r of recs) bySlot[r.client] = (bySlot[r.client] ?? 0) + 1;

for (const [i, c] of clients.entries()) {
  const p = ps[i];
  report.clients.push({
    name: c.name, kind: c.kind, ...(c.gl ? { gl: c.gl } : {}), shape: c.shape, cut: c.cut, slot: c.slot, actions: Object.values(c.ops).reduce((a, b) => a + b, 0), ops: c.ops, noops: c.noop,
    groupsInLog: bySlot[c.slot] ?? 0, sentGroups: p.sentGroups, stats: p.stats, seq: p.seq, hash: p.hash, textChars: p.text.length, tables: p.tables, comments: p.comments,
    trace: c.trace, loadTries: c.loadTries, ...(c.kind !== 'chromium' ? { recoveries: c.recoveries ?? 0 } : {}), saved: c.saved, ...(c.fallbackTyping !== undefined ? { fallbackTyping: c.fallbackTyping } : {}), problems: c.problems.slice(0, 50), problemCount: c.problems.length,
  });
}
const hashes = ps.map((p) => p.hash);
report.room = { head: recs.at(-1)?.seq ?? 0, records: recs.length, stamped: recs.filter((r) => r.stamped).length, serverSnapshot: serverSnap, audit };
report.headless = { summary: hsum, modelHash: headlessHash };
report.saved = { rereadHashes: rereadH, modelDiffsFromHeadless: savedDiffs, partsDifferingFromHeadless: parts, finalCallback: finalRec };
report.result = {
  quiet: ps.every((p) => p.online && p.pending === 0),
  replicasEqual: hashes.every((h) => h === hashes[0]),
  seqAtHead: ps.every((p) => p.seq === report.room.head),
  headlessEqualsReplicas: headlessHash === hashes[0],
  serverSnapshotPathEqual: serverSnap ? serverSnap.hash === headlessHash : null,
  savedFilesEqual: Object.values(rereadH).every((h) => h === rereadH.headless) && Object.keys(rereadH).length === clients.length + 2,
  savedPartsEqual: Object.values(parts).every((d) => d.length === 0),
  headlessFailedSteps: hsum.failed,
};
report.converged = report.result.quiet && report.result.replicasEqual && report.result.seqAtHead && report.result.headlessEqualsReplicas && report.result.savedFilesEqual && report.result.serverSnapshotPathEqual !== false;
// no user name from a local path in a report that may be committed
const lad = (process.env.LOCALAPPDATA ?? '').split(path.sep).join('/');
report.dataDir = DATA.split(path.sep).join('/');
if (lad) report.dataDir = report.dataDir.replace(lad, '%LOCALAPPDATA%');
report.durationS = Math.round((Date.now() - t00) / 1000);

// recordings
for (const c of clients.filter((x) => x.kind === 'chromium')) { const v = c.page.video(); await c.ctx.close(); c.videoPath = v ? await v.path() : null; }
if (ANDROID) {
  rec.stop = true;
  try { ash('pkill -2 screenrecord'); } catch { /* none */ }
  await sleep(3000);
  const vids = [];
  for (const f of rec.segs) { const d = path.join(OUT, 'video', 'Android', path.basename(f)); fs.mkdirSync(path.dirname(d), { recursive: true }); try { adb('pull', f, d); vids.push(d); } catch (e) { log('pull', f, e.message); } try { ash(`rm -f ${f}`); } catch { /* gone */ } }
  const droid = clients.find((x) => x.kind === 'android-chrome');
  droid.videoPaths = vids;
  // the device as found: our origins' storage gone (through the page's own session: the browser target refuses it on Android)
  try { const s = droid.cdp ?? await droid.ctx.newCDPSession(droid.page); for (const origin of [PUB_DS, PUB_HOST]) await s.send('Storage.clearDataForOrigin', { origin, storageTypes: 'all' }); } catch (e) { log('clear storage', e.message); }
  await droid.page.close().catch(() => {});
  // the CDP forward removed, airplane mode off
  try { ash('cmd connectivity airplane-mode disable'); } catch { /* fine */ }
  try { adb('forward', '--remove', `tcp:${CDP_PORT}`); } catch { /* fine */ }
  con?.close();
}
const size = (f) => { try { return fs.statSync(f).size; } catch { return 0; } };
report.recordings = clients.flatMap((c) => (c.videoPaths ?? (c.videoPath ? [c.videoPath] : [])).map((f) => ({ client: c.name, file: f.replace(/\\/g, '/'), bytes: size(f) })));
report.proxies = nets.map((n, i) => ({ ip: IPS[i], ds: n.ds.stats, host: n.host.stats }));
fs.writeFileSync(path.join(OUT, 'report.json'), JSON.stringify(report, null, 2));
if (EVIDENCE) {
  fs.mkdirSync(EVIDENCE, { recursive: true });
  // the committed copy: each client's trace as counts by kind plus its first 40 entries (the full report stays in OUT)
  const slim = { ...report, clients: report.clients.map((c) => {
    const kinds = {};
    for (const x of c.trace) { const k = x.ev ?? `ws.${x.ws}${x.ws === 'refused' ? '.' + (JSON.parse(x.data ?? '{}').reason ?? '') : ''}`; kinds[k] = (kinds[k] ?? 0) + 1; }
    return { ...c, trace: { kinds, first: c.trace.slice(0, 40).map((x) => ({ ...x, ...(x.data ? { data: x.data.slice(0, 80) } : {}) })) } };
  }) };
  fs.writeFileSync(path.join(EVIDENCE, `run-s${SEED}.json`), JSON.stringify(slim, null, 2));
  for (const c of clients) for (const w of ['start', 'end']) { const f = path.join(OUT, 'shots', `${w}-${c.name}.png`); if (fs.existsSync(f)) fs.copyFileSync(f, path.join(EVIDENCE, `s${SEED}-${w}-${c.name}.png`)); }
}
log('RESULT', report.converged ? 'CONVERGED' : 'NOT CONVERGED', JSON.stringify(report.result));
await cleanup();
process.exit(report.converged ? 0 : 1);
