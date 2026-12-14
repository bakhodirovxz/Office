//! Synthetic fixtures (no corpus): built with the engine's own commands, then runs normalised (both candidates start from the
//! same normalised base, so a replica rebuilt from the CRDT and the original compare equal).
use serde_json::json;
use wordcraft_doc::{Document, Pos, StoryRef};
use wordcraft_engine::Session;
use wordcraft_engine::Selection;

const WORDS: &[&str] = &[
    "hujjat", "bo'lim", "kitob", "maktab", "o'quvchi", "shahar", "yangi", "katta", "kichik", "daryo", "tog'", "bahor", "kuz", "ish", "reja", "hisobot",
    "jadval", "ma'lumot", "tahrir", "xodim", "bosqich", "natija", "loyiha", "muddat", "tashkilot", "qaror", "buyruq", "ariza",
];

fn sentence(i: usize, n: usize) -> String {
    let mut s: Vec<&str> = (0..n).map(|k| WORDS[(i * 7 + k * 5) % WORDS.len()]).collect();
    let first = s[0].to_string();
    let mut c = first.chars();
    let cap: String = c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
    s[0] = Box::leak(cap.into_boxed_str());
    s.join(" ") + "."
}

pub fn run(s: &mut Session, id: &str, v: serde_json::Value) {
    if let Err(e) = s.run(id, &v) {
        panic!("fixture {id}: {e}");
    }
}

fn select(s: &mut Session, p: usize, a: usize, b: usize) {
    s.sel = Selection { anchor: Pos::body(p, a), focus: Pos::body(p, b) };
}

/// Eight paragraphs, a heading, some bold and italic words.
pub fn text_doc() -> Document {
    let mut d = Document::from_text(&(0..8).map(|i| sentence(i, 9)).collect::<Vec<_>>().join("\n"));
    d.normalize_runs();
    let mut s = Session::new(d);
    select(&mut s, 0, 0, 0);
    run(&mut s, "para.heading1", json!({}));
    for p in [1, 3, 5] {
        select(&mut s, p, 0, 6);
        run(&mut s, "format.bold", json!({}));
        select(&mut s, p, 10, 18);
        run(&mut s, "format.italic", json!({}));
    }
    finish(s.doc)
}

/// Three paragraphs, a 3 x 3 table with text, two paragraphs.
pub fn table_doc() -> Document {
    let d = Document::from_text(&(0..5).map(|i| sentence(i + 3, 7)).collect::<Vec<_>>().join("\n"));
    let mut s = Session::new(d);
    s.sel = Selection::caret(Pos::body(2, s.doc.para(StoryRef::Body, &wordcraft_doc::Path::top(2)).map(|p| p.len()).unwrap_or(0)));
    run(&mut s, "insert.table", json!({"rows": 3, "cols": 3}));
    // type into every cell
    let paths = s.doc.para_paths(StoryRef::Body);
    for (k, p) in paths.iter().filter(|p| p.0.len() > 1).enumerate() {
        s.sel = Selection::caret(Pos::new(StoryRef::Body, p.clone(), 0));
        run(&mut s, "text.insert", json!({"text": format!("{} {}", WORDS[k % WORDS.len()], k)}));
    }
    finish(s.doc)
}

/// Five paragraphs with two comments.
pub fn comments_doc() -> Document {
    let d = Document::from_text(&(0..5).map(|i| sentence(i + 11, 10)).collect::<Vec<_>>().join("\n"));
    let mut s = Session::new(d);
    select(&mut s, 1, 5, 25);
    run(&mut s, "review.newComment", json!({"text": "Birinchi izoh"}));
    select(&mut s, 3, 0, 15);
    run(&mut s, "review.newComment", json!({"text": "Ikkinchi izoh"}));
    finish(s.doc)
}

pub fn finish(mut d: Document) -> Document {
    d.normalize_runs();
    d.ensure_nonempty();
    d
}

pub fn small() -> Vec<(&'static str, Document)> {
    vec![("text", text_doc()), ("table", table_doc()), ("comments", comments_doc())]
}

pub fn load(path: &str) -> Document {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    finish(wordcraft_docx::read(&bytes).unwrap_or_else(|e| panic!("{path}: {e}")))
}
