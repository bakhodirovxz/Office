//! The live channel (PLAN phase 9, 6.2): `GET /ds/session/{sid}/live` (WebSocket) and, for a proxy that does not pass `Upgrade`, the same
//! messages over `POST` and `GET /ds/session/{sid}/steps?since=N` (long poll).
//!
//! The WebSocket's first message is `{"t":"hello","token":<session token>,"seq":N}`: the token is never in the URL (logs). After it the
//! client sends `steps {base, cseq, steps}`, `presence {data}`, `renew {token}`, `bye`; the server sends `welcome`, `joined`, `left`,
//! `remote`, `ack`, `reject`, `refused`, `presence`, `keeper`, `snapshot`, `replaced`, `closed`, `expired`, `error` (see
//! `docs/phase9/server-protocol.md`). The long-poll client authenticates every request with the bearer token instead.
use super::room::{Outbox, Refuse, Room, now_ms};
use crate::Docserver;
use crate::api::{Cl, authorize, authorize_token, blk, client};
use crate::tokens::SESSION_TTL_S;
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use convert_api::jwt::now;
use convert_api::routes::{ApiError, Client};
use serde::Deserialize;
use serde_json::{json, value::RawValue};
use std::sync::Arc;
use std::time::Duration;

type Ds = State<Arc<Docserver>>;

#[derive(Deserialize)]
struct In {
    t: String,
    token: Option<String>,
    seq: Option<u64>,
    base: Option<u64>,
    cseq: Option<u64>,
    steps: Option<Box<RawValue>>,
    data: Option<Box<RawValue>>,
}

fn off() -> Response {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "co-editing is off").into_response()
}

/// One message of a connected member. Err names why the connection must end.
fn on_message(
    ds: &Docserver,
    room: &Room,
    sid: &str,
    exp: &mut u64,
    text: &str,
) -> Result<(), &'static str> {
    if text.len() > ds.coedit.cfg.limits.max_step_bytes + 4096 {
        return Err("too_large");
    }
    let m: In = serde_json::from_str(text).map_err(|_| "bad_message")?;
    match m.t.as_str() {
        "steps" => {
            let (Some(base), Some(cseq), Some(steps)) = (m.base, m.cseq, m.steps) else {
                return Err("bad_message");
            };
            match room.submit(sid, base, cseq, steps, now_ms()) {
                Ok(()) => {}
                Err(Refuse::Reason(r)) => room.refuse(sid, r, Some(cseq)),
                Err(Refuse::Stale(_)) => {}
            }
            Ok(())
        }
        "presence" => {
            room.presence(sid, m.data.ok_or("bad_message")?, now_ms());
            Ok(())
        }
        "renew" => {
            let c = ds
                .session_claims(m.token.as_deref().unwrap_or(""), now())
                .ok_or("unauthorized")?;
            if c.sid != sid {
                return Err("unauthorized");
            }
            *exp = (now() + SESSION_TTL_S).min(ds.load_session(sid).map_or(0, |r| r.expires));
            room.renew(sid, *exp);
            Ok(())
        }
        "bye" => Err("bye"),
        _ => Err("bad_message"),
    }
}

fn bad(ds: &Docserver, sid: &str, why: &str) {
    if why != "bye" {
        ds.audit_once(
            &format!("coedit.bad.{sid}"),
            "coedit.refused",
            json!({"session": crate::audit::sid_ref(sid), "reason": why}),
        );
    }
}

pub(crate) async fn ws_route(
    State(ds): Ds,
    cl: Cl,
    Path(sid): Path<String>,
    up: WebSocketUpgrade,
) -> Response {
    if !ds.coedit.cfg.on {
        return off();
    }
    let max = ds.coedit.cfg.limits.max_step_bytes + 4096;
    up.max_message_size(max)
        .max_frame_size(max)
        .on_upgrade(move |s| ws_conn(ds, client(cl), sid, s))
}

async fn say(sock: &mut WebSocket, t: &str, reason: &str) {
    let _ = sock
        .send(Message::Text(
            json!({"t": t, "reason": reason}).to_string().into(),
        ))
        .await;
}

async fn ws_conn(ds: Arc<Docserver>, cl: Client, sid: String, mut sock: WebSocket) {
    let first = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match sock.recv().await {
                Some(Ok(Message::Text(t))) => return Some(t.as_str().to_string()),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                _ => return None,
            }
        }
    })
    .await;
    let Ok(Some(text)) = first else { return };
    let h = match serde_json::from_str::<In>(&text) {
        Ok(h) if h.t == "hello" => h,
        _ => return say(&mut sock, "error", "bad_message").await,
    };
    let (d, s, tok) = (ds.clone(), sid.clone(), h.token.unwrap_or_default());
    let rec = match blk(move || authorize_token(&d, &tok, &s, false, "live", &cl)).await {
        Ok(Ok(r)) => r,
        _ => return say(&mut sock, "refused", "unauthorized").await,
    };
    let out = Arc::new(Outbox::default());
    let mut exp = (now() + SESSION_TTL_S).min(rec.expires);
    let (d, r2, o2, seq, e2) = (
        ds.clone(),
        rec.clone(),
        out.clone(),
        h.seq.unwrap_or(0),
        exp,
    );
    let room = match blk(move || d.coedit_join(&r2, seq, o2, false, e2)).await {
        Ok(Ok((room, j))) => {
            // the host's answer is not waited for: the welcome is already queued
            let (d, r2) = (ds.clone(), rec.clone());
            tokio::spawn(blk(move || d.coedit_announce(&r2, &j)));
            room
        }
        Ok(Err(why)) => return say(&mut sock, "refused", why).await,
        Err(_) => return,
    };
    let mut cur = 0u64;
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    'conn: loop {
        let (msgs, next) = out.take(cur);
        cur = next;
        for m in msgs {
            if sock.send(Message::Text(m.into())).await.is_err() {
                break 'conn;
            }
        }
        if out.is_closed() {
            break;
        }
        tokio::select! {
            () = out.notify.notified() => {}
            m = sock.recv() => match m {
                Some(Ok(Message::Text(t))) => {
                    if let Err(why) = on_message(&ds, &room, &sid, &mut exp, t.as_str()) {
                        bad(&ds, &sid, why);
                        if why != "bye" {
                            say(&mut sock, "error", why).await;
                        }
                        break;
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                _ => {}
            },
            _ = tick.tick() => {
                if now() > exp {
                    say(&mut sock, "expired", "token").await;
                    break;
                }
            }
        }
    }
    let _ = sock.send(Message::Close(None)).await;
    let d = ds.clone();
    let _ = blk(move || d.coedit_left(&rec, &room, now())).await;
}

fn refused(why: &str) -> Response {
    (
        StatusCode::CONFLICT,
        axum::Json(json!({"ok": false, "reason": why})),
    )
        .into_response()
}

/// `POST /ds/session/{sid}/steps`: one client message (a `hello` joins). The answers come back through `GET .../steps`.
pub(crate) async fn poll_post(
    State(ds): Ds,
    cl: Cl,
    Path(sid): Path<String>,
    h: HeaderMap,
    body: Bytes,
) -> Response {
    if !ds.coedit.cfg.on {
        return off();
    }
    let rec = match authorize(&ds, &h, &sid, false, "live", &client(cl)) {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };
    let Some(text) = std::str::from_utf8(&body)
        .ok()
        .filter(|t| t.len() <= ds.coedit.cfg.limits.max_step_bytes + 4096)
    else {
        return ApiError::new(StatusCode::BAD_REQUEST, "bad_request", "not a message")
            .into_response();
    };
    let Ok(m) = serde_json::from_str::<In>(text) else {
        return ApiError::new(StatusCode::BAD_REQUEST, "bad_request", "not a message")
            .into_response();
    };
    if m.t == "hello" {
        let exp = (now() + SESSION_TTL_S).min(rec.expires);
        let (d, r2, seq) = (ds.clone(), rec.clone(), m.seq.unwrap_or(0));
        return match blk(move || d.coedit_join(&r2, seq, Arc::new(Outbox::default()), true, exp))
            .await
        {
            Ok(Ok((_, j))) => {
                let (d, r2, edit, slot) = (ds.clone(), rec.clone(), j.edit, j.slot);
                tokio::spawn(blk(move || d.coedit_announce(&r2, &j)));
                axum::Json(json!({"ok": true, "client": slot, "edit": edit})).into_response()
            }
            Ok(Err(why)) => refused(why),
            Err(e) => e.into_response(),
        };
    }
    let Some(room) = rec
        .room
        .as_deref()
        .and_then(|id| ds.coedit_find(id))
        .filter(|r| r.is_member(&sid))
    else {
        return refused("not_joined");
    };
    room.touch(&sid, now());
    let mut exp = now() + SESSION_TTL_S;
    match on_message(&ds, &room, &sid, &mut exp, text) {
        Ok(()) => axum::Json(json!({"ok": true})).into_response(),
        Err("bye") => {
            let (d, rec) = (ds.clone(), rec);
            let _ = blk(move || d.coedit_left(&rec, &room, now())).await;
            axum::Json(json!({"ok": true})).into_response()
        }
        Err(why) => {
            bad(&ds, &sid, why);
            refused(why)
        }
    }
}

/// `GET /ds/session/{sid}/steps?since=N`: the messages after cursor `N` (0 at first), held up to `poll_s` seconds when there are none.
pub(crate) async fn poll_get(
    State(ds): Ds,
    cl: Cl,
    Path(sid): Path<String>,
    h: HeaderMap,
    req: Request,
) -> Response {
    if !ds.coedit.cfg.on {
        return off();
    }
    let rec = match authorize(&ds, &h, &sid, false, "live", &client(cl)) {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };
    let since = req
        .uri()
        .query()
        .and_then(|q| q.split('&').find_map(|p| p.strip_prefix("since=")))
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    let Some((room, out)) = rec
        .room
        .as_deref()
        .and_then(|id| ds.coedit_find(id))
        .and_then(|r| r.touch(&sid, now()).map(|o| (r, o)))
    else {
        return refused("not_joined");
    };
    let (mut msgs, mut next) = out.take(since);
    // a stored wake-up permit may be stale: ask again until something is there or the time is up
    let end = tokio::time::Instant::now() + Duration::from_secs(ds.coedit.cfg.poll_s);
    while msgs.is_empty() && !out.is_closed() && tokio::time::Instant::now() < end {
        let _ = tokio::time::timeout_at(end, out.notify.notified()).await;
        (msgs, next) = out.take(since);
    }
    room.touch(&sid, now());
    // every message is a JSON object already: the array is built without parsing them again
    let body = format!(
        "{{\"msgs\":[{}],\"next\":{next},\"closed\":{}}}",
        msgs.join(","),
        out.is_closed()
    );
    (
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        body,
    )
        .into_response()
}
