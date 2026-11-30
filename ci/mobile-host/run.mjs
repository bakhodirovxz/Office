// WP17 mobile-embed rehearsal (owner requirement 2026-11-30): a fresh docker run of the document server configured only by the documented
// env (packaging/docserver/README.md), the generic integrator backend (ci/web-smoke/generic-host/host.mjs) beside it, and the generic
// integrator's Android app (ci/mobile-host, a thin WebView) on the emulator. Per mode (page = the integrator's own host page; inline =
// inline HTML with baseUrl = the document server) and file type: open -> edit (Gboard keys) -> save (callback 6) -> export / save a copy
// (the file reaches the app) -> close (callback 2) -> reopen shows the edit. Synthetic fixtures only.
// Usage: node ci/mobile-host/run.mjs [--scheme http|https] [--image <tag>] [--modes page,inline] [--docs docx,xlsx,pptx,pdf] [--out <dir>]
// Needs: the image (packaging/docserver/build.sh), node:22-alpine, the emulator up (node scripts/mobile/rig.mjs start HRM_Pixel_8).
import { execFileSync, spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { connect } from './cdp.mjs';

process.env.RIG_SCALE ??= '0.5';   // the rig's 1080x2400 key map on a `wm size 540x1200` display
const L = await import('../../scripts/mobile/lib.mjs');
const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const args = process.argv.slice(2);
const opt = (n, d) => (args.includes(n) ? args[args.indexOf(n) + 1] : d);
const SCHEME = opt('--scheme', 'http'), IMAGE = opt('--image', 'hoshiya-docserver:p6-mobembed');
// over https a plain-http host page may not embed the server (only https or localhost origins), so the https run is the inline mode
const MODES = opt('--modes', SCHEME === 'https' ? 'inline' : 'page,inline').split(','), DOCS = opt('--docs', 'docx,xlsx,pptx,pdf').split(',');
const OUT = path.resolve(opt('--out', path.join(ROOT, 'docs/phase6/evidence/mobile-embed', SCHEME)));
const RUN = `${process.env.MH_TARGET ?? "E:/office-target/p6-mobembed"}/run-${SCHEME}-${new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19)}`;
const BIG = path.join(RUN, 'rec');   // recordings: large, outside the repo, SHA-256 listed in the JSON
const AVD = 'HRM_Pixel_8', S = L.serial(AVD), PKG = 'test.mobilehost', CDP_PORT = 9341;
const DSPORT = SCHEME === 'https' ? 18543 : 18580, APPPORT = 13080;
const DS = `${SCHEME}://10.0.2.2:${DSPORT}`, HOST = `http://10.0.2.2:${APPPORT}`, HOST_LOCAL = `http://127.0.0.1:${APPPORT}`;
const NET = 'mh_net', DSC = 'mh-docserver', APPC = 'mh-app', VOL = 'mh-data';
fs.mkdirSync(OUT, { recursive: true }); fs.mkdirSync(BIG, { recursive: true });
const result = { scheme: SCHEME, image: IMAGE, docserver: DS, host: HOST, items: [], probes: {}, notes: [] };
const say = (...a) => console.log(new Date().toISOString().slice(11, 19), ...a);
const docker = (...a) => execFileSync('docker', a, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], env: { ...process.env, MSYS_NO_PATHCONV: '1' } }).trim();
const dsLog = () => { const r = spawnSync('docker', ['logs', DSC], { encoding: 'utf8', maxBuffer: 1 << 26 }); return (r.stdout ?? '') + (r.stderr ?? ''); };
const pidOf = () => { try { return L.sh(S, 'pidof ' + PKG); } catch { return ''; } };
const ssl = (...a) => execFileSync('openssl', a, { cwd: RUN, stdio: 'pipe', env: { ...process.env, MSYS_NO_PATHCONV: '1' } });
const sha = (b) => crypto.createHash('sha256').update(b).digest('hex');
const until = async (what, f, ms = 120000) => { const t = Date.now(); while (Date.now() - t < ms) { const v = await f(); if (v) return v; await L.sleep(800); } throw new Error('timeout: ' + what); };

// ---- logcat: the app logs `event <name> <json>` (DocsAPI events) and `native <what> <json>`
const logcat = () => spawnSync('adb', ['-s', S, 'logcat', '-d', '-s', 'MOBHOST', '-v', 'raw'], { encoding: 'utf8', maxBuffer: 1 << 26 }).stdout.replace(/\r/g, '');
const lines = () => logcat().split('\n').map((l) => /^(event|native) (\S+) (.*)$/.exec(l)).filter(Boolean).map((m) => { let d = null; try { d = JSON.parse(m[3]); } catch { d = m[3]; } return { kind: m[1], name: m[2], data: d }; });
const has = (name, pred = () => true) => lines().find((l) => l.name === name && pred(l.data));
const hostState = async () => (await fetch(`${HOST_LOCAL}/state`)).json();

// ---- the docserver quick start (README) + the generic host, fresh
function cleanup() { for (const c of [DSC, APPC]) spawnSync('docker', ['rm', '-f', c]); spawnSync('docker', ['volume', 'rm', VOL]); spawnSync('docker', ['network', 'rm', NET]); }
async function startServers() {
  cleanup();
  fs.mkdirSync(path.join(RUN, 'docs'), { recursive: true }); fs.mkdirSync(path.join(RUN, 'secrets'), { recursive: true }); fs.mkdirSync(path.join(RUN, 'certs'), { recursive: true });
  const fx = { docx: 'domains/docs/crates/docs-translit/tests/fixtures/word/01-split-runs.docx', xlsx: 'domains/sheets/tests/translit-fixtures/xlsx/01-styles.xlsx', pptx: 'domains/slides/tests/translit-fixtures/pptx/01-shapes-notes.pptx', pdf: 'docs/phase4/wp23/fixtures/namuna-hisobot.pdf' };
  for (const [e, p] of Object.entries(fx)) fs.copyFileSync(path.join(ROOT, p), path.join(RUN, 'docs', `sample.${e}`));
  for (const k of ['server-secret', 'audit-key']) fs.writeFileSync(path.join(RUN, 'secrets', k), crypto.randomBytes(32).toString('hex'));
  // the throwaway CA: baked into the test APK (both schemes, the network config names it); the leaf only for https, for 10.0.2.2
  ssl('ecparam', '-name', 'prime256v1', '-genkey', '-noout', '-out', 'ca.key');
  ssl('req', '-x509', '-new', '-key', 'ca.key', '-sha256', '-days', '2', '-subj', '/CN=mobile-embed-ca', '-out', 'ca.pem');
  const tls = [];
  if (SCHEME === 'https') {
    ssl('ecparam', '-name', 'prime256v1', '-genkey', '-noout', '-out', 'leaf.key');
    ssl('pkcs8', '-topk8', '-nocrypt', '-in', 'leaf.key', '-out', 'certs/server.key');
    ssl('req', '-new', '-key', 'leaf.key', '-subj', '/CN=10.0.2.2', '-out', 'leaf.csr');
    fs.writeFileSync(path.join(RUN, 'ext.cnf'), 'subjectAltName=IP:10.0.2.2,DNS:localhost\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\n');
    ssl('x509', '-req', '-in', 'leaf.csr', '-CA', 'ca.pem', '-CAkey', 'ca.key', '-CAcreateserial', '-days', '2', '-sha256', '-extfile', 'ext.cnf', '-out', 'certs/server.pem');
    for (const f of fs.readdirSync(path.join(RUN, 'certs'))) fs.chmodSync(path.join(RUN, 'certs', f), 0o644);
    tls.push('-e', 'DOCSERVER_TLS_CERT=/certs/server.pem', '-e', 'DOCSERVER_TLS_KEY=/certs/server.key');
  }
  const secret = crypto.randomBytes(24).toString('hex');
  docker('network', 'create', NET);
  // THE QUICK START: only the documented settings (README "Quick start" / "Production: https")
  docker('run', '-d', '--name', DSC, '--network', NET, '--read-only', '--cap-drop', 'ALL', '--security-opt', 'no-new-privileges:true', '--tmpfs', '/tmp:size=256m,uid=10002',
    '-p', `127.0.0.1:${DSPORT}:8787`, '-v', `${VOL}:/data`, '-v', `${RUN}/secrets:/run/secrets:ro`, '-v', `${RUN}/certs:/certs:ro`,
    '-e', 'JWT_ENABLED=true', '-e', `JWT_SECRET=${secret}`, '-e', `DOCSERVER_PUBLIC_URL=${DS}`, ...tls,
    '-e', `DOCSERVER_FETCH_ALLOW=http://${APPC}:3000`, ...(SCHEME === 'http' ? ['-e', `DOCSERVER_FRAME_ORIGINS=${HOST}`] : []),
    ...(args.includes('--opaque-switch') ? ['-e', 'DOCSERVER_ALLOW_OPAQUE_ORIGIN=1'] : []),
    '-e', 'DOCSERVER_INTERNAL_PORT=8780', '-e', `DOCSERVER_INTERNAL_URL=http://${DSC}:8780`, '-e', `DOCSERVER_INTERNAL_ALLOW=${APPC}`, IMAGE);
  docker('run', '-d', '--name', APPC, '--network', NET, '-p', `127.0.0.1:${APPPORT}:3000`, '-v', `${ROOT}/ci/web-smoke/generic-host:/host:ro`, '-v', `${RUN}/docs:/docs:ro`,
    '-e', 'PORT=3000', '-e', `DS_URL=${DS}`, '-e', `SELF_URL=http://${APPC}:3000`, '-e', `JWT_SECRET=${secret}`, 'node:22-alpine', 'node', '/host/host.mjs');
  await until('docserver healthy', () => docker('inspect', '-f', '{{.State.Health.Status}}', DSC) === 'healthy', 90000);
  result.docserver_start = dsLog().split('\n').slice(0, 6);
}

// ---- the app
function buildApp() {
  const apk = path.join(RUN, 'apk', 'mobile-host.apk');
  execFileSync('bash', [path.join(ROOT, 'ci/mobile-host/build.sh'), path.join(RUN, 'ca.pem'), apk], { stdio: 'inherit', env: { ...process.env, MSYS_NO_PATHCONV: '1' } });
  try { L.adb(S, 'uninstall', PKG); } catch { /* not installed */ }
  L.adb(S, 'install', '-r', apk);
}
const extras = (o) => Object.entries(o).map(([k, v]) => `--es ${k} '${v}'`).join(' ');
async function launch(mode, doc, more = {}) {
  L.sh(S, 'am force-stop ' + PKG); L.adb(S, 'logcat', '-c');
  L.sh(S, `am start -n ${PKG}/.MainActivity ${extras({ mode, host: HOST, ds: DS, doc, ...more })}`);
  await until('pid', () => pidOf() || null, 20000);
}
async function cdp() {
  const pid = pidOf();
  try { L.adb(S, 'forward', '--remove', `tcp:${CDP_PORT}`); } catch { /* none */ }
  L.adb(S, 'forward', `tcp:${CDP_PORT}`, `localabstract:webview_devtools_remote_${pid}`);
  return until('devtools', () => connect(CDP_PORT).catch(() => null), 30000);
}
// the emulator's own apps (Messages, System UI) raise "isn't responding" dialogs under load: wait them out, never close our app
const dismiss = () => { try { for (let i = 0; i < 3 && L.tapText(S, /^Wait$/); i++); } catch { /* no dialog */ } };
const imeShown = () => /mInputShown=true|isInputViewShown=true/.test(L.sh(S, 'dumpsys input_method'));
const shot = (name) => { dismiss(); const p = path.join(OUT, name); fs.writeFileSync(p, L.screencap(S)); return path.relative(ROOT, p).replace(/\\/g, '/'); };
async function typeGboard(text) {
  for (const c of text) { const [x, y] = c === ' ' ? L.KEY.space : L.EN_LAYOUT[c]; L.tap(S, x, y); await L.sleep(350); }
}

// what each frame of the page sees: origin, secure context, storage, clipboard, the phone parameter, the viewport
const PROBE = `(() => { let ls = 'ok'; try { localStorage.setItem('__p', '1'); localStorage.removeItem('__p'); } catch (e) { ls = String(e).slice(0, 80); }
  return { url: location.href.replace(/[?#].*/, ''), origin: location.origin, secure: isSecureContext, ancestors: [...(location.ancestorOrigins || [])], localStorage: ls,
    indexedDB: typeof indexedDB, clipboardApi: !!(navigator.clipboard && navigator.clipboard.writeText), phone: new URLSearchParams(location.search).get('phone'),
    w: innerWidth, h: innerHeight, dpr: devicePixelRatio, coarse: matchMedia('(pointer: coarse)').matches }; })()`;
async function probe(c) {
  const out = [];
  for (const f of await c.frames()) out.push(await c.evalIn(new RegExp('^' + f.url.replace(/[.*+?^${}()|[\]\\]/g, '\\$&') + '$'), PROBE).catch((e) => ({ url: f.url, error: String(e) })));
  return out;
}

// the edit per type: Gboard taps where the editor takes text (a cell, the document), CDP keys where the phone has no text target
async function edit(ext, c) {
  if (ext === 'docx' || ext === 'xlsx') {
    // docx: a tap in the page puts the caret there; xlsx: a cell (double tap starts editing it)
    dismiss();
    const [x, y] = ext === 'docx' ? [270, 560] : [200, 420];
    L.sh(S, `input tap ${x} ${y}`);
    if (ext === 'xlsx') { await L.sleep(300); L.sh(S, `input tap ${x} ${y}`); }
    const shown = await until('IME', () => imeShown(), 20000).catch(() => false);
    if (shown) {
      await L.sleep(1500);
      const before = await c.evalIn(null, 'innerHeight');
      await typeGboard('salom ');
      if (ext === 'xlsx') { L.tap(S, ...L.KEY.enter); await L.sleep(500); }
      const after = await c.evalIn(null, 'innerHeight');
      return { how: 'gboard', text: 'salom', ime: true, innerHeight_keyboard: after, innerHeight_note: `top page height with the keyboard up: ${after} CSS px (${before} measured after the keyboard rose)` };
    }
    // no soft keyboard: the same keys through CDP (recorded as such)
    for (const ch of 'salom') await c.key(ch, 'Key' + ch.toUpperCase(), 0, ch);
    if (ext === 'xlsx') await c.key('Enter', 'Enter', 0, '\r');
    return { how: 'cdp-keys (no soft keyboard came up)', text: 'salom', ime: false };
  }
  if (ext === 'pptx') {
    L.sh(S, 'input tap 270 500'); await L.sleep(800);
    await c.key('N', 'KeyN', 2 | 8);   // Ctrl+Shift+N: a new slide
    return { how: 'cdp-keys Ctrl+Shift+N (no text target on a phone)', ime: false };
  }
  L.sh(S, 'input tap 270 500'); await L.sleep(800);
  await c.key('k', 'KeyK', 2); await L.sleep(600);   // pdf: the command palette, Rotate pages clockwise
  for (const ch of 'Rotate pages clockwise') await c.send('Input.insertText', { text: ch });
  await L.sleep(400); await c.key('Enter', 'Enter', 0, '\r');
  return { how: 'cdp-keys: palette, Rotate pages clockwise', ime: false };
}

const zipText = (b) => { try { return execFileSync('python', ['-X', 'utf8', '-I', '-c', 'import sys,zipfile;z=zipfile.ZipFile(sys.argv[1]);print("".join(z.read(n).decode("utf8","replace") for n in z.namelist() if n.endswith(".xml")))', b], { encoding: 'utf8', maxBuffer: 1 << 26 }); } catch { return ''; } };
const slideCount = (f) => (zipText(f).match(/<p:sld /g) || []).length;

async function item(mode, ext) {
  const doc = `sample.${ext}`, it = { mode, ext, steps: {} }, id = `${mode}-${ext}`;
  result.items.push(it);
  const st0 = await hostState();
  const v0 = Buffer.from(await (await fetch(`${HOST_LOCAL}/download?doc=${doc}`)).arrayBuffer());
  // page mode: the host page as it is (layout decided by the editor) and the plain-download path; inline: signed type "mobile" and onRequestSaveAs
  const more = mode === 'page' ? {} : { q: 'type=mobile', saveas: '1' };
  if (/^(opaque|file)$/.test(mode)) it.console = () => logcat().split(String.fromCharCode(10)).filter((l) => /^console|event boot|refused|frame/i.test(l)).slice(0, 12);
  const rec = L.startRecord(S);
  const t0 = Date.now();
  try {
    await launch(mode, doc, more);
    await until('onDocumentReady', () => has('onDocumentReady') || has('onError'), /^(opaque|file)$/.test(mode) ? 60000 : 180000);
    if (has('onError')) throw new Error('onError: ' + JSON.stringify(has('onError').data));
    it.steps.open = { ms: Date.now() - t0, boot: has('boot')?.data ?? null };
    await L.sleep(2500);
    const c = await cdp();
    it.steps.frames = await probe(c);
    it.steps.open.shot = shot(`${id}-open.png`);

    if (mode === 'page' && ext === 'docx') {
      // rotation: the activity is not recreated (configChanges), the editor stays and relays out
      L.sh(S, 'settings put system accelerometer_rotation 0'); L.sh(S, 'settings put system user_rotation 1');
      await L.sleep(4000);
      const land = { shot: shot(`${id}-landscape.png`), w: await c.evalIn(null, 'innerWidth'), pages: lines().filter((l) => l.name === 'pageFinished').length, ready: await c.evalIn(null, '!!window.__editor') };
      L.sh(S, 'settings put system user_rotation 0'); await L.sleep(4000);
      it.steps.rotate = { ...land, back_w: await c.evalIn(null, 'innerWidth'), pages_after: lines().filter((l) => l.name === 'pageFinished').length, errors: lines().filter((l) => l.name === 'onError').length };
    }

    it.steps.edit = await edit(ext, c);
    await until('dirty', () => has('onDocumentStateChange', (d) => d === true), 30000).catch(() => null);
    it.steps.edit.dirty = !!has('onDocumentStateChange', (d) => d === true);
    it.steps.edit.shot = shot(`${id}-edited.png`);
    // the host's own Save button: requestSave -> status 6
    await c.evalIn(null, 'window.__editor.requestSave()');
    await until('onSaved', () => has('onSaved') || has('onWarning'), 90000).catch(() => null);
    it.steps.save = { saved: has('onSaved')?.data ?? null, warning: has('onWarning')?.data ?? null, host: (await hostState()).received.slice(st0.received.length).map((r) => r.status) };

    // a file for the user: Export PDF (Docs, its File > Export command) and the History panel's "Save a copy" (every editor)
    const dl0 = lines().filter((l) => l.name === 'downloaded').length;
    if (ext === 'docx') {
      await c.evalIn(/\/ds\/editor/, `document.querySelector('iframe').contentWindow.postMessage({ type: 'wordcraft:run', id: 'file.exportPdf' }, location.origin)`);
      await until('export downloaded', () => lines().filter((l) => l.name === 'downloaded' || l.name === 'downloadFailed').length > dl0, 90000).catch(() => null);
      const d = lines().filter((l) => l.name === 'downloaded' || l.name === 'downloadFailed').slice(dl0)[0];
      it.steps.export = { got: d?.name ?? 'nothing', ...(d?.data ?? {}), via_event: has('onRequestSaveAs')?.data ? { fileType: has('onRequestSaveAs').data.fileType, title: has('onRequestSaveAs').data.title } : null, pdf: d?.data?.head?.startsWith('255044462d') ?? false };
    }
    const dl1 = lines().filter((l) => l.name === 'downloaded').length;
    const opened = await c.evalIn(/\/ds\/editor/, `(async () => { const b = document.getElementById('hist-open'); if (!b) return 'no history button'; b.click();
      for (let i = 0; i < 50; i++) { await new Promise((r) => setTimeout(r, 200)); const x = [...document.querySelectorAll('#hist-vers button')].find((e) => /Save a copy|copy/i.test(e.textContent)); if (x) { x.click(); return 'clicked'; } } return 'no copy button'; })()`, true).catch((e) => String(e));
    await until('copy downloaded', () => lines().filter((l) => l.name === 'downloaded' || l.name === 'downloadFailed').length > dl1, 60000).catch(() => null);
    const cp = lines().filter((l) => l.name === 'downloaded' || l.name === 'downloadFailed').slice(dl1)[0];
    it.steps.copy = { panel: opened, got: cp?.name ?? 'nothing', ...(cp?.data ?? {}) };
    it.steps.copy.shot = shot(`${id}-copy.png`);
    await c.evalIn(/\/ds\/editor/, `document.getElementById('hist-panel') && [...document.querySelectorAll('#hist-panel button')].find((b) => /Close/i.test(b.textContent))?.click()`).catch(() => null);

    // close: status 2 to the host (the edit was saved in this session)
    await c.evalIn(null, 'window.__editor.close()');
    await until('onClosed', () => has('onClosed'), 90000).catch(() => null);
    await L.sleep(1500);
    const st1 = await hostState();
    it.steps.close = { closed: has('onClosed')?.data ?? null, host_statuses: st1.received.slice(st0.received.length).map((r) => r.status), rejected: st1.rejected };
    c.close();
  } finally {
    it.recording = await L.stopRecord(S, rec, path.join(BIG, `${id}.mp4`)).catch((e) => ({ error: String(e) }));
  }

  // reopen: the host serves what it received; the editor shows it
  const v1 = Buffer.from(await (await fetch(`${HOST_LOCAL}/download?doc=${doc}`)).arrayBuffer());
  const f1 = path.join(RUN, `${id}-v1.${ext}`); fs.writeFileSync(f1, v1);
  const f0 = path.join(RUN, `${id}-v0.${ext}`); fs.writeFileSync(f0, v0);
  it.steps.host_copy = { changed: sha(v0) !== sha(v1), sha256: sha(v1), size: v1.length,
    marker: ext === 'docx' || ext === 'xlsx' ? zipText(f1).includes('salom') : undefined,
    slides: ext === 'pptx' ? [slideCount(f0), slideCount(f1)] : undefined };
  await launch(mode, doc, more);
  await until('reopen ready', () => has('onDocumentReady') || has('onError'), 180000).catch(() => null);
  await L.sleep(3000);
  it.steps.reopen = { ready: !!has('onDocumentReady'), error: has('onError')?.data ?? null, shot: shot(`${id}-reopen.png`) };
  const c2 = await cdp();
  await c2.evalIn(null, 'window.__editor.close()').catch(() => null);
  await until('reopen closed', () => has('onClosed'), 60000).catch(() => null);
  c2.close();
  say(id, JSON.stringify(it.steps.close), JSON.stringify(it.steps.host_copy));
}

try {
  if (!L.isUp(S)) throw new Error(`${AVD} is not up: node scripts/mobile/rig.mjs start ${AVD}`);
  L.sh(S, 'wm size 540x1200'); L.sh(S, 'wm density 240');
  L.sh(S, 'settings put global hide_error_dialogs 1'); L.sh(S, 'settings put secure show_ime_with_hard_keyboard 1');
  L.gboardEnable(S);
  L.sh(S, 'am force-stop com.google.android.apps.messaging');
  result.versions = L.versions(S);
  fs.mkdirSync(RUN, { recursive: true });
  await startServers();
  buildApp();
  for (const mode of MODES) for (const ext of DOCS) {
    try { await item(mode, ext); } catch (e) { result.notes.push(`${mode}-${ext}: ${e.message}`); say('FAIL', mode, ext, e.message); const it = result.items.at(-1); if (it?.console) it.console = it.console(); it.ds_refusals = dsLog().split(String.fromCharCode(10)).filter((l) => /auth.fail|refus/i.test(l)).slice(-5); }
  }
} finally {
  result.docserver_log_tokens = dsLog().split('\n').filter((l) => /eyJ[A-Za-z0-9_-]{10,}|\?t=/.test(l)).length;
  fs.writeFileSync(path.join(OUT, 'docserver-log.txt'), dsLog().split('\n').filter((l) => !/secret|eyJ/i.test(l)).join('\n'));
  fs.writeFileSync(path.join(OUT, 'logcat.txt'), logcat().split('\n').filter((l) => !/\?t=|eyJ/.test(l)).join('\n'));
  fs.writeFileSync(path.join(OUT, 'result.json'), JSON.stringify(result, null, 2));
  if (!args.includes('--keep')) cleanup();
  try { L.adb(S, 'forward', '--remove', `tcp:${CDP_PORT}`); } catch { /* none */ }
  L.sh(S, 'am force-stop ' + PKG);
  say('wrote', path.join(OUT, 'result.json'));
}
