# Document server (ONLYOFFICE-API compatible)

A self-hosted document server for your own application. Your app embeds it exactly as it would embed ONLYOFFICE Document Server:
load `api.js`, hand `DocsAPI.DocEditor` a config signed with a shared JWT secret, and receive save callbacks. It opens, edits and
saves **docx, xlsx, pptx and pdf** (and opens them view-only). It runs as one container; accounts are not part of it (your app
decides who may open what and signs the config).

This page is for a **new install**. Replacing an ONLYOFFICE container that already runs is the installer path
(`install.sh`, [docs/phase5/dropin.md](../../docs/phase5/dropin.md)).

**Running it:** the operator guide, [docs/ops/](../../docs/ops/README.md), covers requirements and sizing, install (plain http, https,
the installer, the converter, the pdf2docx helper), upgrade and rollback, backup and restore, monitoring and troubleshooting. This page
is the reference for the settings, co-editing, connecting your application and mobile apps.

## Quick start (plain http, as ONLYOFFICE)

Like ONLYOFFICE Document Server, the server runs on plain http when its public URL is `http://` and no certificate is given:

```sh
mkdir -p secrets && openssl rand -hex 32 > secrets/server-secret && openssl rand -hex 32 > secrets/audit-key
openssl rand -hex 24 > secrets/ds_jwt   # the shared secret; give the same value to your app
docker run -d --name docserver --restart unless-stopped --network appnet -p 80:8787   --read-only --cap-drop ALL --security-opt no-new-privileges:true --tmpfs /tmp:size=256m,uid=10002,noexec,nosuid   -v docserver-data:/data -v ./secrets:/run/secrets:ro   -e JWT_ENABLED=true   -e JWT_SECRET_FILE=/run/secrets/ds_jwt   -e DOCSERVER_PUBLIC_URL=http://docs.example.lan   -e DOCSERVER_FETCH_ALLOW=http://app:3000   -e DOCSERVER_FRAME_ORIGINS=http://app.example.lan   -e DOCSERVER_INTERNAL_PORT=8780 -e DOCSERVER_INTERNAL_URL=http://docserver:8780 -e DOCSERVER_INTERNAL_ALLOW=app   <image>
```

Use the same secret in your app. `JWT_SECRET_FILE` keeps it out of the container environment (`docker inspect`, `/proc`); `-e JWT_SECRET=...` also works, for tests only.
The container runs with a read-only root, no capabilities and no-new-privileges; it writes only `/data` and the `/tmp` tmpfs.
At least 16 bytes are required, 32 or more recommended. Without `JWT_SECRET` or `JWT_SECRET_FILE` the container refuses to start;
there is no built-in secret.

`./secrets` keeps the server's own keys off the data volume, so a copy or backup of the volume holds none: `server-secret` signs
the session and file tokens and keys the version history, `audit-key` keys the audit log in `/data`. Keep both (readable by uid
10002) for every later run. Without them the server secret is generated once into `/data/secrets` and the audit log is not keyed
(a warning at start each).

The server prints a warning at every start: **over plain http the editor config token, the session token and the documents cross
the network in cleartext**, so anyone on the path can read them or take over an open session. Use it on a trusted network or for a
trial; for production use https (next section). What else differs over plain http, measured in
Chromium on a page that is not `localhost`:

- Copying from an editor to the system clipboard does not work: the browser gives its clipboard API to secure pages only, and the
  editor logs "Clipboard is not available because we are not in a secure context". Paste comes from the browser's paste event,
  which needs no secure context (read in the code, not measured). WebGPU is not offered either; the editors draw with WebGL.
- Browsers offer `br` (brotli) to secure origins only, so a plain-http page gets the gzip files the image carries beside each brotli one: the Docs editor's first open is about 16.9 MB instead of 10.0 MB over https (measured, Chromium). Without them it would be the raw 45.9 MB wasm.
- No HSTS header, and nothing redirects to https.
- Pages on plain http may embed the editor (`DOCSERVER_FRAME_ORIGINS` may list `http://` origins; over https only `localhost` may be http).
- `X-Forwarded-For` is ignored unless the peer is listed in `DOCSERVER_TRUSTED_PROXIES` (optional here: a plain-http proxy).

## Production: https

Give the server a certificate and key as files, as below, or put a TLS proxy in front (see `DOCSERVER_TRUSTED_PROXIES`); the public
URL is then `https://`.

```sh
mkdir -p secrets && openssl rand -hex 32 > secrets/server-secret && openssl rand -hex 32 > secrets/audit-key
docker run -d --name docserver --restart unless-stopped --network appnet -p 8443:8787 \
  -v docserver-data:/data -v ./certs:/certs:ro -v ./secrets:/run/secrets:ro \
  -e JWT_ENABLED=true \
  -e JWT_SECRET="$(openssl rand -hex 24)" \
  -e DOCSERVER_PUBLIC_URL=https://docs.example.com:8443 \
  -e DOCSERVER_TLS_CERT=/certs/fullchain.pem -e DOCSERVER_TLS_KEY=/certs/privkey.pem \
  -e DOCSERVER_FETCH_ALLOW=http://app:3000 \
  -e DOCSERVER_FRAME_ORIGINS=https://app.example.com \
  -e DOCSERVER_INTERNAL_PORT=8780 -e DOCSERVER_INTERNAL_URL=http://docserver:8780 -e DOCSERVER_INTERNAL_ALLOW=app \
  <image>
```

`JWT_SECRET` and `./secrets` as in the plain-http quick start. The same as compose:

```yaml
services:
  docserver:
    image: <image>
    read_only: true
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
    tmpfs: ["/tmp:size=256m,uid=10002"]
    ports: ["8443:8787"]
    volumes: ["docserver-data:/data", "./certs:/certs:ro"]   # key and certificate readable by uid 10002
    environment:
      JWT_ENABLED: "true"
      JWT_SECRET_FILE: /run/secrets/ds_jwt
      DOCSERVER_PUBLIC_URL: https://docs.example.com:8443
      DOCSERVER_TLS_CERT: /certs/fullchain.pem
      DOCSERVER_TLS_KEY: /certs/privkey.pem
      DOCSERVER_FETCH_ALLOW: http://app:3000
      DOCSERVER_FRAME_ORIGINS: https://app.example.com
      DOCSERVER_INTERNAL_PORT: "8780"
      DOCSERVER_INTERNAL_URL: http://docserver:8780
      DOCSERVER_INTERNAL_ALLOW: app
    secrets: [ds_jwt, server-secret, audit-key]   # in /run/secrets, off the data volume
  app:                         # your application, on the same compose network
    ...
volumes: { docserver-data: {} }
secrets:
  ds_jwt: { file: ./ds_jwt.txt }
  server-secret: { file: ./secrets/server-secret }
  audit-key: { file: ./secrets/audit-key }
```

A missing required setting stops the container with a one-line message naming it (`docker logs docserver`).

## Settings

ONLYOFFICE's names first (same meaning), then ours (`DOCSERVER_*`). The container sets `JWT_*` from the environment only when
`JWT_SECRET` or `JWT_SECRET_FILE` is present.

| Setting | Default | Meaning |
|---|---|---|
| `JWT_ENABLED` | `true` | `false` is refused: the server never runs without a token. |
| `JWT_SECRET` / `JWT_SECRET_FILE` | none, **required** | The HS256 secret your app signs the editor config with and the server signs callbacks with. |
| `JWT_HEADER`, `JWT_IN_BODY` | `Authorization`, `true` | Accepted for compatibility, ignored (a warning at start): the callback token is always in the body and in `Authorization`. |
| `DOCSERVER_PUBLIC_URL` | **required** | `http://host[:port]` or `https://host[:port]` your users' browsers use to reach this server (no path). `http://` is the plain-http mode: no certificate may be set then. |
| `DOCSERVER_TLS_CERT`, `DOCSERVER_TLS_KEY` | none | Certificate chain and key (PEM files) for the server's own TLS. With an `https://` public URL one of these two or `DOCSERVER_TRUSTED_PROXIES` is required; with `http://` they are refused. |
| `DOCSERVER_TRUSTED_PROXIES` | none | Comma list of the proxy addresses, CIDR ranges or container names in front of the server. With `https://` they terminate TLS (no certificate is given) and are the only clients answered; with `http://` they are optional and only they may set `X-Forwarded-For`. |
| `DOCSERVER_FETCH_ALLOW` | **required** | Comma list of `scheme://host[:port]` origins the server may download documents from (your `document.url` hosts). Private addresses are allowed for these entries only. |
| `DOCSERVER_CALLBACK_ALLOW` | = `DOCSERVER_FETCH_ALLOW` | Origins it may POST save callbacks to (your `callbackUrl` hosts). |
| `DOCSERVER_FRAME_ORIGINS` | the public URL only | Comma list of origins of **your pages** that embed the editor. A page not listed gets "the session was refused". |
| `DOCSERVER_INTERNAL_URL` | **required** | `http://host:port` your app uses to download the saved file named in the callback's `url` (the address of this container on the network you share with the app). |
| `DOCSERVER_INTERNAL_PORT` | `80` | The port of that plain-http listener (never publish it with `-p`; a port below 1024 needs `--sysctl net.ipv4.ip_unprivileged_port_start=80`). |
| `DOCSERVER_INTERNAL_ALLOW` | **required** | Who may call it: your app's container names, IP addresses or CIDR ranges. Nobody else is answered. |
| `DOCSERVER_PUBLIC_PORT` | `8787` | The port the public side listens on inside the container. |
| `DOCSERVER_UI_LANG` | the config's `lang` | Force the editors' UI language (for example `ru`, `uz-Latn`). |
| `DOCSERVER_EDIT_TYPES` | `docx,xlsx,pptx,pdf` | File types that may edit; the others open view-only. |
| `DOCSERVER_PROVIDER` | `docsapi` | The name in the audit log. |
| `DOCSERVER_MAX_DOCUMENT_MB` | `100` | Largest document it downloads. |
| `DOCSERVER_ENGINE_MAX_MEM_MB` | `6144` | Memory cap the OS enforces on every engine or compare tool process the server starts (256 to 65536). A hostile document that makes the tool ask for more fails like any engine failure (the saved copy is kept, a compare answers 422) and the server stays up. |
| `DOCSERVER_KEEP_CLOSED_HOURS`, `DOCSERVER_KEEP_ABANDONED_DAYS` | `168`, `7` | Retention of closed and abandoned sessions in `/data`. |
| `DOCSERVER_CLOSE_IDLE_MINUTES` | `5`, `15` with co-editing on | A page that went away is closed (and saved) after this many idle minutes. With co-editing a member that lost its network for longer than this comes back to a closed session (its unsent edits are shown to it, not merged), hence 15 (owner W-O2); a live connection's messages count as activity. |
| `DOCSERVER_COEDIT` | `auto` | `auto`: on when the engine tool (`DOCSERVER_COEDIT_CLI`, `/app/diff/docs-cli` in the image) is present, else off. `on`: editors that open the same `document.key` edit it together (ONLYOFFICE's contract: the same key is one editing session; Docs files only, see [Co-editing](#co-editing)); without the tool a crashed last editor's recent edits are lost (a warning at start). `off`: every open is a private copy, the last save wins. |
| `DOCSERVER_COEDIT_MAX_USERS` | `20` | Most people connected to one document. A further one is refused ("the document is full"). The last quarter of the places is kept for people who may edit: viewers, commenters and reviewers fill at most three quarters (15 of 20). |
| `DOCSERVER_COEDIT_MAX_STEP_KB`, `DOCSERVER_COEDIT_MAX_MSGS_PER_S` | `256`, `50` | The largest group of edit steps one message may carry, and how many messages one person may send per second; over either, the message is refused. |
| `DOCSERVER_COEDIT_MAX_LOG_MB` | `64` | The edit log of one document since its last saved snapshot (a snapshot moves the older part to an archive file); one editor may use a quarter of it. At the limit new edits are refused until a snapshot is saved. |
| `DOCSERVER_COEDIT_GRACE_S` | `10` | After the last editor leaves, the server waits this long (a page reload comes back within it) before the final save and callback status 2. |
| `DOCSERVER_COEDIT_FSYNC_MS` | `10` | The edit log is flushed to disk every this many milliseconds (or 64 edits); an edit is acknowledged only after that. The data directory must be on an SSD (a hard disk is not supported). |
| `DOCSERVER_COEDIT_CLI` | `/app/diff/docs-cli` if present | The engine tool that builds the final file from the log when the last editor's browser died. Without it the newest saved copy is used and the loss is written to the audit log. |
| `DOCSERVER_ALLOW_OPAQUE_ORIGIN` | `0` | Only for a mobile WebView with an opaque (`null`) page origin; see dropin.md D3b. |
| `DOCSERVER_SECRETS_DIR` | `/run/secrets` | Where `server-secret` and `audit-key` (and optionally `converter-secret`) are read from. Without them `server-secret` is generated once into `/data/secrets` (a warning), the audit log is not keyed, and the converter's secret is new on every start (nothing outside uses it). |

The container is built to run with a read-only root: the `/data` volume (sessions, version history, audit log) and a `/tmp`
tmpfs are the only writable places. `/data` holds working copies for a few days, not your documents (your application keeps those), so
the backup is the secrets and the run configuration, not the volume; what to save and how to restore:
[docs/ops/upgrade-backup.md](../../docs/ops/upgrade-backup.md#backup). The volume carries a format marker, `/data/docserver/format`:
a server refuses to start on a volume marked with a newer format than it knows.

## Co-editing

Several people who open the same `document.key` edit one document live, as with ONLYOFFICE Document Server: your application gives
them the same key (and a different `editorConfig.user.id` each) and nothing else changes. What the server tells your callback URL:

| Status | When | Body |
|---|---|---|
| 1 | each time an editor connects or disconnects | `users`: everybody now connected; `actions`: `[{"type":1,"userid":...}]` connected, `[{"type":0,...}]` disconnected |
| 6 | an editor saved (Save button, `requestSave`) | `users`: that editor; `actions`: `[{"type":2,"userid":...}]`; `url`, `forcesavetype` |
| 2 | `DOCSERVER_COEDIT_GRACE_S` after the last editor left | `users`: the last editor; `url` of the final file |
| 4 | the last editor left and nobody changed anything | as today |
| 3 | the final file could not be built from the step log after 12 tries (see below) | `users`: the last editor; no `url` |

A document with its own protection (Word's Restrict Editing) lets the first editor type; later people open it read-only with a notice.
A view-only session sees the edits live and sends no callback. `coEditing.mode = "strict"` runs as `fast` (the editor shows a warning).
`changesurl` and `history` are not sent.

The live connection is a WebSocket at `/ds/session/{sid}/live` (plain `ws://` when the server runs on plain http, `wss://` behind TLS)
with a long-poll fallback on `/ds/session/{sid}/steps` for proxies that do not pass `Upgrade`; the browser chooses by itself. A TLS
proxy must forward the upgrade, as it does for ONLYOFFICE's own socket:

- nginx, in the `location` that proxies to the document server (pass `Host` and `X-Forwarded-Proto` on, or the server sees the proxy rather than the public host and scheme):

  ```nginx
  proxy_pass http://docserver:8787;
  proxy_http_version 1.1;
  proxy_set_header Host $http_host;   # not $host: that drops the port, and the server answers 421 on any port but 443
  proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
  proxy_set_header X-Forwarded-Proto $scheme;
  proxy_set_header Upgrade $http_upgrade;
  proxy_set_header Connection $connection_upgrade;  # map $http_upgrade $connection_upgrade { default upgrade; '' close; } in http{}
  proxy_read_timeout 3600s;
  client_max_body_size 100m;          # nginx's 1 MB default refuses larger saves; not below DOCSERVER_MAX_DOCUMENT_MB
  ```
- Traefik: nothing to add, it passes `Upgrade` by default.

**Who writes the final file.** With the engine tool (`DOCSERVER_COEDIT_CLI`, present in the image) the file your callback receives is
always built by the server from the step log, which checks every edit and stamps its author and date; an editor's own copy is kept on
the server as a recovery copy but never sent to you. When the tool cannot build the file (busy or failing), no status 2 is sent: the
server tries again at each idle close (`DOCSERVER_CLOSE_IDLE_MINUTES`, also after a restart), and after 12 failed tries it sends
status 3 without a `url` (your stored file stays as it was), audits `coedit.final_failed`, and keeps the step log and the editors'
copies in `/data/docserver/` for the administrator until `DOCSERVER_KEEP_CLOSED_HOURS`. A forced save the tool cannot build is
refused and the editor shows the error. **Without the engine tool** (`DOCSERVER_COEDIT=on` with no tool, warned at start) the final
file and every forced save are an editor's own copy: it is not checked against the step log, so an editor with a modified client can
put any content and any author or date into it. Run co-editing without the tool only when every editor is trusted.

The step log of a document lives in `/data/docserver/rooms/` and is deleted with the closed session (`DOCSERVER_KEEP_CLOSED_HOURS`). The
wire format is in `docs/phase9/server-protocol.md`.

### Sizing co-editing (measured, `docs/phase9/wp11.md`)

Measured on one node with the server on 4 threads, release build, the step log on an SSD, editors typing one change a second each, in
rooms of two. Plan for **60 % of the knee**; the knee is where the 95th percentile of the wait for an edit's acknowledgement passes 200 ms.

| | default (`DOCSERVER_COEDIT_FSYNC_MS=10`) | `DOCSERVER_COEDIT_FSYNC_MS=50` (the default before 2026-12-16) |
|---|---|---|
| people typing at once in one document | 20 and more (p95 33 ms) | 3-4 (p95 130 ms with 2, 285 ms with 5) |
| open documents on the node (2 typists each) | knee at 300-400, plan for about 200 (400 editors) | knee at 200-300, plan for about 120 (240 editors) |
| edits per second the node orders | knee about 510/s | knee about 340/s |
| p95 acknowledgement below the knee | 32 ms | 124 ms |

- **Memory:** about 9 MB + 0.2 MB for each connected editor + 0.04 MB for each open document (plus the document itself): 100 documents with 5
  editors each use about 105 MB. Memory did not grow over a 2-hour run.
- **CPU is not the limit:** the server used 20-30 % of one core at the knee. The limit is edits that collide in one document and wait for the
  next log sync; a smaller `DOCSERVER_COEDIT_FSYNC_MS` shortens that wait (the edit is still acknowledged only after the sync).
- **Disk:** the data directory must be on an SSD; a hard disk is not supported. On a busy hard disk (fsync about 130 ms) five people typing in one document gave a 1 s p95
  and 25 documents did not work. Log growth is about 230 bytes per edit on disk plus a snapshot every 2,000 edits, about 80 MB an hour at
  100 edits a second.
- **Restarts:** a crash or restart of the server (killed 4 times in a 2-hour run at 100 edits a second) lost no edit: every editor reconnected
  by itself and its confirmed edits matched the server's log exactly; the wait for an edit during the 40 s after a restart peaks at about 4 s.
- **Many documents closing at once** (everybody leaves together): two final files are built from the log at a time and the others wait
  their turn (each up to 2 minutes; 50 documents closing together all got their full file). A file that still cannot be built is never
  replaced by an older copy: no status 2 is sent, the session stays open with the room's log, the server tries again at the session's
  next idle close (`DOCSERVER_CLOSE_IDLE_MINUTES`, also after a restart) and audits `coedit.final_deferred`.

## Connecting your application

An existing ONLYOFFICE connector needs three changes: the server URL, the secret, and the network rules below.

1. **api.js.** Load it from `<public url>/web-apps/apps/api/documents/api.js`, then `new DocsAPI.DocEditor(id, config)` as you do now.
2. **JWT.** Sign the whole config (everything but `events`) with HS256 and the shared secret, put the result in `config.token`.
   A token without `exp` is accepted (as ONLYOFFICE does); one session lasts at most 12 h. The save callback body carries `token`
   (a JWT of the body) and an `Authorization: Bearer` header (a JWT of `{"payload": body}`); verify either with the same secret.
3. **Document URL.** `document.url` must be on an origin in `DOCSERVER_FETCH_ALLOW` and reachable from the container; it must
   answer the document bytes (a short-lived token in the URL is the usual protection), without redirects.
   `document.fileType` must match the file (docx, xlsx, pptx, pdf), `document.key` is yours (new per open is fine; history is
   kept per session) and `documentType` is `word`, `cell`, `slide` or `pdf`.
4. **Callback URL.** `editorConfig.callbackUrl` must be on an origin in `DOCSERVER_CALLBACK_ALLOW`. On status 2 (document closed
   with changes) and 6 (force save) the body has a `url`: download it from your app, from a network the server lists in
   `DOCSERVER_INTERNAL_ALLOW`. Answer `{"error":0}`. Status 4 means closed without changes; a view-only session sends nothing.
5. **Your page** must be in `DOCSERVER_FRAME_ORIGINS`.
6. **View-only:** `document.permissions.edit: false` and `editorConfig.mode: "view"` (leave out `callbackUrl`). The server then
   refuses saves for that session, whatever the page does.

7. **Downloads:** a file the user exports in the editor (PDF, a picture, another format) or saves from the History panel reaches
   your page's `onRequestSaveAs` (`{fileType, title, url}`) or else `onDownloadAs` (`{fileType, url}`) if you declare one, else the
   browser downloads it. `url` is a link on this server, valid 10 minutes. Mobile apps: see [Mobile apps](#mobile-apps).

A working host of about 100 lines, with no dependencies, is `ci/web-smoke/generic-host/host.mjs`.

## Mobile apps

Your own Android or iOS app can embed the editor in a WebView with the same DocsAPI, in either of two ways:

- **Your web page:** the WebView loads a page of your web application that loads `api.js` and calls `new DocsAPI.DocEditor(...)`.
  The page's origin goes into `DOCSERVER_FRAME_ORIGINS` as for a browser.
- **Inline HTML:** the app fetches the signed config from your backend, builds the page itself and loads it with the document server
  as its base URL (Android `loadDataWithBaseURL("https://docs.example.com/", html, "text/html", "utf-8", null)`, iOS
  `loadHTMLString(html, baseURL:)`). The page then has the server's own origin, which is always allowed: no frame setting is needed.
  Without a web base URL (no base, `file://`, an app scheme) the page has no origin; that works only with
  `DOCSERVER_ALLOW_OPAQUE_ORIGIN=1` (it removes the frame check for everyone, see dropin.md D3b). Otherwise the editor never opens and
  `onError` arrives after 30 s.
  With the switch on, the editor wrapper also posts its events (and export links) to `'*'` and sends no `frame-ancestors`, so a page of any
  site, including a sandboxed `null`-origin frame, can embed the wrapper and receive them. The config token stays the bearer capability
  (an attacker needs a config signed for that document), so leave the switch off unless a WebView needs it.

A phone gets the desktop UI of every editor, made to work on a narrow touch screen, with or without `"type": "mobile"` in the
config. In Docs the user can switch to the phone layout with the status bar's Phone button and back; the choice is kept per device.
`type` never changes what the user may do.

What the app must set (a WebView does none of it by default):

| Setting | Why |
|---|---|
| JavaScript on; DOM storage on | the editor is a script; it keeps small settings in `localStorage` (it still opens without it) |
| the WebView has focus (`requestFocus()`) | otherwise the soft keyboard never shows for the editor |
| `windowSoftInputMode="adjustResize"`; on target SDK 35+ also pad the root view by the IME and system-bar insets | the keyboard must shrink the page so the editor's bottom bar stays above it (edge to edge is enforced from SDK 35) |
| `configChanges` with `orientation\|screenSize` (Android) | a rotation must not recreate the activity: a reload ends the editing session |
| exports: `setDownloadListener`, or the DocsAPI events `onRequestSaveAs` / `onDownloadAs` | the editor's exports (PDF, pictures, other formats) and the History panel's copies arrive as a link `https://<server>/ds/exports/...` valid 10 minutes. A declared event gets it (`onRequestSaveAs` first: `{fileType, title, url}`; else `onDownloadAs`: `{fileType, url}`); otherwise the page opens it as a download, which a WebView hands to the download listener and drops without one. Download it from the app or your backend (a script of your page cannot read it). Needs `permissions.download` |
| a file chooser (`onShowFileChooser`; WKWebView has its own) | Insert > Picture opens a file input; without it nothing opens |
| keep your pages in the WebView, open other links outside (`shouldOverrideUrlLoading`) | a link the user opens from a document would otherwise replace the editor page |
| on Back, call `docEditor.destroyEditor()` first | the server then sends the final callback at once; otherwise it closes the session after `DOCSERVER_CLOSE_IDLE_MINUTES` |
| the same scheme for page and server | an https page cannot load an http server (mixed content); an https server accepts only https (or localhost) page origins |

Not available inside a WebView: Print (the WebView has no print dialog; use Export PDF, and Android `PrintManager` if you need paper)
and, over plain http, copying to the system clipboard.

Android (Kotlin), the parts above:

```kotlin
val wv = WebView(this)
setContentView(wv)
wv.settings.javaScriptEnabled = true
wv.settings.domStorageEnabled = true
ViewCompat.setOnApplyWindowInsetsListener(wv) { v, insets ->     // target SDK 35+: keyboard and system bars
    val i = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.ime())
    v.setPadding(i.left, i.top, i.right, i.bottom)
    WindowInsetsCompat.CONSUMED
}
wv.webViewClient = object : WebViewClient() {
    override fun shouldOverrideUrlLoading(view: WebView, r: WebResourceRequest): Boolean {
        val ours = r.url.host == "docs.example.com" || r.url.host == "app.example.com"
        if (!ours && (r.url.scheme == "https" || r.url.scheme == "http")) try { startActivity(Intent(Intent.ACTION_VIEW, r.url)) } catch (e: ActivityNotFoundException) { /* no app for it */ }
        return !ours
    }
}
wv.webChromeClient = object : WebChromeClient() {
    override fun onShowFileChooser(v: WebView, cb: ValueCallback<Array<Uri>>, p: FileChooserParams): Boolean {
        pendingPick = cb      // answer from your ActivityResult callback: cb.onReceiveValue(arrayOf(uri)), or null when cancelled
        pickImage.launch("image/*")
        return true
    }
}
wv.setDownloadListener { url, _, disposition, mime, _ ->
    val req = DownloadManager.Request(Uri.parse(url))
        .setDestinationInExternalFilesDir(this, Environment.DIRECTORY_DOWNLOADS, URLUtil.guessFileName(url, disposition, mime))
        .setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED)
    getSystemService(DownloadManager::class.java).enqueue(req)
}
wv.requestFocus()
wv.loadUrl("https://app.example.com/editor?doc=42")   // or loadDataWithBaseURL("https://docs.example.com/", html, "text/html", "utf-8", null)
```

In the manifest: `android:windowSoftInputMode="adjustResize"` and
`android:configChanges="orientation|screenSize|keyboard|keyboardHidden|navigation|touchscreen|fontScale|colorMode|smallestScreenSize|screenLayout|uiMode"` on the activity (a missing flag recreates the activity and reloads the page, e.g. when a Bluetooth keyboard connects); allow cleartext for
the server's host only if it runs on plain http. The test app in `ci/mobile-host/` does the same in Java (its downloads use a plain
`HttpURLConnection`; the `DownloadManager` lines above were not run).

iOS (Swift, WKWebView; **not verified**: no Mac was available):

```swift
let web = WKWebView(frame: .zero, configuration: WKWebViewConfiguration())
web.navigationDelegate = self
// a link the user opens: outside the app
func webView(_ w: WKWebView, decidePolicyFor a: WKNavigationAction, decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
    if let u = a.request.url, a.targetFrame?.isMainFrame != false,
       !["docs.example.com", "app.example.com"].contains(u.host ?? "") {
        UIApplication.shared.open(u)
        return decisionHandler(.cancel)
    }
    decisionHandler(.allow)
}
// an export link: let WebKit download it (iOS 14.5+); a WKDownloadDelegate chooses where it goes
func webView(_ w: WKWebView, decidePolicyFor r: WKNavigationResponse, decisionHandler: @escaping (WKNavigationResponsePolicy) -> Void) {
    let export = r.response.url?.path.hasPrefix("/ds/exports/") ?? false
    decisionHandler(export || !r.canShowMIMEType ? .download : .allow)
}
web.loadHTMLString(html, baseURL: URL(string: "https://docs.example.com/"))   // or web.load(URLRequest(url: yourPage))
```

The Android proof (a generic integrator app against a fresh container, both ways, http and https) is `ci/mobile-host/`; results in
[docs/phase6/mobile-embed.md](../../docs/phase6/mobile-embed.md).

## Differences from ONLYOFFICE that matter

Full tables: [docs/phase5/onlyoffice-compat.md](../../docs/phase5/onlyoffice-compat.md). In short:

- Allow lists: ONLYOFFICE downloads from any address you hand it; this server downloads from `DOCSERVER_FETCH_ALLOW` only, and your
  app downloads saved files only through the internal listener, from `DOCSERVER_INTERNAL_ALLOW`.
- Outside a co-editing room, callback status 1 (a user connected) is sent once on the first change, not on every connection; in a
  room it follows the [Co-editing](#co-editing) table. Status 2 is sent when the document is closed (or the idle close), status 6 on
  `requestSave` or forcesave.
- Only HS256 tokens, only the four file types, no `doc`, `odt`, `rtf` or `txt`. Co-editing (one room per `document.key`) and the
  comment-only and review-only modes are Docs only; Sheets and Slides open one private copy per user. Fields not listed in the compat
  tables are ignored.
- The editors are ours (not ONLYOFFICE's), so layout, fonts and the toolbar differ.

## Upgrading

Stop and remove the container, then run the new image with the same settings, the same `/data` volume and the same secrets. A session
that was open stays usable after the restart (its token is keyed with `server-secret`, so keep it). Rollback, what happens to open
co-edit rooms, and the format check are in [docs/ops/upgrade-backup.md](../../docs/ops/upgrade-backup.md#upgrade).

## Logs and health

`docker logs docserver`: one line per start, refusal and audit event; tokens, URLs with tokens and document contents are never
logged. The image's `HEALTHCHECK` asks `/healthz` on the public port. The audit log is in `/data/docserver`. Which lines to alert on,
and troubleshooting (proxy `Upgrade`, clock skew and `exp`, the fetch allow list): [docs/ops/monitoring.md](../../docs/ops/monitoring.md).

## Proof

`rehearse-generic.sh` starts this image fresh with the settings above only, drives the generic host through open, edit, save,
reopen and download for docx, xlsx, pptx and pdf and a view-only open for each, in Chromium; `SCHEME=http rehearse-generic.sh` does
the same over plain http, with host names that are not `localhost` (so no page is a secure context). Results: `docs/STATUS.md`
(Phase 5, quick start) and screenshots in `docs/phase5/evidence/generic/`.
