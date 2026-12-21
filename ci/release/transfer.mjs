// What a Chromium client really receives for the first open of an editor page (PLAN phase 10, WP3, F4): the Accept-Encoding it sends,
// whether the page is a secure context, and the bytes on the wire per file (CDP encodedDataLength). Run it on a non-localhost origin:
// Chromium treats localhost and 127.0.0.0/8 as secure, so use the machine's LAN address.
//   NODE_PATH=<dir with node_modules of ci/web-smoke> node ci/release/transfer.mjs http://10.0.0.5:8080 [/docs/]
import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);
const { chromium } = require('playwright');
const base = process.argv[2], path = process.argv[3] ?? '/docs/';
// HOST_RULES="MAP docs.test 127.0.0.1" reaches a local server under a name that is not localhost (insecure context) without the machine's NIC
const browser = await chromium.launch({ args: process.env.HOST_RULES ? [`--host-resolver-rules=${process.env.HOST_RULES}`] : [] });
const page = await (await browser.newContext()).newPage();
const cdp = await page.context().newCDPSession(page);
await cdp.send('Network.enable');
const files = new Map();
cdp.on('Network.responseReceived', (e) => files.set(e.requestId, { url: e.response.url, enc: e.response.headers['content-encoding'] ?? e.response.headers['Content-Encoding'] ?? 'identity', ae: e.response.requestHeaders?.['Accept-Encoding'] ?? '-' }));
cdp.on('Network.loadingFinished', (e) => { const f = files.get(e.requestId); if (f) f.bytes = e.encodedDataLength; });
await page.goto(base + path, { waitUntil: 'load' });
await page.waitForTimeout(8000);
console.log('secure context:', await page.evaluate(() => window.isSecureContext));
let total = 0;
for (const f of [...files.values()].filter((f) => f.bytes)) { total += f.bytes; if (f.bytes > 100000) console.log(`${String(f.bytes).padStart(10)}  ${f.enc.padEnd(8)} AE=${f.ae}  ${f.url}`); }
console.log('total bytes on the wire:', total);
await browser.close();
