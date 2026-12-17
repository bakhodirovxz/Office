// PLAN phase 9 WP10 (docs/phase9/wp10.md section 2): the seeded random edit script of the co-editing gate harness. One stream of actions per
// client, from a seed; the same seed gives the same actions (the interleaving with the other clients is the machine's, not the seed's).
// The distribution and why each weight is what it is: wp10.md section 2. `node ci/coedit/edits.mjs --self-test` checks it.

/** mulberry32: small, fast, good enough for test scripts (not crypto). */
export function rng(seed) {
  let a = seed >>> 0;
  const next = () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  const int = (lo, hi) => lo + Math.floor(next() * (hi - lo + 1));
  const pick = (xs) => xs[Math.floor(next() * xs.length)];
  return { next, int, pick };
}

// weight per action kind (sum 100)
export const WEIGHTS = {
  type: 33,      // typing a few words: most of what people do in a document
  place: 14,     // caret placed with the pointer (click / tap), biased to the first and last lines (hot spots: concurrent edits at one place)
  nav: 8,        // caret moved with keys (Home, End, Ctrl+Home, Ctrl+End, arrows)
  enter: 6,      // paragraph split (then a word): structure changes under the others' carets
  backspace: 8,  // deleting backwards, 1-4 characters (merges paragraphs at a paragraph start)
  del: 4,        // deleting forwards, 1-4 characters
  selDel: 5,     // select one or two words with Shift+Ctrl+Arrow and delete or type over them
  format: 10,    // select (words or to the line end) and Ctrl+B / Ctrl+I / Ctrl+U: mark steps over text others type in
  undo: 3,       // Ctrl+Z, once or twice: selective undo of the own steps only, while others edit
  redo: 1,       // Ctrl+Y
  table: 2,      // insert a 2-3 x 2-3 table and type in its cells (Tab moves): block structure under concurrent typing
  comment: 4,    // comment on the selected word: an anchored object other users may delete under it
  reply: 1,      // reply to a random comment
  resolve: 1,    // resolve or reopen a random comment
};

const LATIN = 'abcdefghijklmnopqrstuvwxyz';
const CYR = 'абвгдежзийклмнопрстуфхцчшщъыьэюяўқғҳ';
const word = (r, alphabet) => Array.from({ length: r.int(2, 8) }, () => alphabet[Math.floor(r.next() * alphabet.length)]).join('');

/**
 * The next action of one client. `latinOnly`: the Android leg types through the soft keyboard's English layout (wp10.md 2.2).
 * Every value the drivers need is drawn here, so the script is the seed's alone.
 */
export function nextAction(r, { latinOnly = false } = {}) {
  let x = r.next() * 100;
  let kind = 'type';
  for (const [k, w] of Object.entries(WEIGHTS)) { if (x < w) { kind = k; break; } x -= w; }
  const words = (n) => Array.from({ length: n }, () => word(r, !latinOnly && r.next() < 0.1 ? CYR : LATIN)).join(' ') + ' ';
  switch (kind) {
    case 'type': return { kind, text: words(r.int(1, 3)) };
    // fx, fy: where in the page area (fractions); 40 % the first line, 30 % low (the end), 30 % anywhere
    case 'place': { const z = r.next(); return { kind, fx: 0.15 + 0.7 * r.next(), fy: z < 0.4 ? 0 : z < 0.7 ? 1 : r.next() }; }
    case 'nav': return { kind, key: r.pick(['Home', 'End', 'Control+Home', 'Control+End', 'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight']), times: r.int(1, 4) };
    case 'enter': return { kind, text: words(1) };
    case 'backspace': case 'del': return { kind, times: r.int(1, 4) };
    case 'selDel': return { kind, dir: r.pick(['Left', 'Right']), words: r.int(1, 2), replace: r.next() < 0.5 ? words(1) : null };
    case 'format': return { kind, sel: r.pick(['wordLeft', 'wordRight', 'toEnd']), mark: r.pick(['b', 'i', 'u']) };
    case 'undo': return { kind, times: r.int(1, 2) };
    case 'redo': return { kind };
    case 'table': return { kind, rows: r.int(2, 3), cols: r.int(2, 3), cells: [words(1), words(1)] };
    case 'comment': return { kind, text: 'note ' + words(r.int(1, 3)).trim() };
    case 'reply': return { kind, pick: r.next(), text: 'reply ' + words(1).trim() };
    case 'resolve': return { kind, pick: r.next() };
    default: throw new Error(kind);
  }
}

/** Think time before the next action, ms: exponential with the given mean, at least 100 ms. */
export const think = (r, mean) => Math.max(100, Math.round(-Math.log(1 - r.next()) * mean));

if (process.argv.includes('--self-test')) {
  const assert = (c, m) => { if (!c) { console.error('FAIL', m); process.exit(1); } };
  assert(Object.values(WEIGHTS).reduce((a, b) => a + b, 0) === 100, 'weights sum to 100');
  const seq = (s) => { const r = rng(s); return JSON.stringify(Array.from({ length: 50 }, () => nextAction(r))); };
  assert(seq(7) === seq(7), 'same seed, same actions');
  assert(seq(7) !== seq(8), 'another seed, other actions');
  const r = rng(1), n = 100_000, count = {};
  for (let i = 0; i < n; i++) { const a = nextAction(r, { latinOnly: true }); count[a.kind] = (count[a.kind] ?? 0) + 1; if (a.text) assert(/^[a-z ]+$/.test(a.text.replace(/^note |^reply /, '')), 'latin only: ' + a.text); }
  for (const [k, w] of Object.entries(WEIGHTS)) assert(Math.abs(count[k] / n * 100 - w) < 0.5, `${k}: ${count[k] / n * 100} vs ${w}`);
  console.log('edits.mjs self-test ok', JSON.stringify(count));
}
