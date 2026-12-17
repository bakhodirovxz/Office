// The home shell (PLAN phase 4, 3.2). Plain JS, no framework, no wasm. An editor is an iframe made the first time it is used
// (?host=parent) and driven by the postMessage bridge: <prefix>:ready / :open / :save / :dirty / :failed. Recent files, by mode
// (review M2): in the desktop host the host's own list over IPC (names and paths, no copies); connected to a server, or in the
// desktop host's browser fallback, names only, in this tab, cleared on Disconnect; in the plain web host, copies in this browser (IndexedDB, capped, oldest dropped first).
// No product name is written here: it comes from /shell-config.json.
(() => {
  'use strict';
  const $ = (id) => document.getElementById(id);
  const CAP = 200 * 1024 * 1024;          // bytes of Recent kept in IndexedDB
  const READY_MS = 60000;                 // an editor that has not said ready by then cannot take a file
  const EXT = { docs: 'docx doc odt rtf txt', sheets: 'xlsx xlsm xls csv ods', slides: 'pptx ppt odp', pdf: 'pdf' };
  const S = { cfg: null, i18n: {}, lang: 'en', theme: 'system', frames: {}, current: null, recent: [], db: null, templates: [], mode: 'web' };
  const CMD_APPS = ['docs'];              // editors that answer <prefix>:commands (the palette, PLAN phase 6 WP11); others join with their bridge patch
  const NAMES_CAP = 50;                   // names mode: names kept in the tab

  const store = (k, v) => { try { return v === undefined ? localStorage.getItem(k) : localStorage.setItem(k, v); } catch (_) { return null; } };
  const t = (k, p = {}) => String((S.i18n[S.lang] || {})[k] ?? S.i18n.en[k] ?? k).replace(/\{(\w+)\}/g, (m, n) => p[n] ?? m);
  const appName = (a) => a.names[S.lang] || a.names.en;
  const baseName = (p) => String(p).split(/[\\/]/).pop();
  const appOf = (name) => { const e = name.split('.').pop().toLowerCase(); return S.cfg.apps.find((a) => EXT[a.id].split(' ').includes(e)); };
  const fmtSize = (n) => (n < 1048576 ? Math.max(1, Math.round(n / 1024)) + ' KB' : (n / 1048576).toFixed(1) + ' MB');
  // A repeated button text ("New", "Use") gets the card's name, so a screen reader list tells the buttons apart; the visible text stays first in it.
  const named = (btn, what) => { btn.setAttribute('aria-label', `${btn.textContent}: ${what}`); return btn; };
  const el = (tag, props = {}, ...kids) => { const e = Object.assign(document.createElement(tag), props); e.append(...kids); return e; };
  const fail = (msg) => { const e = $('error'); e.textContent = msg; e.hidden = !msg; if (msg) $('ed-status').textContent = msg; bars(); };
  // Every editor draws its own title bar (owner 2026-12-15): the shell's header is hidden in every mode, so there is one bar. Its Home is the editor's own home icon (<prefix>:back).
  // An error shows the header again, it is the only place the message is.
  // The desktop UI (the default since 2026-11-30) keeps Chrome's keyboard default; only the phone layout, which the user picks, takes the resize (see `viewport`).
  const bars = () => { const f = S.current && S.frames[S.current.id]; $('editor').classList.toggle('bare', !$('error').textContent); $('editor').classList.toggle('phone', !!(f && f.phone)); viewport(!!(f && f.phone)); };

  // A short message at the bottom while the header (and its status line) is hidden on a phone; the live region stays in the page, its text changes.
  let toastTimer;
  const toast = (msg) => { const e = $('toast'); e.textContent = msg; e.classList.add('on'); clearTimeout(toastTimer); toastTimer = setTimeout(() => { e.classList.remove('on'); toastTimer = setTimeout(() => { e.textContent = ''; }, 400); }, 2000); };

  // A request to the desktop host (WebView IPC); the answer arrives as the 'suite-host' event of that type. null on refusal or silence.
  const host = (msg, type) => new Promise((ok) => {
    const done = (e) => {
      const d = e.detail || {};
      if (d.type === type || d.type === 'rejected') { removeEventListener('suite-host', done); clearTimeout(tm); ok(d.type === type ? d : null); }
    };
    const tm = setTimeout(() => { removeEventListener('suite-host', done); ok(null); }, 3000);
    addEventListener('suite-host', done);
    window.ipc.postMessage(JSON.stringify(msg));
  });
  const session = (k, v) => { try { return v === undefined ? sessionStorage.getItem(k) : v === null ? sessionStorage.removeItem(k) : sessionStorage.setItem(k, v); } catch (_) { return null; } };

  // ---- IndexedDB: store "meta" {id, app, name, size, ts}, store "blob" {id -> ArrayBuffer} ----
  const idb = (stores, mode, fn) => new Promise((ok, bad) => {
    if (!S.db) return bad(new Error('no storage'));
    const tx = S.db.transaction(stores, mode); let out;
    tx.oncomplete = () => ok(out); tx.onerror = tx.onabort = () => bad(tx.error);
    out = fn(...stores.map((s) => tx.objectStore(s)));
  });
  const req = (r) => new Promise((ok, bad) => { r.onsuccess = () => ok(r.result); r.onerror = () => bad(r.error); });
  async function openDb() {
    S.db = await new Promise((ok, bad) => {
      const r = indexedDB.open('shell', 1);
      r.onupgradeneeded = () => { r.result.createObjectStore('meta', { keyPath: 'id', autoIncrement: true }); r.result.createObjectStore('blob'); };
      r.onsuccess = () => ok(r.result); r.onerror = () => bad(r.error);
    });
  }
  async function loadRecent() {
    if (S.mode === 'desktop') {
      const r = await host({ type: 'recent' }, 'recent');
      S.recent = ((r && r.items) || []).map((i) => ({ app: i.app, path: i.path, name: baseName(i.path), ts: i.ts * 1000 }));
    } else if (S.mode === 'names') {
      try { S.recent = JSON.parse(session('sh.recent') || '[]'); } catch (_) { S.recent = []; }
    } else {
      try { S.recent = (await idb(['meta'], 'readonly', (m) => req(m.getAll()))) || []; } catch (_) { S.recent = []; }
    }
    S.recent.sort((a, b) => b.ts - a.ts);
  }
  async function remember(app, name, bytes) {
    if (S.mode === 'desktop') return;     // the host's download handler records where the file went
    if (S.mode === 'names') {            // the name only: no copy of a document stays in the browser
      const kept = S.recent.filter((r) => !(r.app === app && r.name === name));
      session('sh.recent', JSON.stringify([{ app, name, ts: Date.now() }, ...kept].slice(0, NAMES_CAP)));
      return loadRecent();
    }
    try {
      const old = S.recent.filter((r) => r.app === app && r.name === name).map((r) => r.id);
      let total = S.recent.filter((r) => !old.includes(r.id)).reduce((s, r) => s + r.size, 0) + bytes.byteLength;
      const drop = [...old];
      for (const r of [...S.recent].reverse()) { if (total <= CAP) break; if (!old.includes(r.id)) { drop.push(r.id); total -= r.size; } }
      await idb(['meta', 'blob'], 'readwrite', (m, b) => {
        drop.forEach((id) => { m.delete(id); b.delete(id); });
        req(m.add({ app, name, size: bytes.byteLength, ts: Date.now() })).then((id) => b.put(bytes, id));
      });
      await loadRecent();
    } catch (_) { /* no storage (private window): the download still happened */ }
  }

  // ---- editors ----
  // The command palette (palette.js): a canvas editor has no DOM, so its commands are offered here; F1 in the editor or the shell opens it, F6 in the editor leaves it.
  const cur = () => S.current && S.frames[S.current.id];
  const post1 = (type, extra) => { const f = cur(); if (f) f.el.contentWindow.postMessage({ type: f.app.prefix + ':' + type, ...extra }, location.origin); };
  const pal = Palette.make({
    t, say: (m) => { $('ed-status').textContent = m; }, post: post1,
    back: () => { const f = cur(); if (f) { f.el.contentWindow.focus(); post1('focus'); } },
  });
  // Editors that post <prefix>:opened once the opened document is drawn: until then a cover names the file (phase 6 M3, a large
  // document on a phone takes seconds; the editor's frame is blank or frozen meanwhile). The others clear the status on ready.
  const SAYS_OPENED = ['docs', 'slides'];
  function cover() {
    const f = S.current && S.frames[S.current.id], name = f ? f.opening : '';
    $('ed-cover').hidden = !name; $('ed-cover').textContent = name ? t('ed.opening', { name }) : '';
  }
  function frameOf(a) {
    if (S.frames[a.id]) return S.frames[a.id];
    const f = { app: a, ready: false, dirty: false, pending: null, timer: 0, opening: '' };
    f.el = el('iframe', { src: a.route + '?host=parent&back=1&lang=' + encodeURIComponent(S.lang) + '&theme=' + S.theme, title: appName(a) });
    $('frames').append(f.el);
    return (S.frames[a.id] = f);
  }
  function post(f, file) {
    f.pending = null; clearTimeout(f.timer);
    if (f.rec && window.SuiteHost && !SAYS_OPENED.includes(f.app.id)) SuiteHost.recovered(f.app.id);   // this editor posts no 'opened'
    f.el.contentWindow.postMessage({ type: f.app.prefix + ':open', name: file.name, bytes: file.bytes, dirty: file.dirty }, location.origin, [file.bytes]);
  }
  // Recovery (phase 6 WP12): the last <prefix>:autosave, per frame (f.auto) and in the Android host's file or (web mode) IndexedDB; dropped only when saved or discarded
  const recPut = (id, a) => { if (window.SuiteHost) SuiteHost.autosave(id, a.name, b64(a.bytes)); else if (S.db) idb(['blob'], 'readwrite', (b) => b.put(a, 'rec:' + id)).catch(() => {}); };
  const recDrop = (id) => { if (window.SuiteHost) SuiteHost.discard(id); else if (S.db) idb(['blob'], 'readwrite', (b) => b.delete('rec:' + id)).catch(() => {}); };
  const recGet = async (id) => {
    if (!window.SuiteHost) return S.db && idb(['blob'], 'readonly', (b) => req(b.get('rec:' + id)));
    const r = await fetch('/__recover/' + id);
    return r.status === 200 && { name: decodeURIComponent(r.headers.get('X-Name')), bytes: await r.arrayBuffer(), suspect: r.headers.has('X-Suspect') };
  };
  const saved = (f, name) => { if (f.auto && name.split('.').pop() === f.auto.name.split('.').pop()) { f.auto = null; recDrop(f.app.id); } };
  const revive = (f) => { f.lost = false; f.ready = false; f.phone = false; fail(''); f.pending = { ...f.auto, bytes: f.auto.bytes.slice(0), dirty: true }; f.rec = f.auto.name; f.el.contentWindow.location.reload(); };
  // Docs' phone layout (only when the user picks it, 2026-11-30) has a bottom toolbar that must stay above the soft keyboard (PLAN phase 6 section 5.1/6,
  // docs/phase6/phone-layout.md): the keyboard then shrinks the layout viewport. The desktop UI of every editor keeps Chrome's default (WP7, docs/phase6/keyboard.md).
  const viewport = (on) => { const m = document.querySelector('meta[name=viewport]'); if (m) m.content = 'width=device-width, initial-scale=1' + (on ? ', interactive-widget=resizes-content' : ''); };
  function show(a, file) {
    fail('');
    let f = S.frames[a.id];
    // an editor that panicked is dead (wordcraft/0193): the next open starts a fresh one
    if (f && f.dead) { f.el.remove(); delete S.frames[a.id]; f = null; }
    // a file replaces the document in the editor; a second New starts from the editor's own blank page
    if (f && (f.dirty || f.rec) && !confirm(t('ed.dirty', { name: f.title || (f.auto && f.auto.name) || appName(a) }))) return;   // f.rec: a recovered copy is on its way in
    if (f && f.auto) { f.auto = null; recDrop(a.id); }   // the unsaved work is discarded
    // a file over unsaved work the user just chose to leave: start the editor clean too, else it asks "Save changes?" again under the cover (2026-11-30)
    let was = f ? f.title || '' : '';   // the name the frame shows until this open succeeds (F9)
    if (f && (!file || f.dirty) && f.ready) { was = ''; f.ready = false; f.dirty = false; f.phone = false; f.el.contentWindow.location.reload(); }
    f = frameOf(a);
    f.was = was; f.title = file ? file.name : '';
    f.tok = file && file.tok || '';   // the Android host's write-back token of this document; a new one has none and saves through Save as (H1)
    f.opening = file && SAYS_OPENED.includes(a.id) ? file.name : '';
    if (file) {
      f.pending = file; clearTimeout(f.timer);
      f.timer = setTimeout(() => { if (f.pending) { f.opening = ''; cover(); fail(t('err.bridge', { app: appName(a) })); } }, READY_MS);
      if (f.ready) post(f, file);
    }
    reveal(a, f, file ? file.name : appName(a));
  }
  // Show the editor frame of `a` (a new document, an opened one, or the one still holding unsaved work: the Home card "Continue editing").
  function reveal(a, f, title) {
    for (const x of Object.values(S.frames)) x.el.hidden = x !== f;
    S.current = a; $('ed-title').textContent = title;
    $('ed-status').textContent = f.opening ? t('ed.opening', { name: f.opening }) : f.ready ? '' : t('ed.loading', { app: appName(a) });
    cover();
    pal.button.hidden = !CMD_APPS.includes(a.id);
    $('home').hidden = true; $('editor').hidden = false; document.title = appName(a);
    bars();
    $('back').focus(); // the focused card is hidden now: keep the keyboard user's place, one Tab from the editor
  }
  function home() {
    const prev = S.current;
    $('editor').hidden = true; $('home').hidden = false; S.current = null; render();
    viewport(false); bars();
    if (prev) $('cards').querySelectorAll('button')[Math.max(S.cfg.apps.findIndex((x) => x.id === prev.id), 0)]?.focus(); // back where the user left
  }

  addEventListener('message', (ev) => {
    if (ev.origin !== location.origin) return;
    const f = Object.values(S.frames).find((x) => x.el.contentWindow === ev.source);
    const d = ev.data;
    if (!f || !d || typeof d.type !== 'string' || !d.type.startsWith(f.app.prefix + ':')) return;
    if (S.plg) S.plg.onMessage(f, d);
    switch (d.type.slice(f.app.prefix.length + 1)) {
      case 'ready': f.ready = true; if (!f.opening) $('ed-status').textContent = ''; if (f.pending) post(f, f.pending); break;
      case 'opened': if (f.opening) { f.opening = ''; $('ed-status').textContent = ''; cover(); } if (f.rec) { if (window.SuiteHost) SuiteHost.recovered(f.app.id); $('ed-status').textContent = t('rec.done', { name: f.rec }); if ($('editor').classList.contains('bare')) toast($('ed-status').textContent); f.rec = ''; } break;
      case 'dirty': f.dirty = !!d.dirty; break;
      case 'commands': case 'ran': pal.onMessage(d.type.slice(f.app.prefix.length + 1), d); break;
      case 'focusOut': if (d.palette) pal.open(); else $('back').focus(); break;
      case 'phone': f.phone = !!d.on; bars(); break;
      case 'back': home(); break;
      // while a file is opening, the editor's failure is that file's (wordcraft/0192: a refused open is answered, not left under the cover)
      // a panic (wordcraft/0193, d.panic) stops the editor for good: its message is shown for the user to report
      // the editor asks about this open (password, unsaved changes; wordcraft/0196): lift the cover so the question can be answered
      case 'asking': if (f.opening) { f.opening = ''; $('ed-status').textContent = ''; cover(); } break;
      // the user cancelled the editor's question: nothing failed, so no error, only the title the frame had before
      case 'failed': if (d.error === 'cancelled') { if (f.was !== undefined) { f.title = f.was; $('ed-title').textContent = f.title || appName(f.app); } f.opening = ''; cover(); break; }
        fail(t(f.opening ? 'err.open' : d.panic ? 'err.crash' : 'err.failed', { name: f.opening, error: String(d.error) })); if (f.opening) { f.title = f.was; $('ed-title').textContent = f.title || appName(f.app); } f.opening = ''; cover(); f.lost = d.error === 'webglcontextlost'; f.dead = !!d.panic; break;
      case 'autosave':   // after a lost WebGL context too: the page is reloaded with it (revive)
        if (!(d.bytes instanceof ArrayBuffer)) return;
        f.auto = { name: baseName(d.name), bytes: d.bytes }; recPut(f.app.id, f.auto);
        if (f.lost) revive(f);
        break;
      case 'save': {
        // only this app's own file types, and no path parts: an editor fed a hostile document cannot make the shell save x.lnk or x.hta
        const name = baseName(d.name), bytes = d.bytes;
        if (!(bytes instanceof ArrayBuffer)) return;
        if (!name || !EXT[f.app.id].split(' ').includes(name.split('.').pop().toLowerCase())) return fail(t('err.type'));
        // Android host: the native side writes back to the opened content:// URI or asks for Save as; it answers with hostSaved() and the document stays dirty until it does
        if (window.SuiteHost) { S.saving = { f, name, copy: bytes.slice(0) }; SuiteHost.save(name, b64(bytes), f.tok || ''); break; }
        const a = el('a', { href: URL.createObjectURL(new Blob([bytes])), download: name });
        document.body.append(a); a.click(); a.remove(); setTimeout(() => URL.revokeObjectURL(a.href), 10000);
        $('ed-status').textContent = t('ed.saved', { name }); f.dirty = false; saved(f, name);
        if ($('editor').classList.contains('bare')) toast(t('ed.saved', { name }));
        // the bridges keep a document unsaved until the host says it stored it (R6): the download is the shell's storing
        f.el.contentWindow.postMessage({ type: f.app.prefix + ':saved', ok: true }, location.origin);
        remember(f.app.id, name, bytes.slice(0));
        break;
      }
    }
  });
  addEventListener('keydown', (e) => { if (e.key === 'F1' && !e.ctrlKey && !e.altKey && !e.shiftKey && !pal.button.hidden && !$('editor').hidden) { e.preventDefault(); pal.open(); } });
  addEventListener('beforeunload', (e) => { if (Object.values(S.frames).some((f) => f.dirty)) { e.preventDefault(); e.returnValue = ''; } });

  async function openPicked(file, only) {
    fail('');
    const a = appOf(file.name);
    if (!a || (only && a.id !== only)) return fail(t('err.type'));
    show(a, { name: file.name, bytes: await file.arrayBuffer() });
  }

  // ---- the theme: light or dark on <html data-theme>, the logo and the accent follow ----
  const darkOs = matchMedia('(prefers-color-scheme: dark)');
  function applyTheme() {
    const dark = S.theme === 'dark' || (S.theme !== 'light' && darkOs.matches);
    document.documentElement.dataset.theme = dark ? 'dark' : 'light';
    $('logo-dark').media = dark ? 'all' : 'not all';
    if (S.cfg) document.documentElement.style.setProperty('--accent', dark ? S.cfg.accent.dark : S.cfg.accent.light);
    // the Android host paints the bars' background and picks the status bar icon colour from the page's own colours (QA 2026-12-16 L1)
    if (window.SuiteHost && SuiteHost.chrome) { const c = getComputedStyle(document.body).backgroundColor.match(/\d+/g) || []; SuiteHost.chrome(dark, (c[0] << 16) | (c[1] << 8) | c[2]); }
  }
  // before the first paint: the browser's saved choice (web) or the OS (desktop, until the host answers)
  S.theme = (!window.ipc && store('sh.theme')) || 'system';
  applyTheme();

  // ---- rendering ----
  function render() {
    document.documentElement.lang = S.lang;
    document.title = S.cfg.product;
    $('product').textContent = S.cfg.product;
    $('lang').value = S.lang;
    $('theme').value = S.theme;
    document.querySelectorAll('[data-i18n]').forEach((n) => { n.textContent = t(n.dataset.i18n); });
    document.querySelectorAll('[data-i18n-ph]').forEach((n) => { n.placeholder = t(n.dataset.i18nPh); });
    // a host without a converter (the APK) sends no "convert": the section is hidden, not a dead link
    $('sec-convert').hidden = !S.cfg.convert;
    if (S.cfg.convert) $('convert').textContent = S.cfg.convert.names[S.lang] || S.cfg.convert.names.en;
    // An editor still holding unsaved work: Home gives a way back to it (it asks only when another file is opened over it)
    const unsaved = S.cfg.apps.filter((a) => S.frames[a.id] && (S.frames[a.id].dirty || S.frames[a.id].rec));
    $('cards').replaceChildren(...unsaved.map((a) => { const f = S.frames[a.id], n = f.title || (f.auto && f.auto.name) || appName(a);
      return el('li', { className: 'resume' }, el('span', { className: 'name' }, n + ' (' + t('home.unsaved') + ')'),
        named(el('button', { type: 'button', className: 'btn', onclick: () => reveal(a, f, f.title || n) }, t('home.continue')), n)); }),
      ...S.cfg.apps.map((a) => el('li', {}, el('span', { className: 'name' }, appName(a)),
      named(el('button', { type: 'button', className: 'btn', onclick: () => (a.id === 'pdf' ? pick('pdf') : show(a)) }, t(a.id === 'pdf' ? 'home.open.pdf' : 'home.new.doc')), appName(a)))));
    $('sec-templates').hidden = !S.templates.length;
    $('templates').replaceChildren(...S.templates.map((x) => el('li', {}, el('span', { className: 'name' }, x.name[S.lang] || x.name.en),
      named(el('button', { type: 'button', className: 'btn ghost', onclick: () => useTemplate(x) }, t('home.use')), x.name[S.lang] || x.name.en))));
    const q = $('search').value.trim().toLowerCase();
    const rows = S.recent.filter((r) => r.name.toLowerCase().includes(q));
    $('recent').replaceChildren(...rows.map((r) => el('li', {},
      el('button', { type: 'button', className: 'open', onclick: () => reopen(r) }, r.name),
      el('span', { className: 'muted' }, (r.size ? fmtSize(r.size) + ' · ' : '') + new Date(r.ts).toLocaleDateString(S.lang)),
      // the desktop list is the host's open log: the page cannot edit it
      ...(S.mode === 'desktop' ? [] : [el('button', { type: 'button', className: 'btn ghost', 'aria-label': t('recent.remove', { name: r.name }), onclick: () => forget(r) }, t('recent.remove.short'))]))));
    $('recent-note').textContent = t(S.mode === 'desktop' ? 'home.recent.note.desktop' : S.mode === 'names' ? 'home.recent.note.names' : 'home.recent.note');
    const none = $('recent-empty');
    none.hidden = rows.length > 0; none.textContent = t(S.recent.length ? 'home.search.none' : 'home.recent.empty');
  }
  async function reopen(r) {
    if (S.mode === 'desktop') return window.ipc.postMessage(JSON.stringify({ type: 'open', path: r.path }));
    if (S.mode === 'names') return pick(r.app);   // no copy is kept: choose the file again
    try {
      const bytes = await idb(['blob'], 'readonly', (b) => req(b.get(r.id)));
      show(S.cfg.apps.find((a) => a.id === r.app), { name: r.name, bytes });
    } catch (_) { fail(t('err.gone', { name: r.name })); }
  }
  async function forget(r) {
    if (S.mode === 'names') { session('sh.recent', JSON.stringify(S.recent.filter((x) => x !== r))); await loadRecent(); return render(); }
    try { await idb(['meta', 'blob'], 'readwrite', (m, b) => { m.delete(r.id); b.delete(r.id); }); await loadRecent(); } catch (_) { /* ignore */ }
    render();
  }
  async function useTemplate(x) {
    try {
      const res = await fetch('shell/' + x.file); if (!res.ok) throw new Error(String(res.status));
      show(S.cfg.apps.find((a) => a.id === x.app), { name: x.file.split('/').pop(), bytes: await res.arrayBuffer() });
    } catch (e) { fail(t('err.gone', { name: x.file })); }
  }
  let only = '';   // the app the file picker is limited to ('' = any)
  function pick(app) {
    if (window.SuiteHost) { SuiteHost.pick(app || ''); return; }   // Android host: the system document picker; the file comes back through hostOpen()
    // desktop host (WebView2): the native dialog and the native editor, over WebView IPC (services/suite-desktop); the answer arrives as 'suite-host'
    if (window.ipc) { window.ipc.postMessage(JSON.stringify(app ? { type: 'pick', app } : { type: 'pick' })); return; }
    const f = $('file'); only = app; f.value = ''; f.accept = '.' + (app ? EXT[app] : Object.values(EXT).join(' ')).split(' ').join(',.');
    f.click();
  }

  // F18 (PLAN 6): what the host's pre-open guard found in a workbook. A workbook over the wall is refused (error), external links only
  // warn (notice); each offers Excel when the host found it. The text is ours (guard.*); the host sends the code, not the sentence.
  function guardNote(d) {
    const g = $('guard'), b = $('guard-excel');
    g.hidden = !d.guard;
    if (!d.guard) return;
    const sheets = S.cfg.apps.find((a) => a.id === 'sheets');
    $('guard-text').textContent = t('guard.' + d.guard, { app: sheets ? appName(sheets) : '' });
    g.className = d.ok ? 'muted' : 'error';
    b.hidden = !d.excel;
    b.onclick = () => host({ type: 'open_in_excel', path: d.path }, 'excel').then((r) => { if (r && !r.ok) fail(String(r.error)); });
  }

  // ---- Android host (packaging/android): MainActivity calls these, the page calls window.SuiteHost ----
  const b64 = (buf) => { const u = new Uint8Array(buf); let r = ''; for (let i = 0; i < u.length; i += 0x8000) r += String.fromCharCode.apply(null, u.subarray(i, i + 0x8000)); return btoa(r); };
  // a document the host parked (VIEW, SEND or the picker): fetched once from /__open, 204 when there is none
  window.hostOpen = async () => {
    if (!S.cfg) return;   // main() has not finished: it calls this itself at its end
    try {
      const r = await fetch('/__open'); if (r.status !== 200) return;
      const name = decodeURIComponent(r.headers.get('X-Name') || ''), a = appOf(name);
      if (!a) return fail(t('err.type'));
      show(a, { name, bytes: await r.arrayBuffer(), tok: r.headers.get('X-Token') || '' });
    } catch (e) { fail(String(e.message || e)); }
  };
  window.hostOpenFailed = (r) => fail(String(r.error));
  window.hostSaved = (r) => {
    const s = S.saving; S.saving = null;
    // R6: the editor keeps its unsaved mark until the host says it stored the document (ok: false keeps it)
    if (s) s.f.el.contentWindow?.postMessage({ type: s.f.app.prefix + ':saved', ok: !!r.ok }, location.origin);
    if (!r.ok) return fail(String(r.error));   // the document stays dirty: nothing was written
    if (s) { s.f.dirty = false; if (r.token) s.f.tok = r.token; saved(s.f, s.name); remember(s.f.app.id, r.name || s.name, s.copy); }
    const msg = t('ed.saved', { name: r.name || (s && s.name) });
    $('ed-status').textContent = msg;
    if ($('editor').classList.contains('bare')) toast(msg);
  };
  window.hostBack = () => { if (!S.current) return false; home(); return true; };

  addEventListener('suite-host', (e) => {
    const d = e.detail || {};
    if (d.type === 'opened') { guardNote(d); fail(d.ok || d.cancelled || d.guard ? '' : String(d.error)); if (d.ok || d.guard) loadRecent().then(render); }
    // the host's download handler: where a saved file went (or why it was refused)
    if (d.type === 'saved') { if (d.ok) $('ed-status').textContent = t('ed.saved', { name: d.name }); else fail(String(d.error)); loadRecent().then(render); }
  });

  async function main() {
    const get = async (u) => { const r = await fetch(u); if (!r.ok) throw new Error(u + ' ' + r.status); return r.json(); };
    [S.cfg, S.i18n] = await Promise.all([get('/shell-config.json'), get('shell/i18n.json')]);
    S.templates = await get('shell/templates.json').catch(() => []);
    // plugins (PLAN phase 7): the page host is fetched only when one is enabled (shell-config.json lists them)
    if ((S.cfg.plugins || []).length) document.head.append(el('script', { src: 'shell/plugins/host.js', onload: () => { S.plg = PluginHost.make(S, (m) => { $('ed-status').textContent = m; if ($('editor').classList.contains('phone')) toast(m); }, $('frames')); } }));
    $('back').after(pal.button);   // before the first render, which fills its text
    const nav = (navigator.language || 'en').toLowerCase();
    S.mode = window.ipc ? 'desktop' : session('cv.token') || S.cfg.local ? 'names' : 'web';
    // the desktop keeps the language in the host's settings, not in the WebView's storage
    const settings = S.mode === 'desktop' ? ((await host({ type: 'settings_get' }, 'settings')) || { values: {} }).values : {};
    const saved = S.mode === 'desktop' ? settings.lang : store('sh.lang');
    // settings.toml `lang`: 'auto' (the default) follows the browser; 'uz-Latn-2026' has no shell catalog yet and shows uz-Latn
    S.lang = saved && saved !== 'auto' ? saved : (nav.startsWith('uz') ? (nav.includes('cyrl') ? 'uz-Cyrl' : 'uz-Latn') : nav.startsWith('ru') ? 'ru' : 'en');
    if (!S.i18n[S.lang]) S.lang = S.lang.startsWith('uz-Latn') ? 'uz-Latn' : 'en';
    S.theme = (S.mode === 'desktop' ? settings.theme : store('sh.theme')) || 'system';
    applyTheme();
    darkOs.addEventListener('change', applyTheme);
    // earlier versions kept document copies in the WebView's IndexedDB: drop that database, it is not used in these modes
    if (S.mode !== 'web') { try { indexedDB.deleteDatabase('shell'); } catch (_) { /* ignore */ } } else await openDb().catch(() => {});
    await loadRecent();
    $('lang').onchange = (e) => {
      S.lang = e.target.value; render();
      // editors read the language when they start: drop the idle ones so the next open follows the new language (an editor with unsaved work keeps its own until it is reopened)
      for (const [id, fr] of Object.entries(S.frames)) if (!fr.dirty) { fr.el.remove(); delete S.frames[id]; }
      if (S.mode === 'desktop') host({ type: 'settings_set', key: 'lang', value: S.lang }, 'settings'); else store('sh.lang', S.lang);
    };
    // settings.toml `theme` (system | light | dark): the apps read it when they start, the shell applies it now
    $('theme').onchange = (e) => {
      S.theme = e.target.value; applyTheme();
      // editors read the theme when they start: drop the idle ones, as for the language (one with unsaved work keeps its own until reopened)
      for (const [id, fr] of Object.entries(S.frames)) if (!fr.dirty) { fr.el.remove(); delete S.frames[id]; }
      if (S.mode === 'desktop') host({ type: 'settings_set', key: 'theme', value: S.theme }, 'settings'); else store('sh.theme', S.theme);
    };
    $('search').oninput = render;
    $('file').onchange = (e) => e.target.files[0] && openPicked(e.target.files[0], only);
    $('open-file').onclick = () => pick('');
    $('back').onclick = home;
    render();
    // unsaved work of a page that died is reopened, still unsaved: no question (a browser may answer a confirm() itself, e.g. in a background tab)
    for (const a of S.cfg.apps) {
      const r = await recGet(a.id).catch(() => null);
      // the host saw the last reopen of this copy never finish (it killed the page): the user chooses, so it cannot crash-loop (A2)
      if (r && r.bytes && r.suspect && !confirm(t('rec.suspect', { name: r.name }))) { recDrop(a.id); continue; }
      if (r && r.bytes) { show(a, { name: r.name, bytes: r.bytes, dirty: true }); Object.assign(S.frames[a.id], { auto: r, rec: r.name }); break; }
    }
    if (window.SuiteHost) window.hostOpen();
    // the first screen is drawn after the next two frames: the Android host holds its splash until then (holdSplash)
    if (window.SuiteHost && SuiteHost.shellReady) requestAnimationFrame(() => requestAnimationFrame(() => SuiteHost.shellReady()));
  }
  main().catch((e) => fail(String(e.message || e)));
})();
