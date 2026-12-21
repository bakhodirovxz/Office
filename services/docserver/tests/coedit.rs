//! Phase 9 WP4 and WP5: rooms, the live channel over a real socket, and the callback sequence a host sees when 1, 2 and 3 users join
//! and leave (docs/phase9/PLAN.md 6.1-6.5). The fake host is the HR backend harness; the headless apply is a test double.
use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use base64::Engine;
use docserver::Docserver;
use docserver::coedit::headless::HeadlessApply;
use fake_hrm::{Callback, Config, FakeHrm, Kind};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json, value::RawValue};
use std::io::Write;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;
use tower::ServiceExt;

fn package(tag: &str, settings: Option<&str>) -> Vec<u8> {
    package_with(tag, settings.map(|s| ("word/settings.xml", s)))
}

/// A package whose settings part (if any) is found by relationship, as in a real docx, under `name`.
fn package_with(tag: &str, settings: Option<(&str, &str)>) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
    let mut parts = vec![("[Content_Types].xml", "x"), ("word/document.xml", tag)];
    if let Some((n, s)) = settings {
        parts.push((n, s));
        parts.push(("_rels/.rels", r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#));
    }
    let rels = settings.map(|(n, _)| {
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="{}"/></Relationships>"#,
            n.strip_prefix("word/").unwrap_or(n)
        )
    });
    if let Some(r) = &rels {
        parts.push(("word/_rels/document.xml.rels", r));
    }
    for (n, b) in parts {
        w.start_file(n, zip::write::SimpleFileOptions::default())
            .unwrap();
        w.write_all(b.as_bytes()).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// The engine tool's stand-in: "applies" the steps by writing them into the document.
struct Double;

impl HeadlessApply for Double {
    fn apply(
        &self,
        _ft: &str,
        base: &[u8],
        base_model: bool,
        steps: &[Box<RawValue>],
        out_model: bool,
    ) -> Result<Vec<u8>, String> {
        assert!(base.len() > 10);
        assert_eq!(
            base_model,
            base.starts_with(b"{"),
            "the room says what its snapshot is"
        );
        let text = format!(
            "applied:{}",
            steps.iter().map(|s| s.get()).collect::<Vec<_>>().join("|")
        );
        Ok(if out_model {
            docs_coedit::snapshot(&wordcraft_doc::Document::from_text(&text))
        } else {
            package(&text, None)
        })
    }
}

/// The engine tool while it cannot make the file (`fail`), else [`Double`].
struct Flaky(Arc<std::sync::atomic::AtomicBool>);

impl HeadlessApply for Flaky {
    fn apply(
        &self,
        ft: &str,
        base: &[u8],
        base_model: bool,
        steps: &[Box<RawValue>],
        out_model: bool,
    ) -> Result<Vec<u8>, String> {
        if self.0.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("the engine tool is busy".into());
        }
        Double.apply(ft, base, base_model, steps, out_model)
    }
}

struct W {
    hrm: FakeHrm,
    ds: Arc<Docserver>,
    r: Router,
    ws: SocketAddr,
    cfg: Value,
    secret: String,
    dir: std::path::PathBuf,
}

struct U {
    sid: String,
    tok: String,
    user: String,
}

async fn world(tag: &str, extra: &str, file: Vec<u8>) -> W {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let rewrite = format!("http://localhost:{port}");
    let mut c = Config::generated(&rewrite);
    c.callback_allowed_hosts = vec!["localhost".into()];
    c.ds_secret = "twenty-byte-secret!!".into();
    let hrm = FakeHrm::start(c).await.unwrap();
    hrm.add_file(Kind::File, 7, "report.docx", file);
    let d = std::env::temp_dir().join(format!("docserver-coedit-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("server.key"), [b's'; 40]).unwrap();
    std::fs::write(d.join("prov.key"), hrm.config().ds_secret).unwrap();
    let p = |f: &str| d.join(f).to_string_lossy().replace('\\', "/");
    let t: toml::Table = format!(
        r#"server_secret_file = "{}"
data_dir = "{}"
internal_listen = "127.0.0.1:{port}"
internal_allow = ["localhost"]
internal_url = "{rewrite}"
close_idle_minutes = 1
{grace}{on}coedit_fsync_ms = 1
{extra}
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
        p("prov.key"),
        b = hrm.base_url(),
        on = if extra.contains("coedit =") {
            ""
        } else {
            "coedit = true
"
        },
        grace = if extra.contains("coedit_grace_s") {
            ""
        } else {
            "coedit_grace_s = 0
"
        }
    )
    .parse()
    .unwrap();
    let ds = Arc::new(Docserver::from_table(t, None).unwrap());
    ds.coedit.set_headless(Some(Arc::new(Double)));
    let app = ds
        .internal_router()
        .into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move {
        let _ = axum::serve(l, app).await;
    });
    let url = format!("{}/files/7/editor-config", hrm.base_url());
    let cfg: Value = tokio::task::spawn_blocking(move || {
        let a: ureq::Agent = ureq::Agent::config_builder().proxy(None).build().into();
        serde_json::from_slice(
            &a.get(&url)
                .call()
                .unwrap()
                .body_mut()
                .read_to_vec()
                .unwrap(),
        )
        .unwrap()
    })
    .await
    .unwrap();
    let mut w = W {
        hrm,
        r: ds.routes::<()>(),
        ws: serve(&ds).await,
        ds,
        cfg,
        secret: String::new(),
        dir: d,
    };
    w.secret = "twenty-byte-secret!!".into();
    w
}

async fn serve(ds: &Arc<Docserver>) -> SocketAddr {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let app = ds
        .routes::<()>()
        .into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move {
        let _ = axum::serve(l, app).await;
    });
    addr
}

async fn call(
    r: &Router,
    method: &str,
    uri: &str,
    bearer: Option<&str>,
    body: Vec<u8>,
) -> (StatusCode, Value, Vec<u8>) {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(t) = bearer {
        b = b.header("authorization", format!("Bearer {t}"));
    }
    let mut req = b.body(Body::from(body)).unwrap();
    req.extensions_mut()
        .insert(ConnectInfo("127.0.0.1:4000".parse::<SocketAddr>().unwrap()));
    let res = r.clone().oneshot(req).await.unwrap();
    let s = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap()
        .to_vec();
    (
        s,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        bytes,
    )
}

impl W {
    /// A session of `user` on the same key (the host signs one config per user; here the first config is re-signed).
    async fn open(&self, user: &str, edit: bool) -> U {
        let mut c = self.cfg.clone();
        c.as_object_mut().unwrap().remove("token");
        c["editorConfig"]["user"] = json!({"id": user, "name": format!("Name of {user}")});
        c["document"]["permissions"]["edit"] = json!(edit);
        // a view session is one that neither edits nor comments (a commenting one sends, WP8)
        c["document"]["permissions"]["comment"] = json!(edit);
        let token = convert_api::jwt::sign(self.secret.as_bytes(), &c);
        c["token"] = json!(token);
        let (s, v, _) = call(
            &self.r,
            "POST",
            "/ds/session",
            None,
            json!({"origin": "https://app.test", "config": c})
                .to_string()
                .into_bytes(),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        let u = U {
            sid: v["sid"].as_str().unwrap().into(),
            tok: v["token"].as_str().unwrap().into(),
            user: user.into(),
        };
        let (s, _, _) = call(
            &self.r,
            "GET",
            &format!("/ds/session/{}/document", u.sid),
            Some(&u.tok),
            vec![],
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        u
    }

    /// A session that only comments (`edit` false, `comment` true).
    async fn open_commenter(&self, user: &str) -> U {
        let mut c = self.cfg.clone();
        c.as_object_mut().unwrap().remove("token");
        c["editorConfig"]["user"] = json!({"id": user, "name": format!("Name of {user}")});
        c["document"]["permissions"]["edit"] = json!(false);
        c["document"]["permissions"]["comment"] = json!(true);
        let token = convert_api::jwt::sign(self.secret.as_bytes(), &c);
        c["token"] = json!(token);
        let (s, v, _) = call(
            &self.r,
            "POST",
            "/ds/session",
            None,
            json!({"origin": "https://app.test", "config": c})
                .to_string()
                .into_bytes(),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        let u = U {
            sid: v["sid"].as_str().unwrap().into(),
            tok: v["token"].as_str().unwrap().into(),
            user: user.into(),
        };
        let (s, _, _) = call(
            &self.r,
            "GET",
            &format!("/ds/session/{}/document", u.sid),
            Some(&u.tok),
            vec![],
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        u
    }

    async fn connect(&self, u: &U, seq: u64) -> Ws {
        self.connect_at(self.ws, u, seq).await
    }

    async fn connect_at(&self, at: SocketAddr, u: &U, seq: u64) -> Ws {
        let (s, _) =
            tokio_tungstenite::connect_async(format!("ws://{at}/ds/session/{}/live", u.sid))
                .await
                .unwrap();
        let mut ws = Ws { s, stash: vec![] };
        ws.send(json!({"t": "hello", "token": u.tok, "seq": seq}))
            .await;
        ws
    }

    async fn callbacks(&self, n: usize) -> Vec<Callback> {
        // 60 s: this PC's disk stalls for 30-60 s under parallel builds; a 10 s wait failed only from load
        for _ in 0..2400 {
            let c = self.hrm.callbacks();
            if c.len() >= n {
                return c;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("only {:?} of {n} callbacks", self.hrm.callbacks());
    }

    async fn close(&self, u: &U, seq: Option<u64>, body: Vec<u8>) -> Value {
        let q = seq.map_or(String::new(), |s| format!("?seq={s}"));
        let (s, v, _) = call(
            &self.r,
            "POST",
            &format!("/ds/session/{}/close{q}", u.sid),
            Some(&u.tok),
            body,
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v
    }
}

impl Drop for W {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Ws {
    s: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    stash: Vec<Value>,
}

impl Ws {
    async fn send(&mut self, v: Value) {
        self.s
            .send(Message::Text(v.to_string().into()))
            .await
            .unwrap();
    }

    /// The next message of type `t`; the ones before it are kept for later calls.
    async fn next(&mut self, t: &str) -> Value {
        loop {
            if let Some(i) = self.stash.iter().position(|m| m["t"] == t) {
                return self.stash.remove(i);
            }
            let m = tokio::time::timeout(Duration::from_secs(30), self.s.next())
                .await
                .unwrap_or_else(|_| panic!("no {t}: {:?}", self.stash));
            match m {
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                Some(Ok(Message::Text(x))) => {
                    self.stash.push(serde_json::from_str(x.as_str()).unwrap())
                }
                other => panic!("waiting for {t}: {other:?} {:?}", self.stash),
            }
        }
    }

    /// One group; `steps` stands for its content and is sent inside a payload every replica can read (`pay`).
    /// One group, named as following the sender's group `cseq - 1` (steps.md 3: each test client sends its groups in order).
    async fn steps(&mut self, base: u64, cseq: u64, steps: Value) {
        self.send(json!({"t": "steps", "base": base, "cseq": cseq, "prev": cseq - 1, "steps": pay(&steps)}))
            .await;
    }
}

/// A real payload (steps.md 1) carrying `v` as a notice: the server's default step check reads every group (review H1).
fn pay(v: &Value) -> Value {
    json!({"v": 1, "steps": [{"notice": {"text": v.to_string()}}]})
}

type Seen = (u64, Vec<String>, Vec<(u64, String)>);

fn ids(c: &[Callback]) -> Vec<Seen> {
    c.iter()
        .map(|c| (c.status, c.users.clone(), c.actions.clone()))
        .collect()
}

fn s(x: &str) -> String {
    x.to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_clients_edit_one_key_over_a_real_socket() {
    let w = world("two", "", package("v1", None)).await;
    let (a, b) = (w.open("alice", true).await, w.open("bob", true).await);
    let mut wa = w.connect(&a, 0).await;
    let wel = wa.next("welcome").await;
    assert_eq!(
        (wel["head"].as_u64(), wel["edit"].clone()),
        (Some(0), json!(true))
    );
    let mut wb = w.connect(&b, 0).await;
    assert_eq!(
        wb.next("welcome").await["peers"].as_array().unwrap().len(),
        1
    );
    assert_eq!(wa.next("joined").await["peer"]["name"], "Name of bob");
    wa.steps(0, 1, json!({"ins": "hello"})).await;
    assert_eq!(wa.next("ack").await["seq"], 1);
    let rem = wb.next("remote").await;
    assert_eq!(
        (
            rem["records"][0]["user"].as_str(),
            rem["records"][0]["steps"].clone()
        ),
        (Some("alice"), pay(&json!({"ins": "hello"})))
    );
    // bob typed at the same time, on the old head: told to rebase, then the same group is taken on the new base
    wb.steps(0, 1, json!({"ins": "world"})).await;
    assert_eq!(wb.next("reject").await["head"], 1);
    wb.steps(1, 1, json!({"ins": "world"})).await;
    assert_eq!(wb.next("ack").await["seq"], 2);
    assert_eq!(wa.next("remote").await["records"][0]["seq"], 2);
    // a repeated or forged envelope: the server stamps the user, a message that is not JSON closes the socket
    wa.send(json!({"t": "presence", "data": {"caret": 4}}))
        .await;
    assert_eq!(wb.next("presence").await["data"], json!({"caret": 4}));
    wa.s.send(Message::Text("not json".into())).await.unwrap();
    assert_eq!(wa.next("error").await["reason"], "bad_message");
    // the second user did not make a second copy: one document, one room
    let (_, _, doc) = call(
        &w.r,
        "GET",
        &format!("/ds/session/{}/document", b.sid),
        Some(&b.tok),
        vec![],
    )
    .await;
    assert!(doc.len() > 10);
    assert_eq!(
        std::fs::read_dir(w.dir.join("data/rooms")).unwrap().count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_host_sees_status_1_for_each_join_and_leave_and_2_after_the_last() {
    let w = world("seq", "", package("v1", None)).await;
    // the client copy path (no engine tool); with the tool the server's own file wins (review M2, `one_user_alone...`)
    w.ds.coedit.set_headless(None);
    let (a, b, c) = (
        w.open("a", true).await,
        w.open("b", true).await,
        w.open("c", true).await,
    );
    let mut wa = w.connect(&a, 0).await;
    wa.next("welcome").await;
    w.callbacks(1).await;
    let mut wb = w.connect(&b, 0).await;
    wb.next("welcome").await;
    w.callbacks(2).await;
    let mut wc = w.connect(&c, 0).await;
    wc.next("welcome").await;
    let cb = w.callbacks(3).await;
    assert_eq!(
        ids(&cb),
        [
            (1, vec![s("a")], vec![(1, s("a"))]),
            (1, vec![s("a"), s("b")], vec![(1, s("b"))]),
            (1, vec![s("a"), s("b"), s("c")], vec![(1, s("c"))]),
        ]
    );
    // the editor's own first-dirty call adds nothing: the join said it
    let (st, _, _) = call(
        &w.r,
        "POST",
        &format!("/ds/session/{}/dirty", a.sid),
        Some(&a.tok),
        vec![],
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    wa.steps(0, 1, json!({"n": 1})).await;
    wa.next("ack").await;
    // c leaves, then b: the others are told, no status 2 yet
    let v = w.close(&c, Some(1), vec![]).await;
    assert_eq!(v["status"], Value::Null);
    w.callbacks(4).await; // status 1 waits for a quiet moment: the two leaves would be one
    w.close(&b, Some(1), vec![]).await;
    let cb = w.callbacks(5).await;
    assert_eq!(
        ids(&cb[3..]),
        [
            (1, vec![s("a"), s("b")], vec![(0, s("c"))]),
            (1, vec![s("a")], vec![(0, s("b"))])
        ]
    );
    assert_eq!(w.hrm.received().len(), 0);
    // the last editor leaves with a copy that holds the whole log: status 2 with its bytes, users = the last editor
    let fin = package("final-by-a", None);
    let v = w.close(&a, Some(1), fin.clone()).await;
    assert_eq!(
        (v["status"].as_u64(), v["callback"].as_str()),
        (Some(2), Some("ok")),
        "{v}"
    );
    let cb = w.callbacks(6).await;
    assert_eq!(ids(&cb[5..]), [(2, vec![s("a")], vec![])]);
    assert_eq!(w.hrm.object(Kind::File, 7), Some(fin));
    assert!(w.hrm.rejected().is_empty(), "{:?}", w.hrm.rejected());
    // the room is set aside
    assert!(
        std::fs::read_dir(w.dir.join("data/rooms"))
            .unwrap()
            .all(|e| e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".closed-"))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_user_alone_gets_1_then_2_and_a_view_session_none() {
    let w = world("one", "", package("v1", None)).await;
    let a = w.open("solo", true).await;
    let mut wa = w.connect(&a, 0).await;
    wa.next("welcome").await;
    let v = w.open("watcher", false).await;
    let mut wv = w.connect(&v, 0).await;
    assert_eq!(wv.next("welcome").await["edit"], json!(false));
    wv.steps(0, 1, json!({})).await;
    assert_eq!(wv.next("refused").await["reason"], "read_only");
    w.close(&v, None, vec![]).await;
    wa.steps(0, 1, json!({"n": 1})).await;
    wa.next("ack").await;
    let fin = package("solo-final", None);
    let r = w.close(&a, Some(1), fin.clone()).await;
    assert_eq!(r["status"], 2);
    let cb = w.callbacks(2).await;
    assert_eq!(
        ids(&cb),
        [
            (1, vec![s("solo")], vec![(1, s("solo"))]),
            (2, vec![s("solo")], vec![])
        ]
    );
    // with the engine tool the room's file is the server's own (the log applied), not the client's copy at the head (review M2)
    assert_ne!(w.hrm.object(Kind::File, 7), Some(fin));
    assert_eq!(
        w.hrm.object(Kind::File, 7),
        Some(package(&format!("applied:{}", pay(&json!({"n": 1}))), None))
    );
    // nothing typed: closed without changes (status 4)
    let w = world("one4", "", package("v1", None)).await;
    let a = w.open("solo", true).await;
    let mut wa = w.connect(&a, 0).await;
    wa.next("welcome").await;
    assert_eq!(w.close(&a, Some(0), vec![]).await["status"], 4);
    assert_eq!(ids(&w.callbacks(2).await)[1].0, 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forcesave_by_each_user_is_tagged_with_a_seq_and_names_the_requester() {
    let w = world("force", "", package("v1", None)).await;
    let (a, b) = (w.open("a", true).await, w.open("b", true).await);
    let mut wa = w.connect(&a, 0).await;
    wa.next("welcome").await;
    w.callbacks(1).await; // status 1 waits for a quiet moment: one join each
    let mut wb = w.connect(&b, 0).await;
    wb.next("welcome").await;
    w.callbacks(2).await;
    wa.steps(0, 1, json!({"n": 1})).await;
    wa.next("ack").await;
    wb.next("remote").await;
    let save = async |u: &U, seq: u64, tag: &str| {
        call(
            &w.r,
            "POST",
            &format!("/ds/session/{}/save?seq={seq}", u.sid),
            Some(&u.tok),
            package(tag, None),
        )
        .await
    };
    // a copy that claims more than the log holds is sent back to catch up
    let (st, v, _) = save(&b, 5, "ahead").await;
    assert_eq!(
        (st, v["error"]["code"].as_str()),
        (StatusCode::CONFLICT, Some("catch_up")),
        "{v}"
    );
    // a copy behind the head is no longer refused (review M6, a busy room): with the engine tool the server stores the room's own file
    // at the head, never the client's bytes (M2)
    let (st, v, _) = save(&b, 0, "stale").await;
    assert_eq!(
        (st, v["callback"].as_str()),
        (StatusCode::OK, Some("ok")),
        "{v}"
    );
    let stored =
        w.ds.read_version(&b.sid, v["version"].as_u64().unwrap())
            .unwrap();
    assert_eq!(
        stored,
        package(&format!("applied:{}", pay(&json!({"n": 1}))), None)
    );
    let (st, v, _) = save(&a, 1, "by-a").await;
    assert_eq!(
        (st, v["callback"].as_str()),
        (StatusCode::OK, Some("ok")),
        "{v}"
    );
    let (st, v, _) = save(&b, 1, "by-b").await;
    assert_eq!(
        (st, v["callback"].as_str()),
        (StatusCode::OK, Some("ok")),
        "{v}"
    );
    let cb = w.callbacks(5).await;
    assert_eq!(
        ids(&cb[2..]),
        [
            (6, vec![s("b")], vec![(2, s("b"))]),
            (6, vec![s("a")], vec![(2, s("a"))]),
            (6, vec![s("b")], vec![(2, s("b"))])
        ]
    );
    // a saved .docx is the host's file, never the room's base (review C1: a .docx round trip renumbers revisions)
    let early = w.open("early", true).await;
    let (_, _, doc) = call(
        &w.r,
        "GET",
        &format!("/ds/session/{}/document", early.sid),
        Some(&early.tok),
        vec![],
    )
    .await;
    assert_eq!(
        doc,
        package("v1", None),
        "a joiner still starts from the room's base, not from a save"
    );
    // the room's snapshot is the server's own (review N2): built from the log with the engine tool, never uploaded by an editor
    let (st, _, _) = call(
        &w.r,
        "POST",
        &format!("/ds/session/{}/snapshot?seq=1", a.sid),
        Some(&a.tok),
        docs_coedit::snapshot(&wordcraft_doc::Document::new()),
    )
    .await;
    assert_ne!(st, StatusCode::OK, "no editor uploads the room's snapshot");
    assert_eq!(w.ds.coedit_compact_all(), 1);
    let model = docs_coedit::snapshot(&wordcraft_doc::Document::from_text(&format!(
        "applied:{}",
        pay(&json!({"n": 1}))
    )));
    assert_eq!(wa.next("snapshot").await["seq"], 1);
    // a joiner now starts from the model snapshot and the seq it holds
    let c = w.open("c", true).await;
    let (_, _, doc) = call(
        &w.r,
        "GET",
        &format!("/ds/session/{}/document", c.sid),
        Some(&c.tok),
        vec![],
    )
    .await;
    assert_eq!(doc, model, "the snapshot is the server's model at seq 1");
    let mut wc = w.connect(&c, 1).await;
    let wel = wc.next("welcome").await;
    assert_eq!(
        (
            wel["head"].as_u64(),
            wel["snapshot"].as_u64(),
            wel["records"].as_array().unwrap().len()
        ),
        (Some(1), Some(1), 0)
    );
    assert!(w.hrm.rejected().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_last_client_crashing_gets_its_final_copy_from_the_headless_apply() {
    let w = world("crash", "", package("v1", None)).await;
    let (a, b) = (w.open("a", true).await, w.open("b", true).await);
    let mut wa = w.connect(&a, 0).await;
    wa.next("welcome").await;
    w.callbacks(1).await; // status 1 waits for a quiet moment: one callback per change
    let mut wb = w.connect(&b, 0).await;
    wb.next("welcome").await;
    w.callbacks(2).await;
    wa.steps(0, 1, json!({"n": 1})).await;
    wa.next("ack").await;
    wb.steps(1, 1, json!({"n": 2})).await;
    wb.next("ack").await;
    w.close(&b, Some(2), vec![]).await;
    w.callbacks(3).await;
    // a's tab is killed: no close request, no copy
    drop(wa);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(w.hrm.received().len(), 0);
    let ds = w.ds.clone();
    let n = tokio::task::spawn_blocking(move || ds.close_idle(convert_api::jwt::now() + 3600))
        .await
        .unwrap();
    assert_eq!(n, 1);
    let cb = w.callbacks(4).await;
    assert_eq!(cb[3].status, 2);
    let want = package(
        &format!(
            "applied:{}|{}",
            pay(&json!({"n": 1})),
            pay(&json!({"n": 2}))
        ),
        None,
    );
    assert_eq!(
        w.hrm.object(Kind::File, 7),
        Some(want),
        "the log applied to the snapshot"
    );
    assert!(w.hrm.rejected().is_empty());
}

/// WP11 4.3: a final file the engine tool cannot make now (busy past its wait, or failing) is never replaced by a stale one: no status
/// 2 goes out, the session stays open and the room keeps its log, and the next idle close sends the file at the head.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_final_copy_the_engine_cannot_make_is_retried_never_sent_stale() {
    let w = world("deferred", "", package("v1", None)).await;
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(true));
    w.ds.coedit
        .set_headless(Some(Arc::new(Flaky(fail.clone()))));
    let a = w.open("a", true).await;
    let mut wa = w.connect(&a, 0).await;
    wa.next("welcome").await;
    wa.steps(0, 1, json!({"n": 1})).await;
    wa.next("ack").await;
    // the tab is killed: no close request, no copy
    drop(wa);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (ds, t) = (w.ds.clone(), convert_api::jwt::now() + 3600);
    tokio::task::spawn_blocking(move || ds.close_idle(t))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        w.hrm.callbacks().iter().all(|c| c.status != 2),
        "no status 2 with a file behind the head"
    );
    assert_eq!(w.hrm.object(Kind::File, 7), Some(package("v1", None)));
    assert!(
        w.ds.load_session(&a.sid).unwrap().closed.is_none(),
        "the session stays open"
    );
    // the engine tool works again: the next idle close makes the file at the head
    fail.store(false, std::sync::atomic::Ordering::SeqCst);
    let ds = w.ds.clone();
    tokio::task::spawn_blocking(move || ds.close_idle(t + 3600))
        .await
        .unwrap();
    assert_eq!(w.hrm.callbacks().last().map(|c| c.status), Some(2));
    assert_eq!(
        w.hrm.object(Kind::File, 7),
        Some(package(&format!("applied:{}", pay(&json!({"n": 1}))), None)),
        "the log applied to the snapshot"
    );
}

/// WP12 S7: with the engine tool configured but failing, no client's bytes reach the host: a forced save is refused, and the last
/// editor's close copy and recovery copy, both claiming the head, are kept but never promoted (the finish is deferred). A new editor
/// joining the deferred room gets its log; once the tool works the final file is the headless one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_the_engine_tool_failing_no_client_copy_becomes_the_final_file() {
    let w = world("s7", "", package("v1", None)).await;
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(true));
    w.ds.coedit
        .set_headless(Some(Arc::new(Flaky(fail.clone()))));
    let a = w.open("a", true).await;
    let mut wa = w.connect(&a, 0).await;
    wa.next("welcome").await;
    wa.steps(0, 1, json!({"n": 1})).await;
    wa.next("ack").await;
    let post = async |u: &U, what: &str, seq: u64, tag: &str| {
        call(
            &w.r,
            "POST",
            &format!("/ds/session/{}/{what}?seq={seq}", u.sid),
            Some(&u.tok),
            package(tag, None),
        )
        .await
    };
    let (st, v, _) = post(&a, "save", 1, "forged-save").await;
    assert_eq!(
        (st, v["error"]["code"].as_str()),
        (StatusCode::CONFLICT, Some("catch_up")),
        "a save the server cannot build is refused, not stored from the client: {v}"
    );
    let versions = w.ds.load_session(&a.sid).unwrap().versions.len();
    assert_eq!(
        post(&a, "autosave", 1, "forged-autosave").await.0,
        StatusCode::OK
    );
    let r = w.close(&a, Some(1), package("forged-close", None)).await;
    assert_eq!(r["callback"], "deferred", "{r}");
    drop(wa);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        w.hrm.callbacks().iter().all(|c| c.status == 1),
        "{:?}",
        ids(&w.hrm.callbacks())
    );
    assert_eq!(w.hrm.object(Kind::File, 7), Some(package("v1", None)));
    let rec = w.ds.load_session(&a.sid).unwrap();
    assert!(rec.closed.is_none(), "the session stays open");
    assert_eq!(
        rec.versions.len(),
        versions,
        "no client copy became a version"
    );
    assert_eq!(
        (rec.autosave.as_ref().and_then(|x| x.seq), rec.final_tries),
        (Some(1), 1),
        "the close copy is kept as the recovery copy"
    );
    // a reopen: a new editor joins the deferred room and gets its log, then types
    let b = w.open("b", true).await;
    let mut wb = w.connect(&b, 0).await;
    let wel = wb.next("welcome").await;
    assert_eq!(
        (
            wel["head"].as_u64(),
            wel["records"].as_array().unwrap().len()
        ),
        (Some(1), 1)
    );
    wb.steps(1, 1, json!({"n": 2})).await;
    wb.next("ack").await;
    // the tool works again; b leaves (a is still the room's session), then a's idle close finishes with the server's file
    fail.store(false, std::sync::atomic::Ordering::SeqCst);
    let r = w.close(&b, Some(2), package("forged-b", None)).await;
    assert!(r["status"].is_null(), "{r}");
    drop(wb);
    let (ds, t) = (w.ds.clone(), convert_api::jwt::now() + 3600);
    tokio::task::spawn_blocking(move || ds.close_idle(t))
        .await
        .unwrap();
    assert_eq!(w.hrm.callbacks().last().map(|c| c.status), Some(2));
    assert_eq!(
        w.hrm.object(Kind::File, 7),
        Some(package(
            &format!(
                "applied:{}|{}",
                pay(&json!({"n": 1})),
                pay(&json!({"n": 2}))
            ),
            None
        )),
        "the log applied to the snapshot, no client's copy"
    );
    assert!(w.hrm.rejected().is_empty());
}

/// WP12 S7: an engine tool that never makes the final file does not leave the host waiting for ever: after `FINAL_TRIES` (12) tries,
/// counted across a restart, the host gets status 3 without a file; the client's copy is still not promoted, and the room's log and the
/// copy stay on disk.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_engine_tool_that_never_makes_the_final_file_ends_in_status_3() {
    let w = world("s7bound", "", package("v1", None)).await;
    let broken = || -> Arc<dyn HeadlessApply> {
        Arc::new(Flaky(Arc::new(std::sync::atomic::AtomicBool::new(true))))
    };
    w.ds.coedit.set_headless(Some(broken()));
    let a = w.open("a", true).await;
    let mut wa = w.connect(&a, 0).await;
    wa.next("welcome").await;
    wa.steps(0, 1, json!({"n": 1})).await;
    wa.next("ack").await;
    assert_eq!(
        w.close(&a, Some(1), package("forged-close", None)).await["callback"],
        "deferred"
    );
    drop(wa);
    let versions = w.ds.load_session(&a.sid).unwrap().versions.len();
    let t = convert_api::jwt::now() + 3600;
    for i in 1..11 {
        let ds = w.ds.clone();
        tokio::task::spawn_blocking(move || ds.close_idle(t + i * 3600))
            .await
            .unwrap();
    }
    let rec = w.ds.load_session(&a.sid).unwrap();
    assert_eq!((rec.closed.is_none(), rec.final_tries), (true, 11));
    assert!(w.hrm.callbacks().iter().all(|c| c.status == 1));
    // a restart keeps the count: the 12th try is the last
    let ds2 = reopen(&w).await;
    ds2.coedit.set_headless(Some(broken()));
    let d = ds2.clone();
    tokio::task::spawn_blocking(move || d.close_idle(t + 12 * 3600))
        .await
        .unwrap();
    let cb = w.callbacks(2).await;
    assert_eq!(
        ids(&cb[1..]),
        [(3, vec![s("a")], vec![])],
        "status 3, once: {:?}",
        ids(&cb)
    );
    assert_eq!(w.hrm.object(Kind::File, 7), Some(package("v1", None)));
    let rec = ds2.load_session(&a.sid).unwrap();
    assert_eq!(rec.closed.as_ref().map(|c| c.status), Some(3));
    assert_eq!(
        rec.versions.len(),
        versions,
        "the client's copy is not promoted"
    );
    assert_eq!(
        rec.autosave.as_ref().and_then(|x| x.seq),
        Some(1),
        "but kept"
    );
    let kept = std::fs::read_dir(w.dir.join("data").join("rooms"))
        .unwrap()
        .flatten()
        .any(|e| e.path().join("steps.log").exists());
    assert!(kept, "the room's log is kept on disk");
    // a later idle sweep sends nothing more
    tokio::task::spawn_blocking(move || ds2.close_idle(t + 13 * 3600))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(w.hrm.callbacks().len(), 2);
}

/// WP12 S7 (review L2): a room only commenters used, whose final file is deferred at the last commenter's close, is finished by the
/// idle close once the engine tool works (an idle commenter session was never closed by it before).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_comment_only_room_deferred_at_its_close_is_finished_by_the_idle_close() {
    let w = world("s7l2", "", package("v1", None)).await;
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(true));
    w.ds.coedit
        .set_headless(Some(Arc::new(Flaky(fail.clone()))));
    let c = w.open_commenter("carol").await;
    let mut wc = w.connect(&c, 0).await;
    let id = wc.next("welcome").await["client"].as_u64().unwrap() << 21;
    let comment = json!({"commentSet": {"id": id + 1, "c": {"author": "Name of carol", "initials": "C", "date": "x", "parent": null, "resolved": false, "part": id + 900}}});
    wc.send(json!({"t": "steps", "base": 0, "cseq": 1, "prev": 0, "steps": {"v": 1, "steps": [comment]}}))
        .await;
    wc.next("ack").await;
    assert_eq!(w.close(&c, Some(1), vec![]).await["callback"], "deferred");
    drop(wc);
    fail.store(false, std::sync::atomic::Ordering::SeqCst);
    let (ds, t) = (w.ds.clone(), convert_api::jwt::now() + 3600);
    tokio::task::spawn_blocking(move || ds.close_idle(t))
        .await
        .unwrap();
    assert_eq!(w.callbacks(1).await[0].status, 2);
    assert_ne!(w.hrm.object(Kind::File, 7), Some(package("v1", None)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_keeps_the_room_and_a_rejoin_gets_the_log() {
    let w = world("restart", "", package("v1", None)).await;
    let a = w.open("a", true).await;
    let mut wa = w.connect(&a, 0).await;
    wa.next("welcome").await;
    for i in 1..=3 {
        wa.steps(i - 1, i, json!({"n": i})).await;
        wa.next("ack").await;
    }
    drop(wa);
    // a second server process on the same data folder
    let ds2 = reopen(&w).await;
    let w2 = W {
        hrm: FakeHrm::start(Config::generated("http://localhost:1"))
            .await
            .unwrap(),
        r: ds2.routes::<()>(),
        ws: serve(&ds2).await,
        ds: ds2,
        cfg: w.cfg.clone(),
        secret: w.secret.clone(),
        dir: std::env::temp_dir().join("coedit-unused"),
    };
    let mut wa = w2.connect(&a, 0).await;
    let wel = wa.next("welcome").await;
    assert_eq!(
        (
            wel["head"].as_u64(),
            wel["records"].as_array().unwrap().len(),
            wel["client"].as_u64()
        ),
        (Some(3), 3, Some(1))
    );
    wa.steps(3, 4, json!({"n": 4})).await;
    assert_eq!(wa.next("ack").await["seq"], 4);
}

/// A new `Docserver` on the data folder of `w` (the same config file text).
async fn reopen(w: &W) -> Arc<Docserver> {
    let d = &w.dir;
    let p = |f: &str| d.join(f).to_string_lossy().replace('\\', "/");
    let t: toml::Table = format!(
        r#"server_secret_file = "{}"
data_dir = "{}"
coedit_grace_s = 0
coedit = true
coedit_fsync_ms = 1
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
        p("prov.key"),
        b = w.hrm.base_url()
    )
    .parse()
    .unwrap();
    Arc::new(Docserver::from_table(t, None).unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_protected_document_lets_one_editor_type_and_the_rest_view() {
    let prot = package(
        "v1",
        Some(
            r#"<w:settings><w:documentProtection w:edit="readOnly" w:enforcement="1"/></w:settings>"#,
        ),
    );
    let w = world("prot", "", prot).await;
    let (a, b) = (w.open("a", true).await, w.open("b", true).await);
    let mut wa = w.connect(&a, 0).await;
    assert_eq!(wa.next("welcome").await["edit"], json!(true));
    let mut wb = w.connect(&b, 0).await;
    let wel = wb.next("welcome").await;
    assert_eq!(
        (wel["edit"].clone(), wel["reason"].as_str()),
        (json!(false), Some("protected"))
    );
    wb.steps(0, 1, json!({})).await;
    assert_eq!(wb.next("refused").await["reason"], "protected");
    // b never counts as an editor in the host's eyes: only a's join was reported
    let cb = w.callbacks(1).await;
    assert_eq!(cb.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn long_poll_carries_the_same_messages_when_the_socket_cannot_upgrade() {
    let w = world("poll", "", package("v1", None)).await;
    let (a, b) = (w.open("a", true).await, w.open("b", true).await);
    let post = async |u: &U, m: Value| {
        call(
            &w.r,
            "POST",
            &format!("/ds/session/{}/steps", u.sid),
            Some(&u.tok),
            m.to_string().into_bytes(),
        )
        .await
    };
    let poll = async |u: &U, since: u64| {
        call(
            &w.r,
            "GET",
            &format!("/ds/session/{}/steps?since={since}", u.sid),
            Some(&u.tok),
            vec![],
        )
        .await
        .1
    };
    let (st, v, _) = post(&a, json!({"t": "hello", "seq": 0})).await;
    assert_eq!((st, v["ok"].clone()), (StatusCode::OK, json!(true)), "{v}");
    let (_, v, _) = post(&b, json!({"t": "hello", "seq": 0})).await;
    assert_eq!(v["client"], 2);
    let p = poll(&a, 0).await;
    assert_eq!(p["msgs"][0]["t"], "welcome");
    let next = p["next"].as_u64().unwrap();
    let (st, v, _) = post(
        &a,
        json!({"t": "steps", "base": 0, "cseq": 1, "steps": pay(&json!({"n": 1}))}),
    )
    .await;
    assert_eq!((st, v["ok"].clone()), (StatusCode::OK, json!(true)), "{v}");
    let pb = poll(&b, 0).await;
    let kinds: Vec<&str> = pb["msgs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["t"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"welcome"), "{kinds:?}");
    let mut seen = kinds.contains(&"remote");
    if !seen {
        let pb = poll(&b, pb["next"].as_u64().unwrap()).await;
        seen = pb["msgs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["t"] == "remote");
    }
    assert!(seen);
    let pa = poll(&a, next).await;
    let kinds: Vec<&str> = pa["msgs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["t"].as_str().unwrap())
        .collect();
    assert!(
        kinds.contains(&"ack") || kinds.contains(&"joined"),
        "{kinds:?}"
    );
    // without a token the route is closed, and a member that never joined is told so
    let (st, _, _) = call(
        &w.r,
        "GET",
        &format!("/ds/session/{}/steps", a.sid),
        None,
        vec![],
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn coedit_off_refuses_the_channel_and_a_wrong_token_never_joins() {
    let w = world("off", "coedit = false", package("v1", None)).await;
    let a = w.open("a", true).await;
    assert!(
        tokio_tungstenite::connect_async(format!("ws://{}/ds/session/{}/live", w.ws, a.sid))
            .await
            .is_err()
    );
    let w = world("tok", "", package("v1", None)).await;
    let (a, b) = (w.open("a", true).await, w.open("b", true).await);
    // b's token on a's session
    let mut x = w
        .connect(
            &U {
                sid: a.sid.clone(),
                tok: b.tok.clone(),
                user: s("b"),
            },
            0,
        )
        .await;
    assert_eq!(x.next("refused").await["reason"], "unauthorized");
    assert_eq!(a.user, "a");
}

/// WP12 security review S3: a live socket ends with the token it was opened (or renewed) with, not 15 minutes after the hello (a
/// token with seconds left, a stolen one for instance, kept a socket for a quarter of an hour).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_socket_ends_when_its_token_does() {
    let w = world("tokexp", "", package("v1", None)).await;
    let a = w.open("a", true).await;
    let rec = w.ds.load_session(&a.sid).unwrap();
    let minted = convert_api::jwt::now() - docserver::tokens::SESSION_TTL_S + 8;
    let old = U {
        sid: a.sid.clone(),
        tok: w.ds.mint_session_token(&rec, minted),
        user: s("a"),
    };
    let mut ws = w.connect(&old, 0).await;
    ws.next("welcome").await;
    let t = std::time::Instant::now();
    assert_eq!(ws.next("expired").await["reason"], "token");
    assert!(t.elapsed() < Duration::from_secs(20), "{:?}", t.elapsed());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_within_the_grace_does_not_end_the_room() {
    let w = world("grace", "coedit_grace_s = 3", package("v1", None)).await;
    // the client copy path (no engine tool); with the tool the server's own file wins (review M2, `one_user_alone...`)
    w.ds.coedit.set_headless(None);
    let a = w.open("a", true).await;
    let mut wa = w.connect(&a, 0).await;
    wa.next("welcome").await;
    w.callbacks(1).await;
    wa.steps(0, 1, json!({"n": 1})).await;
    wa.next("ack").await;
    // the reloaded page's session is ready before the old page leaves (the slow disk here would eat the grace otherwise)
    let a2 = w.open("a", true).await;
    let v = w.close(&a, Some(1), package("a-final", None)).await;
    assert_eq!(v["callback"], "deferred");
    let mut wa2 = w.connect(&a2, 0).await;
    let wel = wa2.next("welcome").await;
    assert_eq!(
        wel["records"].as_array().unwrap().len(),
        1,
        "the room kept its log"
    );
    tokio::time::sleep(Duration::from_millis(4500)).await;
    assert!(
        w.hrm.callbacks().iter().all(|c| c.status != 2),
        "{:?}",
        ids(&w.hrm.callbacks())
    );
    // when the second leaves for good, the room finishes after the grace
    let v = w.close(&a2, Some(1), package("a2-final", None)).await;
    assert_eq!(v["callback"], "deferred");
    // a's join is the only status 1: the reload's join leaves the editor set as it was
    let cb = w.callbacks(2).await;
    assert_eq!(cb.last().unwrap().status, 2);
    // the callback is recorded before the host has downloaded the file: wait for the bytes
    for _ in 0..200 {
        if w.hrm.object(Kind::File, 7) == Some(package("a2-final", None)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(w.hrm.object(Kind::File, 7), Some(package("a2-final", None)));
}

// ---- the architect review of d2c6eb01 / 7495e58d: every finding has a test here or in room.rs ----

/// C1: viewers and a protected document's refused editors do not hold the final save back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connected_viewer_does_not_stop_the_final_status_2() {
    let w = world("c1", "", package("v1", None)).await;
    // the client copy path (no engine tool); with the tool the server's own file wins (review M2, `one_user_alone...`)
    w.ds.coedit.set_headless(None);
    let (a, v) = (w.open("a", true).await, w.open("watcher", false).await);
    let (mut wa, mut wv) = (w.connect(&a, 0).await, w.connect(&v, 0).await);
    wa.next("welcome").await;
    wv.next("welcome").await;
    wa.steps(0, 1, json!({"n": 1})).await;
    wa.next("ack").await;
    let fin = package("final-a", None);
    let r = w.close(&a, Some(1), fin.clone()).await;
    assert_eq!(
        (r["status"].as_u64(), r["callback"].as_str()),
        (Some(2), Some("ok")),
        "{r}"
    );
    let cb = w.callbacks(2).await;
    assert_eq!(
        ids(&cb),
        [
            (1, vec![s("a")], vec![(1, s("a"))]),
            (2, vec![s("a")], vec![])
        ]
    );
    assert_eq!(
        wv.next("closed").await["t"],
        "closed",
        "the viewer is told the room ended"
    );
    assert_eq!(w.hrm.object(Kind::File, 7), Some(fin));
}

/// C1 variants: a viewer joining in the grace does not cancel the finish, and the closing session's own socket cannot come back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_the_grace_a_viewer_changes_nothing_and_the_closing_session_is_not_let_back() {
    let w = world("c1b", "coedit_grace_s = 2", package("v1", None)).await;
    let (a, v) = (w.open("a", true).await, w.open("watcher", false).await);
    let mut wa = w.connect(&a, 0).await;
    wa.next("welcome").await;
    wa.steps(0, 1, json!({"n": 1})).await;
    wa.next("ack").await;
    let fin = package("final-a", None);
    assert_eq!(
        w.close(&a, Some(1), fin.clone()).await["callback"],
        "deferred"
    );
    let mut wv = w.connect(&v, 0).await;
    wv.next("welcome").await;
    let mut again = w.connect(&a, 0).await;
    // room_closed while the grace runs; unauthorized once the finish has closed the session (a slow disk can eat the 2 s grace)
    let reason = again.next("refused").await["reason"].clone();
    assert!(
        reason == "room_closed" || reason == "unauthorized",
        "no ghost editor: {reason}"
    );
    let cb = w.callbacks(2).await;
    assert_eq!(cb.last().unwrap().status, 2, "{:?}", ids(&cb));
}

/// H1: a second close request, or the idle sweep, during the grace does not lose the status 2.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_close_or_the_idle_sweep_in_the_grace_keeps_the_status_2() {
    let w = world("h1", "coedit_grace_s = 2", package("v1", None)).await;
    // the client copy path (no engine tool); with the tool the server's own file wins (review M2, `one_user_alone...`)
    w.ds.coedit.set_headless(None);
    let a = w.open("a", true).await;
    let mut wa = w.connect(&a, 0).await;
    wa.next("welcome").await;
    wa.steps(0, 1, json!({"n": 1})).await;
    wa.next("ack").await;
    let fin = package("final-a", None);
    assert_eq!(
        w.close(&a, Some(1), fin.clone()).await["callback"],
        "deferred"
    );
    assert_eq!(
        w.close(&a, Some(1), vec![]).await["callback"],
        "deferred",
        "the second close changes nothing"
    );
    let ds = w.ds.clone();
    tokio::task::spawn_blocking(move || ds.close_idle(convert_api::jwt::now() + 3600))
        .await
        .unwrap();
    let cb = w.callbacks(2).await;
    assert_eq!(cb.last().unwrap().status, 2, "{:?}", ids(&cb));
    for _ in 0..200 {
        if w.hrm.object(Kind::File, 7) == Some(fin.clone()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        w.hrm.object(Kind::File, 7),
        Some(fin),
        "with the copy the first close handed over"
    );
}

/// H3 and M11: only an editing member of the room may send a copy, and it must name its seq.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_rooms_editors_may_save_and_every_copy_names_its_seq() {
    let prot = package(
        "v1",
        Some(
            r#"<w:settings><w:documentProtection w:edit="readOnly" w:enforcement="1"/></w:settings>"#,
        ),
    );
    let w = world("h3", "", prot).await;
    let (a, b) = (w.open("a", true).await, w.open("b", true).await);
    let (mut wa, mut wb) = (w.connect(&a, 0).await, w.connect(&b, 0).await);
    wa.next("welcome").await;
    assert_eq!(
        wb.next("welcome").await["edit"],
        json!(false),
        "protected: b only views"
    );
    let post = async |u: &U, route: &str, body: Vec<u8>| {
        call(
            &w.r,
            "POST",
            &format!("/ds/session/{}/{route}", u.sid),
            Some(&u.tok),
            body,
        )
        .await
    };
    // the refused editor holds an edit-permission session, but is no editor of the room
    let (st, v, _) = post(&b, "save?seq=0", package("by-b", None)).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{v}");
    let (st, v, _) = post(&b, "autosave?seq=0", package("by-b", None)).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{v}");
    // the editor: a copy without a seq is not taken either
    let (st, v, _) = post(&a, "save", package("by-a", None)).await;
    assert_eq!(
        (st, v["error"]["code"].as_str()),
        (StatusCode::CONFLICT, Some("catch_up")),
        "{v}"
    );
    let (st, _, _) = post(&a, "autosave", package("by-a", None)).await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert!(
        w.hrm.callbacks().iter().all(|c| c.status != 6),
        "no status 6 reached the host"
    );
    // M11: an edit session that never opened the live channel, while the room exists
    let c = w.open("c", true).await;
    let (st, v, _) = post(&c, "save?seq=0", package("private", None)).await;
    assert_eq!(
        (st, v["error"]["code"].as_str()),
        (StatusCode::CONFLICT, Some("catch_up")),
        "{v}"
    );
    let r = w.close(&c, None, package("private", None)).await;
    assert_eq!(
        (r["status"].clone(), r["callback"].clone()),
        (Value::Null, Value::Null),
        "a private close sends nothing"
    );
    // the editor's own save at the head goes through
    let (st, v, _) = post(&a, "save?seq=0", package("by-a", None)).await;
    assert_eq!(
        (st, v["callback"].as_str()),
        (StatusCode::OK, Some("ok")),
        "{v}"
    );
    assert!(
        w.hrm
            .callbacks()
            .iter()
            .all(|c| c.status == 1 || c.status == 6),
        "{:?}",
        ids(&w.hrm.callbacks())
    );
}

/// M4: acknowledged steps with no engine tool and no whole copy are never reported as "closed without changes".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acknowledged_steps_without_a_final_copy_never_end_as_status_4() {
    let w = world("m4", "", package("v1", None)).await;
    w.ds.coedit.set_headless(None);
    let a = w.open("a", true).await;
    let mut wa = w.connect(&a, 0).await;
    wa.next("welcome").await;
    wa.steps(0, 1, json!({"n": 1})).await;
    wa.next("ack").await;
    drop(wa);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let ds = w.ds.clone();
    tokio::task::spawn_blocking(move || ds.close_idle(convert_api::jwt::now() + 3600))
        .await
        .unwrap();
    let cb = w.callbacks(2).await;
    assert_eq!(cb.last().unwrap().status, 2, "{:?}", ids(&cb));
}

/// M5: the closing editor's copy is kept as the recovery copy at once, so a restart in the grace does not lose it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_closing_copy_is_stored_before_the_grace_starts() {
    let w = world("m5", "coedit_grace_s = 3", package("v1", None)).await;
    let a = w.open("a", true).await;
    let mut wa = w.connect(&a, 0).await;
    wa.next("welcome").await;
    wa.steps(0, 1, json!({"n": 1})).await;
    wa.next("ack").await;
    assert_eq!(
        w.close(&a, Some(1), package("final-a", None)).await["callback"],
        "deferred"
    );
    assert!(w.ds.load_session(&a.sid).unwrap().autosave.is_some());
}

/// M9: status 1 only when the set of connected editors changes: a second tab of the same user adds nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_1_is_sent_only_when_the_set_of_editors_changes() {
    let w = world("m9", "", package("v1", None)).await;
    let (t1, t2) = (w.open("same", true).await, w.open("same", true).await);
    let mut w1 = w.connect(&t1, 0).await;
    w1.next("welcome").await;
    w.callbacks(1).await;
    let mut w2 = w.connect(&t2, 0).await;
    w2.next("welcome").await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(
        ids(&w.hrm.callbacks()),
        [(1, vec![s("same")], vec![(1, s("same"))])]
    );
}

#[test]
fn the_envelope_base64_helper_is_linked() {
    // keeps the dev-dependency honest: the host tokens above are plain base64url JWTs
    assert!(
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(b"x")
            .len()
            == 2
    );
}

/// p9-web review H1: an editor that is not the last one closes with a copy (edits its page may not have sent): the copy is kept (a
/// version of its own session, audited), never dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_from_an_editor_that_is_not_the_last_is_kept() {
    let w = world("h1copy", "", package("v1", None)).await;
    let (a, b) = (w.open("a", true).await, w.open("b", true).await);
    let (mut wa, mut wb) = (w.connect(&a, 0).await, w.connect(&b, 0).await);
    wa.next("welcome").await;
    wb.next("welcome").await;
    wa.steps(0, 1, json!({"n": 1})).await;
    wa.next("ack").await;
    let before = w.ds.load_session(&a.sid).unwrap().versions.len();
    let r = w.close(&a, Some(1), package("a-final-unsent", None)).await;
    assert_eq!(r["status"], Value::Null, "b still edits: no callback for a");
    let rec = w.ds.load_session(&a.sid).unwrap();
    assert_eq!(
        rec.versions.len(),
        before + 1,
        "the copy became a version of a's session"
    );
    assert_eq!(
        rec.autosave.as_ref().and_then(|x| x.seq),
        Some(1),
        "with the seq it holds"
    );
}

/// p9-web review M1: without the engine tool the room's final file is the newest candidate by seq: a save at the head beats the
/// room's original file when the last editor closes without a copy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_the_engine_tool_the_final_file_is_the_newest_save() {
    let w = world("m1saved", "", package("v1", None)).await;
    w.ds.coedit.set_headless(None);
    let a = w.open("a", true).await;
    let mut wa = w.connect(&a, 0).await;
    wa.next("welcome").await;
    wa.steps(0, 1, json!({"n": 1})).await;
    wa.next("ack").await;
    let (st, v, _) = call(
        &w.r,
        "POST",
        &format!("/ds/session/{}/save?seq=1", a.sid),
        Some(&a.tok),
        package("saved-a", None),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let saved = v["sha256"].as_str().unwrap().to_string();
    let n = w.ds.load_session(&a.sid).unwrap().versions.len();
    // the last editor closes without a copy (a page whose copy was too large for the keepalive close)
    w.close(&a, None, vec![]).await;
    let cb = w.callbacks(3).await;
    assert_eq!(cb.last().unwrap().status, 2, "{:?}", ids(&cb));
    let rec = w.ds.load_session(&a.sid).unwrap();
    assert_eq!(
        rec.versions.len(),
        n,
        "the saved version is the final file: no older file was promoted over it"
    );
    assert_eq!(rec.versions.last().unwrap().sha256, saved);
}

/// WP8 (PLAN 10.2): a commenting session sends its own comment (stamped by the server), and a forged author or a text step is refused,
/// audited, and ends that session's socket; the editors in the room are not disturbed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_commenting_session_is_stamped_and_a_forgery_is_refused_audited_and_closed() {
    let w = world("wp8", "", package("v1", None)).await;
    let (a, c) = (w.open("alice", true).await, w.open_commenter("carol").await);
    let mut wa = w.connect(&a, 0).await;
    wa.next("welcome").await;
    let mut wc = w.connect(&c, 0).await;
    let wel = wc.next("welcome").await;
    assert_eq!(
        (
            wel["edit"].clone(),
            wel["level"].clone(),
            wel["name"].clone()
        ),
        (json!(true), json!("comment"), json!("Name of carol"))
    );
    let id = wel["client"].as_u64().unwrap() << 21;
    let comment = |author: &str, date: &str| json!({"commentSet": {"id": id + 1, "c": {"author": author, "initials": "C", "date": date, "parent": null, "resolved": false, "part": id + 900}}});
    let send = |cseq: u64, base: u64, steps: Value| json!({"t": "steps", "base": base, "cseq": cseq, "prev": cseq - 1, "steps": {"v": 1, "steps": [steps]}});
    wc.send(send(1, 0, comment("Name of carol", "1999-01-01T00:00:00Z")))
        .await;
    let ack = wc.next("ack").await;
    let c1 = &ack["steps"]["steps"][0]["commentSet"]["c"];
    assert_eq!(c1["author"], "Name of carol");
    assert_ne!(
        c1["date"], "1999-01-01T00:00:00Z",
        "the server's time, not the client's"
    );
    let rem = wa.next("remote").await;
    assert_eq!(
        rem["records"][0]["steps"]["steps"][0]["commentSet"]["c"]["date"], c1["date"],
        "the editors get the stamped form"
    );
    // a forged author: refused, then the socket ends
    wc.send(send(2, 1, comment("Name of alice", "2000-01-01T00:00:00Z")))
        .await;
    assert_eq!(wc.next("refused").await["reason"], "forged");
    assert_eq!(wc.next("error").await["reason"], "forged");
    assert!(
        matches!(
            wc.s.next().await,
            None | Some(Ok(Message::Close(_))) | Some(Err(_))
        ),
        "the socket ends"
    );
    // typing is not a comment (a second connection of the same session): refused and closed too
    let mut wc = w.connect(&c, 1).await;
    wc.next("welcome").await;
    wc.send(send(
        2,
        1,
        json!({"textIns": {"s": "body", "p": [0], "off": 0, "text": "x", "runs": [{"len": 1}]}}),
    ))
    .await;
    assert_eq!(wc.next("refused").await["reason"], "forbidden");
    assert_eq!(wc.next("error").await["reason"], "forbidden");
    let audit = std::fs::read_to_string(w.dir.join("data/audit.jsonl")).unwrap();
    let lines: Vec<&str> = audit
        .lines()
        .filter(|l| l.contains("coedit.refused"))
        .collect();
    assert!(
        lines.iter().any(|l| l.contains("forged")) && lines.iter().any(|l| l.contains("forbidden")),
        "{lines:?}"
    );
    wa.steps(1, 1, json!({"n": 1})).await;
    assert_eq!(wa.next("ack").await["seq"], 2, "the editor goes on");
}

/// Security review L2: a room only comment sessions joined still finishes when the last of them closes: the comments made are in the
/// final file the host gets (status 2), the room does not stay behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_last_commenter_closing_finishes_a_room_nobody_edits() {
    let w = world("l2", "", package("v1", None)).await;
    let (c1, c2) = (
        w.open_commenter("carol").await,
        w.open_commenter("dave").await,
    );
    let mut w1 = w.connect(&c1, 0).await;
    let id = w1.next("welcome").await["client"].as_u64().unwrap() << 21;
    let mut w2 = w.connect(&c2, 0).await;
    w2.next("welcome").await;
    let comment = json!({"commentSet": {"id": id + 1, "c": {"author": "Name of carol", "initials": "C", "date": "x", "parent": null, "resolved": false, "part": id + 900}}});
    w1.send(json!({"t": "steps", "base": 0, "cseq": 1, "prev": 0, "steps": {"v": 1, "steps": [comment]}}))
        .await;
    w1.next("ack").await;
    // one commenter is still connected: the room stays
    let r1 = w.close(&c1, Some(1), vec![]).await;
    assert!(r1["status"].is_null(), "{r1}");
    assert!(w.hrm.received().is_empty());
    let r = w.close(&c2, Some(1), vec![]).await;
    assert_eq!(r["status"], 2, "{r}");
    assert_eq!(w.callbacks(1).await[0].status, 2);
    assert_ne!(
        w.hrm.object(Kind::File, 7),
        Some(package("v1", None)),
        "the file holds the comment"
    );
}

/// S9: the room decides "protected" the engine's way: settings found by relationship (any part name), any enforcement value but 0/false/off.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn protection_is_read_through_the_rels_with_the_engines_rule() {
    let cases = [
        ("word/custom-settings.xml", "1", true),
        ("word/settings.xml", "True", true),
        ("word/settings.xml", "0", false),
        ("word/settings.xml", "false", false),
        ("word/settings.xml", "off", false),
    ];
    for (i, (part, v, prot)) in cases.into_iter().enumerate() {
        let s = format!(
            r#"<w:settings><w:documentProtection w:edit="readOnly" w:enforcement="{v}"/></w:settings>"#
        );
        let w = world(&format!("s9-{i}"), "", package_with("v1", Some((part, &s)))).await;
        let (a, b) = (w.open("a", true).await, w.open("b", true).await);
        let mut wa = w.connect(&a, 0).await;
        wa.next("welcome").await;
        let mut wb = w.connect(&b, 0).await;
        assert_eq!(
            wb.next("welcome").await["edit"],
            json!(!prot),
            "{part} enforcement={v}"
        );
    }
}

/// S10: a restore does not reach a live room's log and the room's final file would overwrite it, so it is refused (409) while the key has
/// a room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn history_restore_is_refused_while_the_key_has_a_live_room() {
    let w = world("s10", "", package("v1", None)).await;
    w.ds.coedit.set_headless(None);
    let a = w.open("a", true).await;
    let restore = async || {
        call(
            &w.r,
            "POST",
            &format!("/ds/session/{}/history/1/restore", a.sid),
            Some(&a.tok),
            vec![],
        )
        .await
    };
    let mut wa = w.connect(&a, 0).await;
    wa.next("welcome").await;
    let (st, v, _) = restore().await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
}

/// S11: a client that reconnects in a loop makes the host hear about the editors once, not twice per reconnect.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reconnect_loop_sends_a_couple_of_status_1_callbacks() {
    let w = world("s11", "", package("v1", None)).await;
    w.ds.coedit.set_headless(None);
    let (a, b) = (w.open("a", true).await, w.open("b", true).await);
    let mut wa = w.connect(&a, 0).await;
    wa.next("welcome").await;
    let mut wb = w.connect(&b, 0).await;
    wb.next("welcome").await;
    w.callbacks(2).await;
    for _ in 0..8 {
        drop(wb);
        wb = w.connect(&b, 0).await;
        wb.next("welcome").await;
    }
    tokio::time::sleep(Duration::from_secs(4)).await;
    let cb = w.hrm.callbacks();
    assert!(cb.iter().all(|c| c.status == 1), "{cb:?}");
    assert!(cb.len() <= 4, "{} callbacks: {cb:?}", cb.len());
}

/// The engine tool counting its runs, each taking a moment.
struct Slow(Arc<std::sync::atomic::AtomicUsize>);

impl HeadlessApply for Slow {
    fn apply(
        &self,
        ft: &str,
        base: &[u8],
        base_model: bool,
        steps: &[Box<RawValue>],
        out_model: bool,
    ) -> Result<Vec<u8>, String> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(300));
        Double.apply(ft, base, base_model, steps, out_model)
    }
}

/// Review A1: saves flooding one room run the engine once per head, one at a time, so they cannot hold the server's slots from other
/// rooms.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_save_flood_in_one_room_runs_the_engine_once_per_head() {
    let w = world("flood", "", package("v1", None)).await;
    let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    w.ds.coedit.set_headless(Some(Arc::new(Slow(runs.clone()))));
    let a = w.open("a", true).await;
    let mut wa = w.connect(&a, 0).await;
    wa.next("welcome").await;
    wa.steps(0, 1, json!({"n": 1})).await;
    wa.next("ack").await;
    let hs: Vec<_> = (0..8)
        .map(|_| {
            let (r, sid, tok) = (w.r.clone(), a.sid.clone(), a.tok.clone());
            tokio::spawn(async move {
                call(
                    &r,
                    "POST",
                    &format!("/ds/session/{sid}/save?seq=1"),
                    Some(&tok),
                    package("x", None),
                )
                .await
            })
        })
        .collect();
    for h in hs {
        let (st, v, _) = h.await.unwrap();
        assert_eq!(st, StatusCode::OK, "{v}");
    }
    assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 1);
    // a new step is a new head: one more run
    wa.steps(1, 2, json!({"n": 2})).await;
    wa.next("ack").await;
    let (st, v, _) = call(
        &w.r,
        "POST",
        &format!("/ds/session/{}/save?seq=2", a.sid),
        Some(&a.tok),
        package("x", None),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 2);
}

/// Review A3: the long-poll body is read only after the token, and capped at the step limit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_steps_body_is_read_after_its_token_and_capped() {
    let w = world("stepsbody", "", package("v1", None)).await;
    let a = w.open("a", true).await;
    let uri = format!("/ds/session/{}/steps", a.sid);
    let (st, ..) = call(&w.r, "POST", &uri, None, vec![b' '; 1_500_000]).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, ..) = call(&w.r, "POST", &uri, Some(&a.tok), vec![b' '; 1_500_000]).await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
}
