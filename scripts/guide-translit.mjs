#!/usr/bin/env node
// Makes docs/guide/uz-Cyrl from docs/guide/uz-Latn with our own transliterator (crates/uz-translit, as the npm package scripts/build-npm.sh builds).
//   node scripts/guide-translit.mjs           write docs/guide/uz-Cyrl
//   node scripts/guide-translit.mjs --check   fail (exit 1) when docs/guide/uz-Cyrl is not what the writer would make
// Env: UZ_TRANSLIT_PKG = the unpacked package (default $OFFICE_TARGET/dist/npm/uz-translit).
//
// What is not transliterated (the Latin stays as written):
//   fenced code, `inline code`, link and image targets, URLs, HTML comments and tags, file names with an extension, key combinations,
//   and the review mark. Put anything else that must stay in `inline code`.
// UI labels: a **bold** span in the Latin text is a button or menu name. It is looked up, exactly, in the catalogs (i18n/*.tsv, the web catalogs,
//   brand/brand.toml) and replaced by that catalog's uz-Cyrl text; a label that is in no catalog is an error (a label is never invented).
// Wrong words: docs/guide/translit-exceptions.tsv (Latin <TAB> Cyrillic, whole words, longest first) is the only way to change the output.
//   The product and app names come from brand/brand.toml, never from this file.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const GUIDE = path.join(ROOT, 'docs/guide');
const SRC = path.join(GUIDE, 'uz-Latn');
const DST = path.join(GUIDE, 'uz-Cyrl');
const check = process.argv.includes('--check');
const rel = (p) => path.relative(ROOT, p).replace(/\\/g, '/');

const pkg = process.env.UZ_TRANSLIT_PKG ?? path.join(process.env.OFFICE_TARGET ?? 'E:/office-target/p1', 'dist/npm/uz-translit');
if (!fs.existsSync(path.join(pkg, 'uz_translit.js'))) {
  console.error(`guide-translit: the uz-translit package is not at ${pkg} (build it with scripts/build-npm.sh, or set UZ_TRANSLIT_PKG)`);
  process.exit(2);
}
const tr = await import(pathToFileURL(path.join(pkg, 'uz_translit.js')).href);
tr.initSync({ module: fs.readFileSync(path.join(pkg, 'uz_translit_bg.wasm')) });

// ---- the label catalogs -------------------------------------------------------------------------------------------------------------------
const apos = (s) => s.replace(/[\u02bb\u02bc\u2018\u2019`']/g, "'").replace(/\s+/g, ' ').trim();
const key = (s) => apos(s).replace(/[\u2026.:]+$/, '').replace(/&/g, '');
const labels = new Map(); // key(uz-Latn) -> [{ lat, cyr }]
const addLabel = (lat, cyr) => {
  if (!lat || !cyr) return;
  const k = key(lat);
  if (!labels.has(k)) labels.set(k, []);
  labels.get(k).push({ lat: apos(lat), cyr: cyr.trim() });
};
// the catalog text that fits the label as written (the same trailing colon, dot or ellipsis), else the one text all entries agree on
const pick = (lab) => {
  const all = labels.get(key(lab));
  if (!all) return null;
  const exact = all.filter((e) => e.lat === apos(lab));
  const cyrs = [...new Set((exact.length ? exact : all).map((e) => e.cyr))];
  return cyrs;
};
for (const f of fs.readdirSync(path.join(ROOT, 'i18n')).filter((n) => n.endsWith('.tsv') && !n.startsWith('glossary'))) {
  const [head, ...rows] = fs.readFileSync(path.join(ROOT, 'i18n', f), 'utf8').split(/\r?\n/);
  const h = head.split('\t');
  const [il, ic] = [h.indexOf('uz_latn'), h.indexOf('uz_cyrl')];
  if (il < 0 || ic < 0) continue;
  for (const r of rows) { const c = r.split('\t'); addLabel(c[il], c[ic]); }
}
for (const j of ['web/shell/i18n.json', 'web/plugins/i18n.json', 'services/convert-api/ui/i18n.json']) {
  const d = JSON.parse(fs.readFileSync(path.join(ROOT, j), 'utf8'));
  for (const k of Object.keys(d['uz-Latn'] ?? {})) addLabel(d['uz-Latn'][k], d['uz-Cyrl']?.[k]);
}
// brand.toml: the product name and the app names (the Cyrillic product name is the first word the uz-Cyrl app names share)
const brand = fs.readFileSync(path.join(ROOT, 'brand/brand.toml'), 'utf8');
const product = /^\[product\][^[]*?\nname = "([^"]+)"/m.exec(brand)[1];
const appNames = [...brand.matchAll(/names = \{[^}]*?uz-Latn = "([^"]+)", uz-Cyrl = "([^"]+)"/g)].map((m) => [m[1], m[2]]);
for (const [l, c] of appNames) addLabel(l, c);
const firstWords = new Set(appNames.map(([, c]) => c.split(' ')[0]));
const productCyr = firstWords.size === 1 ? [...firstWords][0] : null;

// ---- the exceptions -----------------------------------------------------------------------------------------------------------------------
const exceptions = [];
if (productCyr) exceptions.push([product, productCyr]);
for (const [l, c] of appNames) exceptions.push([l, c]);
const exFile = path.join(GUIDE, 'translit-exceptions.tsv');
if (fs.existsSync(exFile)) {
  for (const line of fs.readFileSync(exFile, 'utf8').split(/\r?\n/)) {
    if (!line.trim() || line.startsWith('#')) continue;
    const [l, c] = line.split('\t');
    if (!l || c === undefined) { console.error(`guide-translit: bad exceptions line: ${line}`); process.exit(2); }
    exceptions.push([l, c]);
  }
}
exceptions.sort((a, b) => b[0].length - a[0].length);
const esc = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
const L = "A-Za-z0-9\u02bb\u02bc\u2018\u2019'";
const exRe = exceptions.length ? new RegExp(`(?<![${L}])(?:${exceptions.map(([l]) => esc(l)).join('|')})(?![${L}])`, 'g') : null;
const exMap = new Map(exceptions);

// ---- conversion of one file -----------------------------------------------------------------------------------------------------------------
const PROTECT = [
  /<!--[\s\S]*?-->/g,
  /<\/?[a-zA-Z][^>\n]*>/g,
  /`[^`\n]+`/g,
  /(?<=\])\([^)\n]*\)/g, // link and image targets
  /https?:\/\/[^\s)>\]]+/g,
  /reviewed:agent-[A-Za-z0-9._-]+:\d{4}-\d{2}-\d{2}/g,
  /(?<![\w/])\*?[A-Za-z0-9_-]*(?:\.[A-Za-z0-9_-]+)*\.(?:docx|doc|xlsx|xls|pptx|ppt|pdf|csv|tsv|odt|ods|odp|rtf|html|md|txt|zip|msi|apk|toml|json|png|exe|wasm)\b/g,
  /\b(?:Ctrl|Alt|Shift|Win|Esc|Enter|Tab|Delete|Backspace|Space|F\d{1,2})(?:\+(?:Ctrl|Alt|Shift|Win|Esc|Enter|Tab|Delete|Backspace|Space|F\d{1,2}|[A-Z0-9]|[`~=-]))+/g,
];
const problems = [];

function convertLine(line, where) {
  // 1. spans that stay as they are, or are replaced by a fixed text
  const spans = [];
  const hold = (text) => { spans.push(text); return `wzw${spans.length - 1}wzw`; };
  let s = line;
  // **bold** = a UI label, taken from the catalogs
  s = s.replace(/\*\*([^*]+)\*\*/g, (m, lab) => {
    const c = pick(lab);
    if (!c) { problems.push(`${where}: label not in any catalog: **${lab}**`); return hold(m); }
    if (c.length > 1) problems.push(`${where}: label has more than one uz-Cyrl text (${c.join(' | ')}): **${lab}**`);
    return hold(`**${c[0]}**`);
  });
  for (const re of PROTECT) s = s.replace(re, (m) => hold(m));
  if (exRe) s = s.replace(exRe, (m) => hold(exMap.get(m)));
  // 2. the engine, on the text between the held spans (a held mark glued to a word would make the engine copy the word as foreign)
  s = s.split(/(wzw\d+wzw)/).map((p, i) => (i % 2 ? p : tr.toCyrillic(p))).join('');
  // 3. put the held text back (a held text may itself hold another one)
  for (let i = 0; i < 4 && /wzw\d+wzw/.test(s); i++) s = s.replace(/wzw(\d+)wzw/g, (m, n) => spans[+n]);
  if (/wzw\d+wzw/.test(s)) problems.push(`${where}: a protected span was lost`);
  return s;
}

function convertFile(text, where) {
  const out = [];
  let fence = false;
  text.split('\n').forEach((line, i) => {
    if (/^\s*```/.test(line)) { fence = !fence; out.push(line); return; }
    out.push(fence || !line.trim() ? line : convertLine(line, `${where}:${i + 1}`));
  });
  return out.join('\n');
}

const files = fs.readdirSync(SRC).filter((n) => n.endsWith('.md')).sort();
const stale = [];
for (const n of files) {
  const latn = fs.readFileSync(path.join(SRC, n), 'utf8').replace(/\r\n/g, '\n');
  const want = `<!-- Made by scripts/guide-translit.mjs from ../uz-Latn/${n}. Do not edit: change the Latin page or docs/guide/translit-exceptions.tsv. -->\n${convertFile(latn, `${rel(SRC)}/${n}`)}`;
  const dst = path.join(DST, n);
  if (check) {
    const have = fs.existsSync(dst) ? fs.readFileSync(dst, 'utf8').replace(/\r\n/g, '\n') : null;
    if (have !== want) stale.push(rel(dst));
  } else {
    fs.mkdirSync(DST, { recursive: true });
    fs.writeFileSync(dst, want);
  }
}
if (fs.existsSync(DST)) {
  for (const n of fs.readdirSync(DST).filter((x) => x.endsWith('.md') && !files.includes(x))) {
    if (check) stale.push(`${rel(path.join(DST, n))} (no Latin page)`); else fs.rmSync(path.join(DST, n));
  }
}
if (problems.length) { console.error(problems.join('\n')); process.exit(1); }
if (check) {
  if (stale.length) { console.error(`guide-translit: out of date (run: node scripts/guide-translit.mjs):\n  ${stale.join('\n  ')}`); process.exit(1); }
  console.log(`guide-translit: ${files.length} pages up to date (rules ${tr.rulesVersion()})`);
} else {
  console.log(`guide-translit: wrote ${files.length} pages to ${rel(DST)} (rules ${tr.rulesVersion()})`);
}
