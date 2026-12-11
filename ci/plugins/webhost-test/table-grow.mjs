// Writes table-grow.wasm, the binary of table-grow.wat (no wat tool needed): node table-grow.mjs
import { writeFileSync } from 'node:fs';
const leb = (n) => { const o = []; do { let b = n & 127; n >>>= 7; if (n) b |= 128; o.push(b); } while (n); return o; };
const sec = (id, body) => [id, ...leb(body.length), ...body];
const vec = (items) => [...leb(items.length), ...items.flat()];
const str = (s) => [...leb(s.length), ...Buffer.from(s)];
const fn = (code) => { const b = [0, ...code, 0x0b]; return [...leb(b.length), ...b]; };
const types = [[0x60, 0, 1, 0x7f], [0x60, 1, 0x7f, 1, 0x7f], [0x60, 2, 0x7f, 0x7f, 0], [0x60, 2, 0x7f, 0x7f, 1, 0x7e]];
const bytes = new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0,
  ...sec(1, vec(types)),
  ...sec(2, vec([[...str('env'), ...str('memory'), 2, 0, 1]])),
  ...sec(3, vec([[0], [1], [2], [3]])),
  ...sec(4, vec([[0x70, 0, 0]])),   // funcref, min 0, no maximum
  ...sec(7, vec([[...str('api_version'), 0, 0], [...str('alloc'), 0, 1], [...str('free'), 0, 2], [...str('call'), 0, 3]])),
  ...sec(10, vec([fn([0x41, 1]), fn([0x41, 0]), fn([]), fn([0xd0, 0x70, 0x41, ...leb(10_000_000), 0xfc, 0x0f, 0, 0x1a, 0x42, 0])]))]);
await WebAssembly.compile(bytes);   // valid wasm
writeFileSync(new URL('table-grow.wasm', import.meta.url), bytes);
