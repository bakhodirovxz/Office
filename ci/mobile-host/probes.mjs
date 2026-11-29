// WP17 survey probes in the generic integrator app (ci/mobile-host), against the servers a `run.mjs --scheme http --keep` left running:
// DOM storage off; no download listener; a link the editor opens (window.open); Insert > Picture (the file chooser); Print; the Back key
// (destroyEditor); the app killed with unsaved edits (the server's idle close). Writes probes.json next to run.mjs's evidence.
// Usage: node ci/mobile-host/probes.mjs [--out <dir>] [--skip-kill] [--only dom|nolistener|link|chooser|back|kill]
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { connect } from './cdp.mjs';

process.env.RIG_SCALE ??= '0.5';
const L = await import('../../scripts/mobile/lib.mjs');
const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const args = process.argv.slice(2);
const OUT = path.resolve(args.includes('--out') ? args[args.indexOf('--out') + 1] : path.join(ROOT, 'docs/phase6/evidence/mobile-embed/probes'));
fs.mkdirSync(OUT, { recursive: true });
const S = L.serial('HRM_Pixel_8'), PKG = 'test.mobilehost', PORT = 9342;
const HOST = 'http://10.0.2.2:13080', DS = 'http://10.0.2.2:18580', HOST_LOCAL = 'http://127.0.0.1:13080';
const out = {};
const only = args.includes('--only') ? args[args.indexOf('--only') + 1] : null, run = (n) => !only || only === n;
const logcat = () => spawnSync('adb', ['-s', S, 'logcat', '-d', '-s', 'MOBHOST', '-v', 'raw'], { encoding: 'utf8', maxBuffer: 1 << 26 }).stdout.replace(/\r/g, '').split('\n');
const has = (re) => logcat().find((l) => re.test(l));
const until = async (f, ms) => { const t = Date.now(); while (Date.now() - t < ms) { const v = await f(); if (v) return v; await L.sleep(700); } return null; };
const pidOf = () => { try { return L.sh(S, 'pidof ' + PKG); } catch { return ''; } };
const dismiss = () => { try { for (let i = 0; i < 3 && L.tapText(S, /^Wait$/); i++); } catch { /* none */ } };
const shot = (n) => { dismiss(); fs.writeFileSync(path.join(OUT, n), L.screencap(S)); return n; };
const state = async () => (await fetch(`${HOST_LOCAL}/state`)).json();
async function open(extra = {}) {
  L.sh(S, 'am force-stop ' + PKG); L.adb(S, 'logcat', '-c');
  const ex = Object.entries({ mode: 'page', host: HOST, ds: DS, doc: 'sample.docx', ...extra }).map(([k, v]) => `--es ${k} '${v}'`).join(' ');
  L.sh(S, `am start -n ${PKG}/.MainActivity ${ex}`);
  const ready = await until(() => has(/^event (onDocumentReady|onError)/), 120000);
  await L.sleep(2500);
  L.adb(S, 'forward', `tcp:${PORT}`, `localabstract:webview_devtools_remote_${pidOf()}`);
  const c = await until(() => connect(PORT).catch(() => null), 20000);
  return { ready, c };
}
const exportPdf = (c) => c.evalIn(/\/ds\/editor/, `document.querySelector('iframe').contentWindow.postMessage({ type: 'wordcraft:run', id: 'file.exportPdf' }, location.origin)`);
const typeInDoc = async () => {
  dismiss(); L.sh(S, 'input tap 270 560');
  await until(() => /mInputShown=true/.test(L.sh(S, 'dumpsys input_method')), 15000);
  await L.sleep(1200);
  for (const ch of 'probe ') { const [x, y] = ch === ' ' ? L.KEY.space : L.EN_LAYOUT[ch]; L.tap(S, x, y); await L.sleep(350); }
};

// 1. DOM storage off (WebView default): does the editor still open, does anything break?
if (run('dom')) {
  const { ready, c } = await open({ dom: '0' });
  out.dom_storage_off = { ready: ready ?? 'nothing', storage: await c.evalIn(/\/docs\//, `(() => { try { return typeof localStorage + ':' + String(localStorage); } catch (e) { return 'throws ' + e.name; } })()`).catch(String), shot: shot('dom-off.png'), console_errors: logcat().filter((l) => /^console ERROR/.test(l)).slice(0, 5) };
  c.close();
}
// 2. No download listener: Export PDF without the DocsAPI events and without setDownloadListener
if (run('nolistener')) {
  const { c } = await open({ dl: 'none' });
  await exportPdf(c); await L.sleep(8000);
  out.no_download_listener = { downloaded: !!has(/^native downloaded/), navigations: logcat().filter((l) => /native navigate/.test(l)), page_still_there: await c.evalIn(null, '!!window.__editor').catch(() => false), shot: shot('no-listener.png') };
  c.close();
}
// 3. A link the editor opens (as a hyperlink does: window.open from the editor frame, with a user gesture)
if (run('link')) {
  const { c } = await open();
  const r = await c.evalIn(/\/docs\//, `String(window.open('https://example.org/help', '_blank'))`, true).catch(String);
  await L.sleep(3000);
  out.window_open = { returned: r, navigations: logcat().filter((l) => /native navigate/.test(l)), page_still_there: await c.evalIn(null, 'location.href.replace(/[?#].*/, "")').catch(String) };
  // 4. Print (Docs' own print: a PDF in a hidden frame, then print())
  await c.evalIn(/\/ds\/editor/, `document.querySelector('iframe').contentWindow.postMessage({ type: 'wordcraft:run', id: 'file.print' }, location.origin)`);
  await L.sleep(6000);
  out.print = { page: shot('print.png') };
  // the Backstage Print page (desktop layout only; the phone layout offers no Print): its Print button, then "Save these pages" (a PDF)
  dismiss(); L.sh(S, 'input tap 450 307'); await L.sleep(6000);
  out.print.after_print_button = { shot: shot('print-1.png'), focus: L.sh(S, 'dumpsys window | grep -E "mCurrentFocus"'), console: logcat().filter((l) => /^console/.test(l)).slice(-4) };
  const n0 = logcat().filter((l) => /native downloaded/.test(l)).length;
  dismiss(); L.sh(S, 'input tap 450 371'); await until(() => logcat().filter((l) => /native downloaded/.test(l)).length > n0, 30000);
  out.print.save_these_pages = logcat().filter((l) => /native (downloaded|downloadStart)/.test(l)).slice(n0 ? -1 : 0);
  c.close();
}
// 5. Insert > Picture from the phone layout: Insert in the bottom bar, then Picture; the app's onShowFileChooser answers with a picture
if (run('chooser')) {
  const { c } = await open();
  await typeInDoc();
  L.sh(S, 'input keyevent 111'); await L.sleep(1500);   // Escape: the keyboard down, the bottom bar at the screen's foot
  shot('chooser-0.png');
  out.file_chooser = { before: logcat().filter((l) => /fileChooser/.test(l)).length };
  // the bar's five slots: Insert is the third (x = 2.5 / 5 of the width), 24 dp above the bottom of the WebView
  const h = await c.evalIn(null, 'innerHeight'), dpr = await c.evalIn(null, 'devicePixelRatio');
  out.file_chooser.viewport = { h, dpr };
  await c.tap(180, h - 24); await L.sleep(1500);
  shot('chooser-1.png');
  dismiss(); L.sh(S, 'input tap 115 563'); await until(() => has(/native fileChooser/), 15000); await L.sleep(4000);
  out.file_chooser.chooser = logcat().filter((l) => /native fileChooser/.test(l));
  out.file_chooser.after = shot('chooser-2.png');
  out.file_chooser.dirty = logcat().filter((l) => /onDocumentStateChange true/.test(l)).length > 0;
  c.close();
}
// 6. Back closes the editor first (MainActivity.onBackPressed -> destroyEditor): the final callback comes at once
if (run('back')) {
  const st0 = (await state()).received.length;
  const { c } = await open();
  await typeInDoc();
  await L.sleep(4000);
  c.close();
  L.sh(S, 'input keyevent 4'); await L.sleep(300); L.sh(S, 'input keyevent 4');   // the first Back hides the keyboard
  await L.sleep(8000);
  out.back_key = { host_statuses: (await state()).received.slice(st0).map((r) => r.status), native_back: !!has(/native back/) };
}
// 7. The app killed with unsaved edits (no Back, no close): the autosave holds them, the server's idle close (5 min) sends status 2
if (run('kill') && !args.includes('--skip-kill')) {
  const st0 = (await state()).received.length;
  await L.sleep(20000);   // anything still on its way from an earlier probe lands first
  const st1 = (await state()).received.length;
  const { c } = await open();
  await typeInDoc();
  await L.sleep(6000);   // the editor's autosave runs 3 s after the last edit
  c.close();
  L.sh(S, 'am force-stop ' + PKG);
  const t0 = Date.now();
  const got = await until(async () => (await state()).received.slice(st1).find((r) => r.status === 2), 9 * 60000);
  out.app_killed = { earlier: (await state()).received.slice(st0, st1).map((r) => r.status), host_statuses: (await state()).received.slice(st1).map((r) => r.status), status2_after_s: got ? Math.round((Date.now() - t0) / 1000) : null };
}
try { L.adb(S, 'forward', '--remove', `tcp:${PORT}`); } catch { /* none */ }
L.sh(S, 'am force-stop ' + PKG);
fs.writeFileSync(path.join(OUT, 'probes.json'), JSON.stringify(out, null, 2));
console.log(JSON.stringify(out, null, 2));
