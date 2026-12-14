//! p9-server <a|b> <base.json> <port>: one room over WebSocket (`/ws/<client id>`), plain ws:// on 127.0.0.1 (O11).
//! B: JSON text frames, the sequencer of `p9_core::collab`; A: binary frames, the y-sync relay of `p9_crdt`.
//! `GET /dump` writes nothing and answers the server's model as JSON (the room's state for the M1 comparison) and stats.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::response::IntoResponse;
use axum::routing::get;
use tokio::sync::mpsc;
use wordcraft_doc::Document;

enum Room {
    A(p9_crdt::Server),
    B(p9_core::collab::Server),
}

// shortcut: the yrs server type is not Send (its observers use Rc); one room behind a std Mutex on a current-thread
// runtime is enough for three clients on one PC.
struct App {
    base: Document,
    room: Room,
    peers: HashMap<u32, mpsc::UnboundedSender<Vec<u8>>>,
    bytes_in: u64,
    bytes_out: u64,
    msgs_in: u64,
}

// SAFETY: the runtime is current-thread, so the room (whose yrs observers hold `Rc`s) is only ever touched by that one
// thread; the bound is needed by axum's types, never used across threads.
unsafe impl Send for App {}

type Shared = Arc<Mutex<App>>;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let cand = a.get(1).cloned().unwrap_or_else(|| "b".into());
    let base: Document = serde_json::from_slice(&std::fs::read(a.get(2).expect("base.json")).expect("read base")).expect("base json");
    let port: u16 = a.get(3).and_then(|x| x.parse().ok()).unwrap_or(8790);
    let room = if cand == "a" { Room::A(p9_crdt::Server::new(&base)) } else { Room::B(p9_core::collab::Server::default()) };
    let app: Shared = Arc::new(Mutex::new(App { base, room, peers: HashMap::new(), bytes_in: 0, bytes_out: 0, msgs_in: 0 }));
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async move {
        let r = Router::new().route("/ws/{id}", get(ws)).route("/dump", get(dump)).with_state(app);
        let l = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.expect("bind");
        println!("p9-server {cand} listening on ws://127.0.0.1:{port}/ws/<id>");
        axum::serve(l, r).await.unwrap();
    });
}

async fn ws(Path(id): Path<u32>, State(app): State<Shared>, up: WebSocketUpgrade) -> impl IntoResponse {
    up.on_upgrade(move |s| client(id, app, s))
}

async fn client(id: u32, app: Shared, mut sock: WebSocket) {
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    app.lock().unwrap().peers.insert(id, tx);
    let is_a = matches!(app.lock().unwrap().room, Room::A(_));
    loop {
        tokio::select! {
            m = sock.recv() => {
                let Some(Ok(m)) = m else { break };
                let bytes = match m {
                    Message::Text(t) => t.as_bytes().to_vec(),
                    Message::Binary(b) => b.to_vec(),
                    Message::Close(_) => break,
                    _ => continue,
                };
                let mut g = app.lock().unwrap();
                g.bytes_in += bytes.len() as u64;
                g.msgs_in += 1;
                let out: Vec<(Option<u32>, Option<u32>, Vec<u8>)> = match &mut g.room {
                    Room::B(s) => s.on_msg(id, &bytes).into_iter().map(|(d, m)| match d {
                        p9_core::collab::Dest::One(c) => (Some(c), None, m),
                        p9_core::collab::Dest::All => (None, None, m),
                        p9_core::collab::Dest::AllBut(c) => (None, Some(c), m),
                    }).collect(),
                    Room::A(s) => s.on_msg(id, &bytes).into_iter().map(|(d, m)| match d {
                        p9_crdt::Dest::One(c) => (Some(c), None, m),
                        p9_crdt::Dest::AllBut(c) => (None, Some(c), m),
                    }).collect(),
                };
                let mut sent = 0u64;
                for (one, but, m) in out {
                    for (pid, tx) in g.peers.iter() {
                        let to = match (one, but) { (Some(c), _) => *pid == c, (None, Some(b)) => *pid != b, (None, None) => true };
                        if to {
                            sent += m.len() as u64;
                            let _ = tx.send(m.clone());
                        }
                    }
                }
                g.bytes_out += sent;
            }
            out = rx.recv() => {
                let Some(m) = out else { break };
                let msg = if is_a { Message::Binary(m.into()) } else { Message::Text(String::from_utf8(m).unwrap_or_default().into()) };
                if sock.send(msg).await.is_err() { break; }
            }
        }
    }
    app.lock().unwrap().peers.remove(&id);
}

async fn dump(State(app): State<Shared>) -> impl IntoResponse {
    let g = app.lock().unwrap();
    let (doc, extra) = match &g.room {
        Room::B(s) => {
            let log_bytes: usize = s.log.iter().map(|(_, gr)| serde_json::to_vec(gr).map(|v| v.len()).unwrap_or(0)).sum();
            (s.replay(&g.base), serde_json::json!({"groups": s.log.len(), "log_json_bytes": log_bytes, "accepted": s.accepted, "rejected": s.rejected}))
        }
        Room::A(s) => {
            let st = s.rep.diff_for(&[0]);
            (s.rep.to_doc(), serde_json::json!({"y_state_bytes": st.len()}))
        }
    };
    serde_json::json!({"doc": doc, "stats": extra, "bytes_in": g.bytes_in, "bytes_out": g.bytes_out, "msgs_in": g.msgs_in}).to_string()
}
