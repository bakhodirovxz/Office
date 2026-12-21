#!/usr/bin/env node
// Header conformance of the static web assets (PLAN phase 10, WP3). Requests the shell and every editor's index.html, then every
// js/wasm/css file the page names, with Accept-Encoding br, gzip and none, and checks Content-Type, Content-Encoding, Vary,
// Cache-Control (hashed trunk files immutable, everything else no-cache), CSP, X-Frame-Options (or frame-ancestors) and HSTS
// (present on https, absent on http). Nothing is decompressed: the transfer sizes it prints are what the wire carries.
//   node ci/release/headers.mjs <base-url> [--insecure] [--expect-gzip]
//   --insecure     accept a self-signed certificate (the test one)
//   --expect-gzip  a client that sends only `gzip` must get gzip (br-less browsers on plain http, F4); without it, raw is reported not failed
import http from 'node:http';
import https from 'node:https';

const args = process.argv.slice(2);
const base = new URL(args.find((a) => !a.startsWith('--')) ?? '');
const insecure = args.includes('--insecure');
const expectGzip = args.includes('--expect-gzip');
const tls = base.protocol === 'https:';
const agent = tls ? new https.Agent({ rejectUnauthorized: !insecure }) : undefined;

function get(path, enc) {
  return new Promise((resolve, reject) => {
    const mod = tls ? https : http;
    const headers = { Host: base.host };
    if (enc !== 'none') headers['Accept-Encoding'] = enc;
    else headers['Accept-Encoding'] = 'identity';
    const req = mod.request({ host: base.hostname, port: base.port, path, method: 'GET', headers, agent }, (res) => {
      let n = 0;
      const chunks = [];
      res.on('data', (c) => { n += c.length; if (path.endsWith('.html') || path.endsWith('/')) chunks.push(c); });
      res.on('end', () => resolve({ status: res.statusCode, h: res.headers, bytes: n, body: Buffer.concat(chunks).toString('utf8') }));
    });
    req.on('error', reject);
    req.end();
  });
}

let fails = 0;
const rows = [];
function check(ok, what) { if (!ok) { fails++; console.log(`FAIL ${what}`); } }
const isHashed = (p) => /-[0-9a-f]{15,16}[._]/.test(p.split('/').pop());
const ctype = (p) => (p.endsWith('.wasm') ? /^application\/wasm\b/ : p.endsWith('.js') ? /^(text|application)\/javascript\b/ : p.endsWith('.css') ? /^text\/css\b/ : p.endsWith('/') || p.endsWith('.html') ? /^text\/html\b/ : null);

async function one(path, kind) {
  for (const enc of ['br', 'gzip', 'none']) {
    const r = await get(path, enc);
    const tag = `${path} [${enc}]`;
    check(r.status === 200, `${tag}: status ${r.status}`);
    if (r.status !== 200) continue;
    const ce = r.h['content-encoding'] ?? 'identity';
    const want = ctype(path);
    if (want) check(want.test(r.h['content-type'] ?? ''), `${tag}: Content-Type ${r.h['content-type']}`);
    if (enc === 'none') check(ce === 'identity', `${tag}: Content-Encoding ${ce} for an identity request`);
    // html pages are served as they are (tower-http does not use a .br or .gz beside index.html; a few KB): only assets are asserted
    if (kind === 'html') { /* identity or encoded, both fine */ } else if (enc === 'br') check(ce === 'br' || (ce === 'gzip' && !expectGzip), `${tag}: Content-Encoding ${ce}, wanted br`);
    else if (enc === 'gzip' && expectGzip) check(ce === 'gzip', `${tag}: Content-Encoding ${ce}, wanted gzip (--expect-gzip)`);
    if (ce !== 'identity') check(/accept-encoding/i.test(r.h.vary ?? ''), `${tag}: Vary lacks Accept-Encoding (${r.h.vary})`);
    const cc = r.h['cache-control'] ?? '';
    if (isHashed(path)) check(/max-age=31536000/.test(cc) && /immutable/.test(cc), `${tag}: Cache-Control "${cc}", wanted immutable`);
    else check(/no-cache/.test(cc), `${tag}: Cache-Control "${cc}", wanted no-cache`);
    if (kind === 'html') {
      const csp = r.h['content-security-policy'] ?? '';
      check(/default-src/.test(csp), `${tag}: no CSP`);
      check(r.h['x-frame-options'] || /frame-ancestors/.test(csp), `${tag}: neither X-Frame-Options nor frame-ancestors`);
    }
    const hsts = r.h['strict-transport-security'];
    if (tls) check(hsts && /max-age=\d+/.test(hsts), `${tag}: no HSTS on https`);
    else check(!hsts, `${tag}: HSTS on plain http (${hsts})`);
    rows.push({ path, enc, ce, bytes: r.bytes });
  }
}

const pages = ['/', '/docs/', '/sheets/', '/slides/', '/pdf/', '/docs-coedit/'];
for (const p of pages) {
  const r = await get(p, 'none');
  if (r.status === 404 && p === '/docs-coedit/') { console.log('skip /docs-coedit/ (not served)'); continue; }
  await one(p, 'html');
  const files = new Set();
  for (const m of r.body.matchAll(/(?:href|src)="([^"#?]+\.(?:js|wasm|css))(?:\?[^"]*)?"/g)) files.add(new URL(m[1], new URL(p, base)).pathname);
  check(files.size > 0, `${p}: the page names no js/wasm/css file`);
  for (const f of files) await one(f, 'asset');
}

console.log('\nbytes on the wire (first 12 largest)');
for (const r of rows.sort((a, b) => b.bytes - a.bytes).slice(0, 12)) console.log(`${String(r.bytes).padStart(10)}  ${r.enc.padEnd(5)} ${r.ce.padEnd(8)} ${r.path}`);
console.log(fails ? `\n${fails} check(s) failed` : '\nall header checks passed');
process.exit(fails ? 1 : 0);
