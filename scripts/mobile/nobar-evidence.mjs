// Evidence for "no shell bar over the editors" (owner 2026-12-15): the editor opened from the shell's Home at 1280x800 (mouse) and 915x412 (touch, as a
// Pixel 8 in landscape), before (old shell files) and after. With --after-steps also, per app at 1280x800: Ctrl+S shows "Saved" as a toast, Tab shows the
// shell row while it has the focus, and a click on the editor's own Home control (--home app=x,y: frame pixels) returns to the Hoshiya home.
//   node scripts/mobile/nobar-evidence.mjs --dist <dist root> --tag before|after --apps docs,sheets,slides,pdf [--out <dir>] [--after-steps]
//     [--home docs=x,y;sheets=x,y;slides=x,y;pdf=x,y]
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createRequire } from 'node:module';
import * as L from './lib.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const args = process.argv.slice(2);
const opt = (n, d) => (args.includes(n) ? args[args.indexOf(n) + 1] : d);
const dist = path.resolve(opt('--dist', ''));
const tag = opt('--tag', 'after');
const out = path.resolve(opt('--out', path.join(ROOT, 'docs/phase6/evidence/nobar')));
const apps = opt('--apps', 'docs,sheets,slides,pdf').split(',');
const sizes = [[1280, 800, true], [915, 412, false]];
const homeAt = Object.fromEntries(opt('--home', '').split(';').filter(Boolean).map((p) => { const [k, v] = p.split('='); return [k, v.split(',').map(Number)]; }));
const FIX = { sheets: 'survey.xlsx', slides: 'survey.pptx', pdf: 'survey.pdf', docs: 'wp13.docx' };
fs.mkdirSync(out, { recursive: true });
const pwDir = [path.join(ROOT, 'ci/web-smoke'), process.env.PLAYWRIGHT_DIR, 'E:/office-wt/phase-6/ci/web-smoke'].find((d) => d && fs.existsSync(path.join(d, 'node_modules')));
const { chromium } = createRequire(pwDir + '/')('@playwright/test');

const serve = await L.startServe({ root: ROOT, dist });
const browser = await chromium.launch({ args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist', '--enable-webgl'] });
const log = [];
try {
  for (const app of apps) {
    for (const [w, h, desktop] of sizes) {
      const size = `${w}x${h}`;
      const ctx = await browser.newContext({ viewport: { width: w, height: h }, hasTouch: !desktop, isMobile: !desktop, locale: 'en-US', acceptDownloads: true });
      const page = await ctx.newPage();
      page.on('console', (m) => { if (m.type() === 'error' && !/inline style/.test(m.text())) log.push(`${app} ${size}: ${m.text().slice(0, 160)}`); });
      await page.goto(serve.base + '/', { waitUntil: 'load' });
      await page.waitForSelector('#cards li');
      await page.setInputFiles('#file', path.join(ROOT, 'scripts/mobile/fixtures', FIX[app]));
      await page.waitForSelector('#frames iframe:not([hidden])', { timeout: 60000 });
      await page.waitForFunction(() => document.querySelector('#ed-cover')?.hidden !== false, undefined, { timeout: 180000 });
      await page.waitForTimeout(7000);
      const box = await page.evaluate(() => { const r = document.querySelector('#frames iframe:not([hidden])').getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height }; });
      const bar = await page.evaluate(() => { const r = document.querySelector('#editor > .bar').getBoundingClientRect(); return { y: r.y, h: r.height, focus: document.activeElement?.id || document.activeElement?.tagName }; });
      log.push(`${app} ${size}: frame at y=${Math.round(box.y)} ${Math.round(box.w)}x${Math.round(box.h)}, shell row ${Math.round(bar.h)} px high, focus on ${bar.focus}`);
      const shot = async (what) => { await page.waitForTimeout(1200); await page.screenshot({ path: path.join(out, `${tag}-${app}-${size}-${what}.png`) }); };
      await shot('editor');
      if (args.includes('--after-steps') && desktop) {
        // Ctrl+S in the editor: the shell downloads the bytes and says "Saved" in a toast (no status line to show it)
        await page.mouse.click(box.x + box.w * 0.5, box.y + box.h * 0.6);
        const dl = page.waitForEvent('download', { timeout: 60000 }).catch(() => null);
        await page.keyboard.press('Control+s');
        const got = await dl;
        await page.waitForTimeout(600);
        log.push(`${app} ${size}: save ${got ? 'downloaded ' + got.suggestedFilename() : 'no download'}, toast "${await page.locator('#toast').textContent()}", toast shown ${await page.locator('#toast').evaluate((e) => e.classList.contains('on'))}`);
        await page.screenshot({ path: path.join(out, `${tag}-${app}-${size}-saved-toast.png`) });
        // Tab / focus: the shell row is shown over the editor's top edge while it has the focus
        await page.locator('#back').focus();
        await shot('bar-focused');
        const shown = await page.evaluate(() => { const r = document.querySelector('#back').getBoundingClientRect(); return `${Math.round(r.width)}x${Math.round(r.height)} at y=${Math.round(r.y)}`; });
        log.push(`${app} ${size}: Home button while focused ${shown}`);
        await page.mouse.click(box.x + box.w * 0.5, box.y + box.h * 0.6);
        // the editor's own Home control returns to the Hoshiya home
        if (homeAt[app]) {
          await page.mouse.move(box.x + homeAt[app][0], box.y + homeAt[app][1]);
          await page.waitForTimeout(600);
          await shot('home-hover');
          await page.mouse.click(box.x + homeAt[app][0], box.y + homeAt[app][1]);
          await page.waitForTimeout(1500);
          const home = await page.evaluate(() => !document.querySelector('#home').hidden);
          log.push(`${app} ${size}: click on the editor's Home -> shell home visible: ${home}`);
          await shot('after-home-click');
        }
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
