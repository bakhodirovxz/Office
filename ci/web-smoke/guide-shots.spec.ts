import { test, expect, chromium, type Frame, type Page } from '@playwright/test';
import { spawn, type ChildProcess } from 'node:child_process';
import * as crypto from 'node:crypto';
import * as fs from 'node:fs';
import * as net from 'node:net';
import * as os from 'node:os';
import * as path from 'node:path';

// Screenshots for the Uzbek user guide (docs/guide, PLAN phase 10 WP8): the web build in the uz-Latn UI, synthetic documents only, 1280 x 800.
// The editors draw on a canvas, so they are driven by keyboard and coordinates (a ribbon tab or button is where it is at this size). Re-run per release:
//   npm exec --prefix ci/web-smoke -- playwright test --config ci/web-smoke/playwright.guide-shots.config.ts
// Env: SUITE_SERVE_BIN, CONVERT_API_FAKE_TOOL (default: the services release build), SHELL_DIST_ROOT (dists with shell/ and, for the co-editing shot,
// docs-web-coedit/), GUIDE_IMG_DIR (default docs/guide/img). Nothing is written under the dists; the work files go to the OS temp dir.
const ROOT = path.resolve(__dirname, '../..');
const SVC = process.env.CONVERT_SERVICES_DIR ?? 'E:/office-target/p1/services/release';
const BIN = process.env.SUITE_SERVE_BIN ?? path.join(SVC, 'hoshiya-serve.exe');
const FAKE = process.env.CONVERT_API_FAKE_TOOL ?? path.join(SVC, 'convert-api-fake-tool.exe');
const DIST = process.env.SHELL_DIST_ROOT ?? 'E:/office-target/p1/dist';
const OUT = path.resolve(process.env.GUIDE_IMG_DIR ?? path.join(ROOT, 'docs/guide/img'));
// synthetic inputs: a committed sample PDF, a committed sample document, and a one-page PDF with a document script made below
const SAMPLE_PDF = path.join(ROOT, 'docs/phase4/wp23/fixtures/namuna-hisobot.pdf');
const SAMPLE_DOCX = path.join(ROOT, 'scripts/mobile/fixtures/lines.docx');
const COEDIT_DOCX = path.join(ROOT, 'domains/docs/crates/docs-translit/tests/fixtures/word/01-split-runs.docx');
const GL = ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist', '--enable-webgl'];

const free = () => new Promise<number>((ok) => { const s = net.createServer().listen(0, '127.0.0.1', () => { const p = (s.address() as net.AddressInfo).port; s.close(() => ok(p)); }); });
const f = (p: string) => p.replace(/\\/g, '/');
const shot = (page: Page, name: string) => page.screenshot({ path: path.join(OUT, `${name}.png`) });

/** A one-page PDF whose catalog has an OpenAction JavaScript: the PDF editor answers with its "scripts are off" notice bar. */
function scriptPdf(): Buffer {
  const stream = 'BT /F1 24 Tf 72 740 Td (Sinov hujjati) Tj 0 -36 Td /F1 14 Tf (Bu hujjatda skript bor.) Tj ET';
  const objs = [
    '<< /Type /Catalog /Pages 2 0 R /OpenAction 5 0 R >>',
    '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F1 6 0 R >> >> >>',
    `<< /Length ${stream.length} >>\nstream\n${stream}\nendstream`,
    '<< /S /JavaScript /JS (app.alert\\("Sinov"\\);) >>',
    '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',
  ];
  let out = '%PDF-1.4\n';
  const off: number[] = [];
  objs.forEach((o, i) => { off.push(out.length); out += `${i + 1} 0 obj\n${o}\nendobj\n`; });
  const x = out.length;
  out += `xref\n0 ${objs.length + 1}\n0000000000 65535 f \n${off.map((o) => `${String(o).padStart(10, '0')} 00000 n \n`).join('')}`;
  out += `trailer\n<< /Size ${objs.length + 1} /Root 1 0 R >>\nstartxref\n${x}\n%%EOF\n`;
  return Buffer.from(out, 'latin1');
}

async function start(bin: string, args: string[], env: Record<string, string>): Promise<{ proc: ChildProcess; base: string }> {
  const proc = spawn(bin, args, { env });
  const base = await new Promise<string>((ok, bad) => {
    let out = '';
    proc.stdout!.on('data', (d) => { out += d; const m = /listening on (http:\/\/\S+)/.exec(out); if (m) ok(m[1]); });
    proc.on('exit', (c) => bad(new Error(`suite-serve exited early (${c}): ${out}`)));
    setTimeout(() => bad(new Error('suite-serve did not start')), 20000);
  });
  return { proc, base };
}

let proc: ChildProcess;
let base: string;
let dir: string;

test.beforeAll(async () => {
  fs.mkdirSync(OUT, { recursive: true });
  dir = fs.mkdtempSync(path.join(os.tmpdir(), 'guide-shots-'));
  const cfg = path.join(dir, 'api.toml');
  fs.writeFileSync(cfg, `listen = "127.0.0.1:${await free()}"\nwork_dir = "${f(path.join(dir, 'work'))}"\nmax_file_mb = 1\n`);
  fs.writeFileSync(path.join(dir, 'script.pdf'), scriptPdf());
  const env = { ...process.env } as Record<string, string>;
  for (const t of ['DOCS', 'SHEETS', 'SLIDES', 'PDF']) env[`CONVERT_${t}_CLI`] = FAKE;
  ({ proc, base } = await start(BIN, ['--config', cfg, '--dist', DIST, '--shell', path.join(DIST, 'shell'), '--brand', path.join(ROOT, 'brand/brand.toml')], env));
});
test.afterAll(() => { proc?.kill(); fs.rmSync(dir, { recursive: true, force: true }); });

const frameAt = async (page: Page, part: string) => {
  let frame: Frame | undefined;
  await expect.poll(() => (frame = page.frames().find((fr) => fr.url().includes(part)))).toBeTruthy();
  return frame!;
};
const editorUp = async (page: Page, route: string) => {
  await page.waitForFunction((r) => !!document.querySelector(`iframe[src^="${r}"]`), route);
  const frame = await frameAt(page, route);
  await frame.waitForFunction(() => !!(window as any).wasmBindings && !document.querySelector('[id$="_loading"]'), undefined, { timeout: 120_000 });
  await page.waitForTimeout(2500); // the first frame of the canvas
};
async function home(page: Page) {
  await page.goto(base + '/');
  await page.selectOption('#lang', 'uz-Latn');
  await page.waitForTimeout(600);
}
const card = (page: Page, i: number) => page.locator('#cards li').nth(i).getByRole('button').click();

test('home', async ({ page }) => {
  await home(page);
  await shot(page, 'home');
});

test('docs: text, File menu, export, transliteration, command list', async ({ page }) => {
  await home(page);
  await card(page, 0);
  await editorUp(page, '/docs/');
  await page.mouse.click(640, 300);
  await page.keyboard.type('Hurmatli hamkasblar!');
  await page.keyboard.press('Enter');
  await page.keyboard.type('Majlis ertaga soat 10:00 da oʻtkaziladi. Shahar hokimiyatiga borish kerak.');
  await page.waitForTimeout(500);
  await shot(page, 'docs-text');
  await page.mouse.click(28, 53); // Fayl
  await page.waitForTimeout(700);
  await shot(page, 'docs-file');
  await page.mouse.click(78, 417); // Eksport
  await page.waitForTimeout(900);
  await shot(page, 'docs-export');
  await page.mouse.click(26, 32); // back to the document
  await page.waitForTimeout(700);
  await page.mouse.click(199, 53); // Hujjat
  await page.waitForTimeout(700);
  await shot(page, 'docs-translit');
  await page.mouse.click(458, 100); // Lotinchadan kirillchaga
  await page.waitForTimeout(1500);
  await shot(page, 'docs-translit-result');
  await page.keyboard.press('F1');
  await page.waitForTimeout(1200);
  await shot(page, 'palette');
});

test('sheets: a small table with a sum', async ({ page }) => {
  await home(page);
  await card(page, 1);
  await editorUp(page, '/sheets/');
  await page.mouse.click(56, 148); // A1
  for (const t of ['Mahsulot', 'Qalam', 'Daftar', 'Papka', 'Jami']) { await page.keyboard.type(t); await page.keyboard.press('Enter'); await page.waitForTimeout(200); }
  await page.mouse.click(114, 148); // B1
  for (const t of ['Narx (soʻm)', '1200', '4500', '3000', '=SUM(B2:B4)']) { await page.keyboard.type(t); await page.keyboard.press('Enter'); await page.waitForTimeout(200); }
  await page.mouse.click(114, 215); // B5
  await page.waitForTimeout(600);
  await shot(page, 'sheets-data');
});

test('slides: a title slide', async ({ page }) => {
  await home(page);
  await card(page, 2);
  await editorUp(page, '/slides/');
  await page.mouse.click(760, 290);
  await page.keyboard.type('Yillik hisobot');
  await page.mouse.click(760, 470);
  await page.keyboard.type('2026-yil natijalari');
  await page.mouse.click(700, 640); // outside the placeholders
  await page.waitForTimeout(800);
  await shot(page, 'slides-edit');
});

for (const [name, file] of [['pdf-open', SAMPLE_PDF], ['pdf-scripts', 'script.pdf']] as const) {
  test(`pdf: ${name}`, async ({ page }) => {
    await home(page);
    await page.setInputFiles('#file', file === 'script.pdf' ? path.join(dir, file) : file);
    await editorUp(page, '/pdf/');
    await page.waitForTimeout(2500);
    await shot(page, name);
  });
}

test('converter', async ({ page }) => {
  await page.goto(base + '/convert/');
  await page.selectOption('#lang', 'uz-Latn');
  await page.setInputFiles('input[type=file]', SAMPLE_DOCX);
  await expect(page.locator('body')).toContainText(path.basename(SAMPLE_DOCX));
  await page.waitForTimeout(800);
  await shot(page, 'convert');
});

test('docs on a narrow touch screen: the Telefon button', async ({ browser }) => {
  const ctx = await browser.newContext({ viewport: { width: 400, height: 800 }, hasTouch: true, isMobile: true });
  const page = await ctx.newPage();
  await home(page);
  await page.locator('#cards li').first().getByRole('button').tap();
  await editorUp(page, '/docs/');
  await shot(page, 'docs-phone');
  await ctx.close();
});

// Co-editing: two people, one document key, through the document server and the generic ONLYOFFICE-API host (as coedit-docs.spec.ts).
test('docs: two people edit one document through a server', async () => {
  test.skip(!fs.existsSync(path.join(DIST, 'docs-web-coedit', 'index.html')), 'docs-web-coedit is not built');
  const [dsPort, hostPort, intPort] = [await free(), await free(), await free()];
  const DS = `http://127.0.0.1:${dsPort}`;
  const HOST = `http://localhost:${hostPort}`;
  const cd = path.join(dir, 'coedit');
  fs.mkdirSync(path.join(cd, 'docs'), { recursive: true });
  fs.copyFileSync(COEDIT_DOCX, path.join(cd, 'docs/namuna.docx'));
  const secret = crypto.randomBytes(32).toString('hex');
  fs.writeFileSync(path.join(cd, 'server-secret'), crypto.randomBytes(48));
  fs.writeFileSync(path.join(cd, 'provider-secret'), secret);
  fs.writeFileSync(path.join(cd, 'converter-secret'), crypto.randomBytes(48));
  const q = (n: string) => f(path.join(cd, n));
  fs.writeFileSync(path.join(cd, 'api.toml'), [
    `listen = "127.0.0.1:${dsPort}"`, 'auth = "jwt"', `secret_file = "${q('converter-secret')}"`, 'tls = "none"', `public_url = "${DS}"`,
    `work_dir = "${q('work')}"`, `store_dir = "${q('store')}"`,
    '[docserver]', `server_secret_file = "${q('server-secret')}"`, `data_dir = "${q('data')}"`, `internal_listen = "127.0.0.1:${intPort}"`,
    'internal_allow = ["127.0.0.1"]', `internal_url = "http://127.0.0.1:${intPort}"`, 'close_idle_minutes = 15',
    'coedit = true', 'coedit_max_step_kb = 16', 'coedit_grace_s = 3', 'coedit_fsync_ms = 20',
    '[[docserver.providers]]', 'name = "docsapi"', 'issuer = "docsapi"', 'compat = "docsapi"', `secret_file = "${q('provider-secret')}"`,
    `fetch_allow = [{ url = "http://127.0.0.1:${hostPort}", internal = true }]`, `callback_allow = [{ url = "http://127.0.0.1:${hostPort}", internal = true }]`,
    `frame_origins = ["${HOST}"]`, 'edit_types = ["docx"]', 'history = "session"',
  ].join('\n'));
  const env = { ...process.env } as Record<string, string>;
  for (const t of ['DOCS', 'SHEETS', 'SLIDES', 'PDF']) env[`CONVERT_${t}_CLI`] = 'unused';
  const ds = (await start(BIN, ['--config', path.join(cd, 'api.toml'), '--dist', DIST, '--shell', path.join(DIST, 'shell'), '--brand', path.join(ROOT, 'brand/brand.toml')], env)).proc;
  const host = spawn(process.execPath, [path.join(__dirname, 'generic-host/host.mjs')], {
    env: { ...process.env, PORT: String(hostPort), DS_URL: DS, SELF_URL: `http://127.0.0.1:${hostPort}`, JWT_SECRET: secret, DOCS_DIR: path.join(cd, 'docs') },
  });
  const browser = await chromium.launch({ args: GL });
  try {
    const key = `guide_${Date.now().toString(36)}`;
    const tabs: Page[] = [];
    for (const [id, name] of [['u1', 'Ali'], ['u2', 'Vali']]) {
      const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
      const page = await ctx.newPage();
      await page.goto(`${HOST}/host?doc=namuna.docx&mode=edit&key=${key}&user=${id}&uname=${name}&lang=uz-Latn`);
      await expect.poll(() => page.locator('body').getAttribute('data-state'), { timeout: 120_000 }).toMatch(/ready|error/);
      expect(await page.locator('body').getAttribute('data-state')).toBe('ready');
      tabs.push(page);
    }
    await tabs[0].waitForTimeout(6000);
    // the second person types in the table cell; the first sees the text and the name flag
    await tabs[1].mouse.click(300, 600);
    await tabs[1].keyboard.type('Vali yozdi');
    await tabs[0].waitForTimeout(5000);
    await shot(tabs[0], 'coedit');
  } finally {
    await browser.close();
    ds.kill();
    host.kill();
  }
});
