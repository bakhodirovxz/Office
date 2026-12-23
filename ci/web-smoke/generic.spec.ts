import { test, expect, chromium, type Page, type Frame, type Browser } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import * as crypto from 'node:crypto';
import * as fs from 'node:fs';
import * as path from 'node:path';
import * as zlib from 'node:zlib';

// Generic-host rehearsal (packaging/docserver/rehearse-generic.sh): ci/web-smoke/generic-host/host.mjs, a plain ONLYOFFICE-API host,
// against a document server container started with the quick-start settings only. Per format: open, edit, save (callbacks 1, 6, 2,
// new bytes), reopen (the host serves the saved bytes, the editor opens them), download from the host. Plus a view-only open per format,
// and two users in one Docs room across a restart of the server (DS_CONTAINER; without it, a remote server, there is no restart).
const HOST = process.env.HOST_URL ?? 'http://localhost:3000';
// the host page as the browser opens it: the plain-http run (SCHEME=http in rehearse-generic.sh) uses names that are not localhost, so
// that neither the host page nor the editor is a secure context, as on a real plain-http install
const PAGE_HOST = process.env.PAGE_HOST_URL ?? HOST;
const DS = process.env.DS_URL!;
const PIN = process.env.PIN ?? '';
const PLAIN = DS.startsWith('http://');
const SHOTS = process.env.SHOTS ?? path.resolve(__dirname, '../../docs/phase5/evidence/generic');
const MARK = 'QSTART7';
const sha = (b: Buffer) => crypto.createHash('sha256').update(b).digest('hex');
type State = { received: { doc: string; status: number; sha256: string }[]; rejected: string[]; sha: Record<string, string> };
const state = async () => (await fetch(`${HOST}/state`)).json() as Promise<State>;

// the text of every part of a zip (stored or deflated): enough to look for the typed marker and to count slides
function zipParts(b: Buffer): Record<string, string> {
  const out: Record<string, string> = {};
  const e = b.lastIndexOf(Buffer.from([0x50, 0x4b, 0x05, 0x06]));
  const n = b.readUInt16LE(e + 10);
  let p = b.readUInt32LE(e + 16);
  for (let i = 0; i < n; i++) {
    const method = b.readUInt16LE(p + 10), csize = b.readUInt32LE(p + 20), nlen = b.readUInt16LE(p + 28), xlen = b.readUInt16LE(p + 30), clen = b.readUInt16LE(p + 32), off = b.readUInt32LE(p + 42);
    const name = b.subarray(p + 46, p + 46 + nlen).toString();
    const data = b.subarray(off + 30 + b.readUInt16LE(off + 26) + b.readUInt16LE(off + 28)).subarray(0, csize);
    out[name] = (method === 8 ? zlib.inflateRawSync(data) : data).toString('utf8');
    p += 46 + nlen + xlen + clen;
  }
  return out;
}
const hasMark = (b: Buffer) => Object.values(zipParts(b)).some((t) => t.includes(MARK));
const slides = (b: Buffer) => Object.keys(zipParts(b)).filter((n) => /^ppt\/slides\/slide\d+\.xml$/.test(n)).length;

// route is a prefix: with co-editing on (the default) Docs loads from /docs-coedit/
const FORMATS: { name: string; route: string; magic: string; edit: (page: Page, ed: Frame) => Promise<void>; changed: (before: Buffer, after: Buffer) => boolean }[] = [
  { name: 'sample.docx', route: 'docs', magic: 'PK', edit: async (page, ed) => { await ed.locator('canvas').first().click({ position: { x: 300, y: 200 } }); await page.keyboard.type(MARK, { delay: 60 }); }, changed: (_, a) => hasMark(a) },
  { name: 'sample.xlsx', route: 'sheets', magic: 'PK', edit: async (page, ed) => { await ed.locator('canvas').first().click({ position: { x: 420, y: 420 } }); await page.keyboard.type(MARK, { delay: 60 }); await page.keyboard.press('Enter'); }, changed: (_, a) => hasMark(a) },
  { name: 'sample.pptx', route: 'slides', magic: 'PK', edit: async (page, ed) => { await ed.locator('canvas').first().click({ position: { x: 500, y: 350 } }); await page.keyboard.press('Control+Shift+N'); }, changed: (b, a) => slides(a) === slides(b) + 1 },
  { name: 'sample.pdf', route: 'pdf', magic: '%PDF', edit: async (page, ed) => { await ed.locator('canvas').first().click({ position: { x: 550, y: 400 } }); await page.keyboard.press('Control+k'); await page.waitForTimeout(500); await page.keyboard.type('Rotate pages clockwise'); await page.waitForTimeout(300); await page.keyboard.press('Enter'); }, changed: (b, a) => !a.equals(b) },
];

const ARGS = [PLAIN ? '--host-resolver-rules=MAP *.hoshiya.test 127.0.0.1' : `--ignore-certificate-errors-spki-list=${PIN}`, '--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist', '--enable-webgl'];
const open = async (browser: Browser, doc: string, mode = 'edit', query = '') => {
  const page = await (await browser.newContext({ viewport: { width: 1200, height: 800 } })).newPage();
  const problems: string[] = [], clipboard: string[] = [];
  page.on('pageerror', (e) => problems.push(e.message));
  page.on('console', (m) => { if (/clipboard|copy\/cut/i.test(m.text())) clipboard.push(m.text()); });
  await page.goto(`${PAGE_HOST}/host?doc=${doc}&mode=${mode}${query}`);
  await expect.poll(() => page.locator('body').getAttribute('data-state'), { timeout: 90_000 }).toMatch(/ready|error/);
  expect(`${await page.locator('body').getAttribute('data-state')}|${await page.locator('#detail').textContent()}`).toBe('ready|');
  return { page, problems, clipboard };
};
const closeIt = async (page: Page) => {
  await page.evaluate(() => (window as any).__editor.close());
  await expect.poll(() => page.locator('body').getAttribute('data-state'), { timeout: 30_000 }).toBe('closed');
};

// a co-editing room (docx) makes its last callback coedit_grace_s (10 s) after the last editor left: wait until nothing has come for 15 s
const settled = async (ext: string) => {
  if (ext !== 'docx') return;
  for (let n = -1, now = (await state()).received.length; n !== now; now = (await state()).received.length) { n = now; await new Promise((r) => setTimeout(r, 15_000)); }
};

for (const f of FORMATS) {
  const ext = f.name.split('.').pop()!;
  test(`${ext}: open, edit, save, reopen, download`, async () => {
    fs.mkdirSync(SHOTS, { recursive: true });
    const browser = await chromium.launch({ args: ARGS });
    try {
      const s0 = await state();
      const v0 = Buffer.from(await (await fetch(`${HOST}/download?doc=${f.name}`)).arrayBuffer());
      const { page, problems, clipboard } = await open(browser, f.name);
      await page.screenshot({ path: path.join(SHOTS, `${ext}-1-open.png`) });
      const ed = page.frames().find((fr) => fr.url().startsWith(`${DS}/${f.route}`))!;
      expect(ed, 'the editor frame').toBeTruthy();
      // the plain-http run must really be outside a secure context (localhost would be one), the https run inside
      expect(await ed.evaluate(() => window.isSecureContext), 'isSecureContext of the editor').toBe(!PLAIN);
      await f.edit(page, ed);
      await expect.poll(() => page.evaluate(() => (window as any).__dirty), { timeout: 15_000 }).toBe(true);
      if (ext === 'docx') { // copy to the system clipboard: what the editor logs about it (eframe needs a secure context for it)
        await page.keyboard.press('Control+a'); await page.keyboard.press('Control+c'); await page.waitForTimeout(1000);
        console.log(`docx copy (${PLAIN ? 'http' : 'https'}): clipboard log ${JSON.stringify(clipboard)}`);
      }
      await page.screenshot({ path: path.join(SHOTS, `${ext}-2-edited.png`) });
      await page.evaluate(() => (window as any).__editor.requestSave());
      await expect.poll(() => page.locator('body').getAttribute('data-state'), { timeout: 30_000 }).toBe('saved');
      await closeIt(page);
      // in a co-editing room the final copy (status 2) is made after the last editor has left
      await expect.poll(async () => (await state()).received.length - s0.received.length, { timeout: 60_000 }).toBeGreaterThanOrEqual(3);
      const s1 = await state();
      expect(s1.received.slice(s0.received.length).map((r) => [r.doc, r.status])).toEqual([[f.name, 1], [f.name, 6], [f.name, 2]]); // 1: first change, 6: the save, 2: closed
      expect(s1.rejected).toEqual(s0.rejected);
      expect(s1.sha[f.name]).not.toBe(s0.sha[f.name]);

      // reopen: the host now serves the saved bytes; the editor opens them
      const again = await open(browser, f.name);
      await again.page.screenshot({ path: path.join(SHOTS, `${ext}-3-reopened.png`) });
      await closeIt(again.page); // nothing edited: no new version
      await settled(ext);
      const s2 = await state();
      expect(s2.sha[f.name]).toBe(s1.sha[f.name]);

      // download from the host: the saved document
      const v1 = Buffer.from(await (await fetch(`${HOST}/download?doc=${f.name}`)).arrayBuffer());
      expect(v1.subarray(0, f.magic.length).toString('latin1')).toBe(f.magic);
      expect(sha(v1)).toBe(s1.sha[f.name]);
      expect(f.changed(v0, v1), 'the saved bytes hold the edit').toBe(true);
      expect(problems.concat(again.problems)).toEqual([]);
      console.log(`${ext}: ${v0.length} -> ${v1.length} bytes, callbacks ${s1.received.slice(s0.received.length).map((r) => r.status)}`);
    } finally { await browser.close(); }
  });

  test(`${ext}: view-only open takes no edit and saves nothing`, async () => {
    const browser = await chromium.launch({ args: ARGS });
    try {
      const s0 = await state();
      const { page, problems } = await open(browser, f.name, 'view');
      const ed = page.frames().find((fr) => fr.url().startsWith(`${DS}/${f.route}`))!;
      await f.edit(page, ed);
      await page.keyboard.press('Control+s');
      await page.waitForTimeout(3000);
      expect(await page.evaluate(() => (window as any).__dirty)).not.toBe(true);
      await page.evaluate(() => (window as any).__editor.requestSave());
      await page.waitForTimeout(2000);
      await page.screenshot({ path: path.join(SHOTS, `${ext}-4-viewonly.png`) });
      await closeIt(page);
      await settled(ext);
      const s1 = await state();
      expect(s1.received.length).toBe(s0.received.length); // no callback at all for a view session
      expect(s1.sha[f.name]).toBe(s0.sha[f.name]);
      expect(problems).toEqual([]);
    } finally { await browser.close(); }
  });
}

test('docx: two users edit one document, the server restarts, the final file holds everything once', async () => {
  const browser = await chromium.launch({ args: ARGS });
  try {
    const s0 = await state();
    const key = `room_${crypto.randomBytes(6).toString('hex')}`;
    const join = async (u: string) => {
      const o = await open(browser, 'sample.docx', 'edit', `&key=${key}&user=${u}&uname=${u}`);
      const wrapper = o.page.frames().find((f) => f.url().includes('/ds/editor'))!;
      const ed = o.page.frames().find((f) => f.url().startsWith(`${DS}/docs-coedit/`))!;
      expect(ed, 'the co-edit build of Docs').toBeTruthy();
      const net = () => wrapper.evaluate(() => `${document.body.dataset.coedit} ${document.body.dataset.coeditTransport}`);
      return { ...o, ed, net };
    };
    const a = await join('ua'), b = await join('ub');
    const type = async (m: typeof a, text: string) => {
      await m.ed.locator('canvas').first().click({ position: { x: 300, y: 200 } });
      await m.page.keyboard.press('Control+End');
      await m.page.keyboard.type(text, { delay: 60 });
      await m.page.waitForTimeout(3000); // reaches the other member before that one types at the same place
    };
    for (const m of [a, b]) await expect.poll(m.net, { timeout: 30_000 }).toBe('online socket');
    await type(a, 'ROOMAA');
    await type(b, 'ROOMBB');
    const ds = process.env.DS_CONTAINER;
    if (ds) {
      const docker = (...x: string[]) => execFileSync('docker', x).toString().trim();
      docker('stop', ds);
      await expect.poll(a.net, { timeout: 30_000 }).toContain('offline');
      const upgrade = process.env.DS_UPGRADE; // `docker run` arguments, one per line: another image takes over the data (UPGRADE_TO)
      if (upgrade) { docker('rm', ds); docker(...upgrade.split('\n')); } else docker('start', ds);
      await expect.poll(() => docker('inspect', '-f', '{{.State.Health.Status}}', ds), { timeout: 90_000 }).toBe('healthy');
      for (const m of [a, b]) await expect.poll(m.net, { timeout: 90_000 }).toContain('online');
      console.log(`after the restart: ${await a.net()}, ${await b.net()}`);
      await type(a, 'ROOMCC');
      await type(b, 'ROOMDD');
    }
    await a.page.screenshot({ path: path.join(SHOTS, 'docx-5-room.png') });
    await closeIt(a.page);
    await closeIt(b.page);
    await settled('docx');
    const s1 = await state();
    expect(s1.received.slice(s0.received.length).filter((r) => r.status === 2).length).toBe(1); // one final copy for the room
    expect(s1.received.at(-1)!.status).toBe(2);
    expect(s1.rejected).toEqual(s0.rejected);
    const bytes = Buffer.from(await (await fetch(`${HOST}/download?doc=sample.docx`)).arrayBuffer());
    const text = zipParts(bytes)['word/document.xml'].replace(/<[^>]*>/g, '');
    for (const m of ['ROOMAA', 'ROOMBB', ...(ds ? ['ROOMCC', 'ROOMDD'] : [])]) expect(text.split(m).length - 1, m).toBe(1);
    expect(a.problems.concat(b.problems)).toEqual([]);
  } finally { await browser.close(); }
});
