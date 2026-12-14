// Serves bench.html, the wasm-bindgen output and the .docx, cross-origin isolated, and drives it in headless Chromium.
// Usage: node web/run.mjs <dir with p9_wasm.js and p9_wasm_bg.wasm> <uz108.docx> <playwright module path>
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';

const [wasmDir, docx, pwPath] = process.argv.slice(2);
const here = path.dirname(new URL(import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, '$1'));
const types = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.docx': 'application/octet-stream' };
const srv = http.createServer((req, res) => {
  const name = req.url.slice(1).split('?')[0];
  const file = name === 'uz108.docx' ? docx : [path.join(here, name), path.join(wasmDir, name)].find((f) => name && fs.existsSync(f));
  if (!file) { res.writeHead(404); return res.end(); }
  res.writeHead(200, { 'content-type': types[path.extname(file)] || 'application/octet-stream', 'cross-origin-opener-policy': 'same-origin', 'cross-origin-embedder-policy': 'require-corp' });
  fs.createReadStream(file).pipe(res);
});
await new Promise((r) => srv.listen(0, '127.0.0.1', r));
const { chromium } = createRequire(import.meta.url)(pwPath);
const browser = await chromium.launch();
const page = await browser.newPage();
page.on('console', (m) => console.error('page:', m.text()));
page.on('pageerror', (e) => console.error('pageerror:', e.message));
await page.goto(`http://127.0.0.1:${srv.address().port}/bench.html`);
await page.waitForFunction(() => window.result, null, { timeout: 600000 });
console.log(JSON.stringify(await page.evaluate(() => window.result), null, 1));
console.log('chromium', browser.version());
await browser.close();
srv.close();
