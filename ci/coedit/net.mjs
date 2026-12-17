// PLAN phase 9 WP10 (docs/phase9/wp10.md section 3): the per-client network of the gate harness. Each client reaches the host page and the
// document server through its own TCP proxy, which shapes the traffic (latency, jitter, a bandwidth cap; order kept per direction) and cuts it:
//   reset      every open connection is reset and new ones are refused (a dropped link that the client sees at once)
//   blackhole  connections stay open and nothing passes either way (a dead route; the client finds out by its own timers); at the end of the
//              cut the held connections are reset, as a NAT or a mobile network does
// Shaping is off until `shape()` (the editor loads at full speed). `node ci/coedit/net.mjs --self-test` checks order, delay and both cuts.
import net from 'node:net';

/**
 * A first-in first-out release queue: `push(chunk, at)` hands each chunk to `write` at `at` (ms, Date.now() clock) or later, never
 * before an earlier chunk. One timer for the head only: a timer per chunk reorders them (timers made in one event-loop turn share its
 * start time while Date.now() moves on; wp10.md 6, F1).
 */
export function fifo(write) {
  const q = [];
  let timer = null;
  const pump = () => {
    timer = null;
    while (q.length && q[0].at <= Date.now()) write(q.shift().d);
    if (q.length) timer = setTimeout(pump, Math.max(1, Math.ceil(q[0].at - Date.now())));
  };
  return {
    push: (d, at) => { q.push({ d, at }); if (!timer) pump(); },
    get length() { return q.length; },
    clear: () => { q.length = 0; clearTimeout(timer); timer = null; },
  };
}

export function proxy({ host, port, to }) {
  const conns = new Set();
  let cut = null, sh = null;
  const st = { conns: 0, bytesUp: 0, bytesDown: 0, refused: 0, cuts: [], ends: [] };
  const pipe = (from, toSock, c, dir) => {
    let last = 0;
    const out = fifo((d) => { if (!toSock.destroyed && c.alive) toSock.write(d); });
    from.on('data', (d) => {
      st[dir] += d.length;
      if (cut === 'blackhole') return;
      if (!sh && !out.length) { toSock.write(d); return; }
      // release time: latency with jitter, then the bytes at the cap; the queue keeps the order
      const now = Date.now();
      last = sh ? Math.max(last, now + sh.latency + Math.random() * sh.jitter) + (d.length * 8) / sh.kbps : now;
      out.push(d, last);
    });
  };
  const server = net.createServer((sock) => {
    if (cut === 'reset') { st.refused++; sock.resetAndDestroy(); return; }
    const up = net.connect(to.port, to.host);
    const c = { sock, up, alive: true };
    conns.add(c); st.conns++;
    const t = Date.now();
    // who ended a connection (for a run's diagnosis): the client side, the server side, or this proxy (a cut)
    const end = (by) => () => {
      if (!c.alive) return;
      c.alive = false; conns.delete(c); sock.destroy(); up.destroy();
      if (st.ends.length < 500) st.ends.push({ at: Date.now(), by, lived: Date.now() - t, up: c.bytesUp, down: c.bytesDown });
    };
    for (const [s, by] of [[sock, 'client'], [up, 'server']]) { s.on('error', end(by)); s.on('close', end(by)); s.setNoDelay(true); }
    sock.on('data', (d) => { c.bytesUp = (c.bytesUp ?? 0) + d.length; });
    up.on('data', (d) => { c.bytesDown = (c.bytesDown ?? 0) + d.length; });
    pipe(sock, up, c, 'bytesUp');
    pipe(up, sock, c, 'bytesDown');
  });
  const resetAll = () => { for (const c of [...conns]) { c.alive = false; conns.delete(c); c.sock.resetAndDestroy(); c.up.destroy(); if (st.ends.length < 500) st.ends.push({ at: Date.now(), by: 'proxy' }); } };
  return {
    stats: st,
    listen: () => new Promise((ok, bad) => { server.once('error', bad); server.listen(port, host, ok); }),
    /** latency and jitter in ms, kbps in kbit/s; null turns shaping off */
    shape: (s) => { sh = s; },
    cut: (mode) => { cut = mode; st.cuts.push({ mode, at: Date.now() }); if (mode === 'reset') resetAll(); },
    restore: () => { const was = cut; cut = null; if (was === 'blackhole') resetAll(); st.cuts.at(-1).end = Date.now(); },
    get cutMode() { return cut; },
    close: () => new Promise((ok) => { resetAll(); server.close(() => ok()); }),
  };
}

if (process.argv.includes('--self-test')) {
  const assert = (c, m) => { if (!c) { console.error('FAIL', m); process.exit(1); } };
  const echo = net.createServer((s) => { s.on('error', () => {}); s.pipe(s); }).listen(0, '127.0.0.1');
  await new Promise((r) => echo.once('listening', r));
  const srv = await new Promise((ok) => { const s = net.createServer(); s.listen(0, '127.0.0.1', () => { const n = s.address().port; s.close(() => ok(n)); }); });
  const q = proxy({ host: '127.0.0.1', port: srv, to: { host: '127.0.0.1', port: echo.address().port } });
  await q.listen();
  const talk = async (msgs) => {
    const s = net.connect(srv, '127.0.0.1');
    s.on('error', () => {});
    let got = '';
    s.on('data', (d) => { got += d; });
    await new Promise((r) => s.once('connect', r));
    for (const m of msgs) s.write(m);
    return { s, got: () => got };
  };
  q.shape({ latency: 100, jitter: 50, kbps: 1000 });
  const t0 = Date.now();
  const a = await talk(Array.from({ length: 30 }, (_, i) => `<${i}>`));
  while (a.got().length < 30 * 4 - 10 && Date.now() - t0 < 5000) await new Promise((r) => setTimeout(r, 10));
  await new Promise((r) => setTimeout(r, 500));
  assert(a.got() === Array.from({ length: 30 }, (_, i) => `<${i}>`).join(''), 'order kept under jitter: ' + a.got());
  assert(Date.now() - t0 >= 200, 'round trip delayed');
  // chunks queued inside one event-loop turn with jitter and the clock moving: released in the order pushed (F1: one timer per chunk
  // reordered 24 of 200 in this shape)
  const order = [], f = fifo((d) => order.push(d));
  let at = 0;
  for (let i = 0; i < 200; i++) { at = Math.max(at, Date.now() + 20 + Math.random() * 30); f.push(i, at); for (const b = Date.now(); Date.now() - b < 1;); }
  await new Promise((r) => setTimeout(r, 600));
  assert(order.length === 200 && order.every((v, i) => v === i), 'fifo order: ' + order.join());
  q.shape(null);
  q.cut('reset');
  await new Promise((r) => setTimeout(r, 100));
  assert(a.s.destroyed || a.s.readableEnded || a.s.closed, 'reset closes open connections');
  const b = net.connect(srv, '127.0.0.1');
  const closed = await new Promise((r) => { b.on('error', () => r(true)); b.on('close', () => r(true)); setTimeout(() => r(false), 2000); });
  assert(closed, 'reset refuses new connections');
  q.restore();
  const c = await talk(['x']);
  q.cut('blackhole');
  c.s.write('lost');
  await new Promise((r) => setTimeout(r, 300));
  assert(!c.got().includes('lost'), 'blackhole passes nothing');
  const gone = new Promise((r) => c.s.on('close', () => r(true)));
  q.restore();
  assert(await Promise.race([gone, new Promise((r) => setTimeout(() => r(false), 2000))]), 'end of a blackhole resets the held connections');
  await q.close(); echo.close();
  console.log('net.mjs self-test ok', JSON.stringify(q.stats));
}
