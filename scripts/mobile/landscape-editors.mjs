// F13 for Sheets, Slides and PDF (docs/phase6/checklist.md): the desktop UI on a phone in landscape, in desktop Chromium (touch, DPR --dpr (default 1; 2.625 for a Pixel 8), as a
// Pixel 8; a proxy for the phone). Opens the survey fixture from the shell's Home and shoots the editor at each size; with --taps also a tap on a
// ribbon tab (Sheets, Slides: the dropped-down ribbon) at frame coordinates --tab-at x,y.
//   node scripts/mobile/landscape-editors.mjs --dist <dist root> --tag before|after --apps sheets,slides,pdf [--out <dir>]
//     [--sizes 915x412,800x360,915x200] [--taps] [--tab-at sheets=60,50;slides=60,50] [--full]
// --full: the full ribbon (localStorage `suite.toolbar` = full) instead of the default simple toolbar; shots are named <tag>-full-<app>-...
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
const out = path.resolve(opt('--out', path.join(ROOT, 'docs/phase6/evidence/landscape')));
const dpr = Number(opt('--dpr', '1'));
const apps = opt('--apps', 'sheets,slides,pdf').split(',');
const sizes = opt('--sizes', '915x412,800x360,915x200').split(',').map((s) => s.split('x').map(Number));
const tabAt = Object.fromEntries(opt('--tab-at', 'sheets=60,50;slides=60,50').split(';').map((p) => { const [k, v] = p.split('='); return [k, v.split(',').map(Number)]; }));
const full = args.includes('--full');
const FIX = { sheets: 'survey.xlsx', slides: 'survey.pptx', pdf: 'survey.pdf' };
fs.mkdirSync(out, { recursive: true });
const pwDir = [path.join(ROOT, 'ci/web-smoke'), process.env.PLAYWRIGHT_DIR, 'E:/office-wt/phase-6/ci/web-smoke'].find((d) => d && fs.existsSync(path.join(d, 'node_modules')));
const { chromium } = createRequire(pwDir + '/')('@playwright/test');

const serve = await L.startServe({ root: ROOT, dist });
const browser = await chromium.launch({ args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist', '--enable-webgl'] });
const log = [];
try {
  for (const app of apps) {
    for (const [w, h] of sizes) {
      const size = `l${w}x${h}`;
      const ctx = await browser.newContext({ viewport: { width: w, height: h }, deviceScaleFactor: dpr, hasTouch: true, isMobile: true, locale: 'en-US' });
      if (full) await ctx.addInitScript(() => localStorage.setItem('suite.toolbar', 'full'));
      const page = await ctx.newPage();
      page.on('console', (m) => { if (m.type() === 'error' && !/inline style/.test(m.text())) log.push(`${app} ${size}: ${m.text().slice(0, 160)}`); });
      await page.goto(serve.base + '/', { waitUntil: 'load' });
      await page.waitForSelector('#cards li');
      await page.setInputFiles('#file', path.join(ROOT, 'scripts/mobile/fixtures', FIX[app]));
      await page.waitForSelector('#frames iframe:not([hidden])', { timeout: 60000 });
      await page.waitForFunction(() => document.querySelector('#ed-cover')?.hidden !== false, undefined, { timeout: 180000 });
      await page.waitForTimeout(7000);
      const box = await page.evaluate(() => { const r = document.querySelector('#frames iframe:not([hidden])').getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height }; });
      log.push(`${app} ${size}: header ${Math.round(box.y)} px, frame ${Math.round(box.w)}x${Math.round(box.h)}`);
      const shot = async (what) => { await page.waitForTimeout(1500); await page.screenshot({ path: path.join(out, `${tag}${full ? '-full' : ''}-${app}-${size}-${what}.png`) }); };
      await shot('editor');
      if (args.includes('--taps') && tabAt[app]) {
        await page.touchscreen.tap(box.x + tabAt[app][0], box.y + tabAt[app][1]);
        await shot('tab-tapped');
      }
      await ctx.close();
    }
  }
} finally {
  await browser.close();
  serve.stop();
}
fs.writeFileSync(path.join(out, `${tag}${full ? '-full' : ''}-editors-log.txt`), log.join('\n') + '\n');
console.log(log.join('\n'));
