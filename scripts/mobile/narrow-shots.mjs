// Phase 6, owner decision 2026-11-30 ("the desktop UI on phones too"): screenshots of the four editors' desktop UI on phone-sized touch viewports
// in desktop Chromium (a proxy; the emulator and the APK are shot by hand with adb, docs/phase6/narrow.md).
//   node scripts/mobile/narrow-shots.mjs --dist <dist root> --tag before|after [--out <dir>] [--apps docs,sheets,slides,pdf]
// Serves the dist with hoshiya-serve (scripts/mobile/lib.mjs startServe), opens a synthetic fixture from the shell's Home, and shoots: every editor
// as opened; Docs also File > Options and the Find and Replace dialog. 360x780 and 412x915 portrait, 915x412 landscape, DPR 1 (phone-layout.md 6.3).
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createRequire } from 'node:module';
import * as L from './lib.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const args = process.argv.slice(2);
const opt = (n, d) => (args.includes(n) ? args[args.indexOf(n) + 1] : d);
const dist = path.resolve(opt('--dist', 'E:/office-target/p6-recheck/dist'));
const tag = opt('--tag', 'after');
const out = path.resolve(opt('--out', path.join(ROOT, 'docs/phase6/evidence/narrow')));
const apps = opt('--apps', 'docs,sheets,slides,pdf').split(',');
fs.mkdirSync(out, { recursive: true });
const pwDir = [path.join(ROOT, 'ci/web-smoke'), process.env.PLAYWRIGHT_DIR, 'E:/office-wt/phase-6/ci/web-smoke'].find((d) => d && fs.existsSync(path.join(d, 'node_modules')));
const { chromium } = createRequire(pwDir + '/')('@playwright/test');

const FIX = { docs: 'phone-ux.docx', sheets: 'survey.xlsx', slides: 'survey.pptx', pdf: 'survey.pdf' };
const SIZES = [[360, 780, 'p360'], [412, 915, 'p412'], [915, 412, 'l915']];
const serve = await L.startServe({ root: ROOT, dist });
const browser = await chromium.launch({ args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist', '--enable-webgl'] });
const log = [];
try {
  for (const app of apps) {
    for (const [w, h, size] of SIZES) {
      // --mouse: no touch and a fine pointer (the build before 2026-11-30 then shows Docs' desktop UI, as the owner saw it after "Desktop layout")
      const touch = !args.includes('--mouse');
      const ctx = await browser.newContext({ viewport: { width: w, height: h }, deviceScaleFactor: 1, hasTouch: touch, isMobile: touch, locale: 'en-US' });
      const page = await ctx.newPage();
      page.on('console', (m) => { if (m.type() === 'error' && !/inline style/.test(m.text())) log.push(`${app} ${size}: ${m.text().slice(0, 160)}`); });
      await page.goto(serve.base + '/', { waitUntil: 'load' });
      await page.waitForSelector('#cards li');
      await page.setInputFiles('#file', path.join(ROOT, 'scripts/mobile/fixtures', FIX[app]));
      await page.waitForSelector('#frames iframe:not([hidden])', { timeout: 60000 });
      await page.waitForFunction(() => document.querySelector('#ed-cover')?.hidden !== false, undefined, { timeout: 180000 });
      await page.waitForTimeout(6000);
      const shot = async (what) => { await page.waitForTimeout(1500); await page.screenshot({ path: path.join(out, `${tag}-${app}-${size}-${what}.png`) }); };
      await shot('editor');
      const phone = await page.evaluate(() => document.querySelector('#editor').classList.contains('phone'));
      const box = await page.evaluate(() => { const r = document.querySelector('#frames iframe:not([hidden])').getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height }; });
      log.push(`${app} ${size}: phone=${phone} frame=${Math.round(box.w)}x${Math.round(box.h)}`);
      if (app === 'docs' && !phone) {
        const run = (id) => page.evaluate((id) => document.querySelector('#frames iframe:not([hidden])').contentWindow.postMessage({ type: 'wordcraft:run', id }, location.origin), id);
        await run('edit.findReplace');
        await shot('dialog');
        await page.keyboard.press('Escape');
        await page.mouse.click(box.x + box.w / 2, box.y + box.h / 2);
        await page.waitForTimeout(800);
        // File: the first ribbon tab (frame y 53: under the 33 px title bar)
        const fileAt = JSON.parse(opt('--file-at', '[22, 53]'));
        await page.mouse.click(box.x + fileAt[0], box.y + fileAt[1]);
        await shot('backstage');
        // Options: the 11th rail row (narrow: 40 px rows, wide: 38 px, 4 px apart), the first row starts at frame y 63
        const narrow = box.w < 640;
        const rowH = narrow ? 40 : 38;
        await page.mouse.click(box.x + (narrow ? 28 : 90), box.y + 63 + 10 * (rowH + 4) + rowH / 2);
        await shot('options');
      }
      await ctx.close();
    }
  }
} finally {
  await browser.close();
  serve.stop();
}
fs.writeFileSync(path.join(out, `${tag}-log.txt`), log.join('\n') + '\n');
console.log(log.join('\n'));
