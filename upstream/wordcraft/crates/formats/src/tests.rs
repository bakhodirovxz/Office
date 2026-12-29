//! Round trips through every format, malformed input and fuzzing.

use std::sync::Arc;

use wordcraft_doc::para::InlineObject;
use wordcraft_doc::{Align, Block, CharProps, Document, Paragraph, Table, para_block};

use crate::model::{self, FBlock, Flow, Fmt, Inline, Kind, Para};
use crate::{export, import};

/// A small PNG made with the image crate.
fn png() -> Vec<u8> {
    let img = image::RgbaImage::from_fn(8, 4, |x, _| image::Rgba([(x * 30) as u8, 80, 160, 255]));
    let mut buf = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png).unwrap();
    buf
}

/// Headings, formatted runs, a link, nested lists, a table, a quote, code and a picture.
fn sample() -> Document {
    let mut d = Document::new();
    d.core.title = "Sample Title".into();
    d.core.creator = "Ada Writer".into();
    let mut blocks = Vec::new();
    blocks.push(para_block(Paragraph::with_text("Main Heading", CharProps::default()).styled("Heading1")));
    let mut p = Paragraph::with_text("Plain ", CharProps::default());
    let n = p.len();
    p.insert_text(n, "bold", &CharProps { bold: Some(true), ..Default::default() }).unwrap();
    let n = p.len();
    p.insert_text(n, " and ", &CharProps::default()).unwrap();
    let n = p.len();
    p.insert_text(n, "italic", &CharProps { italic: Some(true), ..Default::default() }).unwrap();
    let n = p.len();
    p.insert_text(n, " then ", &CharProps::default()).unwrap();
    let n = p.len();
    p.insert_text(n, "a link", &CharProps { link: Some("https://example.com/x".into()), ..Default::default() }).unwrap();
    let n = p.len();
    p.insert_text(n, ".", &CharProps::default()).unwrap();
    blocks.push(para_block(p));
    blocks.push(para_block(Paragraph::with_text("Second Level", CharProps::default()).styled("Heading2")));
    let bul = d.numbering.add_list(wordcraft_doc::ListKind::Bullet);
    let num = d.numbering.add_list(wordcraft_doc::ListKind::Numbered);
    for (t, nm, lvl) in [("first bullet", bul, 0u8), ("second bullet", bul, 0), ("nested bullet", bul, 1)] {
        let mut q = Paragraph::with_text(t, CharProps::default()).styled("ListParagraph");
        q.props.numbering = Some(wordcraft_doc::props::NumRef { num: nm, level: lvl });
        blocks.push(para_block(q));
    }
    blocks.push(para_block(Paragraph::with_text("Between lists", CharProps::default())));
    for t in ["step one", "step two"] {
        let mut q = Paragraph::with_text(t, CharProps::default()).styled("ListParagraph");
        q.props.numbering = Some(wordcraft_doc::props::NumRef { num, level: 0 });
        blocks.push(para_block(q));
    }
    let mut t = Table::new(2, 2, 400.0);
    for (r, c, s) in [(0, 0, "Name"), (0, 1, "Value"), (1, 0, "alpha"), (1, 1, "42")] {
        t.rows[r].cells[c].blocks = vec![para_block(Paragraph::with_text(s, CharProps::default()))];
    }
    blocks.push(Arc::new(Block::Table(t)));
    blocks.push(para_block(Paragraph::with_text("A wise quote", CharProps::default()).styled("Quote")));
    let mut c = Paragraph::with_text("Centered text", CharProps::default());
    c.props.align = Some(Align::Center);
    blocks.push(para_block(c));
    let key = d.add_media(png(), "png");
    let mut ip = Paragraph::with_text("Picture: ", CharProps::default());
    let n = ip.len();
    ip.insert_object(
        n,
        InlineObject::Image { media: key, w: 60.0, h: 30.0, alt: "tiny".into(), float: Default::default(), crop: [0.0; 4], ole: None },
        &CharProps::default(),
    )
    .unwrap();
    blocks.push(para_block(ip));
    blocks.push(para_block(Paragraph::with_text("The end", CharProps::default())));
    d.body = blocks;
    d
}

fn flat(doc: &Document) -> Vec<FBlock> {
    model::from_doc(doc).blocks
}

fn para_texts(doc: &Document) -> Vec<String> {
    fn walk(b: &[FBlock], out: &mut Vec<String>) {
        for x in b {
            match x {
                FBlock::Para(p) => {
                    let t = p.text();
                    if !t.trim().is_empty() {
                        out.push(t.trim().to_string());
                    }
                }
                FBlock::Table(t) => {
                    for r in &t.rows {
                        for c in r {
                            walk(&c.blocks, out);
                        }
                    }
                }
            }
        }
    }
    let mut v = Vec::new();
    walk(&flat(doc), &mut v);
    v
}

fn find_para<'a>(b: &'a [FBlock], text: &str) -> Option<&'a model::Para> {
    b.iter().find_map(|x| match x {
        FBlock::Para(p) if p.text().trim() == text => Some(p),
        _ => None,
    })
}

fn check_round_trip(ext: &str, rich: bool) {
    let d = sample();
    let bytes = export(ext, &d).expect("handled").expect("export");
    let back = import(ext, &bytes).expect("handled").unwrap_or_else(|e| panic!("{ext}: {e}"));
    let texts = para_texts(&back);
    for want in [
        "Main Heading",
        "Second Level",
        "first bullet",
        "second bullet",
        "nested bullet",
        "step one",
        "step two",
        "Name",
        "Value",
        "alpha",
        "42",
        "A wise quote",
        "Centered text",
        "The end",
    ] {
        assert!(texts.iter().any(|t| if rich { t.ends_with(want) } else { t.contains(want) }), "{ext}: missing {want:?} in {texts:?}");
    }
    let joined = texts.join("\n");
    assert!(joined.contains("Plain bold and italic then a link."), "{ext}: {joined}");
    if !rich {
        return;
    }
    let b = flat(&back);
    assert_eq!(find_para(&b, "Main Heading").map(|p| p.kind), Some(Kind::Heading(1)), "{ext}");
    assert_eq!(find_para(&b, "Second Level").map(|p| p.kind), Some(Kind::Heading(2)), "{ext}");
    assert_eq!(find_para(&b, "A wise quote").map(|p| p.kind), Some(Kind::Quote), "{ext}");
    if ext != "md" {
        assert_eq!(find_para(&b, "Centered text").and_then(|p| p.align), Some(Align::Center), "{ext}");
    }
    let fb = find_para(&b, "first bullet").and_then(|p| p.list).expect("list");
    assert!(!fb.ordered && fb.level == 0, "{ext}");
    let nb = find_para(&b, "nested bullet").and_then(|p| p.list).expect("nested");
    assert_eq!(nb.level, 1, "{ext}");
    let s1 = find_para(&b, "step one").and_then(|p| p.list).expect("numbered");
    assert!(s1.ordered, "{ext}");
    assert!(find_para(&b, "Between lists").is_some_and(|p| p.list.is_none()), "{ext}");
    let body = find_para(&b, "Plain bold and italic then a link.").expect("para");
    let has = |t: &str, f: &dyn Fn(&model::Fmt) -> bool| body.inlines.iter().any(|i| matches!(i, model::Inline::Text(x, fm) if x == t && f(fm)));
    assert!(has("bold", &|f| f.bold && !f.italic), "{ext}: {:?}", body.inlines);
    assert!(has("italic", &|f| f.italic && !f.bold), "{ext}");
    assert!(has("a link", &|f| f.link.as_deref() == Some("https://example.com/x")), "{ext}: {:?}", body.inlines);
    let table = b.iter().find_map(|x| if let FBlock::Table(t) = x { Some(t) } else { None }).expect("table");
    assert_eq!(table.rows.len(), 2, "{ext}");
    assert_eq!(table.rows[1].iter().map(|c| c.text()).collect::<Vec<_>>(), vec!["alpha", "42"], "{ext}");
}

/// Two bullets directly followed by two numbered items.
fn bullets_then_numbers() -> Document {
    let mut d = Document::new();
    let bul = d.numbering.add_list(wordcraft_doc::ListKind::Bullet);
    let num = d.numbering.add_list(wordcraft_doc::ListKind::Numbered);
    let mut blocks = Vec::new();
    for (t, nm) in [("dot one", bul), ("dot two", bul), ("num one", num), ("num two", num)] {
        let mut q = Paragraph::with_text(t, CharProps::default()).styled("ListParagraph");
        q.props.numbering = Some(wordcraft_doc::props::NumRef { num: nm, level: 0 });
        blocks.push(para_block(q));
    }
    d.body = blocks;
    d
}

#[test]
fn numbered_list_after_bullets_keeps_its_kind() {
    let d = bullets_then_numbers();
    for ext in ["odt", "rtf"] {
        let bytes = export(ext, &d).expect("handled").expect("export");
        let back = import(ext, &bytes).expect("handled").expect("import");
        let b = flat(&back);
        let kind = |t: &str| find_para(&b, t).and_then(|p| p.list).map(|l| l.ordered);
        assert_eq!(kind("dot two"), Some(false), "{ext}");
        assert_eq!(kind("num one"), Some(true), "{ext}");
        assert_eq!(kind("num two"), Some(true), "{ext}");
    }
    let md = String::from_utf8(export("md", &d).expect("handled").expect("export")).unwrap();
    assert!(md.contains("1. num one") && md.contains("2. num two"), "{md}");
}

#[test]
fn markdown_list_items_that_start_like_blocks_keep_their_text() {
    for text in ["---", "--", "1. Intro", "# Agenda", "ordinary item"] {
        let mut d = Document::new();
        let bul = d.numbering.add_list(wordcraft_doc::ListKind::Bullet);
        let mut p = Paragraph::with_text(text, CharProps::default()).styled("ListParagraph");
        p.props.numbering = Some(wordcraft_doc::props::NumRef { num: bul, level: 0 });
        d.body = vec![para_block(p)];
        let bytes = export("md", &d).unwrap().unwrap();
        let blocks = flat(&import("md", &bytes).unwrap().unwrap());
        let [FBlock::Para(p)] = blocks.as_slice() else { panic!("{text}: {}", String::from_utf8_lossy(&bytes)) };
        assert_eq!((p.text().as_str(), p.kind, p.list.map(|l| (l.ordered, l.level, l.start))), (text, Kind::Normal, Some((false, 0, 1))));
    }
}

#[test]
fn markdown_round_trip() {
    check_round_trip("md", true);
}

#[test]
fn html_round_trip() {
    check_round_trip("html", true);
    let html = String::from_utf8(export("html", &sample()).unwrap().unwrap()).unwrap();
    assert!(html.contains("data:image/png;base64,"));
    let back = import("html", html.as_bytes()).unwrap().unwrap();
    assert_eq!(back.media.len(), 1, "picture survives");
    assert_eq!(back.core.title, "Sample Title");
}

#[test]
fn rtf_round_trip() {
    check_round_trip("rtf", true);
    let back = import("rtf", &export("rtf", &sample()).unwrap().unwrap()).unwrap().unwrap();
    assert_eq!(back.media.len(), 1, "picture survives");
    assert_eq!(back.core.title, "Sample Title");
    assert_eq!(back.core.creator, "Ada Writer");
}

#[test]
fn odt_round_trip() {
    check_round_trip("odt", true);
    let bytes = export("odt", &sample()).unwrap().unwrap();
    assert!(bytes.starts_with(b"PK"));
    assert_eq!(bytes.get(30..38), Some(&b"mimetype"[..]), "mimetype is the first entry");
    let back = import("odt", &bytes).unwrap().unwrap();
    assert_eq!(back.media.len(), 1, "picture survives");
    assert_eq!(back.core.title, "Sample Title");
    assert_eq!(back.core.creator, "Ada Writer");
}

#[test]
fn latex_round_trip() {
    check_round_trip("tex", true);
    let tex = String::from_utf8(export("tex", &sample()).unwrap().unwrap()).unwrap();
    let product = option_env!("OFFICE_PRODUCT_NAME").unwrap_or("WordCraft"); // the office overlay writes its own name
    assert!(tex.starts_with(&format!("% Written by {product}")) && tex.contains("\\documentclass{article}"), "{tex}");
    assert!(tex.contains("\\section*{Main Heading}") && tex.contains("\\subsection*{Second Level}"), "{tex}");
    assert!(tex.contains("\\textbf{bold}") && tex.contains("\\textit{italic}"), "{tex}");
    assert!(tex.contains("\\href{https://example.com/x}{a link}"), "{tex}");
    assert!(tex.contains("\\begin{itemize}") && tex.contains("\\begin{enumerate}") && tex.contains("\\begin{quote}"), "{tex}");
    assert!(tex.contains("\\begin{tabular}") && tex.contains("\\begin{center}"), "{tex}");
    assert!(tex.contains("\\textit{[Picture: tiny]}"), "pictures leave their alternative text: {tex}");
    assert!(tex.contains("pdftitle={Sample Title}") && tex.contains("pdfauthor={Ada Writer}"), "{tex}");
    assert!(tex.trim_end().ends_with("\\end{document}"));
    // Exported LaTeX parses back to the same metadata.
    let back = import("tex", tex.as_bytes()).unwrap().unwrap();
    assert_eq!(back.core.title, "", "pdftitle isn't \\title");
    for ext in ["tex", "latex", "ltx", ".TEX"] {
        assert!(import(ext, b"x").is_some() && export(ext, &Document::new()).is_some(), "{ext}");
    }
}

#[test]
fn page_break_char_splits_paragraph() {
    let mut d = Document::new();
    d.body = vec![para_block(Paragraph::with_text("num two\u{c}Page two", CharProps::default()))];
    let b = flat(&d);
    assert!(matches!(&b[..], [FBlock::Para(a), FBlock::Para(c)] if a.text() == "num two" && !a.page_break && c.text() == "Page two" && c.page_break));
    let txt = String::from_utf8(export("txt", &d).unwrap().unwrap()).unwrap();
    assert!(!txt.contains("twoPage"), "{txt:?}");
    let odt = import("odt", &export("odt", &d).unwrap().unwrap()).unwrap().unwrap();
    let b = flat(&odt);
    assert!(b.iter().any(|x| matches!(x, FBlock::Para(p) if p.text().trim() == "Page two" && p.page_break)));
}

#[test]
fn txt_round_trip() {
    check_round_trip("txt", false);
    let d = import("txt", "a\r\nb\nc".as_bytes()).unwrap().unwrap();
    assert_eq!(d.plain_text(wordcraft_doc::StoryRef::Body), "a\nb\nc");
    // UTF-16 LE with BOM, UTF-16 without BOM, Windows-1252.
    let mut u16le = vec![0xFF, 0xFE];
    for u in "héllo".encode_utf16() {
        u16le.extend(u.to_le_bytes());
    }
    assert_eq!(import("txt", &u16le).unwrap().unwrap().plain_text(Default::default()), "héllo");
    let raw: Vec<u8> = "hello world".encode_utf16().flat_map(|u| u.to_be_bytes()).collect();
    assert_eq!(import("txt", &raw).unwrap().unwrap().plain_text(Default::default()), "hello world");
    assert_eq!(import("txt", &[0x63, 0x61, 0x66, 0xE9, 0x80]).unwrap().unwrap().plain_text(Default::default()), "café€");
}

#[test]
fn txt_export_writes_symbol_font_text_as_unicode() {
    let mut d = Document::from_text("Done J\u{F0FC}");
    d.format_range(&wordcraft_doc::Pos::body(0, 5), &wordcraft_doc::Pos::body(0, 9), &|c| c.font = Some("Wingdings".into())).unwrap();
    let out = export("txt", &d).unwrap().unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "Done \u{263A}\u{2713}\r\n");
}

/// #569: a file with an extension we don't know opens as text when it is text (a playlist), and
/// a binary file is told apart.
#[test]
fn text_sniffing() {
    use crate::txt::is_text;
    assert!(is_text(b""));
    assert!(is_text(b"#EXTM3U\r\n#EXTINF:123,Artist - Title\r\nC:\\Music\\song.mp3\r\n"));
    assert!(is_text("#EXTM3U\n#EXTINF:-1,Мелодия — ünïcødé\nhttp://x/y.mp3\n".as_bytes()));
    assert!(is_text(&[0x23, 0x45, 0x58, 0x54, 0xE9, 0x0D, 0x0A, 0x1A])); // Windows-1252, DOS ^Z
    assert!(is_text(&[0xEF, 0xBB, 0xBF, b'a']));
    let u16le: Vec<u8> = "#EXTM3U\r\n".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    assert!(is_text(&u16le));
    assert!(!is_text(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"));
    assert!(!is_text(b"PK\x03\x04\x14\0\x06\0"));
    assert!(!is_text(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n"));
    assert!(!is_text(&[0x7F, b'E', b'L', b'F', 2, 1, 1, 3, 4, 5, 6, 7, 8]));
    // Odd-length bytes with zeros mixed in: binary, not UTF-16.
    assert!(!is_text(&[1, 0, 2, 0, 3]));
}

#[test]
fn dispatch_unknown() {
    assert!(import("xyz", b"").is_none());
    assert!(export("docx", &Document::new()).is_none());
    assert!(import(".MD", b"# x").is_some());
}

#[test]
fn rtf_merged_cells_and_lists() {
    let mut d = Document::new();
    let mut t = Table::new(3, 2, 300.0);
    t.rows[0].cells[0].blocks = vec![para_block(Paragraph::with_text("tall", CharProps::default()))];
    t.rows[0].cells[0].props.vmerge = wordcraft_doc::props::VMerge::Restart;
    t.rows[1].cells[0].props.vmerge = wordcraft_doc::props::VMerge::Continue;
    d.body = vec![Arc::new(Block::Table(t))];
    d.ensure_nonempty();
    for ext in ["rtf", "html", "odt"] {
        let back = import(ext, &export(ext, &d).unwrap().unwrap()).unwrap().unwrap();
        let Some(Block::Table(bt)) = back.body.first().map(|b| &**b) else { panic!("{ext}: no table") };
        assert_eq!(bt.rows.len(), 3, "{ext}");
        assert_eq!(bt.rows[0].cells[0].props.vmerge, wordcraft_doc::props::VMerge::Restart, "{ext}");
        assert_eq!(bt.rows[1].cells[0].props.vmerge, wordcraft_doc::props::VMerge::Continue, "{ext}");
    }
}

#[test]
fn markdown_text_shapes() {
    let md = String::from_utf8(export("md", &sample()).unwrap().unwrap()).unwrap();
    assert!(md.contains("# Main Heading"));
    assert!(md.contains("**bold**") && md.contains("*italic*"));
    assert!(md.contains("[a link](https://example.com/x)"));
    assert!(md.contains("- first bullet") && md.contains("    - nested bullet") && md.contains("1. step one"));
    assert!(md.contains("| Name | Value |"));
    assert!(md.contains("> A wise quote"));
    assert!(md.contains("![tiny]("));
}

#[test]
fn code_blocks_and_rules() {
    let d = import("md", b"```\nfn main() {}\n  indented\n```\n\n***\n\nafter").unwrap().unwrap();
    let b = flat(&d);
    assert!(matches!(&b[0], FBlock::Para(p) if p.kind == Kind::Code && p.text() == "fn main() {}"));
    assert!(matches!(&b[1], FBlock::Para(p) if p.kind == Kind::Code && p.text() == "  indented"));
    assert!(matches!(&b[2], FBlock::Para(p) if p.kind == Kind::Rule));
    for ext in ["md", "html", "rtf", "odt", "tex"] {
        let back = import(ext, &export(ext, &d).unwrap().unwrap()).unwrap().unwrap();
        let bb = flat(&back);
        assert!(bb.iter().any(|x| matches!(x, FBlock::Para(p) if p.kind == Kind::Code && p.text() == "  indented")), "{ext}: {bb:?}");
        assert!(bb.iter().any(|x| matches!(x, FBlock::Para(p) if p.kind == Kind::Rule)), "{ext}: {bb:?}");
    }
}

#[test]
fn deep_nesting_is_bounded() {
    let html = "<div><table><tr><td>".repeat(5000) + "x";
    let d = import("html", html.as_bytes()).unwrap().unwrap();
    assert!(d.plain_text(Default::default()).contains('x'));
    let rtf = format!("{{\\rtf1 {}x{}}}", "{\\b ".repeat(100_000), "}".repeat(100_000));
    let d = import("rtf", rtf.as_bytes()).unwrap().unwrap();
    assert!(d.plain_text(Default::default()).contains('x'));
    let md = ">".repeat(10_000) + " deep";
    assert!(import("md", md.as_bytes()).unwrap().is_ok());
    let md = (0..200).map(|i| format!("{}- item", "  ".repeat(i))).collect::<Vec<_>>().join("\n");
    assert!(import("md", md.as_bytes()).unwrap().is_ok());
    let md = "[".repeat(5000) + &"](x)".repeat(5000);
    assert!(import("md", md.as_bytes()).unwrap().is_ok());
    let md = "*a ".repeat(20_000);
    assert!(import("md", md.as_bytes()).unwrap().is_ok());
    let tex = "{\\textbf{".repeat(50_000) + "x";
    assert!(import("tex", tex.as_bytes()).unwrap().unwrap().plain_text(Default::default()).contains('x'));
    let tex = "\\begin{itemize}\\item ".repeat(10_000) + "deep";
    assert!(import("tex", tex.as_bytes()).unwrap().unwrap().plain_text(Default::default()).contains("deep"));
    let tex = "\\begin{tabular}{l}".repeat(2_000) + "cell";
    assert!(import("tex", tex.as_bytes()).unwrap().is_ok());
    let tex = format!("${}x{}$", "\\frac{".repeat(10_000), "}".repeat(10_000));
    assert!(import("tex", tex.as_bytes()).unwrap().is_ok());
    // `*{n}{…}` column specs: nested 100k deep (the repeat recursed without a limit and overflowed
    // the stack), and repeats multiplying past what a table holds (64^30 columns).
    let tex = format!("\\begin{{tabular}}{{{}l{}}}x\\end{{tabular}}", "*{1}{".repeat(100_000), "}".repeat(100_000));
    assert!(import("tex", tex.as_bytes()).unwrap().unwrap().plain_text(Default::default()).contains('x'));
    let tex = format!("\\begin{{tabular}}{{{}p{{1cm}}{}}}x\\end{{tabular}}", "*{64}{".repeat(30), "}".repeat(30));
    assert!(import("tex", tex.as_bytes()).unwrap().unwrap().plain_text(Default::default()).contains('x'));
    // An equation of unmatched `(`: finding each group rescanned to the end of the input, so
    // exporting it was quadratic (50k took seconds; 200k would take minutes).
    let started = std::time::Instant::now();
    let latex = crate::latex::linear_to_latex(&"(".repeat(200_000));
    assert_eq!(latex.len(), 200_000);
    assert!(started.elapsed() < std::time::Duration::from_secs(10), "{:?}", started.elapsed());
    // Brackets that do match, nested 100k deep: each group was copied out before looking for
    // the `/` of a fraction, which was quadratic as well.
    let started = std::time::Instant::now();
    let nested = format!("{}x{}", "(".repeat(100_000), ")".repeat(100_000));
    assert_eq!(crate::latex::linear_to_latex(&nested).len(), 200_001);
    assert!(started.elapsed() < std::time::Duration::from_secs(10), "{:?}", started.elapsed());
    assert_eq!(crate::latex::linear_to_latex("(a)/(b)"), "\\frac{a}{b}");
    assert_eq!(crate::latex::linear_to_latex("((a)/(b))/(c)"), "\\frac{\\frac{a}{b}}{c}");
    // `\begin{` never closed: the name was looked for through the whole rest of the file.
    let started = std::time::Instant::now();
    let tex = "\\begin{".repeat(300_000);
    assert!(import("tex", tex.as_bytes()).unwrap().is_ok());
    assert!(started.elapsed() < std::time::Duration::from_secs(10), "{:?}", started.elapsed());
}

/// What a document says in an equation or a bookmark name is not written to the exported file as
/// TeX commands: compiling the export must not read files or run programs the document names.
#[test]
fn latex_export_carries_no_commands_from_the_document() {
    let tex = crate::latex::linear_to_latex("\\input secret.txt \\immediate\\write18\\bgroup id\\egroup \\csname x\\endcsname");
    for cmd in ["\\input", "\\immediate", "\\write", "\\bgroup", "\\egroup", "\\csname", "\\endcsname"] {
        assert!(!tex.contains(cmd), "{cmd} in {tex}");
    }
    assert!(tex.contains("\\backslash input"), "{tex}");
    // `^^5c` is how TeX spells a backslash: two carets never come out side by side.
    for linear in ["a^^5cinput secret.txt ", "a^^^^5cinput", "x^(^^5cinput)", "^^5cinput"] {
        assert!(!crate::latex::linear_to_latex(linear).contains("^^"), "{linear}");
    }
    let deep = format!("{}^^5cinput x{}", "x^(".repeat(40), ")".repeat(40));
    assert!(!crate::latex::linear_to_latex(&deep).contains("^^"));
    // Symbols, functions and font switches are still commands.
    assert_eq!(crate::latex::linear_to_latex("\\alpha+\\sin x+\\mathbb R"), "\\alpha+\\sin x+\\mathbb R");
    assert_eq!(crate::latex::linear_to_latex("x^2^3"), "x^2^3");
    // The same through a whole file, and for a bookmark name.
    let d = crate::latex::import("Text $\\input secret.txt $ and \\hypertarget{^^5cinput secret.txt ^^5c}{here}.".as_bytes());
    let out = String::from_utf8(export("tex", &d).unwrap().unwrap()).unwrap();
    assert!(!out.contains("\\input") && !out.contains("^^"), "{out}");
}

/// Many labels in a row, with or without spaces between, are read in linear time (looking back
/// past them for the last text made a megabyte of labels take tens of seconds), and labels
/// separated by text are all kept.
#[test]
fn latex_labels_in_a_row_are_read_in_linear_time() {
    let started = std::time::Instant::now();
    for src in ["\\label{a} ".repeat(100_000) + "x", "\\label{a}".repeat(100_000) + "x", "\\hypertarget{a}{} ".repeat(100_000)] {
        let d = crate::latex::import(src.as_bytes());
        assert!(d.body.len() <= 2);
    }
    assert!(started.elapsed() < std::time::Duration::from_secs(10), "{:?}", started.elapsed());
    let d = crate::latex::import("\\label{one}First \\label{two}second \\label{three}third.".as_bytes());
    let p = d.para_at(&wordcraft_doc::Pos::body(0, 0)).unwrap();
    let names: Vec<&str> = p
        .objects
        .iter()
        .filter_map(|o| if let wordcraft_doc::InlineObject::BookmarkStart { name } = o { Some(name.as_str()) } else { None })
        .collect();
    assert_eq!(names, ["one", "two", "three"]);
    assert_eq!(d.plain_text(wordcraft_doc::StoryRef::Body).replace('\u{FFFC}', ""), "First second third.");
}

#[test]
fn garbage_never_panics() {
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    for len in [0usize, 1, 7, 64, 513, 4096] {
        let bytes: Vec<u8> = (0..len)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed as u8
            })
            .collect();
        for ext in ["txt", "md", "html", "rtf", "odt", "tex"] {
            let _ = import(ext, &bytes);
        }
        let mut rtf = b"{\\rtf1".to_vec();
        rtf.extend(&bytes);
        let _ = import("rtf", &rtf);
        let mut odt = b"PK\x03\x04".to_vec();
        odt.extend(&bytes);
        let _ = import("odt", &odt);
    }
    // A zip that is not an ODF text document.
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    z.start_file("mimetype", zip::write::SimpleFileOptions::default()).unwrap();
    std::io::Write::write_all(&mut z, b"application/zip").unwrap();
    let bytes = z.finish().unwrap().into_inner();
    assert!(import("odt", &bytes).unwrap().is_err());
}

#[test]
fn hostile_rtf_bits() {
    for s in [
        &b"{\\rtf1 \\u-1? \\u99999999999? \\'zz \\bin999999999 }"[..],
        b"{\\rtf1{\\pict\\pngblip 89504e47zz}}",
        b"{\\rtf1\\trowd\\cellx-5 \\intbl a\\cell\\row\\row\\cell}",
        b"{\\rtf1 }}}}}}{{{{",
        b"{\\rtf1\\fs-99999 \\cf999 \\f-3 x\\par}",
    ] {
        let _ = import("rtf", s).unwrap();
    }
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig { cases: 128, ..Default::default() })]

    #[test]
    fn fuzz_markdown(s in "[ -~\\n\\t*_`#>|\\[\\]()!~-]{0,300}") {
        let d = import("md", s.as_bytes()).unwrap().unwrap();
        let _ = export("md", &d).unwrap().unwrap();
    }

    #[test]
    fn fuzz_html(s in "(<(/)?(p|b|i|ul|ol|li|table|tr|td|th|pre|blockquote|a href=x|img src=data:,|br|h2|span style='color:red')>|[a-z &;#<>\"'=]){0,120}") {
        let d = import("html", s.as_bytes()).unwrap().unwrap();
        let _ = export("html", &d).unwrap().unwrap();
    }

    #[test]
    fn fuzz_rtf(s in "(\\{|\\}|\\\\[a-z]{1,8}-?[0-9]{0,4} ?|\\\\'[0-9a-f]{2}|\\\\\\*|[a-z ;]){0,150}") {
        let src = format!("{{\\rtf1 {s}");
        let d = import("rtf", src.as_bytes()).unwrap().unwrap();
        let _ = export("rtf", &d).unwrap().unwrap();
    }

    #[test]
    fn fuzz_latex(s in "(\\\\(begin|end)\\{(itemize|tabular|verbatim|quote|center|x)\\}|\\\\[a-zA-Z]{1,8}\\*?|\\\\[^a-zA-Z]|[{}\\[\\]$&%~^_#]|\n\n|[a-z ]){0,150}") {
        let d = import("tex", s.as_bytes()).unwrap().unwrap();
        let _ = export("tex", &d).unwrap().unwrap();
    }

    #[test]
    fn latex_text_round_trips(words in proptest::collection::vec("[a-zA-Z0-9{}$&%#_~^\\\\<>|`'.!-]{1,8}", 1..8)) {
        let text = words.join(" ");
        let d = Document::from_text(&text);
        let tex = export("tex", &d).unwrap().unwrap();
        let back = import("tex", &tex).unwrap().unwrap();
        let got = back.plain_text(Default::default());
        proptest::prop_assert_eq!(got.trim(), text.trim(), "tex: {}", String::from_utf8_lossy(&tex));
    }

    #[test]
    fn markdown_text_round_trips(words in proptest::collection::vec("[a-zA-Z0-9*_`\\[\\]<>#.!-]{1,8}", 1..8)) {
        let text = words.join(" ");
        let d = Document::from_text(&text);
        let md = export("md", &d).unwrap().unwrap();
        let back = import("md", &md).unwrap().unwrap();
        let got = back.plain_text(Default::default());
        proptest::prop_assert_eq!(got.trim(), text.trim(), "md: {}", String::from_utf8_lossy(&md));
    }
}

#[test]
fn html_img_sources_go_through_the_loader() {
    // Issue #98: an `img` named by a relative path was dropped, leaving only its alt text.
    let html = r#"<p><img src="logo.png" alt="Sample Logo" width="120" height="40"></p><p><img src="gone.png" alt="Missing"></p><p>Text after.</p>"#;
    let pic = png();
    let seen = std::cell::RefCell::new(Vec::new());
    let d = crate::html::import_with(html, &|src| {
        seen.borrow_mut().push(src.to_string());
        (src == "logo.png").then(|| std::sync::Arc::new(pic.clone()))
    });
    assert_eq!(*seen.borrow(), ["logo.png", "gone.png"]);
    assert_eq!(d.media.len(), 1);
    let text = d.plain_text(wordcraft_doc::StoryRef::Body);
    assert!(text.contains("Missing") && !text.contains("Sample Logo"), "{text:?}");
    // Without a loader only data: URIs load.
    assert!(import("html", html.as_bytes()).unwrap().unwrap().media.is_empty());
}

#[test]
fn chart_alt_text_is_an_image_alt_never_body_text() {
    let mut p = Paragraph::with_text("See below", CharProps::default());
    let chart = InlineObject::Graphic { w: 100.0, h: 50.0, alt: "Sales".into(), float: Default::default(), graphic: Arc::new(Default::default()) };
    p.insert_object(4, chart, &CharProps::default()).unwrap();
    let mut d = Document::new();
    d.body = vec![para_block(p)];
    let text = |ext: &str| String::from_utf8(export(ext, &d).unwrap().unwrap()).unwrap();
    assert!(text("html").contains(r#"<img alt="Sales">"#), "{}", text("html"));
    assert!(text("md").contains("![Sales]()"), "{}", text("md"));
    for ext in ["txt", "rtf", "tex"] {
        assert!(!text(ext).contains("Sales"), "{ext}: {}", text(ext));
    }
    assert_eq!(para_texts(&d), ["See below"]);
}

/// Hostile Markdown and HTML that rescanned the rest of the text from every `[`, `![`, `<` or `&`
/// took quadratic time: a few hundred KB froze the importer for tens of seconds.
#[test]
fn hostile_importer_input_takes_linear_time() {
    use std::time::{Duration, Instant};
    let cases: [(&str, String); 5] = [
        ("md", "*[".repeat(50_000)),
        ("md", "![a](b".repeat(100_000)),
        ("md", "[a](".repeat(100_000)),
        ("md", "<a".repeat(200_000)),
        ("html", "&#".repeat(500_000)),
    ];
    for (ext, text) in cases {
        let t = Instant::now();
        let d = import(ext, text.as_bytes()).unwrap().unwrap();
        let _ = d.plain_text(Default::default());
        assert!(t.elapsed() < Duration::from_secs(5), "{ext} {:?}... took {:?}", &text[..8], t.elapsed());
    }
}

/// Backtick runs that never close, each a different length, sent every code span and every link
/// bracket scan over them looking for a closing run through the rest of the text: superlinear
/// time on hostile Markdown.
#[test]
fn unmatched_backtick_runs_take_linear_time() {
    use std::time::{Duration, Instant};
    // Runs of 1, 2, … 2000 backticks (2 MB), none of them closed.
    let runs = (1..=2000).map(|n| "`".repeat(n)).collect::<Vec<_>>().join(" ");
    let cases = [runs.clone(), format!("{}{runs}{}", "[".repeat(8), "]".repeat(8)), format!("[{runs}")];
    for text in cases {
        let t = Instant::now();
        let d = import("md", text.as_bytes()).unwrap().unwrap();
        let plain = d.plain_text(Default::default());
        let elapsed = t.elapsed();
        eprintln!("{:?}... took {elapsed:?}", &text[..4]);
        assert!(elapsed < Duration::from_secs(5), "{:?}... took {elapsed:?}", &text[..4]);
        assert_eq!(plain.matches('`').count(), text.matches('`').count(), "every backtick stays text");
    }
}

/// Code spans and brackets around backticks read as before the backtick runs were indexed.
#[test]
fn code_spans_and_links_around_backticks_read_as_before() {
    // An escaped backtick before a span, a span holding a shorter run, a run nothing closes, a `]`
    // inside a code span in link text, and link text with a backtick that nothing closes.
    let flow = crate::markdown::parse("\\``e` `` a ` b `` then ``` and `c` [x `]` y](http://a.org) [p ` q](http://b.org) ``f");
    let FBlock::Para(p) = &flow.blocks[0] else { panic!("{:?}", flow.blocks) };
    let spans: Vec<(String, bool, Option<String>)> =
        p.inlines.iter().filter_map(|i| if let model::Inline::Text(t, f) = i { Some((t.clone(), f.code, f.link.clone())) } else { None }).collect();
    let code: Vec<&str> = spans.iter().filter(|s| s.1).map(|s| s.0.as_str()).collect();
    assert_eq!(code, ["e", "a ` b", "c", "]"], "{spans:?}");
    let linked = |url: &str| spans.iter().filter(|s| s.2.as_deref() == Some(url)).map(|s| s.0.as_str()).collect::<String>();
    assert_eq!(linked("http://a.org"), "x ] y");
    assert_eq!(linked("http://b.org"), "p ` q");
    assert_eq!(p.text(), "`e a ` b then ``` and c x ] y p ` q ``f");
}

/// A `[` nothing closes, bracketed text that is not a link and links themselves used up the bracket
/// scans' budget as if each had read the rest of the text: later links in the paragraph were plain
/// text.
#[test]
fn brackets_do_not_turn_later_links_into_text() {
    let links = |md: &str| {
        let flow = crate::markdown::parse(md);
        let FBlock::Para(p) = &flow.blocks[0] else { panic!("{:?}", flow.blocks) };
        let mut urls: Vec<String> = p.inlines.iter().filter_map(|i| if let model::Inline::Text(_, f) = i { f.link.clone() } else { None }).collect();
        urls.dedup();
        urls
    };
    // An interval nothing closes, before a link.
    assert_eq!(links("Intervals [0, 1) and [docs](http://x.org)"), ["http://x.org"]);
    // References early in a long paragraph, a link at its end.
    let refs = (1..=12).map(|n| format!("[{n}]")).collect::<Vec<_>>().join(" ");
    assert_eq!(links(&format!("{refs} {}[docs](http://x.org)", "word ".repeat(4000))), ["http://x.org"]);
    // Many links through one paragraph.
    let urls: Vec<String> = (0..60).map(|n| format!("http://x.org/{n}")).collect();
    assert_eq!(links(&urls.iter().map(|u| format!("[link]({u}) {}", "word ".repeat(20))).collect::<String>()), urls);
}

/// The bounded scans must not change how ordinary links, images, tags and entities read.
#[test]
fn bounded_scans_keep_ordinary_markdown_and_entities() {
    let md =
        import("md", b"See [the *docs*](https://example.com/a(b) and ![alt](x.png) & &amp; <b>bold</b> <https://example.com>.\n").unwrap().unwrap();
    let text = md.plain_text(Default::default());
    assert!(text.contains("the docs"), "{text}");
    assert!(text.contains("& &"), "{text}");
    let html = import("html", "<p>&lt;&amp;&#65;&eacute; &nosuchentity; &#x41;</p>".as_bytes()).unwrap().unwrap();
    assert_eq!(html.plain_text(Default::default()).trim(), "<&Aé &nosuchentity; A");
    // An entity name longer than the scan window is left alone, as before.
    let long = format!("<p>&{};</p>", "a".repeat(40));
    let t = import("html", long.as_bytes()).unwrap().unwrap().plain_text(Default::default());
    assert!(t.contains(&"a".repeat(40)), "{t}");
}

/// A document's hyperlink can be `javascript:` (WordCraft refuses to follow it); the exported
/// HTML and Markdown must not hand it to a browser either. Web, mail, bookmark and relative links
/// still export as links.
#[test]
fn exported_links_keep_only_safe_targets() {
    let links = [
        ("script", "javascript:alert(1)"),
        ("split", "java\nscript:alert(1)"),
        ("vb", "vbscript:MsgBox(1)"),
        ("data", "data:text/html,<b>x</b>"),
        ("web", "https://ok.example/x"),
        ("mail", "mailto:a@b.example"),
        ("bookmark", "#top"),
        ("relative", "other.html"),
    ];
    let mut d = Document::new();
    let mut p = Paragraph::with_text("", CharProps::default());
    for (text, l) in links {
        let n = p.len();
        p.insert_text(n, text, &CharProps { link: Some(l.to_string()), ..Default::default() }).unwrap();
        let n = p.len();
        p.insert_text(n, " ", &CharProps::default()).unwrap();
    }
    d.body = vec![para_block(p)];
    let html = String::from_utf8(export("html", &d).unwrap().unwrap()).unwrap();
    let md = String::from_utf8(export("md", &d).unwrap().unwrap()).unwrap();
    for bad in ["javascript", "vbscript", "data:"] {
        assert!(!html.to_ascii_lowercase().contains(bad), "html: {html}");
        assert!(!md.to_ascii_lowercase().replace('\n', "").contains(bad), "md: {md}");
    }
    for (text, _) in links {
        assert!(html.contains(text), "html keeps the text {text:?}: {html}");
        assert!(md.contains(text), "md keeps the text {text:?}: {md}");
    }
    for (text, l) in &links[4..] {
        assert!(html.contains(&format!("<a href=\"{l}\">{text}</a>")), "html: {html}");
        assert!(md.contains(&format!("[{text}]({l})")), "md: {md}");
    }
    for text in ["script", "split", "vb", "data"] {
        assert!(!html.contains(&format!(">{text}</a>")), "html: {html}");
        assert!(!md.contains(&format!("[{text}](")), "md: {md}");
    }
}

#[test]
fn hidden_drawings_are_left_out_of_exports() {
    let mut d = wordcraft_doc::Document::from_text("x");
    let key = d.add_media(vec![0x89, b'P', b'N', b'G'], "png");
    for hidden in [false, true] {
        let float = wordcraft_doc::para::Float { hidden, ..Default::default() };
        let image = wordcraft_doc::InlineObject::Image { media: key.clone(), w: 10.0, h: 10.0, alt: "Logo".into(), float, crop: [0.0; 4], ole: None };
        d.insert_object(&wordcraft_doc::Pos::body(0, 0), image, &Default::default()).unwrap();
    }
    // Two pictures, one hidden: one comes out.
    assert_eq!(crate::html::export(&d).matches("<img").count(), 1);
}

/// Spacing, indents, tab stops, list indents, the styles' look, and a table's place, padding,
/// borders and row heights survive the formats that have them.
#[test]
fn appearance_round_trips_through_rtf_and_odt() {
    use wordcraft_doc::props::{Border, BorderStyle, Borders, LineSpacing, TabAlign, TabLeader, TabStop, VAlign};
    use wordcraft_doc::{Align, ParaProps, Rgb};
    let mut d = Document::new();
    d.styles.default_chr.font = Some("Arial".into());
    d.styles.default_chr.size = Some(11.0);
    d.styles.default_para.space_after = Some(8.0);
    d.styles.default_para.line_spacing = Some(LineSpacing::Multiple(1.1));
    let h = d.styles.get_mut("Heading1").unwrap();
    (h.chr.size, h.chr.bold, h.chr.color) = (Some(17.0), Some(true), Some(wordcraft_doc::TextColor::Rgb(Rgb(0x20, 0x40, 0x60))));
    (h.para.space_before, h.para.space_after) = (Some(15.0), Some(3.0));
    let with = |t: &str, props: ParaProps| {
        let mut p = Paragraph::with_text(t, CharProps::default());
        p.props = props;
        p
    };
    let tabs = vec![
        TabStop { pos: 200.0, align: TabAlign::Center, leader: TabLeader::None },
        TabStop { pos: 400.0, align: TabAlign::Right, leader: TabLeader::Dot },
    ];
    let head = with("Title one", ParaProps { style: Some("Heading1".into()), ..Default::default() });
    let set = with(
        "Set",
        ParaProps {
            align: Some(Align::Justify),
            space_before: Some(6.0),
            space_after: Some(0.0),
            line_spacing: Some(LineSpacing::Exactly(20.0)),
            indent_left: Some(30.0),
            indent_first: Some(12.0),
            tabs: Some(tabs.clone()),
            ..Default::default()
        },
    );
    let mut empty = with("", ParaProps::default());
    empty.mark.size = Some(20.0);
    let line = Some(Border { style: BorderStyle::Single, width: 1.5, color: Some(Rgb(255, 0, 0)), space: 0.0 });
    let cell = model::Cell {
        blocks: vec![FBlock::Para(Para { inlines: vec![Inline::Text("cell".into(), Fmt::default())], ..Default::default() })],
        borders: Some(Borders { top: line, ..Default::default() }),
        valign: Some(VAlign::Center),
        ..Default::default()
    };
    let table = model::to_doc(&Flow {
        blocks: vec![FBlock::Table(model::FTable {
            rows: vec![vec![cell.clone(), cell]],
            widths: vec![100.0, 200.0],
            borderless: true,
            indent: Some(10.0),
            margins: Some([1.0, 4.0, 2.0, 6.0]),
            heights: vec![Some((40.0, false))],
            ..Default::default()
        })],
        ..Default::default()
    });
    d.body = vec![para_block(head), para_block(set), para_block(empty), para_block(with("Plain", ParaProps::default()))];
    d.body.extend(table.body.iter().filter(|b| matches!(&***b, wordcraft_doc::Block::Table(_))).cloned());
    d.body.push(para_block(with("End", ParaProps::default())));
    for f in ["rtf", "odt"] {
        let r = import(f, &export(f, &d).unwrap().unwrap()).unwrap().unwrap();
        let paras: Vec<&Paragraph> = r.body.iter().filter_map(|b| b.as_para()).collect();
        for (i, want) in d.body.iter().filter_map(|b| b.as_para()).enumerate().take(4) {
            let got = paras[i];
            let (a, b) = (d.styles.resolve_para(&want.props), r.styles.resolve_para(&got.props));
            let near = |x: f32, y: f32| (x - y).abs() < 0.06;
            for (n, x, y) in [
                ("before", a.space_before, b.space_before),
                ("after", a.space_after, b.space_after),
                ("left", a.indent_left, b.indent_left),
                ("first", a.indent_first, b.indent_first),
            ] {
                assert!(near(x, y), "{f}: {n} of paragraph {i}: {x} != {y}");
            }
            let line = |l: LineSpacing| match l {
                LineSpacing::Multiple(v) => (0, v * 12.0),
                LineSpacing::AtLeast(v) => (1, v),
                LineSpacing::Exactly(v) => (2, v),
            };
            assert!(line(a.line_spacing).0 == line(b.line_spacing).0 && near(line(a.line_spacing).1, line(b.line_spacing).1), "{f}: line {i}");
            assert_eq!(a.align, b.align, "{f}: paragraph {i}");
            assert_eq!(a.tabs, b.tabs, "{f}: paragraph {i}");
            let chr = |d: &Document, p: &Paragraph| {
                let c = d.styles.resolve_char(p.props.style.as_deref(), &p.mark);
                (c.font, c.size, c.bold, c.color)
            };
            assert_eq!(chr(&d, want), chr(&r, got), "{f}: paragraph {i}");
        }
        // The plain paragraph and the heading have nothing of their own.
        assert_eq!((paras[3].props.space_after, paras[0].props.space_before), (None, None), "{f}");
        let t = r.body.iter().find_map(|b| b.as_table()).unwrap();
        assert_eq!(t.grid.iter().map(|w| w.round()).collect::<Vec<_>>(), [100.0, 200.0], "{f}");
        assert_eq!((t.props.indent, t.props.cell_margins), (Some(10.0), Some([1.0, 4.0, 2.0, 6.0])), "{f}");
        assert_eq!(t.rows[0].props.height, Some(40.0), "{f}");
        let c = &t.rows[0].cells[0].props;
        assert_eq!(
            (c.valign, c.borders.and_then(|b| b.top).map(|b| (b.width, b.color))),
            (Some(VAlign::Center), Some((1.5, Some(Rgb(255, 0, 0))))),
            "{f}"
        );
        assert!(c.borders.unwrap().bottom.is_none_or(|b| b.style == BorderStyle::None), "{f}");
    }
}

/// List definitions go through `.odt` and `.rtf` as they are: every item keeps its label, lists of
/// one definition go on counting across other text, and one with a start of its own starts over.
#[test]
fn list_definitions_keep_their_labels() {
    use wordcraft_doc::numbering::{Counters, Level, Num};
    use wordcraft_doc::section::NumFormat;
    let lvl = |format, text: &str, start| Level { format, text: text.into(), start, ..Default::default() };
    let mut bullet = lvl(NumFormat::Bullet, "\u{F0B7}", 1);
    bullet.chr.font = Some("Symbol".into());
    let mut levels = vec![lvl(NumFormat::Decimal, "%1)", 3), lvl(NumFormat::LowerLetter, "(%1.%2)", 1), lvl(NumFormat::UpperRoman, "\u{a7}%3", 1)];
    levels.push(bullet);
    levels.resize(9, lvl(NumFormat::None, "", 1));
    let mut doc = Document::from_text("a\nb\nc\nd\ntext\ne\nf\ntext\ng\nh\ni");
    let one = doc.numbering.try_add_levels(None, levels).unwrap();
    let again = one + 1;
    let abstract_id = doc.numbering.num(one).unwrap().abstract_id;
    doc.numbering.nums.push(Num { id: again, abstract_id, start_overrides: vec![(0, 7)], ..Default::default() });
    let items = [(0, one, 0), (1, one, 1), (2, one, 1), (3, one, 2), (5, one, 0), (6, one, 3), (8, again, 0), (9, again, 0), (10, one, 0)];
    for (at, num, level) in items {
        let p = wordcraft_doc::Pos::body(at, 0);
        doc.format_paragraphs(&p, &p, &|q| q.numbering = Some(wordcraft_doc::props::NumRef { num, level })).unwrap();
    }
    let labels = |d: &Document| {
        let mut c = Counters::default();
        let mut out = Vec::new();
        for b in d.body.iter() {
            let wordcraft_doc::Block::Para(p) = &**b else { continue };
            let label = d.styles.resolve_para(&p.props).numbering.and_then(|n| c.next_label(&d.numbering, n.num, n.level));
            out.push(label.map(|(t, l)| (t, l.chr.font, l.indent, l.hanging)));
        }
        out
    };
    let want = labels(&doc);
    let texts: Vec<&str> = want.iter().flatten().map(|l| l.0.as_str()).collect();
    assert_eq!(texts, ["3)", "(3.a)", "(3.b)", "\u{a7}I", "4)", "\u{F0B7}", "7)", "8)", "9)"]);
    for ext in ["rtf", "odt"] {
        let mut d = doc.clone();
        for round in 1..=2 {
            d = import(ext, &export(ext, &d).unwrap().unwrap()).unwrap().unwrap();
            assert_eq!(labels(&d), want, "{ext}, round {round}");
        }
    }
}

/// Text boxes, shapes, groups and pictures beside the text reach `.odt` and `.rtf`.
#[test]
fn drawings_are_written_with_their_text() {
    use wordcraft_doc::para::{Float, GroupChild, InlineObject, ShapeKind, Wrap};
    use wordcraft_doc::{CharProps, Paragraph, PartKind, Pos};
    let mut doc = Document::from_text("body");
    let story =
        doc.add_part(PartKind::TextBox, vec![std::sync::Arc::new(wordcraft_doc::Block::Para(Paragraph::with_text("boxed", CharProps::default())))]);
    let shape = |kind, rot, story, extra| InlineObject::Shape {
        kind,
        w: 100.0,
        h: 20.0,
        fill: None,
        stroke: Some(wordcraft_doc::Rgb(255, 0, 0)),
        stroke_width: 1.0,
        float: Float { wrap: Wrap::InFrontOfText, x: 10.0, y: 50.0, rot, ..Default::default() },
        story,
        freeform: None,
        effects: Default::default(),
        extra,
    };
    let arrow = wordcraft_doc::connector::ShapeExtra { arrow_end: true, ..Default::default() };
    let float = Float { wrap: Wrap::Inline, ..Default::default() };
    let mut wmf = vec![0xd7, 0xcd, 0xc6, 0x9a];
    wmf.resize(22, 0);
    wmf.extend([1, 0, 9, 0, 0xab]);
    doc.media.insert("m.wmf".into(), std::sync::Arc::new(wmf));
    let pic = InlineObject::Image { media: "m.wmf".into(), w: 72.0, h: 36.0, alt: String::new(), float: float.clone(), crop: [0.0; 4], ole: None };
    let children =
        vec![GroupChild { x: 0.0, y: 0.0, obj: shape(ShapeKind::StraightConnector, 180.0, None, arrow) }, GroupChild { x: 0.0, y: 40.0, obj: pic }];
    let group = InlineObject::Group { w: 200.0, h: 100.0, float, ch_w: 200.0, ch_h: 100.0, children, canvas: Some(Default::default()) };
    for obj in [shape(ShapeKind::TextBox, 90.0, Some(story), Default::default()), group] {
        doc.insert_object(&Pos::body(0, 0), obj, &CharProps::default()).unwrap();
    }

    let rtf = String::from_utf8(export("rtf", &doc).unwrap().unwrap()).unwrap();
    // On its side, 100 x 20 about the same centre: 50, 10 to 70, 110.
    for want in [
        "\\notvatxbx",
        "\\shpleft1000\\shptop200\\shpright1400\\shpbottom2200",
        "{\\sn txflTextFlow}{\\sv 3}",
        "boxed",
        "{\\sn lineEndArrowhead}{\\sv 1}",
    ] {
        assert!(rtf.contains(want), "{want}");
    }
    assert!(rtf.contains("\\wmetafile8\\picw2540\\pich1270\\picwgoal1440\\pichgoal720\n01000900ab"));

    let odt = export("odt", &doc).unwrap().unwrap();
    let part = |name: &str| {
        let mut s = String::new();
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(&odt)).unwrap();
        std::io::Read::read_to_string(&mut z.by_name(name).unwrap(), &mut s).unwrap();
        s
    };
    let (content, styles) = (part("content.xml"), part("styles.xml"));
    for want in [
        "<draw:g ",
        "boxed",
        "draw:transform=\"rotate(-1.57",
        "draw:marker-end=\"Arrow\"",
        "svg:x1=\"100pt\" svg:y1=\"20pt\" svg:x2=\"0pt\" svg:y2=\"0pt\"",
    ] {
        assert!(content.contains(want), "{want}");
    }
    assert!(styles.contains("<draw:marker draw:name=\"Arrow\""));
}

/// Drawings come back from what the writers made of them, their text included; a text box in a
/// text box leaves its text in the outer one.
#[test]
fn drawings_are_read_back() {
    use wordcraft_doc::para::{Anchor, Float, GroupChild, InlineObject, ShapeKind, Wrap};
    use wordcraft_doc::{CharProps, Paragraph, PartKind, Pos};
    let shape = |kind, rot, flip_h, story| InlineObject::Shape {
        kind,
        w: 100.0,
        h: 20.0,
        fill: (kind != ShapeKind::ElbowConnector).then_some(wordcraft_doc::Rgb(1, 2, 3)),
        stroke: Some(wordcraft_doc::Rgb(255, 0, 0)),
        stroke_width: 1.5,
        float: Float { wrap: Wrap::Square, h_rel: Anchor::Page, v_rel: Anchor::Paragraph, x: 30.0, y: 50.0, rot, flip_h, ..Default::default() },
        story,
        freeform: None,
        effects: Default::default(),
        extra: Default::default(),
    };
    type Seen = (ShapeKind, [f32; 7], bool, Option<wordcraft_doc::Rgb>, String);
    fn seen(doc: &Document, obj: &InlineObject, at: (f32, f32), out: &mut Vec<Seen>) {
        match obj {
            InlineObject::Shape { kind, w, h, fill, stroke_width, float: f, story, .. } => {
                let text = story.and_then(|id| doc.parts.get(&id)).map_or(String::new(), |p| {
                    let paras = p.blocks.iter().filter_map(|b| if let wordcraft_doc::Block::Para(p) = &**b { Some(p.plain_text()) } else { None });
                    paras.collect::<Vec<_>>().join("|")
                });
                let v = [at.0, at.1, f.x, f.y, *w, *h, f.rot].map(|v| (v * 10.0).round() / 10.0);
                out.push((*kind, [v[0], v[1], v[2], v[3], v[4], v[5], v[6] + stroke_width], f.flip_h, *fill, text));
            }
            InlineObject::Group { children, .. } => children.iter().for_each(|c| seen(doc, &c.obj, (c.x, c.y), out)),
            _ => {}
        }
    }
    let all = |doc: &Document| {
        let mut out = Vec::new();
        for b in doc.body.iter() {
            if let wordcraft_doc::Block::Para(p) = &**b {
                p.objects.iter().for_each(|o| seen(doc, o, (0.0, 0.0), &mut out));
            }
        }
        out
    };
    let mut doc = Document::from_text("body");
    let mut text = |t: &str| {
        let p = Paragraph::with_text(t, CharProps::default());
        doc.add_part(PartKind::TextBox, vec![std::sync::Arc::new(wordcraft_doc::Block::Para(p))])
    };
    let (one, two) = (text("Ўзбек"), text("two"));
    let member = |x, y, obj| {
        let mut obj: InlineObject = obj;
        *obj.float_mut().unwrap() = Float { rot: obj.frame().unwrap().2.rot, flip_h: obj.frame().unwrap().2.flip_h, ..Default::default() };
        GroupChild { x, y, obj }
    };
    let children = vec![
        member(0.0, 0.0, shape(ShapeKind::Rectangle, 0.0, false, None)),
        member(20.0, 60.0, shape(ShapeKind::RoundedRectangle, 30.0, false, Some(two))),
        member(90.0, 70.0, shape(ShapeKind::ElbowConnector, 0.0, true, None)),
    ];
    let group = InlineObject::Group {
        w: 200.0,
        h: 100.0,
        float: Float { wrap: Wrap::Inline, ..Default::default() },
        ch_w: 200.0,
        ch_h: 100.0,
        children,
        canvas: None,
    };
    for obj in [
        group,
        shape(ShapeKind::TextBox, 0.0, false, Some(one)),
        shape(ShapeKind::Arrow, 270.0, true, None),
        shape(ShapeKind::Ellipse, 90.0, false, None),
    ] {
        doc.insert_object(&Pos::body(0, 0), obj, &CharProps::default()).unwrap();
    }
    let want = all(&doc);
    assert_eq!(want.len(), 6);
    // Word reads what an RTF drawing is placed from only here; one in the text has no such place.
    let rtf = String::from_utf8(export("rtf", &doc).unwrap().unwrap()).unwrap();
    let count = |s: &str| rtf.matches(s).count();
    assert_eq!((count("{\\sn posrelh}{\\sv 1}"), count("{\\sn posrelv}{\\sv 2}")), (3, 3));
    // Formats that can't draw keep the text, after the paragraph.
    let mut hidden = doc.clone();
    if let wordcraft_doc::Block::Para(p) = std::sync::Arc::make_mut(&mut hidden.body[0]) {
        p.objects.iter_mut().filter_map(|o| o.float_mut()).for_each(|f| f.hidden = true);
    }
    assert_eq!(String::from_utf8(crate::txt::export(&hidden)).unwrap(), "body\r\n");
    let plain = String::from_utf8(crate::txt::export(&doc)).unwrap();
    assert!(plain.starts_with("body\r\n") && plain.contains("Ўзбек\r\n") && plain.contains("two\r\n") && plain.lines().count() == 3, "{plain:?}");
    for ext in ["html", "md", "tex"] {
        let file = String::from_utf8(crate::export(ext, &doc).unwrap().unwrap()).unwrap();
        assert!(file.contains("Ўзбек") && file.contains("two"), "{ext}: {file}");
    }
    for ext in ["rtf", "odt"] {
        let mut d = doc.clone();
        for round in 1..=2 {
            d = import(ext, &export(ext, &d).unwrap().unwrap()).unwrap().unwrap();
            assert_eq!(all(&d), want, "{ext}, round {round}");
        }
    }
    // Word's stand-in for a drawing in line with the text is no picture.
    let hex: String = [&[1u8, 0, 9, 0, 0, 3][..], &[0; 30]].concat().iter().map(|b| format!("{b:02x}")).collect();
    for (value, pictures) in [(1, 0), (0, 1)] {
        let rtf = format!(
            "{{\\rtf1 a{{\\pict{{\\*\\picprop{{\\sp{{\\sn fPseudoInline}}{{\\sv {value}}}}}}}\\wmetafile8\\picwgoal200\\pichgoal200 {hex}}}b\\par}}"
        );
        assert_eq!(import("rtf", rtf.as_bytes()).unwrap().unwrap().media.len(), pictures);
    }
    let nested = br"{\rtf1 a{\shp{\*\shpinst\shpright2000\shpbottom900{\sp{\sn shapeType}{\sv 202}}{\shptxt out{\shp{\*\shpinst{\shptxt in\par}}{\shprslt old}}\par}}{\shprslt old}}b\par}";
    let d = import("rtf", nested).unwrap().unwrap();
    assert_eq!(all(&d).iter().map(|s| s.4.as_str()).collect::<Vec<_>>(), ["out|in"]);
}

/// A table in a cell stays a table, in a cell with text before and after it, three deep.
#[test]
fn tables_in_cells_stay_tables() {
    use wordcraft_doc::Block;
    fn outline(blocks: &wordcraft_doc::Blocks, out: &mut String) {
        for b in blocks.iter() {
            match &**b {
                Block::Para(p) => *out += &format!("{};", p.plain_text()),
                Block::Table(t) => {
                    *out += "[";
                    for r in &t.rows {
                        *out += "(";
                        for c in &r.cells {
                            outline(&c.blocks, out);
                            *out += "|";
                        }
                        *out += ")";
                    }
                    *out += "]";
                }
            }
        }
    }
    let seen = |d: &Document| {
        let mut out = String::new();
        outline(&d.body, &mut out);
        out
    };
    let html = "<p>a</p><table><tr><td>b<table><tr><td>c</td><td>d<table><tr><td>e</td></tr></table></td></tr><tr><td>f</td><td>g</td></tr></table><p>h</p></td><td>i</td></tr><tr><td>j</td><td><table><tr><td>k</td></tr></table></td></tr></table><p>l</p>";
    let doc = import("html", html.as_bytes()).unwrap().unwrap();
    let want = seen(&doc);
    assert_eq!(want.matches('[').count(), 4, "{want}");
    for ext in ["rtf", "odt"] {
        let file = export(ext, &doc).unwrap().unwrap();
        assert_eq!(seen(&import(ext, &file).unwrap().unwrap()), want, "{ext}");
    }
    // A table in a cell is no wider than the cell.
    let rtf = String::from_utf8(export("rtf", &doc).unwrap().unwrap()).unwrap();
    let rights: Vec<i32> =
        rtf.split("\\nesttableprops").skip(1).filter_map(|p| p.split("\\nestrow").next()?.rsplit("\\cellx").next()?.trim().parse().ok()).collect();
    assert!(rights.len() == 4 && rights.iter().all(|r| *r < 4700), "{rights:?}");
    // A file that breaks off, or closes what it never opened.
    for rtf in
        [r"{\rtf1\pard\intbl\itap3 x\nestcell", r"{\rtf1 a\nestrow\nestcell b\row\pard c\par}", r"{\rtf1\pard\intbl\itap2 x\cell\row\pard y\par}"]
    {
        let d = import("rtf", rtf.as_bytes()).unwrap().unwrap();
        assert!(seen(&d).contains(if rtf.contains('x') { 'x' } else { 'c' }), "{rtf}: {}", seen(&d));
    }
}

/// `.rtf` cells have no margins the row does not name (Word: nine rows measured).
#[test]
fn rtf_cells_have_only_the_margins_named() {
    for (words, want) in [("", [0.0; 4]), ("\\trgaph108", [0.0, 5.4, 0.0, 5.4]), ("\\trpaddl200\\trpaddfl3", [0.0, 10.0, 0.0, 0.0])] {
        let rtf = format!("{{\\rtf1\\trowd{words}\\cellx3000\\pard\\intbl a\\cell\\row\\pard b\\par}}");
        let d = import("rtf", rtf.as_bytes()).unwrap().unwrap();
        let t = d.body.iter().find_map(|b| b.as_table()).unwrap();
        assert_eq!(t.props.cell_margins, Some(want), "{words}");
    }
}

/// The footnotes and endnotes of an HTML file, Word's or ours, are notes again; one with no text or
/// no mark stays text, and so does what is pasted.
#[test]
fn html_notes_are_notes_again() {
    use wordcraft_doc::para::NoteKind;
    fn paras(blocks: &wordcraft_doc::Blocks) -> Vec<&Paragraph> {
        blocks
            .iter()
            .flat_map(|b| match &**b {
                Block::Para(p) => vec![p],
                Block::Table(t) => t.rows.iter().flat_map(|r| &r.cells).flat_map(|c| paras(&c.blocks)).collect(),
            })
            .collect()
    }
    // A mark of its own may stand in the note's text as text.
    let refs = |d: &Document| -> Vec<(bool, String, String)> {
        let objects = paras(&d.body).into_iter().flat_map(|p| &p.objects);
        objects
            .filter_map(|o| {
                let InlineObject::NoteRef { kind, id, custom } = o else { return None };
                let text: Vec<String> = paras(&d.parts[id].blocks).iter().map(|p| p.plain_text()).collect();
                Some((*kind == NoteKind::Endnote, custom.clone(), text.join("|").trim_start_matches(['*', ' ']).trim().to_string()))
            })
            .collect()
    };
    let note = |id: &str, back: &str, mark: &str, text: &str| {
        format!(
            "<div id={id}><p class=MsoFootnoteText><a href=\"#_{back}\" name=\"_{id}\" title=\"\"><span class=MsoFootnoteReference>{mark}</span></a> {text}</p></div>"
        )
    };
    let mark = |id: &str, back: &str, mark: &str| {
        format!("<a href=\"#_{id}\" name=\"_{back}\" title=\"\"><span class=MsoFootnoteReference>{mark}</span></a>")
    };
    let html = format!(
        "<html><body><p>One{}.</p><table><tr><td>Two{}</td></tr></table><p>Three{} and {}</p><div><br clear=all><hr align=left size=1 width=\"33%\">{}{}</div><div><hr>{}</div><p>After</p>{}</body></html>",
        mark("ftn1", "ftnref1", "[1]"),
        mark("ftn2", "ftnref2", "*"),
        mark("edn1", "ednref1", "[i]"),
        mark("ftn9", "ftnref9", "[9]"),
        note("ftn1", "ftnref1", "[1]", "first</p><p>more"),
        note("ftn2", "ftnref2", "*", "second"),
        note("edn1", "ednref1", "[i]", "end"),
        note("ftn7", "ftnref7", "[7]", "nobody's"),
    );
    let doc = import("html", html.as_bytes()).unwrap().unwrap();
    let want = vec![(false, String::new(), "first|more".to_string()), (false, "*".into(), "second".into()), (true, String::new(), "end".into())];
    assert_eq!(refs(&doc), want);
    let body = doc.plain_text(wordcraft_doc::StoryRef::Body);
    assert!(body.contains("[9]") && body.contains("After") && body.contains("nobody's"), "{body}");
    assert!(!body.contains("first") && !body.contains("[1]") && !body.contains("[i]"), "{body}");
    for ext in ["html", "rtf", "odt"] {
        let file = export(ext, &doc).unwrap().unwrap();
        assert_eq!(refs(&import(ext, &file).unwrap().unwrap()), want, "{ext}");
    }
    assert!(refs(&crate::html::import(&html)).is_empty());
}

/// The page of an HTML file, as Word reads it (14 files measured): `@page` by the class of a
/// division in use, the last one for the whole file unless a section break comes between.
#[test]
fn html_files_keep_their_pages() {
    let css = "<style><!-- /* Page Definitions */ @page A{size:400pt 600pt;margin:1in 2in 30pt 40pt;} @page B{size:842pt 595pt;margin:20pt;} @page C{size:A5;margin:36pt;}\ndiv.A\n\t{page:A;} div.B{page:B;} div.C{page:C;}--></style>";
    let pages = |body: &str| -> Vec<[f32; 6]> {
        let html = format!("<html><head>{css}</head><body>{body}</body></html>");
        let d = import("html", html.as_bytes()).unwrap().unwrap();
        d.sections().iter().map(|(_, s)| [s.page_w, s.page_h, s.margin_top, s.margin_right, s.margin_bottom, s.margin_left]).collect()
    };
    let (a, b) = ([400.0, 600.0, 72.0, 144.0, 30.0, 40.0], [842.0, 595.0, 20.0, 20.0, 20.0, 20.0]);
    let def = pages("<p>x</p>");
    let (one, two) = ("<div class=A><p>one</p></div>", "<div class=B><p>two</p></div>");
    assert_eq!(pages(one), [a]);
    assert_eq!(pages(&format!("{one}<br clear=all style='page-break-before:always'>{two}")), [b]);
    assert_eq!(pages(&format!("{one}<br clear=all style='page-break-before:always;mso-break-type:section-break'>{two}")), [a, b]);
    // A picture wider than a web page's place for it stays as it is on a page of the file's own.
    let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
    let width = |css: &str| {
        let html = format!("<html><head>{css}</head><body><div class=B><p><img width=1000 height=100 src=\"{png}\"></p></div></body></html>");
        let d = import("html", html.as_bytes()).unwrap().unwrap();
        let p = d.body[0].as_para().unwrap();
        if let Some(InlineObject::Image { w, .. }) = p.objects.first() { *w } else { 0.0 }
    };
    assert_eq!((width(""), width(css)), (468.0, 750.0));
    assert_eq!(pages("<div class=C><p>x</p></div>"), [[def[0][0], def[0][1], 36.0, 36.0, 36.0, 36.0]]);
}

/// Column widths, cell padding and vertical alignment of an HTML file's table. Percentages, and
/// tables wider than the page, keep the text's width; so does what is pasted.
#[test]
fn html_files_keep_their_table_measures() {
    let table = |rows: &str| format!("<table border=1>{rows}</table>");
    let of = |d: &Document| {
        let t = d.body.iter().find_map(|b| b.as_table()).unwrap();
        (t.grid.clone(), t.rows[0].cells[0].props.margins, t.rows[0].cells[0].props.valign)
    };
    let read = |html: &str| of(&import("html", html.as_bytes()).unwrap().unwrap());
    let merged = table(
        "<tr><td colspan=2 valign=bottom style='width:3in;padding:1pt 2pt 3pt 4pt'>x</td></tr><tr><td width=100>a</td><td style='width:50pt'>b</td></tr>",
    );
    assert_eq!(read(&merged), (vec![75.0, 50.0], Some([1.0, 4.0, 3.0, 2.0]), Some(wordcraft_doc::props::VAlign::Bottom)));
    let even = |html: &str| {
        let g = read(html).0;
        g.len() == 2 && (g[0] - g[1]).abs() < 0.01 && g[0] > 150.0
    };
    assert!(even(&table("<tr><td width=\"20%\">a</td><td width=\"80%\">b</td></tr>")));
    assert!(even(&table("<tr><td width=2000>a</td><td width=100>b</td></tr>")));
    assert_eq!(of(&crate::html::import(&merged)).1, None);
    let html = "<table border=1 align=center style='margin-left:-7pt'><tr></tr><tr style='height:30pt'><td>a</td></tr><tr height=40><td>b</td></tr><tr><td>c</td></tr></table>";
    let d = import("html", html.as_bytes()).unwrap().unwrap();
    let t = d.body.iter().find_map(|b| b.as_table()).unwrap();
    assert_eq!((t.props.indent, t.props.align), (Some(-7.0), Some(Align::Center)));
    assert_eq!(t.rows.iter().map(|r| r.props.height).collect::<Vec<_>>(), [Some(30.0), Some(30.0), None]);
}

/// A web page without Word's style sheet looks as Word shows one: Times New Roman in single
/// lines, space around its paragraphs and headings, and what its own style sheet says of elements.
#[test]
fn web_pages_look_as_in_word() {
    use wordcraft_doc::props::LineSpacing;
    let looks = |html: &str| {
        let d = import("html", html.as_bytes()).unwrap().unwrap();
        let look = |p: &Paragraph| {
            let (rp, rc) = (d.styles.resolve_para(&p.props), d.styles.resolve_char(p.props.style.as_deref(), &p.runs[0].props));
            (rc.font, rc.size, rc.bold, rp.space_before, rp.space_after, rp.line_spacing)
        };
        d.body.iter().filter_map(|b| b.as_para()).filter(|p| !p.runs.is_empty()).map(look).collect::<Vec<_>>()
    };
    let one = LineSpacing::Multiple(1.0);
    let times = || "Times New Roman".to_string();
    let plain = looks("<h1>h</h1><p>p</p><div>d</div><p style='margin:0 0 3pt'>q</p><ul><li>i</li></ul>");
    let want = [
        (times(), 24.0, true, 14.0, 14.0, one),
        (times(), 12.0, false, 14.0, 14.0, one),
        (times(), 12.0, false, 0.0, 0.0, one),
        (times(), 12.0, false, 0.0, 3.0, one),
        (times(), 12.0, false, 0.0, 0.0, one),
    ];
    assert_eq!(plain, want);
    let css =
        "<style>body{font-family:Arial;font-size:10pt} p, td{margin:2pt 0;font-weight:bold} h1{font-size:20pt;margin:0} .big{font-size:30pt}</style>";
    let styled = looks(&format!("{css}<h1>h</h1><p>p</p><p class=big>b</p>"));
    let arial = || "Arial".to_string();
    let want = [(arial(), 20.0, true, 0.0, 0.0, one), (arial(), 10.0, true, 2.0, 2.0, one), (arial(), 30.0, true, 2.0, 2.0, one)];
    assert_eq!(styled, want);
    let d = import("html", b"<blockquote>q</blockquote>").unwrap().unwrap();
    let quote = d.styles.resolve_para(&d.body[0].as_para().unwrap().props);
    assert_eq!((quote.indent_left, quote.indent_right, quote.align), (36.0, 36.0, Align::Left));
    // The rules reach the cells and their widths.
    let html = "<style>td{width:50pt;padding:2pt}.w{width:90pt}</style><table><tr><td>a</td><td class=w>b</td></tr></table>";
    let d = import("html", html.as_bytes()).unwrap().unwrap();
    let t = d.body.iter().find_map(|b| b.as_table()).unwrap();
    assert_eq!((&t.grid[..], t.rows[0].cells[0].props.margins), (&[50.0, 90.0][..], Some([2.0; 4])));
}

/// A table the text flows around in an HTML file stands where Word puts it.
#[test]
fn html_files_keep_their_floating_tables() {
    use wordcraft_doc::para::{Anchor, FloatAlign};
    let read = |attrs: &str| {
        let html = format!("<table border=1 {attrs}><tr><td>a</td></tr></table><p>x</p>");
        let d = import("html", html.as_bytes()).unwrap().unwrap();
        let p = &d.body.iter().find_map(|b| b.as_table()).unwrap().props;
        assert!(p.float.is_none() || (p.indent.is_none() && p.align.is_none()), "{attrs}");
        p.float
    };
    let f = read("align=left style='margin-left:6.75pt;margin-right:6pt;margin-top:4pt'").unwrap();
    assert_eq!((f.h_rel, f.v_rel, f.h_align, f.dist, f.overlap), (Anchor::Column, Anchor::Paragraph, None, [9.0, 4.0, 8.25, 0.0], true));
    assert_eq!(read("align=right").unwrap().h_align, Some(FloatAlign::End));
    let f = read("align=left style='mso-table-anchor-vertical:page;mso-table-anchor-horizontal:page;mso-table-left:200.0pt;mso-table-top:bottom;mso-table-overlap:never'").unwrap();
    assert_eq!((f.h_rel, f.v_rel, f.x, f.h_align, f.v_align, f.overlap), (Anchor::Page, Anchor::Page, 200.0, None, Some(FloatAlign::End), false));
    let f = read("align=right style='mso-table-anchor-horizontal:margin;mso-table-left:-20pt'").unwrap();
    assert_eq!((f.h_rel, f.v_rel, f.x, f.h_align), (Anchor::Margin, Anchor::Margin, -20.0, None));
    assert_eq!(read("align=center style='float:left'"), None);
}

/// The classes and heading rules of an HTML file's style sheet: Word's normal text and headings
/// become the document's styles, other classes the paragraph's own formatting.
#[test]
fn html_files_keep_their_style_sheet() {
    use wordcraft_doc::props::LineSpacing;
    let css = "<style><!-- /* Style Definitions */\n p.MsoNormal, li.MsoNormal\n\t{margin-top:0cm; margin-bottom:8.0pt; line-height:107%; font-size:11.0pt; font-family:\"Calibri\",sans-serif;}\nh1\n\t{margin-top:12.0pt; font-size:16.0pt; font-weight:normal;}\n.a3 {margin:0cm 1pt 2pt 36pt; font-size:9pt; text-indent:-18.0pt;}\n@media print { p.a3 {font-size:30pt;} } div p.a3 {font-size:40pt;} span.r {color:red;} --></style>";
    let html = format!(
        "<html><head>{css}</head><body><p class=MsoNormal>n</p><h1>h</h1><p class=a3 style='line-height:14pt'>a<span class=r>r</span></p></body></html>"
    );
    let d = import("html", html.as_bytes()).unwrap().unwrap();
    let paras: Vec<&Paragraph> = d.body.iter().filter_map(|b| b.as_para()).collect();
    let resolved = |p: &Paragraph| {
        let (rp, rc) = (d.styles.resolve_para(&p.props), d.styles.resolve_char(p.props.style.as_deref(), &p.runs[0].props));
        (rp, rc)
    };
    let (n, nc) = resolved(paras[0]);
    assert_eq!((n.space_after, n.line_spacing, nc.size, nc.font.as_str()), (8.0, LineSpacing::Multiple(1.07), 11.0, "Calibri"));
    assert_eq!(paras[0].runs[0].props, CharProps::default());
    let (h, hc) = resolved(paras[1]);
    assert_eq!((h.space_before, hc.size, hc.bold), (12.0, 16.0, false));
    let (a, ac) = resolved(paras[2]);
    assert_eq!((a.space_after, a.indent_left, a.indent_first, a.line_spacing, ac.size), (2.0, 36.0, -18.0, LineSpacing::AtLeast(14.0), 9.0));
    assert!(paras[2].runs[1].props.color.is_some());
    assert_eq!(crate::html::import(&html).styles, crate::html::import("<p>x</p>").styles);
    let html = "<style>p.L{margin-bottom:8pt} p.LCxSpFirst{margin-bottom:0}</style><p class=LCxSpFirst>a<span style='font:bold 7.0pt \"Times New Roman\"'>b</span></p>";
    let p = import("html", html.as_bytes()).unwrap().unwrap().body[0].as_para().unwrap().clone();
    let b = &p.runs[1].props;
    assert_eq!((p.props.space_after, b.size, b.font.as_deref(), b.bold), (Some(8.0), Some(7.0), Some("Times New Roman"), Some(true)));
    // In a table and a list too.
    let html = format!(
        "<html><head>{css}</head><body><table border=1><tr><td><p class=MsoNormal>c</p></td></tr></table><ol><li class=MsoNormal>l</li></ol></body></html>"
    );
    let d = import("html", html.as_bytes()).unwrap().unwrap();
    let cell = d.body.iter().find_map(|b| b.as_table()).unwrap().rows[0].cells[0].blocks[0].as_para().unwrap().clone();
    assert_eq!((cell.props.space_after, cell.props.line_spacing), (Some(8.0), Some(LineSpacing::Multiple(1.07))));
    let item = d.body.iter().filter_map(|b| b.as_para()).find(|p| p.plain_text() == "l").unwrap();
    assert_eq!((item.props.contextual_spacing, item.props.indent_left), (Some(false), None));
}

/// A picture with parts cut off, in the text and beside it, keeps them hidden; `.html` gets what shows.
#[test]
fn a_cropped_picture_stays_cropped() {
    use wordcraft_doc::para::{Anchor, Float, InlineObject, Wrap};
    // 200 dots to the inch: the size ODF counts what is cut off in.
    let mut png = Vec::new();
    image::DynamicImage::new_rgb8(100, 50).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let mut chunk = b"pHYs".to_vec();
    chunk.extend([0, 0, 0x1e, 0xc2, 0, 0, 0x1e, 0xc2, 1]);
    let crc = chunk.iter().fold(!0u32, |c, b| (0..8).fold(c ^ u32::from(*b), |c, _| if c & 1 == 1 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 }));
    png.splice(33..33, [&9u32.to_be_bytes()[..], &chunk, &(!crc).to_be_bytes()].concat());
    let size = crate::model::natural_size(&png).unwrap();
    assert!((size.0 - 36.0).abs() < 0.01 && (size.1 - 18.0).abs() < 0.01, "{size:?}");
    let mut doc = Document::from_text("body");
    let media = doc.add_media(png, "png");
    let beside = Float { wrap: Wrap::Square, h_rel: Anchor::Page, v_rel: Anchor::Paragraph, x: 30.0, y: 50.0, ..Default::default() };
    let want = [([0.1f32, 0.2, 0.3, 0.05], beside), ([-0.1, 0.0, 0.0, -0.2], Float::default())];
    for (crop, float) in want.clone() {
        let pic = InlineObject::Image { media: media.clone(), w: 60.0, h: 40.0, alt: String::new(), float, crop, ole: None };
        doc.insert_object(&wordcraft_doc::Pos::body(0, 0), pic, &Default::default()).unwrap();
    }
    let seen = |d: &Document| {
        let wordcraft_doc::Block::Para(p) = &*d.body[0] else { panic!() };
        let pics = p.objects.iter().filter_map(|o| if let InlineObject::Image { w, h, crop, .. } = o { Some((*w, *h, *crop)) } else { None });
        pics.collect::<Vec<_>>()
    };
    for ext in ["rtf", "odt"] {
        let got = seen(&import(ext, &export(ext, &doc).unwrap().unwrap()).unwrap().unwrap());
        assert_eq!(got.len(), 2, "{ext}");
        for (crop, _) in &want {
            let near = |g: &(f32, f32, [f32; 4])| {
                (g.0 - 60.0).abs() < 0.1 && (g.1 - 40.0).abs() < 0.1 && g.2.iter().zip(crop).all(|(a, b)| (a - b).abs() < 0.003)
            };
            assert!(got.iter().any(near), "{ext}: {crop:?} not in {got:?}");
        }
    }
    let html = import("html", &export("html", &doc).unwrap().unwrap()).unwrap().unwrap();
    let mut px: Vec<_> = html.media.values().map(|m| crate::model::image_px(m).unwrap()).collect();
    px.sort_unstable();
    assert_eq!(px, [(60, 38), (100, 50)]);
}

/// A picture wider than a 6.5" column keeps the size its file gives it, and a metafile is one.
#[test]
fn a_wide_picture_keeps_its_size() {
    let mut doc = Document::from_text("body");
    let wmf: Vec<u8> = [&[1u8, 0, 9, 0, 0, 3][..], &[0; 30]].concat();
    let mut png = Vec::new();
    image::RgbaImage::new(2, 1).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    doc.media.insert("m.png".into(), std::sync::Arc::new(png));
    doc.media.insert("m.wmf".into(), std::sync::Arc::new(wmf));
    let pic = |media: &str| wordcraft_doc::para::InlineObject::Image {
        media: media.into(),
        w: 524.0,
        h: 288.0,
        alt: String::new(),
        float: Default::default(),
        crop: [0.0; 4],
        ole: None,
    };
    for media in ["m.wmf", "m.png"] {
        doc.insert_object(&wordcraft_doc::Pos::body(0, 0), pic(media), &Default::default()).unwrap();
    }
    for ext in ["rtf", "odt"] {
        let d = import(ext, &export(ext, &doc).unwrap().unwrap()).unwrap().unwrap();
        let wordcraft_doc::Block::Para(p) = &*d.body[0] else { panic!("no paragraph") };
        assert_eq!(p.objects.iter().filter_map(|o| o.frame()).map(|(w, h, _)| (w, h)).collect::<Vec<_>>(), [(524.0, 288.0); 2], "{ext}");
        assert!(d.media.values().any(|m| m.starts_with(&[1, 0, 9, 0, 0, 3])), "{ext}");
    }
}
