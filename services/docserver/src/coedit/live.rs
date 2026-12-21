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
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Extension, Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use convert_api::jwt::now;
use convert_api::routes::{ApiError, Client};
use convert_api::tls::ConnHold;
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
    /// the sender's previous group that must already be in the log (steps.md 3; absent = 0, none)
    #[serde(default)]
    prev: u64,
    steps: Option<Box<RawValue>>,
    data: Option<Box<RawValue>>,
}

fn off() -> Response {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "co-editing is off").into_response()
}

/// One message of a connected member. Err names why the connection must end.
fn on_message(
    ds: &Arc<Docserver>,
    room: &Arc<Room>,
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
            match room.submit_ordered(sid, base, cseq, m.prev, steps, now_ms()) {
                Ok(()) => {}
                Err(Refuse::Reason(r)) => {
                    // a step the session may not send, a forged author, or a payload no replica can read: the socket closes (PLAN
                    // 10.2), after the group's refusal went out; every such refusal is audited (the socket ends it, no rate limit)
                    if matches!(r, "forbidden" | "forged" | "bad_steps" | "passthrough") {
                        ds.audit(
                            "coedit.refused",
                            json!({"session": crate::audit::sid_ref(sid), "reason": r, "cseq": cseq, "close": true}),
                        );
                        room.refuse(sid, r, Some(cseq));
                        return Err(r);
                    }
                    ds.audit_once_bg(
                        &format!("coedit.refuse.{sid}.{r}"),
                        "coedit.refused",
                        json!({"session": crate::audit::sid_ref(sid), "reason": r}),
                    );
                    room.refuse(sid, r, Some(cseq));
                }
                Err(Refuse::Stale(_)) => {}
            }
            Ok(())
        }
        "presence" => {
            room.presence(sid, m.data.ok_or("bad_message")?, now_ms());
            Ok(())
        }
        "renew" => {
            // one renewal per half minute is plenty (a token lasts 15 min): the check is an HMAC and a disk read
            if *exp > now() + SESSION_TTL_S - 30 {
                return Ok(());
            }
            let c = ds
                .session_claims(m.token.as_deref().unwrap_or(""), now())
                .ok_or("unauthorized")?;
            if c.sid != sid {
                return Err("unauthorized");
            }
            // the socket lives as long as the token it was renewed with, not 15 min from now (WP12 security review S3)
            *exp = c.exp.min(ds.load_session(sid).map_or(0, |r| r.expires));
            room.renew(sid, *exp);
            Ok(())
        }
        "bye" => Err("bye"),
        _ => Err("bad_message"),
    }
}

fn bad(ds: &Arc<Docserver>, sid: &str, why: &str) {
    if why != "bye" {
        ds.audit_once_bg(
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
    h: HeaderMap,
    hold: Option<Extension<ConnHold>>,
    up: WebSocketUpgrade,
) -> Response {
    if !ds.coedit.cfg.on {
        return off();
    }
    // the wrapper page is ours: a socket opened from another origin is refused (PLAN 6.2; the listener's guard says the same)
    if let Some(o) = h.get(header::ORIGIN) {
        let host = h
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .map(str::to_ascii_lowercase);
        let same = o
            .to_str()
            .ok()
            .and_then(|o| o.split_once("://"))
            .is_some_and(|(_, a)| Some(a.to_ascii_lowercase()) == host);
        if !same {
            return ApiError::new(
                StatusCode::FORBIDDEN,
                "bad_origin",
                "cross-origin requests are not allowed",
            )
            .into_response();
        }
    }
    let max = ds.coedit.cfg.limits.max_step_bytes + 4096;
    let hold = hold.map(|e| e.0);
    up.max_message_size(max)
        .max_frame_size(max)
        .on_upgrade(move |s| ws_conn(ds, client(cl), sid, s, hold))
}

async fn say(sock: &mut WebSocket, t: &str, reason: &str) {
    let _ = sock
        .send(Message::Text(
            json!({"t": t, "reason": reason}).to_string().into(),
        ))
        .await;
}

async fn ws_conn(
    ds: Arc<Docserver>,
    cl: Client,
    sid: String,
    mut sock: WebSocket,
    _hold: Option<ConnHold>,
) {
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
    let authed = blk(move || {
        let r = authorize_token(&d, &tok, &s, false, "live", &cl)?;
        Ok::<_, ApiError>((r, d.session_claims(&tok, now()).map_or(0, |c| c.exp)))
    });
    let (rec, tok_exp) = match authed.await {
        Ok(Ok(r)) => r,
        _ => return say(&mut sock, "refused", "unauthorized").await,
    };
    let out = Arc::new(Outbox::default());
    // the socket ends when the hello's token does (a token 14 minutes old opened a 15-minute socket, WP12 security review S3)
    let mut exp = tok_exp.min(rec.expires);
    let (d, r2, o2, seq, e2) = (
        ds.clone(),
        rec.clone(),
        out.clone(),
        h.seq.unwrap_or(0),
        exp,
    );
    let room = match blk(move || d.coedit_join(&r2, seq, o2, false, e2)).await {
        Ok(Ok((room, j))) => {
            // the host's answer is not waited for: it goes through the callback queue
            ds.coedit_announce(&rec, &j);
            room
        }
        Ok(Err(why)) => return say(&mut sock, "refused", why).await,
        Err(_) => return,
    };
    let mut cur = 0u64;
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    // the live channel's traffic keeps the session from the idle close (owner W-O2), written at most once a minute
    let mut touched = now();
    let mut last_rx = tokio::time::Instant::now();
    // a send that does not finish (a dead mobile socket with a full buffer) ends the connection instead of blocking it
    let send = async |sock: &mut WebSocket, m: Message| {
        matches!(
            tokio::time::timeout(Duration::from_secs(15), sock.send(m)).await,
            Ok(Ok(()))
        )
    };
    'conn: loop {
        let (msgs, next) = out.take(cur);
        cur = next;
        for m in msgs {
            if !send(&mut sock, Message::Text(m.into())).await {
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
                    last_rx = tokio::time::Instant::now();
                    if now() >= touched + 60 {
                        touched = now();
                        let (d, s) = (ds.clone(), sid.clone());
                        // not awaited: the session file is written under the sessions' one lock with a disk sync, and a wave of
                        // them (every editor of a restart reconnects at once) held this loop, its acks and relays, for seconds (WP11 4.2)
                        drop(tokio::spawn(blk(move || d.touch(&s, convert_api::jwt::now()))));
                    }
                    if let Err(why) = on_message(&ds, &room, &sid, &mut exp, t.as_str()) {
                        // the refusal queued for this message goes out before the socket ends
                        let (msgs, _) = out.take(cur);
                        for m in msgs {
                            if !send(&mut sock, Message::Text(m.into())).await {
                                break;
                            }
                        }
                        if !matches!(why, "forbidden" | "forged" | "bad_steps" | "passthrough") {
                            bad(&ds, &sid, why);
                        }
                        if why != "bye" {
                            say(&mut sock, "error", why).await;
                        }
                        break;
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                _ => last_rx = tokio::time::Instant::now(),
            },
            _ = tick.tick() => {
                if now() > exp {
                    say(&mut sock, "expired", "token").await;
                    break;
                }
                // a socket that answers no ping for 45 s is gone (a phone that lost its network keeps the TCP connection for minutes)
                if last_rx.elapsed() > Duration::from_secs(45) || !send(&mut sock, Message::Ping(Vec::new().into())).await {
                    break;
                }
            }
        }
    }
    let _ = tokio::time::timeout(Duration::from_secs(2), sock.send(Message::Close(None))).await;
    // let the client read what was sent and answer the close: dropping a socket with unread data resets it, and the client then loses
    // the last messages (the `closed` of a finished room among them)
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        while sock.recv().await.is_some_and(|m| m.is_ok()) {}
    })
    .await;
    let d = ds.clone();
    let _ = blk(move || d.coedit_left_conn(&rec, &room, &out, now())).await;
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
    body: axum::body::Body,
) -> Response {
    if !ds.coedit.cfg.on {
        return off();
    }
    let rec = match authorize(&ds, &h, &sid, false, "live", &client(cl)) {
        Ok(r) => r,
        Err(e) => return e.into_response(),
    };
    // the body is read only now, up to the step cap (review A3: an anonymous body was buffered before the token check)
    let Ok(body) = axum::body::to_bytes(body, ds.coedit.cfg.limits.max_step_bytes + 4096 + 1).await
    else {
        return ApiError::from(crate::sessions::SessErr::TooLarge).into_response();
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
                ds.coedit_announce(&rec, &j);
                axum::Json(json!({"ok": true, "client": j.slot, "edit": j.send})).into_response()
            }
            Ok(Err(why)) => refused(why),
            Err(e) => e.into_response(),
        };
    }
    let Some(room) = found(&ds, &rec).await.filter(|r| r.is_member(&sid)) else {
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
            if matches!(why, "forbidden" | "forged" | "bad_steps" | "passthrough") {
                // audited where it was refused; the member leaves as a closed socket's would (its queue keeps the refusal for the poll)
                let (d, rec) = (ds.clone(), rec);
                let _ = blk(move || d.coedit_left(&rec, &room, now())).await;
            } else {
                bad(&ds, &sid, why);
            }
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
    let Some((room, out)) = found(&ds, &rec)
        .await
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
    if out.is_closed() {
        // cut off (it fell too far behind, or the room ended): it is not a member any more, and asking again does not make it one
        let (d, rec) = (ds.clone(), rec.clone());
        let _ = blk(move || d.coedit_left(&rec, &room, now())).await;
    } else {
        room.touch(&sid, now());
    }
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

/// The room of a session's record, found off the async workers (it may be read from disk).
async fn found(ds: &Arc<Docserver>, rec: &crate::sessions::SessionRecord) -> Option<Arc<Room>> {
    let (d, id) = (ds.clone(), rec.room.clone()?);
    blk(move || d.coedit_find(&id)).await.ok().flatten()
}
