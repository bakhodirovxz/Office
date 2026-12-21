/*
 * /ds/coedit.js: the live channel of a co-editing room (PLAN phase 9, WP6/WP7; docs/phase9/wp6-wp7.md, server-protocol.md). Loaded by
 * editor.js only when the session co-edits (its answer says `coedit: true` and the co-edit build of the editor is served), so a
 * single-user open fetches none of it. The socket lives here, never in the editor (PLAN F13): the server's messages go to the editor as
 * the server's own JSON text (`wordcraft:coedit`), and what the editor hands over (`wordcraft:coeditSend`) goes out unchanged; no step
 * payload is parsed on the way.
 *
 * WebSocket /ds/session/{sid}/live (ws:// on plain http, O11), the token in the first message, never in the URL; after two upgrades that
 * never opened, the long poll on the same messages. Reconnect with backoff; the editor's applied seq is the next `hello`. A resync
 * reloads the room's document. Every dropped or notice text is shown with a Copy button (O6).
 */
(function () {
  'use strict';
  // the members' colours by slot: the same list as docs-coedit-web proto::COLORS (the carets in the editor)
  var COLORS = ['#1f77b4', '#d62728', '#2ca02c', '#9467bd', '#e377c2', '#8c564b', '#ff7f0e', '#17becf', '#bcbd22', '#7f7f7f'];
  function color(slot) { return COLORS[(((slot - 1) % COLORS.length) + COLORS.length) % COLORS.length]; }

  // o: { sid, token(), api(path, opt), toEditor(type, extra, transfer), t(key, params), note(msg), fail(code, text), renew(), perms,
  //      name, canDownload, canPrint, bar (the wrapper's bar or null) }
  // socket failures this soon after the browser's `online` event are the network coming up, not a proxy without Upgrade (WP10 F3b)
  var SETTLE_MS = 10000;
  function make(o) {
    var t = o.t;
    var C = { ws: null, poll: false, cursor: 0, gen: 0, online: false, everOnline: false, slot: 0, edit: false, seq: 0, pending: 0,
      keeper: false, peers: {}, fails: 0, retry: 0, timer: 0, closed: false, ready: false, q: [], flushT: 0, first: null, lastAck: 0,
      resyncing: false, idle: [], upAt: 0 };

    // ---- the users strip and the connection status (PLAN 7; DOM, our strings, accessible names; a count on a narrow screen)
    // a constructed sheet: the wrapper's CSP (style-src 'self') refuses an inline <style>, not the CSSOM
    var css = '#co-strip{display:flex;align-items:center;gap:8px;margin-right:auto;min-width:0;font:13px system-ui,sans-serif;color:var(--fg)}' +
      '#co-strip ul{display:flex;gap:6px;list-style:none;margin:0;padding:0;min-width:0;overflow:hidden}' +
      '#co-strip li{display:flex;align-items:center;gap:4px;white-space:nowrap}#co-strip .dot{width:10px;height:10px;border-radius:50%;flex:0 0 auto}' +
      '#co-strip .count{display:none}#co-net{white-space:nowrap;color:var(--muted)}#co-net.off{color:#b45309}' +
      '@media (max-width:600px){#co-strip li .nm{display:none}#co-strip li:nth-child(n+4){display:none}#co-strip .count{display:inline}}' +
      '#co-notice{position:fixed;left:8px;right:8px;bottom:8px;max-width:40rem;max-height:60vh;overflow:auto;margin:0 auto;padding:12px 16px;' +
      'background:var(--bg);color:var(--fg);border:1px solid var(--line);border-radius:6px;box-shadow:0 4px 16px var(--shadow,rgba(0,0,0,.3));z-index:20}' +
      '#co-notice textarea{width:100%;box-sizing:border-box;min-height:3.5em;font:inherit}#co-notice h2{font-size:1rem;margin:0 0 8px}';
    try { var sheet = new CSSStyleSheet(); sheet.replaceSync(css); document.adoptedStyleSheets = document.adoptedStyleSheets.concat(sheet); }
    catch (e) { /* an old engine: the strip works unstyled */ }
    var strip = document.createElement('div');
    strip.id = 'co-strip';
    var net = document.createElement('span');
    net.id = 'co-net'; net.setAttribute('role', 'status'); net.setAttribute('aria-live', 'polite');
    var list = document.createElement('ul');
    var count = document.createElement('span');
    count.className = 'count';
    strip.append(net, list, count);
    if (o.bar) o.bar.insertBefore(strip, o.bar.firstChild);
    else { strip.style.cssText = 'flex:0 0 auto;padding:4px 8px;background:var(--bg);border-bottom:1px solid var(--line)'; document.body.insertBefore(strip, document.body.firstChild.nextSibling); }

    function others() { return Object.keys(C.peers).map(function (k) { return C.peers[k]; }).filter(function (p) { return p.client !== C.slot || !C.slot; }); }
    function drawPeers() {
      var ps = others().filter(function (p) { return p.edit || p.client; });
      list.replaceChildren.apply(list, ps.map(function (p) {
        var li = document.createElement('li'), dot = document.createElement('span'), nm = document.createElement('span');
        dot.className = 'dot'; dot.style.background = p.client ? color(p.client) : 'var(--muted)';
        nm.className = 'nm'; nm.textContent = p.name || p.user || '';
        li.title = (p.name || p.user || '') + (p.edit ? '' : ' (' + t('co.viewing') + ')');
        li.append(dot, nm);
        return li;
      }));
      list.setAttribute('aria-label', t('co.users', { n: ps.length }));
      count.textContent = ps.length ? '+' + ps.length : '';
      // the editor paints the other members' carets with these names
      if (C.ready) o.toEditor('coeditPeers', { peers: Object.keys(C.peers).map(function (k) { return { client: C.peers[k].client, name: C.peers[k].name || C.peers[k].user || '' }; }) });
    }
    function drawNet() {
      var key = C.online ? (C.pending ? 'co.sending' : 'co.online') : C.everOnline ? 'co.offline' : 'co.connecting';
      net.textContent = t(key);
      net.className = C.online || !C.everOnline ? '' : 'off';
      document.body.dataset.coedit = C.online ? 'online' : 'offline';
      document.body.dataset.coeditTransport = C.poll ? 'poll' : 'socket';
    }

    // ---- what the user must see (O6): dropped and notice texts, copyable; passing notes for the rest
    var panel = null, lastItem = null, MAX_ITEMS = 20, MAX_TEXT = 4096, hidden = 0;
    function told(kind, text) {
      // C3: a notice flood must not grow the page; keep the newest items, cut each text, say how many went
      text = text.length > MAX_TEXT ? text.slice(0, MAX_TEXT) : text;
      // one keystroke is one group: the drops of one merge come one by one, and are shown as one text
      if (panel && lastItem && lastItem.kind === kind && Date.now() - lastItem.at < 2000) {
        lastItem.text = (lastItem.text + text).slice(0, MAX_TEXT); lastItem.area.value = lastItem.text; lastItem.at = Date.now();
        return;
      }
      if (!panel) {
        panel = document.createElement('aside');
        // announced, not focused: the user may be typing in the editor (review Low)
        panel.id = 'co-notice'; panel.setAttribute('role', 'region'); panel.setAttribute('aria-live', 'assertive'); panel.setAttribute('aria-labelledby', 'co-notice-h');
        var h = document.createElement('h2'); h.id = 'co-notice-h'; h.textContent = t('co.notice.title');
        var close = document.createElement('button'); close.type = 'button'; close.className = 'btn ghost'; close.textContent = t('co.notice.close');
        close.onclick = function () { panel.remove(); panel = null; lastItem = null; hidden = 0; };
        panel.append(h, close);
        document.body.appendChild(panel);
      }
      var p = document.createElement('p'), area = document.createElement('textarea'), copy = document.createElement('button');
      p.textContent = t(kind === 'dropped' ? 'co.dropped' : 'co.notice');
      area.readOnly = true; area.value = text; area.setAttribute('aria-label', p.textContent);
      copy.type = 'button'; copy.className = 'btn'; copy.textContent = t('co.copy');
      copy.onclick = function () {
        area.select();
        var done = function () { copy.textContent = t('co.copied'); };
        if (navigator.clipboard && navigator.clipboard.writeText) navigator.clipboard.writeText(area.value).then(done, function () { document.execCommand('copy'); done(); });
        else { document.execCommand('copy'); done(); }
      };
      var item = document.createElement('div');
      item.className = 'co-item'; item.dataset.kind = kind;
      item.append(p, area, copy);
      panel.insertBefore(item, panel.lastChild);
      var items = panel.querySelectorAll('.co-item');
      if (items.length > MAX_ITEMS) { items[0].remove(); hidden++; }
      if (hidden) {
        var more = panel.querySelector('.co-more');
        if (!more) { more = document.createElement('p'); more.className = 'co-more'; panel.insertBefore(more, panel.querySelector('.co-item')); }
        more.textContent = '+' + hidden; // a number only: no new catalog string
      }
      lastItem = { kind: kind, area: area, text: text, at: Date.now() };
    }

    // ---- to the editor: in order, all that came since the last turn of the event loop in one message (one `receive` per batch)
    function fwd(text) {
      C.q.push(text);
      if (C.ready && !C.flushT) C.flushT = setTimeout(flush, 0);
    }
    function flush() {
      C.flushT = 0;
      if (!C.ready || !C.q.length) return;
      var msgs = C.q; C.q = [];
      o.toEditor('coedit', { msgs: msgs });
    }

    function setOnline(on) {
      if (C.online === on) return;
      C.online = on;
      if (on) C.everOnline = true;
      else if (C.ready) o.toEditor('coeditNet', { online: false });
      drawNet();
    }

    // ---- the server's messages
    function server(text) {
      var m;
      try { m = JSON.parse(text); } catch (e) { return; }
      if (m.t === 'ack' || m.t === 'reject' || m.t === 'refused') C.lastAck = Date.now();
      switch (m.t) {
        case 'welcome':
          // the session lost its right to edit while it was away (a protected document's owner came back...): reopen it read only
          var demoted = C.ready && C.edit && !m.edit;
          C.retry = 0; C.fails = 0; C.slot = m.client; C.edit = !!m.edit; C.peers = {};
          // the answer watchdog times this socket from its welcome: the unsent groups go out again on it, and the last ack before a long cut
          // would drop it at the next tick before any answer could come (WP10 F2)
          C.lastAck = Date.now();
          (m.peers || []).forEach(function (p) { C.peers[p.client || ('v' + p.user)] = p; });
          if (!m.edit && m.reason === 'protected') o.note(t('co.protected'));
          fwd(text);
          setOnline(true);
          drawPeers();
          if (C.first) { var f = C.first; C.first = null; f.ok(m); }
          if (demoted) setTimeout(resync, 0);
          break;
        case 'refused':
          if (m.cseq == null) return refusedAtJoin(m.reason);
          fwd(text);
          break;
        case 'joined': C.peers[m.peer.client || ('v' + m.peer.user)] = m.peer; drawPeers(); break;
        case 'left':
          Object.keys(C.peers).forEach(function (k) { if (C.peers[k].client === m.client) delete C.peers[k]; });
          drawPeers();
          break;
        case 'keeper': C.keeper = m.client === C.slot && C.slot !== 0; break;
        case 'snapshot': break;
        case 'expired': o.renew().then(function () { drop(); connect(); }, function () {}); break;
        case 'replaced': C.closed = true; drop(); setOnline(false); o.note(t('co.replaced')); break;
        case 'closed': C.closed = true; drop(); setOnline(false); o.fail(-1, t('co.closed')); break;
        case 'error': break;   // the server closes the socket next: the reconnect follows
        default: fwd(text);   // remote, ack, reject, presence
      }
    }
    function refusedAtJoin(reason) {
      if (reason === 'resync' || reason === 'bad_seq' || reason === 'not_loaded') {
        // a join in progress (the first open, or a resync's) fails and is tried again by its caller; else a resync starts (review M5)
        if (C.first) { var g = C.first; C.first = null; g.bad(new Error('resync: ' + reason)); return; }
        return resync();
      }
      if (reason === 'unauthorized') return o.renew().then(function () { lost(C.gen, true); }, function () { o.fail(-20, 'the session token was refused'); });
      C.closed = true; drop(); setOnline(false);
      var msg = reason === 'room_full' ? t('co.full') : reason === 'room_closed' ? t('co.closed') : 'co-editing refused (' + reason + ')';
      if (C.first) { var f = C.first; C.first = null; f.bad(new Error(msg)); } else o.fail(-1, msg);
    }

    // ---- the connection
    function drop() {
      C.gen++;
      clearTimeout(C.timer);
      if (C.ws) { var w = C.ws; C.ws = null; w.onclose = w.onmessage = w.onerror = null; try { w.close(); } catch (e) { /* gone */ } }
    }
    function connect() {
      if (C.closed) return;
      drop();
      var gen = C.gen;
      if (C.poll) return pollHello(gen);
      var ws, opened = false;   // `opened`: a welcome came on this socket
      try { ws = new WebSocket((location.protocol === 'https:' ? 'wss:' : 'ws:') + '//' + location.host + '/ds/session/' + o.sid + '/live'); }
      catch (e) { return lost(gen, false); }
      C.ws = ws;
      ws.onopen = function () { ws.send(JSON.stringify({ t: 'hello', token: o.token(), seq: C.seq })); };
      ws.onmessage = function (e) { if (gen !== C.gen) return; if (!opened && /^\{"t":"welcome"/.test(e.data)) opened = true; server(String(e.data)); };
      ws.onclose = function () { if (gen === C.gen) lost(gen, opened); };
    }
    function lost(gen, opened) {
      if (C.closed || gen !== C.gen) return;
      drop();
      setOnline(false);
      var wait = navigator.onLine === false ? 3000 : Math.min(10000, 500 * Math.pow(2, Math.min(C.retry++, 5)));
      // two sockets in a row that brought no welcome while the server answers plain requests (a proxy that does not pass Upgrade):
      // the long poll from now on (server-protocol.md). A server that is down answers neither: it stays the socket. Failures in the
      // first seconds after an `online` event are not counted (WP10 F3b).
      if (!opened && !C.poll && navigator.onLine !== false && Date.now() - C.upAt >= SETTLE_MS && ++C.fails >= 2) {
        C.fails = 0;
        var g = C.gen;   // drop() moved it: a connect started meanwhile (online event, resync) wins
        o.api('/ping', { method: 'POST' }).then(function () { C.poll = true; }, function () { /* down: keep trying the socket */ })
          .then(function () { if (g === C.gen && !C.closed) C.timer = setTimeout(connect, C.poll ? 0 : wait); });
        return;
      }
      C.timer = setTimeout(connect, wait);
    }
    async function pollHello(gen) {
      try { await o.api('/steps', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ t: 'hello', seq: C.seq }) }); }
      // a join refused by the room (resync, bad_seq, room_closed...) is handled as the socket's `refused` at join is, not as a network failure
      // that is asked again for good (WP10 F3)
      catch (e) { return e && e.status === 409 && e.reason ? refusedAtJoin(e.reason) : lost(gen, true); }
      C.cursor = 0;
      while (gen === C.gen && !C.closed) {
        var r;
        try { r = await (await o.api('/steps?since=' + C.cursor)).json(); } catch (e) { return lost(gen, true); }
        if (gen !== C.gen) return;
        C.cursor = r.next;
        r.msgs.forEach(function (m) { server(JSON.stringify(m)); });
        if (r.closed) return lost(gen, true);
      }
    }
    function send(text) {
      if (!C.online) return;   // the editor sends its pending groups again after the next welcome
      if (/^\{"t":"steps"/.test(text) && !C.pending) C.lastAck = Date.now();   // a new batch starts the answer clock
      // a lost POST would leave the batch unanswered for good: reconnect, the editor sends its pending groups again (review M3)
      var g = C.gen;
      if (C.poll) o.api('/steps', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: text }).catch(function () { lost(g, true); });
      else if (C.ws && C.ws.readyState === 1) C.ws.send(text);
    }
    // the browser says the network went away or came back; a socket that carries an unanswered batch for 20 s is taken as dead
    window.addEventListener('offline', function () { if (!C.closed && C.everOnline) lost(C.gen, true); });
    window.addEventListener('online', function () { C.upAt = Date.now(); C.fails = 0; if (!C.closed && !C.online) { clearTimeout(C.timer); connect(); } });
    // timed from the last answer to a group (ack, reject, refused), not from any message: presence keeps coming on a link that lost a batch
    setInterval(function () { if (C.online && C.pending && Date.now() - C.lastAck > 20000) lost(C.gen, true); }, 5000);

    // ---- the room's document: the base the editor must start from (steps.md 4), its seq and kind
    async function load() {
      var r = await o.api('/document');
      var seq = r.headers.get('x-coedit-seq');
      if (seq === null) throw new Error('the document has no position in the room');
      return { bytes: await r.arrayBuffer(), seq: +seq, kind: r.headers.get('x-coedit-snapshot') === 'model' ? 'model' : 'file' };
    }
    async function join() {
      var d = await load();
      C.seq = d.seq; C.ready = false; C.q = [];
      var w = await new Promise(function (ok, bad) { C.first = { ok: ok, bad: bad }; connect(); });
      // a comment or review session opens editable with the commands its level may send (the editor restricts them, wp8.md limit 1)
      var edit = !!w.edit;
      C.level = edit ? String(w.level || 'edit') : 'view';
      o.toEditor('coeditOpen', { name: o.name, bytes: d.bytes, kind: d.kind, seq: d.seq, client: w.client, edit: edit, readOnly: !edit, level: C.level,
        canDownload: o.canDownload, canPrint: o.canPrint }, [d.bytes]);
      C.ready = true;
      flush();
      drawPeers();
    }
    // a join refused with `resync` (its tail went to the archive meanwhile) is tried again on a fresh document, a few times (review M5)
    async function joinRetry() {
      for (var i = 1; ; i++) {
        try { return await join(); } catch (e) {
          if (!/^resync/.test(e.message) || i >= 3 || C.closed) throw e;
          drop(); setOnline(false);
          await new Promise(function (r) { setTimeout(r, 500 * i); });
        }
      }
    }
    async function resync() {
      if (C.resyncing || C.closed) return;
      C.resyncing = true;
      o.note(t('co.resync'));
      drop(); setOnline(false);
      try { await joinRetry(); } catch (e) { o.fail(-1, e.message); }
      C.resyncing = false;
    }
    // resolves when the editor has no unsent group, or after `ms`
    function idle(ms) {
      if (!C.pending) return Promise.resolve(true);
      return new Promise(function (ok) {
        var done = function (v) { clearTimeout(tm); C.idle = C.idle.filter(function (f) { return f !== fin; }); ok(v); };
        var fin = function () { done(true); };
        var tm = setTimeout(function () { done(false); }, ms);
        C.idle.push(fin);
      });
    }

    drawNet();
    return {
      open: joinRetry,
      pending: function () { return C.pending; },
      idle: idle,
      seq: function () { return C.seq; },
      keeper: function () { return C.keeper; },
      online: function () { return C.online; },
      transport: function () { return C.poll ? 'poll' : 'socket'; },
      // the editor shows the document: what a comment or review session may do (shown once the loading status is gone)
      opened: function () { if (C.level === 'comment' || C.level === 'review') o.note(t('co.level.' + C.level)); },
      onEditor: function (kind, d) {
        if (kind === 'coeditSend') (d.msgs || []).forEach(send);
        else if (kind === 'coeditState') {
          C.seq = d.seq; C.pending = d.pending; drawNet();
          if (!C.pending) C.idle.slice().forEach(function (f) { f(); });
        }
        else if (kind === 'coeditEvent') {
          if (d.kind === 'dropped' || d.kind === 'notice') told(d.kind, String(d.text));
          else if (d.kind === 'badGroup') o.note(t('co.badGroup'));
          else if (d.kind === 'retry') o.note(t('co.retry'));
          else if (d.kind === 'restricted') o.note(t('co.restricted'));
          else if (d.kind === 'resync') resync();
        }
      },
      renewed: function () { if (C.ws && C.ws.readyState === 1) C.ws.send(JSON.stringify({ t: 'renew', token: o.token() })); },
      // the session ends (close, page hide): the room learns of it from the close request; the socket says bye
      close: function () { if (C.ws && C.ws.readyState === 1) try { C.ws.send('{"t":"bye"}'); } catch (e) { /* gone */ } C.closed = true; drop(); },
    };
  }
  window.Coedit = { make: make, color: color };
})();
