// PLAN phase 9 WP10 (docs/phase9/wp10.md section 4): the end-of-run comparison. Every replica's model hash (the co-edit build's probe:
// FNV-1a 64 over the model's JSON, docs-coedit-web web.rs `probe`), the server's headless apply of the room's log (`docs-cli coedit-apply`,
// the tool the server runs itself, steps.md 5) hashed the same way, and the saved files (each replica's own .docx, the headless .docx and
// the room's final file) read back into a model by the same tool and hashed, plus compared part by part.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';

/** FNV-1a 64, as the probe computes it, lower-case hex of 16 digits. */
export function fnv(buf) {
  let h = 0xcbf29ce484222325n;
  for (const c of buf) h = BigInt.asUintN(64, (h ^ BigInt(c)) * 0x100000001b3n);
  return h.toString(16).padStart(16, '0');
}

/** The model's own JSON bytes inside a snapshot (`{"v":1,"doc":<model>,"revIds":[...]}`, docs_coedit::snapshot): what the probe hashes. */
export function snapshotDoc(buf) {
  const head = Buffer.from('{"v":1,"doc":'), tail = buf.lastIndexOf(Buffer.from(',"revIds":'));
  if (!buf.subarray(0, head.length).equals(head) || tail < 0) throw new Error('not a model snapshot');
  return buf.subarray(head.length, tail);
}

/** The records of a room's log (`steps.archive` then `steps.log`: u32 LE length + the record's JSON, room.rs), in seq order. */
export function readRoomLog(roomDir) {
  const recs = [];
  for (const f of ['steps.archive', 'steps.log']) {
    const p = path.join(roomDir, f);
    if (!fs.existsSync(p)) continue;
    const b = fs.readFileSync(p);
    for (let o = 0; o + 4 <= b.length;) {
      const n = b.readUInt32LE(o);
      if (o + 4 + n > b.length) throw new Error(`${f}: torn frame at ${o}`);
      const raw = b.toString('utf8', o + 4, o + 4 + n);
      const r = JSON.parse(raw);
      // the payload exactly as logged (steps.md 5: the tool takes the payload bytes): `steps` is the record's last field but for `stamped`
      const i = raw.indexOf('"steps":');
      r.rawSteps = raw.slice(i + 8, raw.endsWith(',"stamped":true}') ? -16 : -1);
      recs.push(r);
      o += 4 + n;
    }
  }
  recs.sort((a, b) => a.seq - b.seq);
  recs.forEach((r, i) => { if (i && r.seq !== recs[i - 1].seq + 1) throw new Error(`log gap at ${recs[i - 1].seq}..${r.seq}`); });
  return recs;
}

/** `docs-cli coedit-apply base steps -o out [--model-out]`; returns the tool's summary line. */
export function apply(cli, base, stepsFile, out, modelOut) {
  const r = spawnSync(cli, ['coedit-apply', base, stepsFile, '-o', out, ...(modelOut ? ['--model-out', modelOut] : [])], { encoding: 'utf8', maxBuffer: 1 << 26 });
  if (r.status !== 0) throw new Error(`coedit-apply ${base}: ${r.stderr || r.stdout}`);
  return JSON.parse(r.stdout.trim().split('\n').pop());
}

/**
 * A .docx read back into a model by the engine (no steps): its hash with the save stamps left out (`core.modified`,
 * `core.lastModifiedBy` and `core.revision` are the saver's clock, name and save count: different in every replica's own save by
 * design, and the headless tool does not count saves; wp10.md 4), and the model itself.
 */
export function reread(cli, docx, work) {
  const empty = path.join(work, 'empty.jsonl');
  fs.writeFileSync(empty, '');
  const out = docx.replace(/\.docx$/, '.reread.json');
  apply(cli, docx, empty, out);
  const doc = JSON.parse(snapshotDoc(fs.readFileSync(out)).toString('utf8'));
  if (doc.core) for (const k of ['modified', 'lastModifiedBy', 'revision']) delete doc.core[k];
  return { hash: fnv(Buffer.from(JSON.stringify(doc))), doc };
}

/** Up to `max` paths where two models differ (for the report when saved files do not agree). */
export function modelDiff(a, b, max = 10, p = '', out = []) {
  if (out.length >= max || JSON.stringify(a) === JSON.stringify(b)) return out;
  if (typeof a !== 'object' || a === null || typeof b !== 'object' || b === null) { out.push(`${p}: ${JSON.stringify(a)?.slice(0, 80)} | ${JSON.stringify(b)?.slice(0, 80)}`); return out; }
  for (const k of new Set([...Object.keys(a), ...Object.keys(b)])) modelDiff(a[k], b[k], max, `${p}.${k}`, out);
  return out;
}

/** The entries of a zip (name -> bytes), through the central directory. */
export function zipEntries(buf) {
  const end = buf.lastIndexOf(Buffer.from([0x50, 0x4b, 0x05, 0x06]));
  const out = {};
  let p = buf.readUInt32LE(end + 16);
  for (let n = buf.readUInt16LE(end + 10); n > 0; n--) {
    const method = buf.readUInt16LE(p + 10), size = buf.readUInt32LE(p + 20), nl = buf.readUInt16LE(p + 28), xl = buf.readUInt16LE(p + 30), cl = buf.readUInt16LE(p + 32);
    const off = buf.readUInt32LE(p + 42), name = buf.toString('utf8', p + 46, p + 46 + nl);
    const start = off + 30 + buf.readUInt16LE(off + 26) + buf.readUInt16LE(off + 28), raw = buf.subarray(start, start + size);
    out[name] = method === 8 ? zlib.inflateRawSync(raw) : Buffer.from(raw);
    p += 46 + nl + xl + cl;
  }
  return out;
}

/** The parts in which two .docx files differ (docProps/* left out: the save time is in it). */
export function partDiff(a, b) {
  const za = zipEntries(a), zb = zipEntries(b), diff = [];
  for (const n of new Set([...Object.keys(za), ...Object.keys(zb)])) {
    if (n.startsWith('docProps/')) continue;
    if (!za[n] || !zb[n] || !za[n].equals(zb[n])) diff.push(n);
  }
  return diff.sort();
}

if (process.argv.includes('--self-test')) {
  const assert = (c, m) => { if (!c) { console.error('FAIL', m); process.exit(1); } };
  // FNV-1a 64 reference values
  assert(fnv(Buffer.from('')) === 'cbf29ce484222325', 'fnv empty');
  assert(fnv(Buffer.from('a')) === 'af63dc4c8601ec8c', 'fnv a');
  assert(snapshotDoc(Buffer.from('{"v":1,"doc":{"x":",\\"revIds\\":"},"revIds":[]}')).toString() === '{"x":",\\"revIds\\":"}', 'snapshot doc');
  const tmp = fs.mkdtempSync(path.join(process.env.TEMP ?? '.', 'wp10-check-'));
  const frame = (o) => { const j = Buffer.from(JSON.stringify(o)); const l = Buffer.alloc(4); l.writeUInt32LE(j.length); return Buffer.concat([l, j]); };
  const rec = (seq, stamped) => ({ seq, client: 1, cseq: seq, base: seq - 1, user: 'u', name: 'n "steps":', ts: 1, steps: { v: 1, steps: [{ a: seq }] }, ...(stamped ? { stamped: true } : {}) });
  fs.writeFileSync(path.join(tmp, 'steps.archive'), frame(rec(1)));
  fs.writeFileSync(path.join(tmp, 'steps.log'), Buffer.concat([frame(rec(2, true)), frame(rec(3))]));
  const log = readRoomLog(tmp);
  assert(log.map((r) => r.seq).join() === '1,2,3', 'seq order');
  assert(log.every((r) => r.rawSteps === JSON.stringify(r.steps)), 'raw payload: ' + log.map((r) => r.rawSteps).join(' | '));
  fs.rmSync(tmp, { recursive: true, force: true });
  console.log('check.mjs self-test ok');
}
