// F13 (docs/phase6/checklist.md): Docs' desktop UI on a phone in landscape, in desktop Chromium (touch, DPR 1; a proxy for the phone, which is shot
// with adb). Opens it in portrait (Text Width), turns the viewport to landscape, scrolls past the top margin, and the synthetic `lines.docx` (80 numbered one-line paragraphs, 11 pt) from the shell's Home and shoots the editor at each size, and on
// the build with the drop-down ribbon also: a tap on the Home tab (dropped down), a tap on a command in it (closed again).
//   node scripts/mobile/landscape-shots.mjs --dist <dist root> --tag before|after [--out <dir>] [--sizes 915x412,800x360,915x200]
//     [--tab-at x,y] [--cmd-at x,y]   (frame coordinates of the Home tab and of a command in its ribbon)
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
const sizes = opt('--sizes', '915x412,800x360,915x200').split(',').map((s) => s.split('x').map(Number));
const xy = (s) => s.split(',').map(Number);
const tabAt = xy(opt('--tab-at', '70,53'));
const cmdAt = opt('--cmd-at', '');
fs.mkdirSync(out, { recursive: true });
const pwDir = [path.join(ROOT, 'ci/web-smoke'), process.env.PLAYWRIGHT_DIR, 'E:/office-wt/phase-6/ci/web-smoke'].find((d) => d && fs.existsSync(path.join(d, 'node_modules')));
const { chromium } = createRequire(pwDir + '/')('@playwright/test');

const serve = await L.startServe({ root: ROOT, dist });
const browser = await chromium.launch({ args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist', '--enable-webgl'] });
const log = [];
try {
  for (const [w, h] of sizes) {
    const size = `l${w}x${h}`;
    // Opened in portrait (a phone-narrow window opens at Text Width, wordcraft/0190), then turned: the rotation of checklist row 9.
    const portrait = w >= 900 ? { width: 412, height: 915 } : { width: 360, height: 800 };
    const ctx = await browser.newContext({ viewport: portrait, deviceScaleFactor: 1, hasTouch: true, isMobile: true, locale: 'en-US' });
    const page = await ctx.newPage();
    page.on('console', (m) => { if (m.type() === 'error' && !/inline style/.test(m.text())) log.push(`${size}: ${m.text().slice(0, 160)}`); });
    await page.goto(serve.base + '/', { waitUntil: 'load' });
    await page.waitForSelector('#cards li');
    await page.setInputFiles('#file', path.join(ROOT, 'scripts/mobile/fixtures/lines.docx'));
    await page.waitForSelector('#frames iframe:not([hidden])', { timeout: 60000 });
    await page.waitForFunction(() => document.querySelector('#ed-cover')?.hidden !== false, undefined, { timeout: 180000 });
    await page.waitForTimeout(6000);
    await page.setViewportSize({ width: w, height: h });
    await page.waitForTimeout(3000);
    // Past the page's top margin, into the text: the lines a reader sees.
    await page.mouse.move(w / 2, h - 60);
    await page.mouse.wheel(0, 250);
    await page.waitForTimeout(1500);
    const shot = async (what) => { await page.waitForTimeout(1500); await page.screenshot({ path: path.join(out, `${tag}-docs-${size}-${what}.png`) }); };
    const box = await page.evaluate(() => { const r = document.querySelector('#frames iframe:not([hidden])').getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height }; });
    log.push(`${size}: header ${Math.round(box.y)} px, frame ${Math.round(box.w)}x${Math.round(box.h)}`);
    await shot('editor');
    if (tag === 'after' || args.includes('--taps')) {
      await page.touchscreen.tap(box.x + tabAt[0], box.y + tabAt[1]);
      await shot('tab-tapped');
      if (cmdAt) {
        const [cx, cy] = xy(cmdAt);
        await page.touchscreen.tap(box.x + cx, box.y + cy);
        await shot('command-ran');
      }
    }
    await ctx.close();
  }
} finally {
  await browser.close();
  serve.stop();
}
fs.writeFileSync(path.join(out, `${tag}-chromium-log.txt`), log.join('\n') + '\n');
console.log(log.join('\n'));
