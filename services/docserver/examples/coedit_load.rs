//! Phase 9 WP11: the capacity and soak load generator for the co-editing channel (docs/phase9/wp11.md). A dev tool, never shipped
//! (an example: built only on request, `cargo build --release -p docserver --example coedit_load`).
//!
//! `run` hosts the fake host in-process and starts the document server as a child process of this same binary (`serve`), so its
//! memory and CPU are the node's own and a restart is a real process kill. Simulated editors (edit sessions over the real WebSocket
//! path) send one-character-run `textIns` groups at a set rate and check, at the end, that every client saw the server's log exactly.
use docserver::Docserver;
use fake_hrm::{Config, FakeHrm, Kind};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::Message;

const SECRET: &str = "twenty-byte-secret!!";
const TEXT_LEN: usize = 10;
static EPOCH: OnceLock<Instant> = OnceLock::new();

fn us_now() -> u64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_micros() as u64
}

fn arg(a: &[String], k: &str, d: &str) -> String {
    a.iter()
        .position(|x| x == k)
        .and_then(|i| a.get(i + 1).cloned())
        .unwrap_or_else(|| d.into())
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let threads: usize = arg(&a, "--threads", "4").parse().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(threads)
        .enable_all()
        .build()
        .unwrap();
    match a.first().map(String::as_str) {
        Some("serve") => rt.block_on(serve(&a)),
        Some("run") => rt.block_on(run(&a)),
        _ => eprintln!(
            "usage: coedit_load serve --config F --internal PORT --public PORT [--threads N]\n       coedit_load run --dir D --cli docs-cli --rooms R --users U --rate S --secs T [--warm S] [--restart-every S] [--server-threads N] [--out F] [--report S] [--fsync-ms N] [--no-final] [--grace S] [--server-exe F]"
        ),
    }
}

// ---------------------------------------------------------------- the server child

async fn serve(a: &[String]) {
    let t: toml::Table = std::fs::read_to_string(arg(a, "--config", ""))
        .unwrap()
        .parse()
        .unwrap();
    let ds = Arc::new(Docserver::from_table(t, None).unwrap());
    ds.spawn_retry_loop();
    ds.spawn_sweep_loop();
    let bind = |p: String| async move {
        tokio::net::TcpListener::bind(format!("127.0.0.1:{p}"))
            .await
            .unwrap()
    };
    let internal = bind(arg(a, "--internal", "0")).await;
    let public = bind(arg(a, "--public", "0")).await;
    let app = ds
        .internal_router()
        .into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move {
        let _ = axum::serve(internal, app).await;
    });
    let app = ds
        .routes::<()>()
        .into_make_service_with_connect_info::<SocketAddr>();
    let _ = axum::serve(public, app).await;
}

// ---------------------------------------------------------------- metrics

#[derive(Default)]
struct Metrics {
    ack: Mutex<Vec<u32>>,
    /// acks that came while a restart or its aftermath held the clients back (kept apart from the steady figures)
    ack_restart: Mutex<Vec<u32>>,
    relay: Mutex<Vec<u32>>,
    sent: AtomicU64,
    acked: AtomicU64,
    rejects: AtomicU64,
    spanned: AtomicU64,
    reconnects: AtomicU64,
    gaps: AtomicU64,
    max_queue: AtomicU64,
    refused: Mutex<BTreeMap<String, u64>>,
}

impl Metrics {
    fn refuse(&self, r: &str) {
        *self.refused.lock().unwrap().entry(r.into()).or_default() += 1;
    }
}

struct Ctl {
    measuring: AtomicBool,
    stop_sending: AtomicBool,
    /// every client has sent and had answered all it will: they may now leave
    quit: AtomicBool,
    done: AtomicU64,
    /// µs on the `us_now` clock until which acks count as restart-affected
    hold_until: AtomicU64,
}

fn pct(v: &mut [u32], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_unstable();
    f64::from(v[(((v.len() - 1) as f64) * p).round() as usize]) / 1000.0
}

fn pcts(v: &mut [u32]) -> Value {
    json!({"n": v.len(), "p50_ms": pct(v, 0.5), "p95_ms": pct(v, 0.95), "p99_ms": pct(v, 0.99), "max_ms": pct(v, 1.0)})
}

/// working set and private bytes, cpu seconds, handles and threads of `pids` (PowerShell: no new dependency, Windows only).
fn proc_stats(pids: &[u32]) -> Vec<Option<[f64; 5]>> {
    pids.iter()
        .map(|p| {
            let q = format!(
                "$p=Get-Process -Id {p} -ErrorAction SilentlyContinue; if($p){{\"$($p.WorkingSet64) $($p.PrivateMemorySize64) $($p.TotalProcessorTime.TotalSeconds) $($p.HandleCount) $($p.Threads.Count)\"}}"
            );
            let o = Command::new("powershell")
                .args(["-NoProfile", "-Command", &q])
                .output()
                .ok()?;
            let s = String::from_utf8_lossy(&o.stdout).replace(',', ".");
            let v: Vec<f64> = s.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            (v.len() == 5).then(|| [v[0], v[1], v[2], v[3], v[4]])
        })
        .collect()
}

fn dir_bytes(d: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(d) else {
        return 0;
    };
    rd.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_bytes(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

// ---------------------------------------------------------------- the world

struct Env {
    ws: SocketAddr,
    secret: String,
    cfgs: Vec<Value>,
    agent: ureq::Agent,
}

struct Sess {
    sid: String,
    tok: String,
    doc_seq: u64,
}

fn http(
    env: &Env,
    method: &str,
    path: &str,
    tok: Option<&str>,
    body: Vec<u8>,
) -> Result<(Vec<u8>, u64), String> {
    let url = format!("http://{}{path}", env.ws);
    let mut req = ureq::http::Request::builder().method(method).uri(url);
    if let Some(t) = tok {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let r = env
        .agent
        .run(req.body(body).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let seq = r
        .headers()
        .get("x-coedit-seq")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let b = r.into_body().read_to_vec().map_err(|e| e.to_string())?;
    Ok((b, seq))
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f).await.unwrap()
}

async fn open_session(env: &Arc<Env>, room: usize, user: &str) -> Result<Sess, String> {
    let (e, user) = (env.clone(), user.to_string());
    blocking(move || {
        let mut c = e.cfgs[room].clone();
        c.as_object_mut().unwrap().remove("token");
        c["editorConfig"]["user"] = json!({"id": user, "name": format!("Name of {user}")});
        c["document"]["permissions"]["edit"] = json!(true);
        c["document"]["permissions"]["comment"] = json!(true);
        let token = convert_api::jwt::sign(e.secret.as_bytes(), &c);
        c["token"] = json!(token);
        let body = json!({"origin": "https://app.test", "config": c}).to_string();
        let (b, _) = http(&e, "POST", "/ds/session", None, body.into_bytes())?;
        let v: Value = serde_json::from_slice(&b).map_err(|e| e.to_string())?;
        let (sid, tok) = (
            v["sid"].as_str().ok_or("no sid")?.to_string(),
            v["token"].as_str().unwrap_or("").to_string(),
        );
        let (_, doc_seq) = http(
            &e,
            "GET",
            &format!("/ds/session/{sid}/document"),
            Some(&tok),
            vec![],
        )?;
        Ok(Sess { sid, tok, doc_seq })
    })
    .await
}

// ---------------------------------------------------------------- one simulated editor

#[derive(Default)]
struct Out {
    room: usize,
    me: u32,
    /// seq -> (client << 40 | cseq) as this client saw it (its own groups from the ack, the others from `remote` and `welcome`)
    seen: BTreeMap<u64, u64>,
    /// the groups this client made: cseq -> seq it was logged at
    mine: BTreeMap<u64, u64>,
    cseq: u64,
    /// the room's folder under `data/rooms` (the welcome names it)
    room_id: String,
    sid: String,
    tok: String,
}

fn payload(text: &str) -> Value {
    json!({"v": 1, "steps": [{"textIns": {"s": "body", "p": [0], "off": 0, "text": text, "runs": [{"len": text.len(), "props": {}}]}}]})
}

/// the send time (µs since the epoch, mod 1e10) inside the text of a group
fn text_us(rec: &Value) -> Option<u64> {
    rec["steps"]["steps"][0]["textIns"]["text"]
        .as_str()?
        .parse()
        .ok()
}

fn relay_us(sent: u64) -> u32 {
    let now = us_now() % 10_000_000_000;
    (now + 10_000_000_000 - sent) as u32 % 10_000_000
}

/// puts a group answered `reject` or `refused` back in the queue, in cseq order (it goes again with the next batch)
fn requeue(queue: &mut VecDeque<Group>, g: Group) {
    let i = queue
        .iter()
        .position(|q| q.cseq > g.cseq)
        .unwrap_or(queue.len());
    queue.insert(i, g);
}

/// Groups in one batch, as the editor's client (`docs_coedit::client::MAX_BATCH`).
const MAX_BATCH: usize = 16;

/// the group `cseq` that was answered: out of the batch in flight, or out of the queue when a reject already took it back
fn take_group(inflight: &mut Vec<Group>, queue: &mut VecDeque<Group>, cseq: u64) -> Option<Group> {
    if let Some(i) = inflight.iter().position(|g| g.cseq == cseq) {
        return Some(inflight.remove(i));
    }
    let i = queue.iter().position(|g| g.cseq == cseq)?;
    queue.remove(i)
}

struct Group {
    due: Instant,
    cseq: u64,
    text: String,
    spanned: bool,
}

#[allow(clippy::too_many_lines)]
async fn client(
    env: Arc<Env>,
    ctl: Arc<Ctl>,
    m: Arc<Metrics>,
    room: usize,
    idx: usize,
    rate: f64,
) -> Out {
    let user = format!("u{room}x{idx}");
    let mut o = Out {
        room,
        ..Out::default()
    };
    let mut sess: Option<Sess> = None;
    let mut known = 0u64;
    let (period, start) = (
        if rate > 0.0 {
            Duration::from_secs_f64(1.0 / rate)
        } else {
            Duration::from_secs(3600)
        },
        Instant::now(),
    );
    let mut k = 0u64;
    let mut next_due = start + period.mul_f64(((room * 7 + idx * 13) % 100) as f64 / 100.0 + 0.01);
    let mut queue: VecDeque<Group> = VecDeque::new();
    let mut inflight: Vec<Group> = Vec::new();
    let mut fails = 0u32;
    let (mut flagged, m_done) = (false, ctl.clone());
    let mut last_ping = Instant::now();
    let mut last_renew = Instant::now();
    'outer: loop {
        if ctl.quit.load(Relaxed) {
            break;
        }
        if let Some(s) = &sess {
            (o.sid, o.tok) = (s.sid.clone(), s.tok.clone());
        }
        // (re)connect
        if sess.is_none() || fails > 60 {
            match open_session(&env, room, &user).await {
                Ok(s) => {
                    known = known.max(s.doc_seq);
                    sess = Some(s);
                    fails = 0;
                }
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    continue;
                }
            }
        }
        let s = sess.as_ref().unwrap();
        let url = format!("ws://{}/ds/session/{}/live", env.ws, s.sid);
        let Ok((mut ws, _)) = tokio_tungstenite::connect_async(url).await else {
            fails += 1;
            tokio::time::sleep(Duration::from_millis(300)).await;
            continue;
        };
        let _ = ws
            .send(Message::Text(
                json!({"t": "hello", "token": s.tok, "seq": known})
                    .to_string()
                    .into(),
            ))
            .await;
        // the welcome, or why not
        let welcome = loop {
            match tokio::time::timeout(Duration::from_secs(20), ws.next()).await {
                Ok(Some(Ok(Message::Text(t)))) => {
                    let v: Value = serde_json::from_str(t.as_str()).unwrap();
                    match v["t"].as_str() {
                        Some("welcome") => break Some(v),
                        Some("refused" | "error") => {
                            m.refuse(&format!("join:{}", v["reason"].as_str().unwrap_or("?")));
                            break None;
                        }
                        _ => {}
                    }
                }
                Ok(Some(Ok(_))) => {}
                _ => break None,
            }
        };
        let Some(w) = welcome else {
            fails += 1;
            // a stale or unknown session: renew its token over http; a refused join is retried
            let (e, sid, tok) = (env.clone(), s.sid.clone(), s.tok.clone());
            if let Ok(Ok((b, _))) = tokio::task::spawn_blocking(move || {
                http(
                    &e,
                    "POST",
                    &format!("/ds/session/{sid}/renew"),
                    Some(&tok),
                    vec![],
                )
            })
            .await
                && let Ok(v) = serde_json::from_slice::<Value>(&b)
                && let Some(t) = v["token"].as_str()
            {
                sess.as_mut().unwrap().tok = t.to_string();
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            continue;
        };
        m.reconnects.fetch_add(1, Relaxed);
        fails = 0;
        o.me = w["client"].as_u64().unwrap() as u32;
        o.room_id = w["room"].as_str().unwrap_or("").to_string();
        let last = w["last"].as_u64().unwrap_or(0);
        let mut head = w["head"].as_u64().unwrap_or(0);
        for r in w["records"].as_array().into_iter().flatten() {
            let (seq, cl, cs) = (
                r["seq"].as_u64().unwrap(),
                r["client"].as_u64().unwrap(),
                r["cseq"].as_u64().unwrap(),
            );
            o.seen.insert(seq, cl << 40 | cs);
            known = known.max(seq);
            head = head.max(seq);
            if cl as u32 == o.me {
                o.mine.insert(cs, seq);
            }
        }
        o.cseq = o.cseq.max(last);
        // the group that was in flight when the socket died: taken, or to be sent again
        for g in std::mem::take(&mut inflight).into_iter().rev() {
            if o.mine.contains_key(&g.cseq) {
                m.acked.fetch_add(1, Relaxed);
                m.spanned.fetch_add(1, Relaxed);
            } else {
                queue.push_front(Group { spanned: true, ..g });
            }
        }
        let mut base = known;
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        // as the editor's client (`docs_coedit::client`): after a reject nothing goes before the head it named; after `rate`/`quota`
        // nothing for a second (`RETRY_MS`)
        let (mut wait_head, mut hold) = (0u64, Instant::now());
        loop {
            // send the next batch when none is in flight
            // (as the editor does: what it has queued goes out as one batch on one base, and the next batch waits for the answers)
            if inflight.is_empty()
                && !queue.is_empty()
                && base >= wait_head
                && Instant::now() >= hold
            {
                let mut dead = false;
                let n = queue.len().min(MAX_BATCH);
                for mut g in queue.drain(..n) {
                    if g.text.is_empty() {
                        g.text = format!("{:0width$}", us_now() % 10_000_000_000, width = TEXT_LEN);
                    }
                    let msg = json!({"t": "steps", "base": base, "cseq": g.cseq, "prev": g.cseq - 1, "steps": payload(&g.text)});
                    dead |= ws
                        .send(Message::Text(msg.to_string().into()))
                        .await
                        .is_err();
                    m.sent.fetch_add(1, Relaxed);
                    inflight.push(g);
                }
                if dead {
                    break;
                }
            }
            let sending = !ctl.stop_sending.load(Relaxed) && rate > 0.0;
            if ctl.stop_sending.load(Relaxed) && queue.is_empty() && inflight.is_empty() && !flagged
            {
                flagged = true;
                m_done.done.fetch_add(1, Relaxed);
            }
            if ctl.quit.load(Relaxed) {
                let s = sess.as_ref().unwrap();
                (o.sid, o.tok) = (s.sid.clone(), s.tok.clone());
                let _ = ws
                    .send(Message::Text(json!({"t": "bye"}).to_string().into()))
                    .await;
                break 'outer;
            }
            let due_in = if sending {
                next_due.saturating_duration_since(Instant::now())
            } else {
                Duration::from_secs(3600)
            };
            let held = hold > Instant::now();
            tokio::select! {
                () = tokio::time::sleep_until(hold.into()), if held => {}
                () = tokio::time::sleep(due_in), if sending => {
                    o.cseq += 1;
                    queue.push_back(Group { due: next_due, cseq: o.cseq, text: String::new(), spanned: false });
                    m.max_queue.fetch_max(queue.len() as u64, Relaxed);
                    k += 1;
                    next_due = start + period.mul_f64(k as f64) + period.mul_f64(0.37);
                }
                _ = tick.tick() => {
                    let s = sess.as_ref().unwrap();
                    if last_ping.elapsed() > Duration::from_secs(30) {
                        last_ping = Instant::now();
                        let (e, sid, tok) = (env.clone(), s.sid.clone(), s.tok.clone());
                        tokio::task::spawn_blocking(move || { let _ = http(&e, "POST", &format!("/ds/session/{sid}/ping"), Some(&tok), vec![]); });
                    }
                    if last_renew.elapsed() > Duration::from_secs(300) {
                        last_renew = Instant::now();
                        let (e, sid, tok) = (env.clone(), s.sid.clone(), s.tok.clone());
                        if let Ok(Ok((b, _))) = tokio::task::spawn_blocking(move || http(&e, "POST", &format!("/ds/session/{sid}/renew"), Some(&tok), vec![])).await
                            && let Ok(v) = serde_json::from_slice::<Value>(&b)
                            && let Some(t) = v["token"].as_str()
                        {
                            sess.as_mut().unwrap().tok = t.to_string();
                            let _ = ws.send(Message::Text(json!({"t": "renew", "token": t}).to_string().into())).await;
                        }
                    }
                }
                msg = ws.next() => {
                    let Some(Ok(Message::Text(t))) = msg else {
                        if matches!(msg, Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Binary(_) | Message::Frame(_)))) { continue; }
                        break;
                    };
                    let v: Value = serde_json::from_str(t.as_str()).unwrap();
                    match v["t"].as_str().unwrap_or("") {
                        "remote" => for r in v["records"].as_array().into_iter().flatten() {
                            let (seq, cl, cs) = (r["seq"].as_u64().unwrap(), r["client"].as_u64().unwrap(), r["cseq"].as_u64().unwrap());
                            if seq != head + 1 && ctl.measuring.load(Relaxed) { m.gaps.fetch_add(1, Relaxed); }
                            if let Some(prev) = o.seen.insert(seq, cl << 40 | cs) && prev != cl << 40 | cs { m.gaps.fetch_add(1, Relaxed); }
                            head = head.max(seq);
                            known = known.max(seq);
                            base = base.max(seq);
                            if ctl.measuring.load(Relaxed) && let Some(us) = text_us(r) { m.relay.lock().unwrap().push(relay_us(us)); }
                        },
                        "ack" => if let Some(g) = take_group(&mut inflight, &mut queue, v["cseq"].as_u64().unwrap_or(0)) {
                            let seq = v["seq"].as_u64().unwrap();
                            o.seen.insert(seq, u64::from(o.me) << 40 | g.cseq);
                            o.mine.insert(g.cseq, seq);
                            head = head.max(seq);
                            known = known.max(seq);
                            base = base.max(seq);
                            m.acked.fetch_add(1, Relaxed);
                            if g.spanned { m.spanned.fetch_add(1, Relaxed); }
                            else if ctl.measuring.load(Relaxed) {
                                let us = g.due.elapsed().as_micros().min(u128::from(u32::MAX)) as u32;
                                if us_now() < ctl.hold_until.load(Relaxed) { m.ack_restart.lock().unwrap().push(us); } else { m.ack.lock().unwrap().push(us); }
                            }
                        },
                        "reject" => {
                            m.rejects.fetch_add(1, Relaxed);
                            // the records up to `head` reached us before this message (server-protocol.md): the group goes again once
                            // the whole batch is answered, on that head
                            let h = v["head"].as_u64().unwrap_or(base);
                            wait_head = wait_head.max(h);
                            if let Some(i) = inflight.iter().position(|g| Some(g.cseq) == v["cseq"].as_u64()) { requeue(&mut queue, inflight.remove(i)); }
                        }
                        "refused" => {
                            let r = v["reason"].as_str().unwrap_or("?").to_string();
                            m.refuse(&r);
                            if let Some(i) = inflight.iter().position(|g| Some(g.cseq) == v["cseq"].as_u64()) { requeue(&mut queue, inflight.remove(i)); }
                            if r == "rate" || r == "quota" { hold = Instant::now() + Duration::from_secs(1); }
                        }
                        "error" | "replaced" | "closed" => { m.refuse(&format!("live:{}", v["t"].as_str().unwrap())); break; }
                        _ => {}
                    }
                }
            }
        }
        fails += 1;
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    o
}

// ---------------------------------------------------------------- the run

fn spawn_server(
    exe: &Path,
    cfg: &Path,
    internal: u16,
    public: u16,
    threads: usize,
    log: &Path,
) -> Child {
    let f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .unwrap();
    Command::new(exe)
        .args(["serve", "--config"])
        .arg(cfg)
        .args([
            "--internal",
            &internal.to_string(),
            "--public",
            &public.to_string(),
            "--threads",
            &threads.to_string(),
        ])
        .stdout(Stdio::null())
        .stderr(f)
        .spawn()
        .unwrap()
}

async fn wait_ready(port: u16) -> Duration {
    let t = Instant::now();
    while tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .is_err()
    {
        assert!(
            t.elapsed() < Duration::from_secs(60),
            "the server did not start (see server.log)"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    t.elapsed()
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// The server's own log of a room: archive then live log (frames: u32 LE length, record JSON).
fn server_log(dir: &Path) -> BTreeMap<u64, u64> {
    let mut m = BTreeMap::new();
    for f in ["steps.archive", "steps.log"] {
        let Ok(b) = std::fs::read(dir.join(f)) else {
            continue;
        };
        let mut i = 0;
        while i + 4 <= b.len() {
            let n = u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as usize;
            let Some(fr) = b.get(i + 4..i + 4 + n) else {
                break;
            };
            if let Ok(r) = serde_json::from_slice::<Value>(fr) {
                m.insert(
                    r["seq"].as_u64().unwrap(),
                    r["client"].as_u64().unwrap() << 40 | r["cseq"].as_u64().unwrap(),
                );
            }
            i += 4 + n;
        }
    }
    m
}

fn doc_chars(docx: &[u8]) -> usize {
    use std::io::Read;
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(docx)).unwrap();
    let mut x = String::new();
    z.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut x)
        .unwrap();
    let (mut n, mut rest) = (0, x.as_str());
    while let Some(i) = rest.find("<w:t") {
        rest = &rest[i + 4..];
        if !rest.starts_with(['>', ' ']) {
            continue;
        }
        let (Some(o), Some(c)) = (rest.find('>'), rest.find("</w:t>")) else {
            break;
        };
        n += rest[o + 1..c].chars().count();
    }
    n
}

#[allow(clippy::too_many_lines)]
async fn run(a: &[String]) {
    let n = |k: &str, d: &str| arg(a, k, d).parse::<u64>().unwrap();
    let (rooms, users, secs, warm) = (
        n("--rooms", "1") as usize,
        n("--users", "3") as usize,
        n("--secs", "60"),
        n("--warm", "10"),
    );
    let rate: f64 = arg(a, "--rate", "3").parse().unwrap();
    let (restart_every, sthreads, report) = (
        n("--restart-every", "0"),
        n("--server-threads", "4") as usize,
        n("--report", "10"),
    );
    let dir = PathBuf::from(arg(a, "--dir", "E:/office-target/p9-soak/run"));
    let cli = PathBuf::from(arg(a, "--cli", "docs-cli"));
    let out = arg(a, "--out", "");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data")).unwrap();
    let (internal, public) = (free_port(), free_port());
    let rewrite = format!("http://localhost:{internal}");
    let mut c = Config::generated(&rewrite);
    c.callback_allowed_hosts = vec!["localhost".into()];
    c.ds_secret = SECRET.into();
    let hrm = FakeHrm::start(c).await.unwrap();
    // one small valid .docx, made by the engine tool
    let (txt, docx) = (dir.join("seed.txt"), dir.join("seed.docx"));
    std::fs::write(&txt, "seed").unwrap();
    let st = Command::new(&cli)
        .args(["convert"])
        .arg(&txt)
        .arg(&docx)
        .status()
        .expect("docs-cli convert");
    assert!(st.success(), "docs-cli convert");
    let seed = std::fs::read(&docx).unwrap();
    for r in 0..rooms {
        hrm.add_file(
            Kind::File,
            100 + r as u64,
            &format!("r{r}.docx"),
            seed.clone(),
        );
    }
    let p = |f: &str| dir.join(f).to_string_lossy().replace('\\', "/");
    std::fs::write(dir.join("server.key"), [b's'; 40]).unwrap();
    std::fs::write(dir.join("prov.key"), SECRET).unwrap();
    let cfg_path = dir.join("server.toml");
    std::fs::write(
        &cfg_path,
        format!(
            r#"server_secret_file = "{}"
data_dir = "{}"
internal_listen = "127.0.0.1:{internal}"
internal_allow = ["localhost"]
internal_url = "{rewrite}"
rate_create_per_min = 100000
rate_auth_fail_per_min = 100000
coedit = true
coedit_grace_s = 2
coedit_max_users = {}
coedit_fsync_ms = {}
coedit_cli = "{}"
min_free_mb = 2048
[[providers]]
name = "docsapi"
issuer = "docsapi"
compat = "docsapi"
edit_types = ["docx"]
secret_file = "{}"
fetch_allow = [{{ url = "{b}", internal = true }}]
callback_allow = [{{ url = "{b}", internal = true }}]
frame_origins = ["https://app.test"]
"#,
            p("server.key"),
            p("data"),
            users.max(20),
            n("--fsync-ms", "10"),
            cli.to_string_lossy().replace('\\', "/"),
            p("prov.key"),
            b = hrm.base_url(),
        ),
    )
    .unwrap();
    // `--server-exe`: another build's server under this build's clients (to tell a server effect from a client one)
    let exe = a.iter().position(|x| x == "--server-exe").map_or_else(
        || std::env::current_exe().unwrap(),
        |i| PathBuf::from(&a[i + 1]),
    );
    let slog = dir.join("server.log");
    let mut child = spawn_server(&exe, &cfg_path, internal, public, sthreads, &slog);
    wait_ready(public).await;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .http_status_as_error(true)
        .build()
        .into();
    let mut cfgs = vec![];
    for r in 0..rooms {
        let (ag, url) = (
            agent.clone(),
            format!("{}/files/{}/editor-config", hrm.base_url(), 100 + r),
        );
        let v: Value = blocking(move || {
            serde_json::from_slice(
                &ag.get(&url)
                    .call()
                    .unwrap()
                    .body_mut()
                    .read_to_vec()
                    .unwrap(),
            )
            .unwrap()
        })
        .await;
        cfgs.push(v);
    }
    let env = Arc::new(Env {
        ws: format!("127.0.0.1:{public}").parse().unwrap(),
        secret: SECRET.into(),
        cfgs,
        agent,
    });
    let (m, ctl) = (
        Arc::new(Metrics::default()),
        Arc::new(Ctl {
            measuring: AtomicBool::new(false),
            stop_sending: AtomicBool::new(false),
            quit: AtomicBool::new(false),
            done: AtomicU64::new(0),
            hold_until: AtomicU64::new(0),
        }),
    );
    let t0 = Instant::now();
    let mut hs = vec![];
    for r in 0..rooms {
        for u in 0..users {
            hs.push(tokio::spawn(client(
                env.clone(),
                ctl.clone(),
                m.clone(),
                r,
                u,
                rate,
            )));
            // joins are spread so a ramp is not a thundering herd of 500 sessions at once
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }
    eprintln!(
        "joined {} clients in {:.1}s",
        rooms * users,
        t0.elapsed().as_secs_f64()
    );
    // measurement window: warm-up, then `secs`
    tokio::time::sleep(Duration::from_secs(warm)).await;
    ctl.measuring.store(true, Relaxed);
    let (mut all_ack, mut all_relay): (Vec<u32>, Vec<u32>) = (vec![], vec![]);
    let (mut series, mut restarts) = (vec![], vec![]);
    let me = std::process::id();
    let mut prev_cpu: Option<(f64, f64, Instant)> = None;
    let (mut last_restart, mut next_report) = (Instant::now(), Instant::now());
    let (mut peak_rss, mut peak_priv, mut max_log, mut base_rss) = (0.0f64, 0.0f64, 0u64, None);
    let (win, mut prev_acked) = (Instant::now(), m.acked.load(Relaxed));
    while win.elapsed() < Duration::from_secs(secs) {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if restart_every > 0 && last_restart.elapsed() > Duration::from_secs(restart_every) {
            let t = Instant::now();
            ctl.hold_until.store(us_now() + 40_000_000, Relaxed);
            child.kill().unwrap();
            let _ = child.wait();
            tokio::time::sleep(Duration::from_secs(2)).await;
            child = spawn_server(&exe, &cfg_path, internal, public, sthreads, &slog);
            let up = wait_ready(public).await;
            restarts.push(json!({"at_s": win.elapsed().as_secs(), "down_s": t.elapsed().as_secs_f64(), "ready_after_spawn_s": up.as_secs_f64()}));
            eprintln!(
                "restart #{} at {}s",
                restarts.len(),
                win.elapsed().as_secs()
            );
            last_restart = Instant::now();
        }
        if Instant::now() < next_report {
            continue;
        }
        next_report = Instant::now() + Duration::from_secs(report);
        let (ack, relay) = (
            std::mem::take(&mut *m.ack.lock().unwrap()),
            std::mem::take(&mut *m.relay.lock().unwrap()),
        );
        let (mut ia, mut ir) = (ack.clone(), relay.clone());
        all_ack.extend(ack);
        all_relay.extend(relay);
        let (ps, now) = (proc_stats(&[child.id(), me]), Instant::now());
        let (srv, ld) = (ps[0].unwrap_or([0.0; 5]), ps[1].unwrap_or([0.0; 5]));
        let cpu = prev_cpu.map(|(s, l, t)| {
            let dt = now.duration_since(t).as_secs_f64();
            ((srv[2] - s) / dt * 100.0, (ld[2] - l) / dt * 100.0)
        });
        prev_cpu = Some((srv[2], ld[2], now));
        let logb = dir_bytes(&dir.join("data"));
        base_rss.get_or_insert(srv[0]);
        peak_rss = peak_rss.max(srv[0]);
        peak_priv = peak_priv.max(srv[1]);
        max_log = max_log.max(logb);
        let acked = m.acked.load(Relaxed);
        let line = json!({"t_s": win.elapsed().as_secs(), "acks_per_s": (acked - prev_acked) as f64 / report as f64,
            "ack": pcts(&mut ia), "relay": pcts(&mut ir), "rejects": m.rejects.load(Relaxed), "reconnects": m.reconnects.load(Relaxed),
            "server_rss_mb": srv[0] / 1048576.0, "server_private_mb": srv[1] / 1048576.0, "server_cpu_pct": cpu.map(|c| c.0), "loader_cpu_pct": cpu.map(|c| c.1),
            "server_handles": srv[3], "server_threads": srv[4], "data_mb": logb as f64 / 1048576.0, "refused": *m.refused.lock().unwrap()});
        prev_acked = acked;
        eprintln!("{line}");
        series.push(line);
    }
    let measured_s = win.elapsed().as_secs_f64();
    // quiesce: no more groups, everything in flight answered
    ctl.stop_sending.store(true, Relaxed);
    let t = Instant::now();
    while ctl.done.load(Relaxed) < hs.len() as u64 && t.elapsed() < Duration::from_secs(120) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    tokio::time::sleep(Duration::from_secs(n("--grace", "3"))).await;
    ctl.quit.store(true, Relaxed);
    let mut outs = vec![];
    for h in hs {
        outs.push(
            tokio::time::timeout(Duration::from_secs(120), h)
                .await
                .ok()
                .and_then(Result::ok),
        );
    }
    let _ = std::mem::take(&mut *m.ack.lock().unwrap());
    // verify: every client saw the server's log
    let (mut problems, mut groups) = (vec![], 0usize);
    let mut rdirs: BTreeMap<usize, BTreeMap<u64, u64>> = BTreeMap::new();
    let mut cache: BTreeMap<String, BTreeMap<u64, u64>> = BTreeMap::new();
    let mut missing_clients = 0;
    for o in outs.iter().flatten() {
        if o.seen.is_empty() {
            continue;
        }
        let log = &*cache
            .entry(o.room_id.clone())
            .or_insert_with(|| server_log(&dir.join("data/rooms").join(&o.room_id)));
        rdirs.entry(o.room).or_insert_with(|| log.clone());
        let head = *log.keys().next_back().unwrap_or(&0);
        let (lo, hi) = (
            *o.seen.keys().next().unwrap(),
            *o.seen.keys().next_back().unwrap(),
        );
        if hi != head || o.seen.len() as u64 != hi - lo + 1 {
            let gone: Vec<String> = (lo..=head)
                .filter(|q| !o.seen.contains_key(q))
                .take(5)
                .map(|q| format!("{q}(client {})", log.get(&q).map_or(0, |v| v >> 40)))
                .collect();
            problems.push(format!(
                "room {} client {}: saw {} records in {lo}..={hi}, server head {head}, missing {gone:?}",
                o.room,
                o.me,
                o.seen.len(),
            ));
        }
        let own = log.values().filter(|v| (*v >> 40) as u32 == o.me).count();
        if own != o.mine.len() || o.mine.len() as u64 != o.cseq {
            problems.push(format!(
                "room {} client {}: made {} groups, confirmed {}, server holds {own}",
                o.room,
                o.me,
                o.cseq,
                o.mine.len()
            ));
        }
    }
    for o in &outs {
        if o.is_none() {
            missing_clients += 1;
        }
    }
    for l in rdirs.values() {
        groups += l.len();
    }
    // the editors leave as a killed page does (a close with no copy): the last one's close makes the server build the room's file
    let nofinal = a.iter().any(|x| x == "--no-final");
    for o in outs.iter().flatten().filter(|_| !nofinal) {
        let (e, sid, tok) = (env.clone(), o.sid.clone(), o.tok.clone());
        let _ = blocking(move || {
            http(
                &e,
                "POST",
                &format!("/ds/session/{sid}/close"),
                Some(&tok),
                vec![],
            )
        })
        .await;
    }
    // the final copies: the clients are gone, the server builds each room's file with the engine tool
    let t = Instant::now();
    let mut final_ok = 0;
    let mut final_bad = vec![];
    while !nofinal && t.elapsed() < Duration::from_secs(300) {
        let done = hrm.callbacks().iter().filter(|c| c.status == 2).count();
        if done >= rooms {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    for r in (0..rooms).filter(|_| !nofinal) {
        let (Some(b), Some(l)) = (hrm.object(Kind::File, 100 + r as u64), rdirs.get(&r)) else {
            final_bad.push(format!("room {r}: no final file"));
            continue;
        };
        let want = (l.len() * TEXT_LEN) as i64;
        let mut got = doc_chars(&b) as i64 - 4; // "seed" is 4 characters
        for _ in 0..60 {
            if got == want {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
            got = hrm
                .object(Kind::File, 100 + r as u64)
                .map_or(-1, |b| doc_chars(&b) as i64 - 4);
        }
        if got == want {
            final_ok += 1;
        } else {
            final_bad.push(format!(
                "room {r}: final file has {got} typed characters, the log has {} groups = {want}",
                l.len()
            ));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    let summary = json!({
        "rooms": rooms, "users": users, "rate_per_user": rate, "server_threads": sthreads, "measured_s": measured_s,
        "offered_groups_per_s": rooms as f64 * users as f64 * rate,
        "acked_per_s_measured": all_ack.len() as f64 / measured_s,
        "ack": pcts(&mut all_ack), "ack_restart_affected": pcts(&mut m.ack_restart.lock().unwrap()), "relay": pcts(&mut all_relay),
        "sent": m.sent.load(Relaxed), "acked": m.acked.load(Relaxed), "rejects": m.rejects.load(Relaxed),
        "spanned_a_reconnect": m.spanned.load(Relaxed), "reconnects": m.reconnects.load(Relaxed), "gaps_or_dupes": m.gaps.load(Relaxed),
        "max_queue": m.max_queue.load(Relaxed), "refused": *m.refused.lock().unwrap(),
        "server_rss_start_mb": base_rss.unwrap_or(0.0) / 1048576.0, "server_rss_peak_mb": peak_rss / 1048576.0, "server_private_peak_mb": peak_priv / 1048576.0,
        "data_peak_mb": max_log as f64 / 1048576.0, "restarts": restarts, "groups_in_logs": groups,
        "verify": {"problems": problems, "clients_missing": missing_clients, "final_files_ok": final_ok, "final_files_bad": final_bad},
        "callbacks_status2": hrm.callbacks().iter().filter(|c| c.status == 2).count(),
    });
    println!("{summary}");
    if !out.is_empty() {
        let mut s = series
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        s.push('\n');
        s.push_str(&summary.to_string());
        s.push('\n');
        let _ = std::fs::write(&out, s);
    }
}
