//! The session handlers of `/ds/session*` and the file route (PLAN phase 5, 3.1). Every one of them checks a token first: the
//! provider's config token on create, our session token on the others, our file token on the file route. A session token for
//! another session, and a session that does not exist, get the same 404 (no existence oracle, S24).
use crate::Docserver;
use crate::audit::sid_ref;
use crate::sessions::{SessErr, SessionRecord, sha256_hex, valid_sid};
use crate::tokens::ct_eq;
use axum::Extension;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use convert_api::jwt::now;
use convert_api::routes::{ApiError, Client};
use serde_json::{Value, json};
use std::sync::Arc;

type Ds = State<Arc<Docserver>>;
type Res = Result<Response, ApiError>;

impl From<SessErr> for ApiError {
    fn from(e: SessErr) -> ApiError {
        match e {
            SessErr::Unauthorized => unauthorized(),
            SessErr::Bad(m) => ApiError::new(StatusCode::BAD_REQUEST, "bad_config", m),
            SessErr::NotFound => not_found(),
            SessErr::Forbidden => ApiError::new(
                StatusCode::FORBIDDEN,
                "forbidden",
                "this session may not do that",
            ),
            SessErr::Conflict(m) => ApiError::new(StatusCode::CONFLICT, "catch_up", m),
            SessErr::TooLarge => ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "too_large",
                "the document is too large",
            ),
            SessErr::BadDocument(m) => {
                ApiError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "bad_document", m)
            }
            SessErr::Upstream(m) => ApiError::new(StatusCode::BAD_GATEWAY, "fetch_failed", m),
            SessErr::NoRoom(code, m) => ApiError::new(StatusCode::INSUFFICIENT_STORAGE, code, m),
            SessErr::Io(m) => ApiError::internal(m),
        }
    }
}

fn unauthorized() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "unauthorized",
        "a valid token is required",
    )
}

/// The request's client address, as the router's guard layer set it (behind a trusted proxy, the forwarded one). The internal listener has
/// no such layer: its callers count as one client.
pub(crate) type Cl = Option<Extension<Client>>;

pub(crate) fn client(c: Cl) -> Client {
    c.map_or_else(
        || Client {
            ip: "internal".into(),
            key: "internal".into(),
        },
        |c| c.0,
    )
}

/// A refused credential: audited and counted against the client (S15, S16). Over the limit the answer is 429 instead of `base`.
fn denied(ds: &Docserver, route: &str, c: &Client, why: &str, base: ApiError) -> ApiError {
    match ds.auth_failed(route, &c.ip, &c.key, why) {
        Ok(()) => base,
        Err(secs) => ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "too many failed attempts",
        )
        .retry(secs),
    }
}

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such session")
}

/// Runs blocking disk work off the async workers.
pub(crate) async fn blk<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ApiError::internal(e.to_string()))
}

pub(crate) fn json_ok(v: Value) -> Res {
    Ok((StatusCode::OK, axum::Json(v)).into_response())
}

/// The session a request may use: a valid session token for `sid`, and the session on disk agreeing with it.
pub(crate) fn authorize(
    ds: &Docserver,
    h: &HeaderMap,
    sid: &str,
    allow_closed: bool,
    route: &str,
    cl: &Client,
) -> Result<SessionRecord, ApiError> {
    let tok = h
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|t| t.len() <= 8192);
    let Some(tok) = tok else {
        return Err(denied(ds, route, cl, "no bearer token", unauthorized()));
    };
    authorize_token(ds, tok, sid, allow_closed, route, cl)
}

/// `authorize` for a token that did not come in a header (the live socket's first message).
pub(crate) fn authorize_token(
    ds: &Docserver,
    tok: &str,
    sid: &str,
    allow_closed: bool,
    route: &str,
    cl: &Client,
) -> Result<SessionRecord, ApiError> {
    let t = now();
    let no = |why: &str| denied(ds, route, cl, why, unauthorized());
    let c = ds
        .session_claims(tok, t)
        .ok_or_else(|| no("bad session token"))?;
    if c.sid != sid || !valid_sid(sid) {
        return Err(not_found());
    }
    let rec = ds.load_session(sid).ok_or_else(not_found)?;
    if rec.provider != c.prov || rec.user_id != c.sub || (rec.closed.is_some() && !allow_closed) {
        return Err(not_found());
    }
    if t > rec.expires {
        return Err(no("session expired"));
    }
    Ok(rec)
}

/// `POST /ds/session`, body `{"origin": "<event.origin of the config message>", "config": {..., "token": "<provider JWT>"}}`: only
/// the signed payload of the token is used, and `origin` must be a frame origin of the provider that signed it (403 otherwise).
async fn create(State(ds): Ds, cl: Cl, body: Bytes) -> Res {
    let cl = client(cl);
    if let Err(secs) = ds.create_allowed(&cl.ip, &cl.key) {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "too many sessions opened from this address",
        )
        .retry(secs));
    }
    let v: Value = serde_json::from_slice(&body).map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "the body must be JSON",
        )
    })?;
    let tok = v
        .pointer("/config/token")
        .and_then(Value::as_str)
        .filter(|t| t.len() <= 16384)
        .ok_or_else(|| denied(&ds, "create", &cl, "no config token", unauthorized()))?
        .to_string();
    let origin = v
        .get("origin")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let t = now();
    let d = ds.clone();
    let (rec, token) = blk(move || {
        let rec = d.create_session(&tok, &origin, t)?;
        let token = d.mint_session_token(&rec, t);
        Ok::<_, SessErr>((rec, token))
    })
    .await?
    .map_err(|e| match e {
        SessErr::Unauthorized => denied(&ds, "create", &cl, "config token refused", e.into()),
        SessErr::Forbidden => denied(&ds, "create", &cl, "origin is not a frame origin", e.into()),
        e => e.into(),
    })?;
    ds.audit(
        "session.create",
        json!({"session": sid_ref(&rec.sid), "provider": rec.provider, "user": rec.user_id,
               "key_ref": &sha256_hex(rec.key.as_bytes())[..16], "mode": rec.mode, "perms": rec.perms,
               "client": cl.ip, "file": rec.title}),
    );
    // the provider's `ui_lang`, when set, is the editors' language whatever `editorConfig.lang` says
    let lang = ds.provider(&rec.provider).and_then(|p| p.ui_lang.clone());
    // `history`: whether the wrapper offers the History panel (the routes refuse it otherwise, history.rs `history_allowed`)
    let history = crate::history::history_allowed(&ds, &rec);
    json_ok(
        json!({"sid": rec.sid, "token": token, "editor": rec.editor, "mode": rec.mode,
                   "perms": rec.perms, "title": rec.title, "expires": rec.expires, "lang": lang,
                   "plugins": ds.plugin_descriptors(&rec), "history": history, "coedit": ds.coedit_for(&rec)}),
    )
}

async fn renew(State(ds): Ds, cl: Cl, Path(sid): Path<String>, h: HeaderMap) -> Res {
    let rec = authorize(&ds, &h, &sid, false, "renew", &client(cl))?;
    json_ok(json!({"token": ds.mint_session_token(&rec, now()), "expires": rec.expires}))
}

async fn document(State(ds): Ds, cl: Cl, Path(sid): Path<String>, h: HeaderMap) -> Res {
    let mut rec = authorize(&ds, &h, &sid, false, "document", &client(cl))?;
    // a key with a live room: the room's snapshot, so every editor starts from the same bytes, and the seq it holds (PLAN 6.4)
    let live = {
        let (d, r2) = (ds.clone(), rec.clone());
        blk(move || d.coedit_document(&r2)).await??
    };
    if let Some((b, seq)) = live {
        if rec.versions.is_empty() {
            let (d, s, p) = (ds.clone(), sid.clone(), rec.provider.clone());
            let bb = b.clone();
            blk(move || d.put_version(&s, &bb, &p, false, now())).await??;
        }
        // the provider's file at seq 0, else a client's model snapshot (steps.md 4): the editor tells them apart by this header
        let model = crate::coedit::is_model_snapshot(&b);
        let ct = if model {
            "application/json"
        } else {
            "application/octet-stream"
        };
        let mut r = ([(header::CONTENT_TYPE, ct)], b).into_response();
        if let Ok(v) = header::HeaderValue::from_str(&seq.to_string()) {
            r.headers_mut().insert("x-coedit-seq", v);
        }
        r.headers_mut().insert(
            "x-coedit-snapshot",
            header::HeaderValue::from_static(if model { "model" } else { "file" }),
        );
        return Ok(r);
    }
    if rec.versions.is_empty() {
        // the first call of a new session: fetch the provider's document (WP4)
        let (d, s) = (ds.clone(), sid.clone());
        blk(move || d.ensure_document(&s, now())).await??;
        rec = ds.load_session(&sid).ok_or_else(not_found)?;
    }
    let n = rec.versions.last().map(|v| v.n).ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "no_document",
            "the document has not been loaded yet",
        )
    })?;
    let first = rec.versions.len() == 1 && ds.coedit_for(&rec);
    let b = blk(move || ds.read_version(&sid, n))
        .await?
        .ok_or_else(not_found)?;
    let mut r = ([(header::CONTENT_TYPE, "application/octet-stream")], b).into_response();
    if first {
        // the provider's own bytes: no step of any room is in them
        r.headers_mut()
            .insert("x-coedit-seq", header::HeaderValue::from_static("0"));
    }
    Ok(r)
}

/// The `seq` of a request's query: the room's log position the sent copy holds.
fn seq_of(q: Option<String>) -> Option<u64> {
    q?.split('&')
        .find_map(|p| p.strip_prefix("seq")?.strip_prefix('=')?.parse().ok())
}

/// A change (save, autosave, dirty) needs the edit permission, and the provider's document fetched first: otherwise a replayed config
/// token (one without `exp`, docs/phase5/dropin.md D1) could open a session and hand any bytes to the provider as the document.
pub(crate) fn editable(rec: &SessionRecord) -> Result<(), ApiError> {
    if !rec.perms.edit {
        return Err(SessErr::Forbidden.into());
    }
    if rec.versions.is_empty() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "no_document",
            "the document has not been loaded yet",
        ));
    }
    Ok(())
}

/// The body of a save: a document of the session's type within the size cap, a sound package of that type (S9).
fn check_body(ds: &Docserver, rec: &SessionRecord, b: &[u8]) -> Result<(), ApiError> {
    crate::ooxml::check(b, &rec.file_type, ds.max_document_mb << 20)
        .map_err(|e| Docserver::doc_err(e).into())
}

/// The request body, read only once the token and the session passed (gate review G1: buffered first, anonymous uploads filled the
/// memory), up to one byte past the cap so that `check_body` names it too large; a longer or broken body is refused the same way.
async fn read_body(ds: &Docserver, body: Body) -> Result<Bytes, ApiError> {
    axum::body::to_bytes(body, (ds.max_document_mb << 20) as usize + 1)
        .await
        .map_err(|_| SessErr::TooLarge.into())
}

async fn save(
    State(ds): Ds,
    cl: Cl,
    Path(sid): Path<String>,
    RawQuery(q): RawQuery,
    h: HeaderMap,
    body: Body,
) -> Res {
    let seq = seq_of(q);
    let rec = authorize(&ds, &h, &sid, false, "save", &client(cl))?;
    editable(&rec)?;
    let body = read_body(&ds, body).await?;
    check_body(&ds, &rec, &body)?;
    // the answer comes after the provider's reply (the async-save ticket, 3.3): ok, failed or unknown; the version is kept either way
    let (v, cb, dirty) = blk(move || {
        // in a live room the copy must hold the whole log (PLAN 6.4): otherwise the client applies the tail and sends again
        // a viewer, a private copy beside a room, or a copy that does not name its seq is refused here (coedit_gate)
        let room = ds.coedit_gate(&rec, seq)?.zip(seq);
        if let Some((r, s)) = &room
            && *s != r.head()
        {
            return Err(SessErr::Conflict(format!(
                "catch up: the room is at seq {}, the copy at {s}",
                r.head()
            )));
        }
        // the saved .docx is the host's file, never the room's base: a .docx round trip renumbers revisions (steps.md 4); the
        // room's snapshot is the model snapshot the keeper sends (`snapshot` route)
        let v = ds.put_version(&sid, &body, &rec.user_id, true, now())?;
        ds.audit(
            "save",
            json!({"session": sid_ref(&sid), "version": v.n, "sha256": v.sha256, "size": v.size, "user": rec.user_id}),
        );
        let rec = ds.load_session(&sid).ok_or(SessErr::NotFound)?;
        if room.is_some() {
            ds.coedit.drain(); // a queued status 1 (a join) goes out before this 6, as before the final 2
        }
        let cb = ds.callback_saved(&rec, &v);
        let dirty = ds.load_session(&sid).is_some_and(|r| r.dirty());
        Ok::<_, SessErr>((v, cb, dirty))
    })
    .await??;
    json_ok(json!({"version": v.n, "sha256": v.sha256, "callback": cb.as_str(), "dirty": dirty}))
}

/// `POST /ds/session/{sid}/dirty`: the editor's first change; the status 1 callback, once.
async fn dirty(State(ds): Ds, cl: Cl, Path(sid): Path<String>, h: HeaderMap) -> Res {
    let rec = authorize(&ds, &h, &sid, false, "dirty", &client(cl))?;
    editable(&rec)?;
    let cb = blk(move || ds.callback_dirty(&sid)).await?;
    json_ok(json!({"callback": cb.map(|c| c.as_str())}))
}

async fn autosave(
    State(ds): Ds,
    cl: Cl,
    Path(sid): Path<String>,
    RawQuery(q): RawQuery,
    h: HeaderMap,
    body: Body,
) -> Res {
    let seq = seq_of(q);
    let rec = authorize(&ds, &h, &sid, false, "autosave", &client(cl))?;
    editable(&rec)?;
    let body = read_body(&ds, body).await?;
    check_body(&ds, &rec, &body)?;
    // in a live room the copy must still name its seq (coedit_gate); it is the recovery copy only, the room's snapshot is the
    // keeper's model snapshot (`snapshot` route, steps.md 4)
    blk(move || {
        ds.coedit_gate(&rec, seq)?;
        ds.put_autosave(&sid, &body, now())
    })
    .await??;
    json_ok(json!({"ok": true, "snapshot": false}))
}

/// `POST /ds/session/{sid}/snapshot?seq=N`: an editor of a live room (the keeper, about every 30 s of activity) sends the room's model
/// snapshot at `N` (`docs_coedit::snapshot`, steps.md 4). It becomes what joiners start from and what the headless apply builds on.
async fn snapshot(
    State(ds): Ds,
    cl: Cl,
    Path(sid): Path<String>,
    RawQuery(q): RawQuery,
    h: HeaderMap,
    body: Body,
) -> Res {
    let seq = seq_of(q);
    let rec = authorize(&ds, &h, &sid, false, "snapshot", &client(cl))?;
    editable(&rec)?;
    // a model is larger than its .docx: four times the document cap
    let body = axum::body::to_bytes(body, (ds.max_document_mb << 22) as usize)
        .await
        .map_err(|_| ApiError::from(SessErr::TooLarge))?;
    if !crate::coedit::is_model_snapshot(&body) || docs_coedit::from_snapshot(&body).is_err() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_snapshot",
            "not a model snapshot the engine can read",
        ));
    }
    let taken = blk(move || {
        let Some((room, s)) = ds.coedit_gate(&rec, seq)?.zip(seq) else {
            return Err(SessErr::Conflict(
                "no co-editing room for this document".into(),
            ));
        };
        Ok::<_, SessErr>(room.set_snapshot(s, &body))
    })
    .await??;
    json_ok(json!({"ok": true, "snapshot": taken}))
}

/// `POST /ds/session/{sid}/ping`: the editor page is still open (every minute); without it an edit session is closed when idle.
async fn ping(State(ds): Ds, cl: Cl, Path(sid): Path<String>, h: HeaderMap) -> Res {
    authorize(&ds, &h, &sid, false, "ping", &client(cl))?;
    blk(move || ds.touch(&sid, now())).await??;
    json_ok(json!({"ok": true}))
}

/// `POST /ds/session/{sid}/close`, with an optional body: the editor's final copy, the edits no autosave holds yet (the wrapper
/// sends it in the one keepalive request that closes, so it cannot arrive after the close). It is checked as an autosave body;
/// one the session cannot take (view session, too large, not a sound document of its type) is left out and the close goes on.
async fn close(
    State(ds): Ds,
    cl: Cl,
    Path(sid): Path<String>,
    RawQuery(q): RawQuery,
    h: HeaderMap,
    body: Body,
) -> Res {
    let seq = seq_of(q);
    let rec = authorize(&ds, &h, &sid, true, "close", &client(cl))?;
    // one byte past the cap, so that `check_body` names it too large; a longer body stops there and is refused the same way
    let cap = (ds.max_document_mb << 20) as usize + 1;
    let sound = |b: &Bytes| {
        editable(&rec)
            .and_then(|()| check_body(&ds, &rec, b))
            .is_ok()
    };
    let (last, copy) = match axum::body::to_bytes(body, cap).await {
        Ok(b) if b.is_empty() => (None, "none"),
        Ok(b) if sound(&b) => (Some(b), "kept"),
        _ => (None, "refused"),
    };
    let (c, cb, dirty) = match blk(move || {
        // a session of a co-editing room: the room decides who reports and which copy is final (PLAN 6.4)
        if let Some(o) = ds.coedit_close(&sid, last.as_ref().map(|b| (b.to_vec(), seq)), now(), true) {
            let cb = if o.deferred { Some("deferred") } else { o.callback.map(|c| c.as_str()) };
            return Ok::<_, SessErr>(Err(json!({"status": o.status, "callback": cb, "dirty": false})));
        }
        let c = ds.close_with(&sid, last.as_deref(), now())?;
        ds.audit(
            "close",
            json!({"session": sid_ref(&sid), "status": c.status, "user": rec.user_id, "final_copy": copy}),
        );
        // status 2 is queued and retried until the provider acknowledges it; 4 is one try
        let cb = ds.callback_closed(&sid);
        let dirty = ds.load_session(&sid).is_some_and(|r| r.dirty());
        Ok::<_, SessErr>(Ok((c, cb, dirty)))
    })
    .await??
    {
        Ok(x) => x,
        Err(v) => return json_ok(v),
    };
    json_ok(json!({"status": c.status, "callback": cb.map(|c| c.as_str()), "dirty": dirty}))
}

/// The `t=` token of a link's query.
fn query_token(req: &Request) -> Option<String> {
    req.uri()
        .query()
        .and_then(|q| q.split('&').find_map(|p| p.strip_prefix("t=")))
        .filter(|t| t.len() <= 8192)
        .map(str::to_string)
}

/// `GET /ds/files/{sid}/{ver}?t=<file token>`: the bytes of one version, for the token bound to exactly that sid, ver and digest.
async fn file(State(ds): Ds, cl: Cl, Path((sid, ver)): Path<(String, u64)>, req: Request) -> Res {
    let cl = client(cl);
    let no = |why: &str| denied(&ds, "file", &cl, why, unauthorized());
    let t = query_token(&req).ok_or_else(|| no("no file token"))?;
    let c = ds
        .file_claims(&t, now())
        .ok_or_else(|| no("bad file token"))?;
    // the provider's working copy is never stamped (owner, 2026-10-26): stamps would pile up as it is saved and reopened; only copies
    // that leave the system (a history download) are
    let b = blk(move || {
        let rec = ds.load_session(&sid)?;
        let v = rec.versions.iter().find(|v| v.n == ver)?;
        if c.sid != sid || c.ver != ver || !ct_eq(c.sha256.as_bytes(), v.sha256.as_bytes()) {
            return None;
        }
        ds.read_version(&sid, ver)
    })
    .await?
    .ok_or_else(not_found)?;
    Ok(([(header::CONTENT_TYPE, "application/octet-stream")], b).into_response())
}

/// The formats the editors hand over as a file (Docs' Save As and exports, the session types for history copies; Sheets, Slides and PDF
/// download their other exports in the browser). The bytes are the client's, served from this origin to whoever holds the link: no
/// program, script or macro type a double click would run (gate review D2), and the body must be of the type (`ooxml::check_export`).
/// `html` stays: Docs exports it, and the link is always an attachment.
const EXPORT_EXTS: &[&str] = &[
    "pdf", "png", "docx", "dotx", "odt", "rtf", "txt", "html", "md", "xml", "xlsx", "pptx",
];

/// A direction override or an invisible character: `x\u{202E}fdp.exe` shows as `xexe.pdf`.
fn hidden(c: char) -> bool {
    matches!(c, '\u{61C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}')
}

/// The name an export downloads as: at most 255 characters, no control, direction or invisible characters or path separators, not
/// starting with a dot, and an extension of `EXPORT_EXTS` (the export's type, lower-cased).
fn export_name(n: &str) -> Option<(String, String)> {
    let ext = n.rsplit_once('.')?.1.to_ascii_lowercase();
    let ok = n.chars().count() <= 255
        && !n.starts_with('.')
        && !n
            .chars()
            .any(|c| c.is_control() || hidden(c) || c == '/' || c == '\\')
        && EXPORT_EXTS.contains(&ext.as_str());
    ok.then(|| (n.to_string(), ext))
}

/// The media type of an export: the editors' document and picture formats by name, anything else as plain bytes (never rendered: the
/// link is always an attachment).
fn export_type(ext: &str) -> &'static str {
    match ext {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

fn safe(c: char) -> bool {
    c.is_ascii_alphanumeric() || "._-".contains(c)
}

/// The name percent-encoded (UTF-8), for a URL path segment and RFC 8187.
fn pct(name: &str) -> String {
    name.bytes()
        .map(|b| {
            if safe(b as char) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// `Content-Disposition: attachment` with an ASCII stand-in name and the real one as RFC 8187 UTF-8.
fn disposition(name: &str) -> String {
    let ascii: String = name
        .chars()
        .map(|c| if safe(c) { c } else { '_' })
        .collect();
    format!(
        "attachment; filename=\"{ascii}\"; filename*=UTF-8''{}",
        pct(name)
    )
}

/// `POST /ds/session/{sid}/export/{name}`: a file the user exported from the editor (PDF, picture, another format) or a history copy,
/// handed to the host page as a link instead of a `blob:` download, which a mobile WebView drops. Needs `permissions.download` (and,
/// with xdfu on, a document without the grif). Answers `{url, fileType}`: the link (a path on this server) works 10 minutes, for the
/// session's newest export only.
async fn export(
    State(ds): Ds,
    cl: Cl,
    Path((sid, name)): Path<(String, String)>,
    h: HeaderMap,
    body: Body,
) -> Res {
    let cl = client(cl);
    let rec = authorize(&ds, &h, &sid, false, "export", &cl)?;
    crate::history::need(&ds, &rec, "export", "download", rec.perms.download)?;
    let (name, ext) = export_name(&name).ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_name",
            "the file name is not allowed",
        )
    })?;
    let body = read_body(&ds, body).await?;
    if body.len() as u64 > ds.max_document_mb << 20 {
        return Err(SessErr::TooLarge.into());
    }
    if !crate::ooxml::check_export(&body, &ext, ds.max_document_mb << 20) {
        return Err(SessErr::BadDocument(format!("the body is not a .{ext} file")).into());
    }
    let (d, n, e) = (ds.clone(), name.clone(), ext.clone());
    let sha = blk(move || {
        crate::history::need(&d, &rec, "export", "xdfu", d.export_allowed(&rec, &body, &e))?;
        let sha = d.put_export(&sid, &body)?;
        d.audit(
            "export",
            json!({"session": sid_ref(&sid), "user": rec.user_id, "client": cl.ip, "file": n, "size": body.len(), "sha256": sha}),
        );
        Ok::<_, ApiError>((sid, sha))
    })
    .await??;
    let t = ds.mint_export_token(&sha.0, &sha.1, &name, now());
    // the name ends the path too: a WebView app names the file from the URL when it cannot parse the header (Android's URLUtil)
    json_ok(json!({"url": format!("/ds/exports/{}/{}?t={t}", sha.0, pct(&name)), "fileType": ext}))
}

/// `GET /ds/exports/{sid}/{name}?t=<export token>`: the session's newest export, as an attachment under its name. The path's name must
/// be the token's (gate review D1: an app that names the download from the URL would otherwise save `update.apk`). No session token: the link
/// is what the host page opens or its app or back end downloads, so it carries its own, purpose-bound and short-lived token. A script of
/// another origin cannot read it (the public listener refuses cross-origin requests); a navigation, an app or a server can.
async fn exported(
    State(ds): Ds,
    cl: Cl,
    Path((sid, path_name)): Path<(String, String)>,
    req: Request,
) -> Res {
    let cl = client(cl);
    let no = |why: &str| denied(&ds, "export.get", &cl, why, unauthorized());
    let t = query_token(&req).ok_or_else(|| no("no export token"))?;
    let (tsid, sha, name) = ds
        .export_claims(&t, now())
        .ok_or_else(|| no("bad export token"))?;
    if tsid != sid || path_name != name {
        return Err(not_found());
    }
    let b = blk(move || ds.read_export(&sid, &sha))
        .await?
        .ok_or_else(not_found)?;
    let ext = export_name(&name).map(|n| n.1).unwrap_or_default();
    Ok((
        [
            (header::CONTENT_TYPE, export_type(&ext).to_string()),
            (header::CONTENT_DISPOSITION, disposition(&name)),
        ],
        b,
    )
        .into_response())
}

impl Docserver {
    /// The session routes: they take their state from `self`, so they merge into any router.
    pub(crate) fn session_routes<S: Clone + Send + Sync + 'static>(self: &Arc<Self>) -> Router<S> {
        Router::new()
            .route(
                "/ds/session",
                post(create).layer(DefaultBodyLimit::max(128 << 10)),
            )
            .route("/ds/session/{sid}/renew", post(renew))
            .route("/ds/session/{sid}/document", get(document))
            .route("/ds/session/{sid}/save", post(save))
            .route("/ds/session/{sid}/autosave", post(autosave))
            .route("/ds/session/{sid}/snapshot", post(snapshot))
            .route("/ds/session/{sid}/dirty", post(dirty))
            .route("/ds/session/{sid}/ping", post(ping))
            .route("/ds/session/{sid}/close", post(close))
            .route("/ds/session/{sid}/live", get(crate::coedit::live::ws_route))
            .route(
                "/ds/session/{sid}/steps",
                post(crate::coedit::live::poll_post).get(crate::coedit::live::poll_get),
            )
            .route("/ds/session/{sid}/export/{name}", post(export))
            .route("/ds/exports/{sid}/{name}", get(exported))
            .with_state(self.clone())
    }

    pub(crate) fn file_route(self: &Arc<Self>) -> Router {
        Router::new()
            .route("/ds/files/{sid}/{ver}", get(file))
            .with_state(self.clone())
    }
}
