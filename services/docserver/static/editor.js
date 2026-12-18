/*
 * The wrapper page /ds/editor (PLAN phase 5, 3.1). It sits between the host page (api.js) and one editor, both in iframes of
 * different origins, and does what neither may: it takes the host's config, opens a session at /ds/session, keeps the bearer
 * session token in this page's memory only (no cookie, no URL, no storage), and carries the document bytes and the saves
 * between /ds/session/... and the editor's `?host=parent` postMessage bridge.
 *
 * postMessage rules (S14): the host's messages count only when they come from window.parent at the origin api.js named in the
 * URL hash; the editor's only from its own iframe at this origin. The server checks the host's origin again at /ds/session.
 * With the server's allow_opaque_origin (docs/phase5/dropin.md D3b) the hash may name an opaque origin, `null`: messages then still
 * count only from window.parent, with event.origin "null" or a non-web scheme (a file: page), and go to window.parent with "*" (an
 * opaque origin cannot be named).
 */
(function () {
  'use strict';
  // the shared theme: ?theme=light|dark from the shell, else the OS (embedded in a host with no setting); the host's uiTheme replaces it in start()
  var th = new URLSearchParams(location.search).get('theme'), mq = window.matchMedia('(prefers-color-scheme: dark)');
  function applyTheme() { document.documentElement.dataset.theme = th === 'dark' || (th !== 'light' && mq.matches) ? 'dark' : 'light'; }
  applyTheme();
  mq.addEventListener('change', applyTheme);
  var OPAQUE = false;   // served as true by the document server when allow_opaque_origin is on (routes.rs)
  var HOST = null;
  try {
    var m = /^#o=(.+)$/.exec(location.hash);
    if (m && OPAQUE && m[1] === 'null') HOST = 'null';
    else if (m) { var u = new URL(decodeURIComponent(m[1])); if (/^https?:$/.test(u.protocol)) HOST = u.origin; }
  } catch (e) { /* no host origin: nothing will be accepted */ }
  if (!HOST || window.parent === window) return;
  var TARGET = HOST === 'null' ? '*' : HOST;   // postMessage cannot target an opaque origin by name

  var S = { sid: null, token: null, timer: 0, ping: 0, saving: 0, prefix: null, frame: null, ready: false, started: false, begun: false, closed: false, closing: null, dirtySent: false, readOnly: false, i18n: {}, lang: 'en', title: 'document', fileType: '' };
  var status = document.createElement('p');
  status.style.cssText = 'margin:0;padding:1em;font:14px system-ui,sans-serif;color:var(--muted)';
  document.body.style.cssText = 'margin:0;height:100vh;overflow:hidden;display:flex;flex-direction:column';
  document.body.appendChild(status);
  var t = function (k, p) { return String((S.i18n[S.lang] || {})[k] || (S.i18n.en || {})[k] || k).replace(/\{(\w+)\}/g, function (a, n) { return (p || {})[n] == null ? a : p[n]; }); };

  function emit(event, data) { window.parent.postMessage({ type: 'docs:event', event: event, data: data }, TARGET); }
  function fail(code, description) {
    status.textContent = t('err.failed', { error: description });
    status.style.display = 'block';
    emit('onError', { errorCode: code, errorDescription: description });
  }
  async function refusal(r) {
    var e = new Error('HTTP ' + r.status);
    e.status = r.status;
    // a co-editing refusal is {ok: false, reason} (409): its reason is kept for the long poll's join (WP10 F3)
    try { var b = await r.json(); e.reason = b.reason; var j = b.error; e.code = j.code; e.message += ': ' + j.message; } catch (x) { /* not our JSON */ }
    return e;
  }
  // 401 and 403 -> -20 (the ONLYOFFICE code for a rejected token), no document -> -4, anything else -> -1
  function codeOf(e) { return e.status === 401 || e.status === 403 ? -20 : e.code === 'no_document' ? -4 : -1; }

  async function api(path, opt) {
    var headers = Object.assign({}, (opt || {}).headers, { Authorization: 'Bearer ' + S.token });
    var r = await fetch('/ds/session/' + S.sid + path, Object.assign({}, opt, { headers: headers, credentials: 'omit', cache: 'no-store' }));
    if (!r.ok) throw await refusal(r);
    return r;
  }

  function renewSoon(expires) {
    clearTimeout(S.timer);
    // session tokens live 15 min: renew at 10, sooner when the session itself ends sooner
    var wait = Math.max(5, Math.min(600, expires - Date.now() / 1000 - 60));
    S.timer = setTimeout(async function () {
      if (S.closed) return;
      try { var r = await (await api('/renew', { method: 'POST' })).json(); S.token = r.token; renewSoon(r.expires); if (S.cx) S.cx.renewed(); }
      // a co-editing page that is offline keeps its edits: the renewal is tried again until the token ends (PLAN phase 9, 8)
      catch (e) { if (S.cx && !e.status) { S.timer = setTimeout(function () { renewSoon(expires); }, 15000); } else fail(codeOf(e), 'the session could not be renewed'); }
    }, wait * 1000);
  }

  // the first call of a session makes the server fetch the file from the host and answers when it is stored
  async function getDocument() { return (await api('/document')).arrayBuffer(); }
  // a co-editing room (PLAN phase 9): every copy the wrapper sends names the room position it holds (server-protocol.md, Saves)
  function seqQ() { return S.cx ? '?seq=' + S.cx.seq() : ''; }

  function toEditor(type, extra, transfer) {
    S.frame.contentWindow.postMessage(Object.assign({ type: S.prefix + ':' + type }, extra), location.origin, transfer || []);
  }

  // sends the session's newest version to the editor: at start, and after a restore (else the editor's next save would overwrite it)
  async function openInEditor() {
    var bytes = await getDocument();
    var ext = '.' + S.fileType;
    toEditor('open', { name: S.title.toLowerCase().endsWith(ext) ? S.title : S.title + ext, bytes: bytes, readOnly: S.readOnly, canDownload: S.canDownload, canPrint: S.canPrint }, [bytes]);
  }

  // an export: a name whose extension is not the session's file type
  function isExport(name) { var m = /\.([A-Za-z0-9]+)$/.exec(String(name || '')); return !!m && m[1].toLowerCase() !== S.fileType; }
  // A file for the user (an export, a history copy): stored on the server as the session's newest export, its link (10 minutes) handed to
  // the host page, where api.js gives it to the host's onRequestSaveAs / onDownloadAs or opens it as a download. Not a blob: link, which a
  // mobile WebView does not download.
  async function deliver(name, bytes) {
    var r = await (await api('/export/' + encodeURIComponent(name), { method: 'POST', body: bytes })).json();
    window.parent.postMessage({ type: 'docs:download', url: location.origin + r.url, title: name, fileType: r.fileType }, TARGET);
  }
  // a passing message over the editor (6 s)
  function note(msg) { status.textContent = msg; status.style.display = 'block'; setTimeout(function () { if (status.textContent === msg && S.ready) status.style.display = 'none'; }, 6000); }

  function opened() { if (S.ready) return; status.style.display = 'none'; S.ready = true; emit('onDocumentReady', {}); }

  async function onEditor(d) {
    if (S.plg) S.plg.onMessage(S.pf, d);
    var kind = d.type.slice(S.prefix.length + 1);
    if (S.cx && kind.indexOf('coedit') === 0) return S.cx.onEditor(kind, d);
    switch (kind) {
      case 'ready':
        if (S.started) return;
        S.started = true;
        // every bridge answers the open with `opened` (or `failed`), docs/phase5/r6.md; in a room the room's document, through the live channel
        try { await (S.cx ? S.cx.open() : openInEditor()); } catch (e) { fail(codeOf(e), 'the document could not be loaded' + (S.cx ? ' (' + e.message + ')' : '')); return; }
        break;
      case 'opened': if (S.cx) { S.unsent = null; opened(); S.cx.opened(); } else opened(); break;   // a room's (re)open: a copy kept before it is not of this document
      case 'dirty':
        emit('onDocumentStateChange', !!d.dirty);
        // the first change of the session: the host learns of it once (callback status 1); best effort, the server sends it once
        if (d.dirty && !S.dirtySent && !S.cx) { S.dirtySent = true; api('/dirty', { method: 'POST' }).catch(function () { S.dirtySent = false; }); }
        break;
      case 'failed': fail(-1, String(d.error)); break;
      case 'commands': case 'ran': if (S.pal) S.pal.onMessage(d.type.slice(S.prefix.length + 1), d); break;
      case 'focusOut': if (S.pal) { if (d.palette) S.pal.open(); else S.pal.button.focus(); } break;   // F1 opens the palette, F6 leaves the canvas
      case 'save':
        // every save is answered with exactly one `saved`, in order (the editor keeps the document dirty until then)
        var ok = false;
        if (isExport(d.name)) {
          // a file of another type than the session's (Export PDF, a picture, Save As another format) is a download, not a save; ok
          // either way, since an export leaves the document's saved state alone
          try { await deliver(d.name, d.bytes); }
          catch (e) { note(t('ed.exportFailed', { error: e.message })); emit('onWarning', { warningCode: 3, warningDescription: 'the exported file could not be handed over (' + e.message + ')' }); }
          toEditor('saved', { ok: true });
          break;
        }
        // a comment or review session in a room saves nothing (the server refuses it): its changes are the room's once sent
        if (S.cx && !S.perms.edit) { toEditor('saved', { ok: await S.cx.idle(10000) }); break; }
        // a small save outlives this page (keepalive, within the browser's 64 KiB budget): Save, then the host leaves at once
        var ka = d.bytes instanceof ArrayBuffer && d.bytes.byteLength <= 60 * 1024;
        if (ka) S.saving++;
        try {
          if (!(d.bytes instanceof ArrayBuffer)) throw new Error('no bytes');
          var r = await (await api('/save' + seqQ(), { method: 'POST', body: d.bytes, keepalive: ka })).json();
          // saved means the host acknowledged it: "failed" and "unknown" (no answer in time) are not, and the document stays dirty
          ok = r.callback === 'ok' && !r.dirty;
          if (ok) emit('onSaved', r);
          else {
            emit('onWarning', { warningCode: 1, warningDescription: 'the host did not accept the saved document' });
            emit('onDocumentStateChange', true);
          }
        } catch (e) {
          // a room moved on since this copy: the editor applies the tail and saves again (a few times, then the error stands)
          if (S.cx && e.code === 'catch_up' && (S.catchUp = (S.catchUp || 0) + 1) <= 5) setTimeout(function () { toEditor('requestSave', {}); }, 800);
          else fail(codeOf(e), 'the document could not be saved');
        }
        if (ok) { S.catchUp = 0; if (S.cx) S.unsent = null; }   // a kept autosave is older than this save (review H2)
        if (ka) S.saving--;
        toEditor('saved', { ok: ok });
        break;
      case 'autosave':
        if (!(d.bytes instanceof ArrayBuffer)) return;
        // in a room only the keeper sends the recovery copy (server-protocol.md: one upload per room instead of one per user); the others
        // keep it as their close's final copy (the editor counts it as handed over, so its own final copy is null)
        if (S.cx && !S.cx.keeper()) { S.unsent = d.bytes; S.unsentSeq = S.cx.seq(); return; }
        // until stored, the copy is also the close's final copy: this request dies with the page, and the editor counts it as handed over
        S.unsent = d.bytes;
        if (S.cx) S.unsentSeq = S.cx.seq();
        try { await api('/autosave' + seqQ(), { method: 'POST', body: d.bytes }); if (S.unsent === d.bytes) S.unsent = null; }
        catch (e) { emit('onWarning', { warningCode: 2, warningDescription: 'the recovery copy could not be stored' }); }
        break;
    }
  }

  // ---- the History panel (PLAN 6.4): the list, download, restore, name and compare of this session's document, over /ds/session/{sid}/history.
  // The token is in this page only, so the panel lives here; the rows and the diff drawing are shared with the shell (/shell/history-ui.js, history.css).
  // Controls the session's permissions do not allow are not drawn (edit: restore, name; download: download, compare); the server refuses them anyway.
  var H = { panel: null, vers: [], opener: null, ui: null };
  var $h = function (id) { return document.getElementById(id); };
  function hsay(msg, bad) { var e = $h('hist-msg'); e.textContent = msg; e.className = bad ? 'error' : 'muted'; e.setAttribute('role', bad ? 'alert' : 'status'); }
  async function hfail(fn) { try { return await fn(); } catch (e) { if (H.panel) hsay(e.message, true); } }
  // A native <dialog>: modal, Esc cancels, focus returns to the button that opened it.
  function ask(dlg) { return new Promise(function (ok) { dlg.onclose = function () { ok(dlg.returnValue === 'ok'); }; dlg.returnValue = ''; dlg.showModal(); }); }
  function dialog(id, title, body, okKey) {
    var E = HistUI.el, d = E('dialog', { id: id });
    d.setAttribute('aria-labelledby', id + '-t');
    var form = E('form', { method: 'dialog' }, E('h2', { id: id + '-t' }, title));
    if (body) form.append(E('p', {}, body));
    form.append(E('p', {}, E('button', { type: 'submit', value: 'ok', className: 'btn' }, t(okKey)), ' ', E('button', { type: 'submit', value: '', className: 'btn ghost' }, t('hist.cancel'))));
    d.append(form);
    return d;
  }
  async function hload() {
    H.vers = (await (await api('/history')).json()).versions;
    var ui = H.ui, can = S.perms.download;
    $h('hist-vers').replaceChildren.apply($h('hist-vers'), ui.versionRows(H.vers, function (v) {
      return [].concat(
        can ? [ui.vbtn('hist.copy', v, function () { hfail(function () { return hdownload(v); }); })] : [],
        S.perms.edit ? [].concat(S.cx ? [] : [ui.vbtn('hist.restore', v, function () { hrestore(v); })], [ui.vbtn('hist.name', v, function () { hname(v); })]) : []);   // no restore in a room: it would replace everyone's document
    }));
    if (can) $h('hist-cmp-bar').hidden = !ui.fillSelects($h('hist-cmp-a'), $h('hist-cmp-b'), H.vers);
  }
  async function hdownload(v) {
    var blob = await (await api('/history/' + v.v)).blob();
    var name = S.title.replace(/\.[^./\\]+$/, '') + '-v' + v.v + (S.fileType ? '.' + S.fileType : '');
    // as an export (a link the host page receives, which a WebView can download); a copy the export route refuses (xdfu stamps it) as a
    // blob download, which a desktop browser takes
    try { return await deliver(name, blob); } catch (e) { /* below */ }
    var a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = name;
    document.body.appendChild(a); a.click(); a.remove();
    setTimeout(function () { URL.revokeObjectURL(a.href); }, 10000);
  }
  async function hrestore(v) {
    var d = dialog('hist-restore', t('hist.restore.title', { v: v.v }), t('hist.restore.body', { v: v.v }), 'hist.restore.ok');
    H.panel.append(d);
    var yes = await ask(d); d.remove();
    if (!yes) return;
    hfail(async function () {
      var r = await (await api('/history/' + v.v + '/restore', { method: 'POST' })).json();
      await openInEditor();
      hsay(t('hist.restored', { from: v.v, v: r.version.v }));
      await hload();
    });
  }
  async function hname(v) {
    var d = dialog('hist-name', t('hist.name.title', { v: v.v }), '', 'hist.name.ok');
    var input = HistUI.el('input', { type: 'text', maxLength: 200, autocomplete: 'off', value: v.name || '' });
    d.querySelector('h2').after(HistUI.el('p', {}, HistUI.el('label', {}, t('hist.name.label'), HistUI.el('br'), input)));
    H.panel.append(d);
    var yes = await ask(d); d.remove();
    if (!yes) return;
    hfail(async function () {
      await api('/history/' + v.v + '/name', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ name: input.value }) });
      hsay(t('hist.named', { v: v.v }));
      await hload();
    });
  }
  // the compare route's error codes (history.rs) in the user's language; any other refusal keeps the server's text
  var CMP_ERR = { not_configured: 'hist.cmp.err.missing', not_supported: 'hist.cmp.err.kind', compare_timeout: 'hist.cmp.err.timeout',
    compare_too_large: 'hist.cmp.err.large', compare_failed: 'hist.cmp.err.failed' };
  async function hcompare() {
    var a = +$h('hist-cmp-a').value, b = +$h('hist-cmp-b').value;
    if (a === b) return hsay(t('hist.cmp.same'), true);
    hsay(t('hist.cmp.busy'));
    hfail(async function () {
      var r;
      try { r = await api('/history/' + a + '/compare/' + b); }
      catch (e) { if (CMP_ERR[e.code]) e.message = t(CMP_ERR[e.code]); throw e; }
      var d = await r.json();
      var items = H.ui.compareItems(d);
      hsay('');
      $h('hist-cmp-sec').hidden = false;
      $h('h-cmp').textContent = t('hist.cmp.title', { a: d.a, b: d.b });
      $h('hist-cmp-none').hidden = items.length > 0;
      $h('hist-cmp').replaceChildren.apply($h('hist-cmp'), items);
      $h('h-cmp').focus();
    });
  }
  function hclose() {
    if (!H.panel) return;
    H.panel.remove(); H.panel = null;
    H.opener.setAttribute('aria-expanded', 'false');
    H.opener.focus();
  }
  async function hopen() {
    if (H.panel) return hclose();
    var E = HistUI.el, ui = H.ui = HistUI.make(t), can = S.perms.download;
    var sel = function (id) { return E('select', { id: id }); };
    var label = function (key, s) { return E('label', {}, E('span', {}, t(key)), ' ', s); };
    var h1 = E('h2', { id: 'hist-h', tabIndex: -1 }, t('hist.title'));
    h1.style.cssText = 'margin:0;flex:1 1 auto;font-size:1.25rem;outline:none';
    var head = E('div', {}, h1, E('button', { type: 'button', className: 'btn ghost', onclick: hclose }, t('hist.close')));
    head.style.cssText = 'display:flex;align-items:center;gap:12px';
    var cmpSec = E('section', { id: 'hist-cmp-sec', hidden: true },
      E('h2', { id: 'h-cmp', tabIndex: -1 }), E('p', { id: 'hist-cmp-none', hidden: true, className: 'muted' }, t('hist.cmp.none')),
      E('ul', { id: 'hist-cmp', className: 'list cmp' }),
      E('p', {}, E('button', { type: 'button', className: 'btn ghost', onclick: function () { cmpSec.hidden = true; $h('hist-cmp-go').focus(); } }, t('hist.cmp.close'))));
    H.panel = E('aside', { id: 'hist-panel', onkeydown: function (e) { if (e.key === 'Escape' && !document.querySelector('dialog[open]')) { e.preventDefault(); hclose(); } } },
      head, E('p', { id: 'hist-msg', className: 'muted', role: 'status' }),
      ...(can ? [E('div', { id: 'hist-cmp-bar', className: 'cmpbar', hidden: true }, label('hist.cmp.from', sel('hist-cmp-a')), label('hist.cmp.to', sel('hist-cmp-b')),
        E('button', { id: 'hist-cmp-go', type: 'button', className: 'btn', onclick: hcompare }, t('hist.compare')))] : []),
      E('ul', { id: 'hist-vers', className: 'list vers' }), ...(can ? [cmpSec] : []));
    H.panel.setAttribute('role', 'dialog');
    H.panel.setAttribute('aria-labelledby', 'hist-h');
    H.panel.style.cssText = 'position:fixed;top:0;right:0;bottom:0;width:min(36rem,100%);overflow:auto;padding:12px 16px;background:var(--bg);color:var(--fg);border-left:1px solid var(--line);box-shadow:-4px 0 12px var(--shadow,rgba(0,0,0,.25));z-index:10';
    document.body.appendChild(H.panel);
    H.opener.setAttribute('aria-expanded', 'true');
    h1.focus();
    hfail(hload);
  }
  // The bar above the editor holds the command palette button (Docs only, shell/palette.js) and then the History button; without a bar
  // the History button floats over the editor. Returns the bar or null.
  function addBar(docs) {
    if (!docs || !window.Palette) return null;
    var bar = document.createElement('div');
    bar.style.cssText = 'flex:0 0 auto;display:flex;justify-content:flex-end;gap:8px;padding:4px 8px;background:var(--bg);border-bottom:1px solid var(--line)';
    S.pal = Palette.make({
      t: t, say: function (m) { status.textContent = m; status.style.display = 'block'; },
      post: function (type, extra) { toEditor(type, extra); },
      back: function () { S.frame.contentWindow.focus(); toEditor('focus', {}); }
    });
    S.pal.button.textContent = t('pal.open');
    S.pal.button.style.cssText = 'padding:2px 10px;font-size:.85rem';
    bar.appendChild(S.pal.button);
    document.body.insertBefore(bar, S.frame);
    return bar;
  }
  // A small icon button: in the bar when there is one, else over the editor with no row of its own (history.css #hist-open: placed
  // where none of the four apps draws a control; the bar moves the app down, so over it the button would cover the app's title row).
  function addHistoryButton(bar) {
    if (!window.HistUI) return;   // the shell files are not served: no panel
    var b = H.opener = document.createElement('button');
    b.type = 'button'; b.id = 'hist-open'; b.title = t('hist.nav');
    b.setAttribute('aria-label', t('hist.nav'));
    b.setAttribute('aria-expanded', 'false'); b.setAttribute('aria-controls', 'hist-panel');
    // a clock with a turning-back arrow
    b.innerHTML = '<svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" focusable="false"><path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="M3 12a9 9 0 1 0 2.6-6.4L3 8M3 3v5h5M12 7v5l3 2"/></svg>';
    b.onclick = hopen;
    if (bar) { b.style.position = 'static'; bar.appendChild(b); } else document.body.appendChild(b);
  }

  // The edits no autosave holds yet, taken from the editor synchronously (window.__hostFinalCopy, the four bridges): the editor page goes
  // away with this one, so a message from it would come too late. Null when there are none or the editor is not (or no longer) there.
  function finalCopy() {
    var b = null;
    try { var w = S.frame && S.frame.contentWindow; b = w && typeof w.__hostFinalCopy === 'function' ? w.__hostFinalCopy() : null; } catch (e) { b = null; }
    // in a room the copy names the room position it holds: the editor's now, or the one the kept autosave was made at
    if (S.cx) {
      // a kept autosave counts only while the room has not moved since it was made (review H2)
      if (!b && S.unsent && S.unsentSeq !== S.cx.seq()) S.unsent = null;
      S.finalSeq = b ? S.cx.seq() : S.unsentSeq;
    }
    return b || S.unsent || null;
  }

  // unloading: called from pagehide, where nothing after the first await runs
  async function closeSession(unloading) {
    // asked twice (close(), then destroyEditor()): the second asker gets the first answer
    if (S.closed) return S.closing.then(emit.bind(null, 'onClosed'));
    S.closed = true;
    clearTimeout(S.timer); clearInterval(S.ping);
    // before the session exists there is nothing to end; keepalive: the host may remove this page right after asking
    S.closing = (async function () {
      if (!S.sid) return { status: 4 };
      // a room (review H1): edits not yet sent go out first (a few seconds at most); a page that is going away cannot wait, and a copy
      // with unsent edits is kept by the server rather than dropped
      if (S.cx && !unloading && S.cx.online() && S.cx.pending() && !(await S.cx.idle(5000)))
        emit('onWarning', { warningCode: 4, warningDescription: 'some edits had not reached the co-editing room when it closed; the server keeps the last copy' });
      if (S.cx) S.cx.close();
      // the final copy goes in the close request itself (one request: it cannot arrive after the close), within the keepalive budget
      var body = S.perms.edit ? finalCopy() : null;
      if (body && body.byteLength > 60 * 1024) {
        // shortcut: the browser's keepalive budget (64 KiB per page) cannot carry a larger copy out of a page that is going away, so
        // pagehide closes without it (the last autosave, at most 30 s old, is kept); upgrade when fetchLater() can carry it.
        if (!unloading) {
          try { await api('/autosave' + (S.cx ? '?seq=' + S.finalSeq : ''), { method: 'POST', body: body }); }
          catch (e) { emit('onWarning', { warningCode: 2, warningDescription: 'the recovery copy could not be stored' }); }
        }
        body = null;
      }
      return (await api('/close' + (S.cx && body ? '?seq=' + S.finalSeq : seqQ()), { method: 'POST', keepalive: true, body: body || undefined })).json();
    })().catch(function () { return { status: 0 }; });
    var c = await S.closing;
    // a close the host did not acknowledge is queued by the server and retried; the host page is told it is not saved yet
    if (c.callback === 'failed' || c.callback === 'unknown' || c.dirty) emit('onWarning', { warningCode: 1, warningDescription: 'the host did not accept the saved document' });
    emit('onClosed', c);
  }

  async function start(cfg, origin) {
    var get = function (p) { return fetch(p, { credentials: 'omit' }).then(function (r) { return r.ok ? r.json() : null; }).catch(function () { return null; }); };
    var res = await Promise.all([get('/shell-config.json'), get('/shell/i18n.json')]);
    var apps = (res[0] && res[0].apps) || [];
    S.i18n = res[1] || {};
    var lang = String((cfg.editorConfig && cfg.editorConfig.lang) || navigator.language || 'en').toLowerCase();
    S.lang = lang.startsWith('ru') ? 'ru' : lang.startsWith('uz') ? (lang.includes('cyrl') ? 'uz-Cyrl' : 'uz-Latn') : 'en';
    document.documentElement.lang = S.lang;
    // editorConfig.customization.uiTheme, ONLYOFFICE names (theme-dark, theme-classic-light, default-dark, ...): wins over ?theme= and the OS; any other name keeps them
    // theme-white and theme-night are the public defaults for light and dark without the suffix
    var un = String((cfg.editorConfig && cfg.editorConfig.customization && cfg.editorConfig.customization.uiTheme) || '');
    var ui = un === 'theme-white' ? 'light' : un === 'theme-night' ? 'dark' : (/-(dark|light)$/.exec(un) || [])[1];
    if (ui) { th = ui; applyTheme(); }
    var s;
    try {
      var r = await fetch('/ds/session', { method: 'POST', credentials: 'omit', cache: 'no-store', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ origin: origin, config: cfg }) });
      if (!r.ok) throw await refusal(r);
      s = await r.json();
    } catch (e) { return fail(codeOf(e), (e.code === 'bad_config' ? 'the configuration was refused' : 'the session was refused') + ' (' + e.message + ')'); }
    S.perms = s.perms || {};
    S.readOnly = !S.perms.edit;
    // permissions.download / print hide the editor's own Save As, export and Print entries (as ONLYOFFICE hides its buttons); the browser's own print cannot be blocked.
    S.canDownload = !(s.perms && s.perms.download === false); S.canPrint = !(s.perms && s.perms.print === false); S.sid = s.sid; S.token = s.token; S.title = s.title; S.fileType = String((cfg.document && cfg.document.fileType) || '').toLowerCase();
    // the provider's ui_lang (server-side) wins over editorConfig.lang
    if (s.lang) document.documentElement.lang = S.lang = s.lang;
    renewSoon(s.expires);
    // an edit session the server hears nothing from for a few minutes is closed there (the page went away without a close)
    if (S.perms.edit) S.ping = setInterval(function () { if (!S.closed) api('/ping', { method: 'POST' }).catch(function () {}); }, 60000);
    var app = apps.find(function (a) { return a.route === '/' + s.editor + '/'; });
    if (!app) return fail(-1, 'no editor for this document type');
    S.prefix = app.prefix;
    // a co-editing room (PLAN phase 9, P9-O13): the co-edit build of the editor and the live channel, both fetched only now
    if (s.coedit && app.coedit) {
      try { await new Promise(function (ok, bad) { var sc = document.createElement('script'); sc.src = '/ds/coedit.js'; sc.onload = ok; sc.onerror = bad; document.head.appendChild(sc); }); }
      catch (e) { return fail(-1, 'the co-editing module could not be loaded'); }
      S.co = app.coedit;
    }
    document.documentElement.dataset.app = s.editor;   // history.css: the host app's look
    status.textContent = t('ed.loading', { app: app.names[S.lang] || app.names.en });
    S.frame = document.createElement('iframe');
    // read once by the editor at start; the full ribbon is the default here (a user's own saved choice in the app wins)
    // the DocsAPI `type: "mobile"` gets the desktop UI like every other type (owner 2026-11-30: no phone layout unless the user picks it with the
    // editor's own switch, which the editor keeps per device); it never changes a right. `?phone=on` on the editor URL remains a developer override.
    S.frame.src = (S.co || app.route) + '?host=parent&theme=' + (th === 'dark' || th === 'light' ? th : 'system') + '&lang=' + S.lang + '&toolbar=full';
    S.frame.title = s.title;
    S.frame.allow = 'clipboard-read; clipboard-write; fullscreen';
    S.frame.style.cssText = 'border:0;display:block;width:100%;flex:1 1 auto;min-height:0';
    document.body.appendChild(S.frame);
    var bar = addBar(app.id === 'docs');
    if (S.co) S.cx = Coedit.make({ sid: S.sid, token: function () { return S.token; }, api: api, toEditor: toEditor, t: t, note: note, fail: fail, perms: S.perms,
      renew: async function () { var r = await (await api('/renew', { method: 'POST' })).json(); S.token = r.token; renewSoon(r.expires); },
      name: S.title.toLowerCase().endsWith('.' + S.fileType) ? S.title : S.title + '.' + S.fileType, canDownload: S.canDownload, canPrint: S.canPrint, bar: bar });
    // the server says whether this session may see the history (edit sessions; view sessions only when the provider allows it)
    if (s.history) addHistoryButton(bar);
    // the app is there: the host's not-ready timer stops now, not after the editor's download (which a host retry would restart)
    emit('onAppReady', {});
    if (s.plugins && s.plugins.length) loadPlugins(s.plugins, s.editor);
  }

  // what the page host did with a plugin's network request goes to the server's audit log (`plugin.network`); the fetch itself runs here, so only this page can tell
  function pluginAudit(x) {
    if (!/^network/.test(x.kind)) return;
    api('/plugin-event', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ plugin: x.plugin, kind: x.kind, origin: x.origin || null }) }).catch(function () { /* best effort */ });
  }

  // Plugins (PLAN phase 7): the session answer lists the provider's plugins; the page host is fetched only then (same files as the shell, /shell/plugins/).
  function loadPlugins(list, editor) {
    S.pf = { app: { id: editor, prefix: S.prefix }, el: S.frame };
    var sc = document.createElement('script');
    sc.src = '/shell/plugins/host.js';
    sc.onload = function () {
      document.body.style.position = 'relative';
      S.plg = PluginHost.make({ cfg: { plugins: list }, get lang() { return S.lang; }, frames: {}, onAudit: pluginAudit }, function (m) { status.textContent = m; status.style.display = 'block'; }, document.body);
      if (S.started) S.plg.onMessage(S.pf, { type: S.prefix + ':ready' });
    };
    document.head.appendChild(sc);
  }

  // The host removed this page (its editor container, a page change) or the tab closes: end the session as close() would, with a
  // keepalive request that outlives the page, carrying the editor's final copy. A small save still in flight goes first; the server's
  // idle close then ends the session.
  window.addEventListener('pagehide', function () { if (S.sid && !S.closed && !S.saving) closeSession(true); });
  // back from the back-forward cache after that close: the session is over
  window.addEventListener('pageshow', function (e) { if (e.persisted && S.closed && S.sid) fail(-1, 'the session has ended'); });

  window.addEventListener('message', function (ev) {
    var d = ev.data;
    if (!d || typeof d.type !== 'string') return;
    if (ev.source === window.parent) {
      // an opaque host (allow_opaque_origin): browsers report it as "null", or as its own non-web scheme (file://); the window is the check
      if (ev.origin !== HOST && !(HOST === 'null' && !/^https?:\/\//.test(ev.origin))) return;
      if (d.type === 'docs:config' && !S.begun && d.config && typeof d.config === 'object') { S.begun = true; start(d.config, HOST); }
      else if (d.type === 'docs:requestSave' && S.ready) toEditor('requestSave', {});
      else if (d.type === 'docs:close') closeSession();
    } else if (S.frame && ev.source === S.frame.contentWindow && ev.origin === location.origin && d.type.indexOf(S.prefix + ':') === 0) {
      onEditor(d);
    }
  });
  window.parent.postMessage({ type: 'docs:ready' }, TARGET);
})();
