//! Real-time client (PLAN 4.1 real-time mode): one editor process against `p9-server` over a real WebSocket, the seeded
//! random editor in wall-clock time, latency and jitter injected on both directions, one disconnect window.
//!
//!   rt <a|b> <ws://host:port> <client id> <minutes> <seed> <base.json> <out.json> [offline_start_s offline_dur_s]
//!
//! After the editing period the client waits until it is idle and nothing arrived for 15 s, then writes its model and
//! counters to <out.json>.
use std::collections::VecDeque;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;
use wordcraft_doc::Document;
use wordcraft_engine::Session;

use crate::cands::{APeer, BPeer};
use crate::editor::Editor;
use crate::rng::Rng;
use crate::sim::Peer;

pub fn main(a: &[String]) {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(run(a));
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(url: &str, id: u32) -> Ws {
    loop {
        match tokio_tungstenite::connect_async(format!("{url}/ws/{id}")).await {
            Ok((s, _)) => return s,
            Err(_) => tokio::time::sleep(Duration::from_millis(300)).await,
        }
    }
}

async fn run(a: &[String]) {
    let cand = a[0].clone();
    let url = a[1].clone();
    let id: u32 = a[2].parse().unwrap();
    let minutes: f64 = a[3].parse().unwrap();
    let seed: u64 = a[4].parse().unwrap();
    let base: Document = serde_json::from_slice(&std::fs::read(&a[5]).unwrap()).unwrap();
    let out_path = a[6].clone();
    let offline: Option<(f64, f64)> = a.get(7).and_then(|s| s.parse().ok()).zip(a.get(8).and_then(|s| s.parse().ok()));

    let mut rng = Rng::new(seed ^ 0x5151);
    let lat = Duration::from_micros(rng.range(10_000, 200_001));
    let mut peer: Box<dyn Peer> = if cand == "a" { Box::new(APeer { c: p9_crdt::Client::new(id, &[]) }) } else { Box::new(BPeer::new(id, &base)) };
    let mut sess = Session::new(base.clone());
    let mut ed = Editor::new(seed.wrapping_mul(31).wrapping_add(id as u64), id + 1);

    let start = Instant::now();
    let end_edit = start + Duration::from_secs_f64(minutes * 60.0);
    let (off_at, on_at) = match offline {
        Some((s, d)) => (Some(start + Duration::from_secs_f64(s)), Some(start + Duration::from_secs_f64(s + d))),
        None => (None, None),
    };
    let mut ws: Option<Ws> = Some(connect(&url, id).await);
    peer.connected();
    // A joins by sync: wait for the room's state before editing (the model is rebuilt from it)
    let mut synced = cand != "a";
    let (mut up_q, mut down_q): (VecDeque<(Instant, Vec<u8>)>, VecDeque<(Instant, Vec<u8>)>) = (VecDeque::new(), VecDeque::new());
    let (mut bytes_up, mut bytes_down, mut msgs_up, mut msgs_down, mut edits) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut next_edit = start + Duration::from_millis(500);
    let mut last_rx = Instant::now();
    let jitter = |rng: &mut Rng| lat + Duration::from_micros((lat.as_micros() as f64 * 0.3 * rng.below(1000) as f64 / 1000.0) as u64);
    loop {
        let now = Instant::now();
        // the disconnect window
        if let (Some(off), Some(on)) = (off_at, on_at) {
            if ws.is_some() && now >= off && now < on {
                if let Some(mut s) = ws.take() {
                    let _ = s.close(None).await;
                }
                up_q.clear();
                down_q.clear();
                peer.disconnected();
                eprintln!("client {id}: offline at {:.0} s", (now - start).as_secs_f64());
            } else if ws.is_none() && now >= on {
                ws = Some(connect(&url, id).await);
                peer.connected();
                eprintln!("client {id}: online again at {:.0} s", (now - start).as_secs_f64());
            }
        }
        // queue what the peer wants to send (only while connected)
        if ws.is_some() {
            let mut t = up_q.back().map(|x| x.0).unwrap_or(now);
            for m in peer.outgoing() {
                t = t.max(now + jitter(&mut rng));
                up_q.push_back((t, m));
            }
        }
        // an edit is due
        if synced && now < end_edit && now >= next_edit {
            let before = sess.doc.clone();
            ed.act(&mut sess);
            let cap = p9_core::capture(&before, &sess.doc);
            if !cap.steps.is_empty() {
                peer.local(&before, cap.steps);
            }
            edits += 1;
            let think = if ed.rng.chance(0.7) { ed.rng.range(100, 300) } else { ed.rng.range(1000, 10_000) };
            next_edit = now + Duration::from_millis(think);
            continue;
        }
        // done: idle, nothing queued, nothing heard for 15 s, editing over
        if now >= end_edit && ws.is_some() && peer.idle() && up_q.is_empty() && down_q.is_empty() && now - last_rx > Duration::from_secs(15) {
            break;
        }
        // wait for the next thing: a send due, a delivery due, an edit due, a message, or 50 ms
        let mut wake = now + Duration::from_millis(50);
        for t in [up_q.front().map(|x| x.0), down_q.front().map(|x| x.0), Some(next_edit).filter(|_| synced && now < end_edit)].into_iter().flatten() {
            wake = wake.min(t);
        }
        let msg = match ws.as_mut() {
            Some(s) => {
                tokio::select! {
                    m = s.next() => m,
                    _ = tokio::time::sleep_until(wake) => None,
                }
            }
            None => {
                tokio::time::sleep_until(wake).await;
                None
            }
        };
        if let Some(Ok(m)) = msg {
            let b = match m {
                Message::Text(t) => t.as_bytes().to_vec(),
                Message::Binary(b) => b.to_vec(),
                _ => Vec::new(),
            };
            if !b.is_empty() {
                let t = down_q.back().map(|x| x.0).unwrap_or(now).max(Instant::now() + jitter(&mut rng));
                down_q.push_back((t, b));
            }
        }
        let now = Instant::now();
        while down_q.front().is_some_and(|x| x.0 <= now) {
            let (_, m) = down_q.pop_front().unwrap();
            bytes_down += m.len() as u64;
            msgs_down += 1;
            last_rx = now;
            if synced {
                peer.on_msg(&m, &mut sess.doc);
                sess.clamp_selection();
            } else {
                let mut tmp = Document::new();
                peer.on_msg(&m, &mut tmp);
            }
            if !synced {
                // first sync answer from the room
                if let Some(d) = peer.extra_docs().pop()
                    && !d.body.is_empty()
                {
                    sess.doc = d;
                    synced = true;
                    eprintln!("client {id}: synced, model equals the base: {}", sess.doc == base);
                }
            }
        }
        while up_q.front().is_some_and(|x| x.0 <= now) {
            let (_, m) = up_q.pop_front().unwrap();
            let Some(s) = ws.as_mut() else { break };
            bytes_up += m.len() as u64;
            msgs_up += 1;
            let msg = if cand == "a" { Message::Binary(m.into()) } else { Message::Text(String::from_utf8(m).unwrap_or_default().into()) };
            if s.send(msg).await.is_err() {
                eprintln!("client {id}: send failed");
            }
        }
    }
    let (dropped, dropped_text, failures, normalizations) = peer.counters();
    let out = serde_json::json!({
        "client": id, "cand": cand, "edits": edits, "bytes_up": bytes_up, "bytes_down": bytes_down, "msgs_up": msgs_up, "msgs_down": msgs_down,
        "dropped": dropped, "dropped_text": dropped_text, "apply_failures": failures, "normalizations": normalizations,
        "seconds": start.elapsed().as_secs_f64(), "lat_ms": lat.as_millis() as u64, "told": peer.told(),
        "doc": sess.doc, "kinds": ed.kinds,
    });
    std::fs::write(&out_path, out.to_string()).unwrap();
    eprintln!("client {id}: done, {edits} edits, up {bytes_up} B, down {bytes_down} B");
}

/// `rtcheck <server dump.json> <client out.json>...`: every model equal (M1) and document.xml equal byte for byte.
pub fn check(a: &[String]) {
    let mut docs = Vec::new();
    let server: serde_json::Value = serde_json::from_slice(&std::fs::read(&a[0]).unwrap()).unwrap();
    docs.push(("server".to_string(), serde_json::from_value::<Document>(server["doc"].clone()).unwrap()));
    for f in &a[1..] {
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(f).unwrap()).unwrap();
        println!(
            "client {}: edits {} up {} B down {} B msgs up {} down {} dropped {} (with text {}) failures {} normalizations {} lat {} ms, {:.0} s",
            v["client"], v["edits"], v["bytes_up"], v["bytes_down"], v["msgs_up"], v["msgs_down"], v["dropped"], v["dropped_text"], v["apply_failures"], v["normalizations"], v["lat_ms"], v["seconds"].as_f64().unwrap_or(0.0)
        );
        docs.push((f.clone(), serde_json::from_value::<Document>(v["doc"].clone()).unwrap()));
    }
    let eq = docs.iter().all(|(_, d)| *d == docs[0].1);
    let xml: Vec<Option<Vec<u8>>> = docs.iter().map(|(_, d)| crate::sim::document_xml(d)).collect();
    let xml_eq = xml.iter().all(|x| x.is_some() && *x == xml[0]);
    println!("server stats: {}", server["stats"]);
    println!("CONVERGED models={eq} document.xml={xml_eq} ({} replicas + server; body blocks {})", docs.len() - 1, docs[0].1.body.len());
    if !eq {
        for (n, d) in &docs[1..] {
            if *d != docs[0].1 {
                println!("  {n}: {}", crate::sim::first_diff(&docs[0].1, d));
            }
        }
    }
}
