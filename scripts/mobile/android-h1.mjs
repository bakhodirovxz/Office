// Gate-review H1 on the emulator: a Save must never write into a file other than the document the page has open.
//   node scripts/mobile/android-h1.mjs <new|dirty|recover|inplace|readonly> <app.apk>   (starts HRM_Pixel_8 when it is not up; installs the apk; a DEBUG apk: the page is driven over CDP)
//   new    VIEW h1-a.docx, Home, New, a save from the new document        -> h1-a.docx must be unchanged, the Save as dialog must be offered
//   dirty  VIEW h1-a.docx (dirty), VIEW h1-b.docx, Cancel "leave unsaved changes?", a save from A -> h1-b.docx must be unchanged, Save as offered
//   inplace  VIEW with a write grant, a save from the opened document -> h1-a.docx holds the saved bytes, no dialog (the token matches)
//   readonly VIEW with a read grant only, a save -> h1-a.docx unchanged, Save as offered
//   recover  (A2) autosave + a renderer crash: the copy is reopened and its .trying marker cleared; then a stale marker + restart: the shell asks, Cancel discards the copy
// The save is the editor's own message (wordcraft:save, posted from the editor frame over CDP, bytes "H1-..."): no editor UI is tapped. Exit 1 when the
// original was overwritten or no Save as dialog came up. Synthetic fixtures only (fixtures/lines.docx, fixtures/blank.docx).
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import * as L from './lib.mjs';

const [kase, apk] = process.argv.slice(2);
if (!['new', 'dirty', 'recover', 'inplace', 'readonly'].includes(kase) || !apk) { console.error('usage: android-h1.mjs <new|dirty|recover|inplace|readonly> <app.apk>'); process.exit(2); }
const HERE = path.dirname(fileURLToPath(import.meta.url));
const S = await L.startAvd('HRM_Pixel_8'), PKG = L.APP_ID, ACT = `${PKG}/office.android.MainActivity`;
const MIME = 'application/vnd.openxmlformats-officedocument.wordprocessingml.document';
const GR = '--grant-read-uri-permission --grant-write-uri-permission';
const sha = (b) => createHash('sha256').update(b).digest('hex').slice(0, 16);
const log = (...a) => console.log(`[h1-${kase}]`, ...a);
const FILES = { 'h1-a.docx': path.join(HERE, 'fixtures/lines.docx'), 'h1-b.docx': path.join(HERE, 'fixtures/blank.docx') };

L.adb(S, 'install', '-r', apk);
L.sh(S, 'am force-stop com.google.android.documentsui'); L.sh(S, 'pm clear ' + PKG);   // no recovery copy of an earlier run: it would ask "leave unsaved changes?" at the first VIEW
const want = {};
for (const [n, f] of Object.entries(FILES)) { L.sh(S, `rm -f /sdcard/Download/${n}`); L.adb(S, 'push', f, `/sdcard/Download/${n}`); want[n] = sha(fs.readFileSync(f)); L.sh(S, `am broadcast -a android.intent.action.MEDIA_SCANNER_SCAN_FILE -d file:///sdcard/Download/${n} >/dev/null`); }
const uri = async (n) => {
  for (let i = 0; i < 15; i++) { const m = new RegExp(`_id=(\\d+), _display_name=${n.replace('.', '\\.')}`).exec(L.sh(S, 'content query --uri content://media/external/downloads --projection _id:_display_name')); if (m) return `content://media/external/downloads/${m[1]}`; await L.sleep(1000); }
  throw new Error(n + ' is not in the media store');
};
const pull = (n) => { const f = path.join(process.env.TEMP ?? '.', `h1-pull-${n}`); L.adb(S, 'pull', `/sdcard/Download/${n}`, f); const h = sha(fs.readFileSync(f)); fs.rmSync(f); return h; };
const view = async (n) => L.sh(S, `am start -a android.intent.action.VIEW -d ${await uri(n)} -t ${MIME} ${GR} -n ${ACT}`);

// ---- raw CDP into the app's WebView (debug apk)
let ws, id = 0; const wait = new Map(), ctx = new Map();
async function attach() {
  let pid = ''; for (let i = 0; i < 40 && !pid; i++) { try { pid = L.sh(S, `pidof ${PKG}`).split(/\s+/)[0]; } catch { /* not yet */ } await L.sleep(500); }
  L.adb(S, 'forward', 'tcp:9223', `localabstract:webview_devtools_remote_${pid}`);
  let t; for (let i = 0; i < 40 && !t; i++) { try { t = (await (await fetch('http://127.0.0.1:9223/json/list')).json()).find((x) => x.type === 'page' && x.url.includes('appassets')); } catch { /* not yet */ } if (!t) await L.sleep(1000); }
  if (!t) throw new Error('no WebView target');
  ws = new WebSocket(t.webSocketDebuggerUrl); await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
  ws.onmessage = (m) => {
    const d = JSON.parse(m.data);
    if (d.id && wait.has(d.id)) { wait.get(d.id)(d); wait.delete(d.id); }
    if (d.method === 'Runtime.executionContextCreated') ctx.set(d.params.context.id, d.params.context);
    if (d.method === 'Runtime.executionContextDestroyed') ctx.delete(d.params.executionContextId);
    if (d.method === 'Runtime.executionContextsCleared') ctx.clear();
  };
  await send('Runtime.enable');
}
const send = (method, params = {}) => new Promise((r, j) => { const i = ++id; wait.set(i, (d) => (d.error ? j(new Error(d.error.message)) : r(d.result))); ws.send(JSON.stringify({ id: i, method, params })); setTimeout(() => { if (wait.delete(i)) j(new Error('cdp timeout ' + method)); }, 60000); });
const ev = async (expression, contextId) => (await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true, ...(contextId ? { contextId } : {}) })).result?.value;
async function frameCtx() {   // the editor iframe's own context (the shell page is the top one)
  for (let i = 0; i < 40; i++) { const c = [...ctx.values()].filter((x) => x.auxData?.isDefault && x.id !== topCtx()).sort((p, q) => q.id - p.id)[0]; if (c) return c.id; await L.sleep(500); }
  throw new Error('no editor frame context');
}
const topCtx = () => { const c = [...ctx.values()].filter((x) => x.auxData?.isDefault).sort((a, b) => a.id - b.id); return c.length ? c[0].id : 0; };
const editorReady = async () => { for (let i = 0; i < 90; i++) { if (await ev(`!document.getElementById('editor').hidden && document.getElementById('ed-status').textContent === ''`).catch(() => false)) return; await L.sleep(1000); } throw new Error('editor not ready'); };
const post = async (msg) => { const c = await frameCtx(); await ev(`parent.postMessage(${msg}, location.origin)`, c); };
const saveMsg = (name, text) => `{type:'wordcraft:save', name:'${name}', bytes:new TextEncoder().encode('${text}').buffer}`;
const tapText = (re) => { try { return L.tapText(S, re); } catch { return false; } };   // uiautomator is killed now and then on a loaded emulator
const focus = () => L.sh(S, 'dumpsys window | grep -m1 mCurrentFocus');

if (kase === 'readonly') L.sh(S, `am start -a android.intent.action.VIEW -d ${await uri('h1-a.docx')} -t ${MIME} --grant-read-uri-permission -n ${ACT}`); else await view('h1-a.docx');
await L.sleep(4000); await attach(); await editorReady(); await L.sleep(2000);
const ls = () => { try { return L.sh(S, `run-as ${PKG} ls files/recover`).split(/\s+/).filter(Boolean); } catch { return []; } };
if (kase === 'recover') {
  const b64 = fs.readFileSync(FILES['h1-a.docx']).toString('base64');
  await post(`{type:'wordcraft:autosave', name:'h1-a.docx', bytes:Uint8Array.from(atob('${b64}'), (c) => c.charCodeAt(0)).buffer}`); await L.sleep(2000);
  log('after autosave, files/recover:', ls().join(' '));
  send('Page.crash').catch(() => {}); ws.close(); ctx.clear(); await L.sleep(8000);
  await attach();
  let st = ''; for (let i = 0; i < 60 && !/^Recovered/.test(st); i++) { await L.sleep(1500); st = await ev(`document.getElementById('ed-status').textContent`).catch(() => ''); }
  await L.sleep(2000);
  const after = ls(); log('renderer crashed, status:', JSON.stringify(st), '; files/recover:', after.join(' '));
  const reopened = /^Recovered/.test(st), cleared = after.includes('docs') && !after.includes('docs.trying');
  L.sh(S, `run-as ${PKG} touch files/recover/docs.trying`);   // the state a recovery that killed the page leaves
  L.sh(S, 'am force-stop ' + PKG); L.sh(S, `am start -n ${ACT}`); await L.sleep(8000);
  let asked = false, cancelled = false;
  for (let i = 0; i < 10 && !asked; i++) { try { L.sh(S, 'uiautomator dump /sdcard/ui.xml >/dev/null'); asked = /Try again|Повторить|urinib|уриниб/.test(L.sh(S, 'cat /sdcard/ui.xml')); } catch { /* retry */ } if (!asked) await L.sleep(2000); }
  if (asked) { for (let i = 0; i < 5 && !cancelled; i++) cancelled = tapText(/^Cancel$/i); }
  await L.sleep(3000);
  const end = ls(); log('stale marker: asked', asked, ', Cancel tapped', cancelled, '; files/recover:', end.join(' ') || '(empty)');
  L.sh(S, 'am force-stop ' + PKG); ws?.close();
  const pass = reopened && cleared && asked && cancelled && !end.includes('docs');
  log(pass ? 'PASS' : 'FAIL'); process.exit(pass ? 0 : 1);
}
let victim;
if (kase === 'inplace' || kase === 'readonly') {
  victim = 'h1-a.docx'; await post(saveMsg('h1-a.docx', 'H1-INPLACE-BYTES'));
} else if (kase === 'new') {
  victim = 'h1-a.docx';
  await ev(`document.getElementById('back').click()`); await L.sleep(1500);
  await ev(`document.querySelector('#cards button').click()`); await L.sleep(2500); tapText(/^OK$/i); await L.sleep(2000); await editorReady();   // the editor may call the opened file dirty: "leave it anyway?" -> OK
  await L.sleep(3000);
  await post(saveMsg('h1-new.docx', 'H1-NEW-DOCUMENT'));
} else {
  victim = 'h1-b.docx';
  await post(`{type:'wordcraft:dirty', dirty:true}`);
  await view('h1-b.docx');
  let ok = false; for (let i = 0; i < 20 && !ok; i++) { await L.sleep(1500); ok = tapText(/^Cancel$/i); }
  if (!ok) throw new Error('no "leave unsaved changes?" dialog');
  await L.sleep(1500);
  await post(saveMsg('h1-a.docx', 'H1-A-EDITS'));
}
await L.sleep(7000);
const f = focus(), offered = /documentsui/i.test(f), got = pull(victim);
log('focus:', f.trim().slice(-70));
log(`${victim} unchanged: ${got === want[victim]} (want ${want[victim]}, got ${got}); Save as dialog offered: ${offered}`);
L.sh(S, 'input keyevent KEYCODE_BACK'); await L.sleep(1000); L.sh(S, 'am force-stop com.google.android.documentsui'); L.sh(S, 'am force-stop ' + PKG);
ws.close();
const pass = kase === 'inplace' ? got === sha(Buffer.from('H1-INPLACE-BYTES')) && !offered : got === want[victim] && offered;
log(pass ? 'PASS' : 'FAIL');
process.exit(pass ? 0 : 1);
