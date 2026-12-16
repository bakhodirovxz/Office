use super::*;

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}
fn rfind(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).rposition(|w| w == needle)
}

/// Parses the xref table back and checks each in-use entry points at `N 0 obj`.
fn check_xref(pdf: &[u8]) -> usize {
    let sx = rfind(pdf, b"startxref\n").unwrap();
    let rest = std::str::from_utf8(&pdf[sx + 10..]).unwrap();
    let off: usize = rest.lines().next().unwrap().trim().parse().unwrap();
    assert!(pdf[off..].starts_with(b"xref\n"), "startxref points at xref");
    let table = std::str::from_utf8(&pdf[off..sx]).unwrap();
    let mut lines = table.lines();
    assert_eq!(lines.next(), Some("xref"));
    let hdr: Vec<usize> = lines.next().unwrap().split(' ').map(|x| x.parse().unwrap()).collect();
    assert_eq!(hdr[0], 0);
    let count = hdr[1];
    let mut checked = 0;
    for i in 0..count {
        let e = lines.next().unwrap();
        assert_eq!(e.len(), 19, "entry `{e}` (20 bytes with newline)");
        let o: usize = e[..10].parse().unwrap();
        if e.trim_end().ends_with('n') {
            let want = format!("{i} 0 obj");
            assert!(pdf[o..].starts_with(want.as_bytes()), "object {i} at {o}");
            checked += 1;
        }
    }
    assert!(table.contains("trailer"));
    assert!(table.contains(&format!("/Size {count}")));
    checked
}

#[test]
fn minimal_document() {
    let pdf = PdfDoc::new().finish();
    assert!(pdf.starts_with(b"%PDF-1.7"));
    assert!(pdf.ends_with(b"%%EOF\n"));
    assert!(check_xref(&pdf) >= 5);
}

#[test]
fn drawing_and_text() {
    let mut d = PdfDoc::new();
    d.info.title = "Report (Q1)".into();
    let p = d.add_page(612.0, 792.0);
    p.fill_rect(10.0, 10.0, 100.0, 20.0, [255, 255, 0]);
    p.rect_stroke(10.0, 10.0, 100.0, 20.0, 0.5, [0, 0, 0]);
    p.stroke_line(0.0, 0.0, 612.0, 792.0, 1.0, [255, 0, 0]);
    p.stroke_line_dashed(0.0, 5.0, 100.0, 5.0, 1.0, [0, 0, 0], &[3.0, 2.0]);
    p.polygon(&[[0.0, 0.0], [10.0, 0.0], [5.0, 8.0]], Some([0, 0, 255]), Some(([0, 0, 0], 1.0)));
    p.circle(300.0, 300.0, 20.0, Some([0, 128, 0]), None);
    p.save();
    p.clip_rect(0.0, 0.0, 50.0, 50.0);
    p.text(72.0, 72.0, 12.0, Font::Helvetica, [0, 0, 0], "Hello (world) \\ café €5");
    p.restore();
    p.text_rotated(100.0, 100.0, 9.0, Font::TimesBold, [0, 0, 0], "Up", -std::f32::consts::FRAC_PI_2);
    let p2 = d.add_page(842.0, 595.0);
    p2.text(10.0, 20.0, 10.0, Font::CourierBold, [0, 0, 0], "Second");
    assert_eq!(d.page_count(), 2);
    let pdf = d.finish();
    check_xref(&pdf);
    assert!(find(&pdf, b"(Hello \\(world\\) \\\\ caf\\351 \\2005) Tj").is_some());
    assert!(find(&pdf, b"(Second) Tj").is_some());
    assert!(find(&pdf, b"/BaseFont /Helvetica /Encoding /WinAnsiEncoding").is_some());
    assert!(find(&pdf, b"/BaseFont /Courier-Bold").is_some());
    assert!(find(&pdf, b"/BaseFont /Times-Bold").is_some());
    assert!(find(&pdf, b"/Count 2").is_some());
    assert!(find(&pdf, b"/MediaBox [0 0 842 595]").is_some());
    assert!(find(&pdf, b"/Title (Report \\(Q1\\))").is_some());
    // Top-left origin: a line from (0,0) starts at the top of the page.
    assert!(find(&pdf, b"0 792 m 612 0 l S").is_some());
}

#[test]
fn images_with_alpha() {
    let mut d = PdfDoc::new();
    let p = d.add_page(200.0, 200.0);
    let mut px = Vec::new();
    for i in 0..16u8 {
        px.extend_from_slice(&[i * 10, 0, 0, if i < 8 { 255 } else { 128 }]);
    }
    p.image_rgba(10.0, 10.0, 40.0, 40.0, &px, 4, 4);
    p.image_rgba(10.0, 10.0, 40.0, 40.0, &[255; 16], 2, 2); // opaque: no mask
    p.image_rgba(0.0, 0.0, 1.0, 1.0, &[1, 2, 3], 4, 4); // too short: ignored
    let pdf = d.finish();
    check_xref(&pdf);
    assert!(find(&pdf, b"/SMask").is_some());
    assert!(find(&pdf, b"/Im1 Do").is_some());
    assert!(find(&pdf, b"/Im2 Do").is_some());
    assert!(find(&pdf, b"/Im3").is_none());
}

#[test]
fn run_length_roundtrip() {
    fn decode(d: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < d.len() {
            let l = d[i];
            i += 1;
            if l == 128 {
                break;
            } else if l < 128 {
                out.extend_from_slice(&d[i..i + l as usize + 1]);
                i += l as usize + 1;
            } else {
                out.extend(std::iter::repeat_n(d[i], 257 - l as usize));
                i += 1;
            }
        }
        out
    }
    let cases: Vec<Vec<u8>> = vec![
        vec![],
        vec![1],
        vec![1, 1],
        vec![1, 2, 3, 3, 3, 3, 4, 5, 5],
        (0..1000).map(|i| (i / 7) as u8).collect(),
        (0..1000).map(|i| (i * 31 % 251) as u8).collect(),
        vec![9; 300],
    ];
    for c in cases {
        assert_eq!(decode(&run_length(&c)), c);
    }
}

#[test]
fn widths() {
    assert!((text_width(Font::Helvetica, 10.0, "Hello") - 22.78).abs() < 0.01);
    assert!(text_width(Font::HelveticaBold, 10.0, "Hello") > text_width(Font::Helvetica, 10.0, "Hello"));
    assert_eq!(text_width(Font::Courier, 10.0, "abc"), 18.0);
    assert!(text_width(Font::TimesRoman, 12.0, "é") > 0.0);
    assert_eq!(text_width(Font::Helvetica, 10.0, ""), 0.0);
    assert_eq!(Font::family_for("Calibri"), Family::Sans);
    assert_eq!(Font::family_for("Times New Roman"), Family::Serif);
    assert_eq!(Font::family_for("Consolas"), Family::Mono);
    assert_eq!(Font::styled(Family::Serif, true, true), Font::TimesBoldItalic);
}

#[test]
fn hostile_inputs_never_panic() {
    let mut d = PdfDoc::new();
    let p = d.add_page(f32::NAN, -5.0);
    p.text(f32::INFINITY, f32::NAN, 1e30, Font::Helvetica, [0, 0, 0], "x");
    p.fill_rect(0.0, 0.0, -1.0, 5.0, [0, 0, 0]);
    p.polygon(&[], None, None);
    p.circle(0.0, 0.0, -3.0, Some([0, 0, 0]), None);
    p.restore();
    p.restore();
    p.save();
    p.image_rgba(0.0, 0.0, 10.0, 10.0, &[], u32::MAX, u32::MAX);
    let pdf = d.finish();
    check_xref(&pdf);
}

fn page_content(d: &PdfDoc) -> &str {
    &d.pages[0].content
}

#[test]
fn text_width_does_not_overflow() {
    // 8,000,000 x 556 units exceeds u32::MAX: a u32 sum panics in debug builds.
    let long = "a".repeat(8_000_000);
    let w = text_width(Font::Helvetica, 10.0, &long);
    assert!(w.is_finite() && w > 0.0);
    assert!(w > text_width(Font::Helvetica, 10.0, &"a".repeat(7_000_000)));
}

#[test]
fn all_zero_dash_is_drawn_solid() {
    let mut d = PdfDoc::new();
    let p = d.add_page(100.0, 100.0);
    p.stroke_line_dashed(0.0, 0.0, 50.0, 0.0, 1.0, [0, 0, 0], &[0.0, 0.0]);
    p.polyline(&[[0.0, 0.0], [5.0, 5.0]], 1.0, [0, 0, 0], &[0.0, 0.0001, f32::NAN]);
    p.stroke_line_dashed(0.0, 0.0, 50.0, 0.0, 1.0, [0, 0, 0], &[3.0, 2.0]);
    let c = page_content(&d);
    assert_eq!(c.matches("[] 0 d").count(), 2);
    assert!(!c.contains("[0 0]"));
    assert!(c.contains("[3 2] 0 d"));
}

#[test]
fn negative_and_nan_stroke_widths_become_zero() {
    let mut d = PdfDoc::new();
    let p = d.add_page(100.0, 100.0);
    p.rect_stroke(1.0, 1.0, 10.0, 10.0, -3.0, [0, 0, 0]);
    p.stroke_line(0.0, 0.0, 5.0, 5.0, f32::NAN, [0, 0, 0]);
    p.polygon(&[[0.0, 0.0], [5.0, 0.0], [5.0, 5.0]], None, Some(([0, 0, 0], -1.0)));
    p.circle(20.0, 20.0, 5.0, None, Some(([0, 0, 0], f32::NEG_INFINITY)));
    let c = page_content(&d);
    assert_eq!(c.matches("\n0 w ").count(), 4);
    assert!(!c.contains("-1 w") && !c.contains("-3 w"));
}

#[test]
fn non_finite_image_size_stores_nothing() {
    let mut d = PdfDoc::new();
    let p = d.add_page(200.0, 200.0);
    let px = [255u8; 16];
    for (w, h) in [(f32::NAN, 10.0), (10.0, f32::NAN), (f32::INFINITY, 10.0), (-1.0, 10.0)] {
        p.image_rgba(0.0, 0.0, w, h, &px, 2, 2);
    }
    p.image_rgba(f32::NAN, 0.0, 10.0, 10.0, &px, 2, 2);
    assert!(p.images.is_empty());
    assert!(p.content.is_empty());
}

#[test]
fn every_draw_method_survives_hostile_numbers() {
    let bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -7.0, 0.0, 1.0e30, -1.0e30];
    let px = [200u8; 16];
    let mut d = PdfDoc::new();
    let p = d.add_page(300.0, 300.0);
    for &a in &bad {
        for &b in &bad {
            p.clip_rect(a, b, a, b);
            p.fill_rect(a, b, b, a, [1, 2, 3]);
            p.rect_stroke(a, b, a, b, a, [1, 2, 3]);
            p.stroke_line(a, b, b, a, a, [1, 2, 3]);
            p.stroke_line_dashed(a, b, b, a, b, [1, 2, 3], &[a, b, 0.0]);
            p.polyline(&[[a, b], [b, a], [1.0, 1.0]], a, [1, 2, 3], &[b, a]);
            p.polygon(&[[a, b], [b, a], [1.0, 1.0]], Some([1, 2, 3]), Some(([4, 5, 6], a)));
            p.circle(a, b, b, Some([1, 2, 3]), Some(([4, 5, 6], a)));
            p.text(a, b, a, Font::Helvetica, [0, 0, 0], "x");
            p.text_rotated(a, b, 10.0, Font::TimesRoman, [0, 0, 0], "y", b);
            p.image_rgba(a, b, b, a, &px, 2, 2);
        }
    }
    p.stroke_line_dashed(0.0, 0.0, 1.0, 1.0, 1.0, [0, 0, 0], &[0.0; 100]);
    let c = page_content(&d);
    assert!(!c.contains("NaN") && !c.contains("inf"));
    let pdf = d.finish();
    check_xref(&pdf);
}

/// Decodes the `<FEFF…>` hex string following `key` in the file bytes.
fn utf16_entry(pdf: &[u8], key: &str) -> String {
    let at = find(pdf, key.as_bytes()).unwrap() + key.len();
    let rest = std::str::from_utf8(&pdf[at..at + 9000.min(pdf.len() - at)]).unwrap_or("");
    let hex = rest.trim_start().strip_prefix("<FEFF").unwrap();
    let hex = &hex[..hex.find('>').unwrap()];
    let units: Vec<u16> = (0..hex.len()).step_by(4).map(|i| u16::from_str_radix(&hex[i..i + 4], 16).unwrap()).collect();
    String::from_utf16(&units).unwrap()
}

#[test]
fn info_strings_with_non_ascii_are_utf16be() {
    let mut doc = PdfDoc::new();
    doc.add_page(200.0, 200.0);
    doc.info.title = "Übersicht €5 – “Q1” 日本 😀".into();
    doc.info.author = "Müller & Søn".into();
    let pdf = doc.finish();
    assert_eq!(utf16_entry(&pdf, "/Title"), "Übersicht €5 – “Q1” 日本 😀");
    assert_eq!(utf16_entry(&pdf, "/Author"), "Müller & Søn");
}

#[test]
fn ascii_info_strings_stay_literal_and_escaped() {
    let mut doc = PdfDoc::new();
    doc.add_page(200.0, 200.0);
    doc.info.title = r"Q1 (draft) a\b".into();
    let pdf = doc.finish();
    assert!(find(&pdf, br"/Title (Q1 \(draft\) a\\b)").is_some());
    assert!(find(&pdf, format!("/Producer ({} PDF)", option_env!("OFFICE_PRODUCT_NAME").unwrap_or("GridCraft")).as_bytes()).is_some());
}

#[test]
fn info_strings_are_capped() {
    let mut doc = PdfDoc::new();
    doc.add_page(200.0, 200.0);
    doc.info.title = "日".repeat(100_000);
    let pdf = doc.finish();
    assert_eq!(utf16_entry(&pdf, "/Title").chars().count(), MAX_INFO_CHARS);
}

// ---- embedded TrueType faces ----------------------------------------------------------------

use std::sync::OnceLock;

/// Ubuntu Light (Latin, Cyrillic, Greek), registered once for the whole test binary.
fn ubuntu() -> Font {
    static F: OnceLock<Font> = OnceLock::new();
    *F.get_or_init(|| register_face(epaint_default_fonts::UBUNTU_LIGHT.to_vec(), 0, None).unwrap())
}

/// A face with no Cyrillic that falls back to [`ubuntu`].
fn emoji_with_fallback() -> Font {
    static F: OnceLock<Font> = OnceLock::new();
    *F.get_or_init(|| register_face(epaint_default_fonts::NOTO_EMOJI_REGULAR.to_vec(), 0, Some(ubuntu())).unwrap())
}

const RU: &str = "Привет, мир! Сотрудники: Иванов Иван Иванович";
/// Uzbek Latin with U+02BC (tutuq belgisi), which Ubuntu Light has; U+02BB (oʻ, gʻ) it lacks.
const UZ_LATN: &str = "Ozbekiston Respublikasi, maʼlumot, sanʼat";
/// Uzbek Latin with U+02BB and U+02BC.
const UZ_OKINA: &str = "Oʻzbekiston Respublikasi, gʻoya, maʼlumot, sanʼat";

/// A system face that has U+02BB, if the machine has one (the bundled Ubuntu Light does not).
fn system_face_with_okina() -> Option<Font> {
    static F: OnceLock<Option<Font>> = OnceLock::new();
    *F.get_or_init(|| {
        let paths = [
            "C:/Windows/Fonts/arial.ttf",
            "C:/Windows/Fonts/calibri.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
            "/Library/Fonts/Arial.ttf",
            "/System/Library/Fonts/Supplemental/Arial.ttf",
        ];
        paths.iter().find_map(|p| register_face(std::fs::read(p).ok()?, 0, Some(ubuntu())).filter(|f| f.covers(UZ_OKINA)))
    })
}
const UZ_CYRL: &str = "Ўзбекистон Ғ қ ҳ";

/// Decodes the text a PDF viewer would extract: every `<hex> Tj` of the page content mapped
/// through the `ToUnicode` `bfchar` entries of the embedded face(s).
fn extract(pdf: &[u8]) -> String {
    let s = String::from_utf8_lossy(pdf).into_owned();
    let mut map = std::collections::HashMap::new();
    for block in s.split("beginbfchar").skip(1) {
        let block = block.split("endbfchar").next().unwrap();
        for line in block.lines().filter(|l| l.starts_with('<')) {
            let mut it = line.split(['<', '>']).filter(|p| !p.trim().is_empty());
            let (g, u) = (it.next().unwrap(), it.next().unwrap());
            let units: Vec<u16> = (0..u.len()).step_by(4).map(|i| u16::from_str_radix(&u[i..i + 4], 16).unwrap()).collect();
            map.insert(u16::from_str_radix(g, 16).unwrap(), String::from_utf16(&units).unwrap());
        }
    }
    let mut out = String::new();
    for part in s.split(" Tj").filter(|p| p.ends_with('>')) {
        let hex = part.rsplit('<').next().unwrap().trim_end_matches('>');
        for i in (0..hex.len()).step_by(4) {
            let g = u16::from_str_radix(&hex[i..i + 4], 16).unwrap();
            out.push_str(map.get(&g).map(String::as_str).unwrap_or("\u{FFFD}"));
        }
    }
    out
}

fn one_line(font: Font, text: &str) -> Vec<u8> {
    let mut d = PdfDoc::new();
    d.add_page(300.0, 100.0).text(10.0, 50.0, 12.0, font, [0, 0, 0], text);
    d.finish()
}

#[test]
fn embedded_font_covers_cyrillic_and_uzbek_cyrillic() {
    assert!(ubuntu().covers(RU));
    assert!(ubuntu().covers(UZ_CYRL));
    // The standard fonts cannot: this is the bug the embedding fixes.
    assert!(!Font::Helvetica.covers(RU));
    assert!(!Font::Helvetica.covers(UZ_CYRL));
}

#[test]
fn cyrillic_text_is_embedded_not_question_marks() {
    let pdf = one_line(ubuntu(), RU);
    check_xref(&pdf);
    let s = String::from_utf8_lossy(&pdf);
    for needle in ["/Subtype /Type0", "/Encoding /Identity-H", "/CIDFontType2", "/FontFile2", "/ToUnicode", "/CIDToGIDMap /Identity"] {
        assert!(s.contains(needle), "missing {needle}");
    }
    // The standard-font path would have written `(?????? …)`.
    assert!(!s.contains("(?"));
    assert_eq!(extract(&pdf), RU);
}

#[test]
fn uzbek_modifier_letters_round_trip_through_tounicode() {
    for text in [UZ_LATN, UZ_CYRL, "ʼ ʼʼ"] {
        let pdf = one_line(ubuntu(), text);
        assert_eq!(extract(&pdf), text, "text layer for {text:?}");
    }
    // U+02BB needs a face that has it; without one the glyph is .notdef but nothing breaks.
    assert!(!ubuntu().covers(UZ_OKINA));
    assert!(text_width(ubuntu(), 10.0, UZ_OKINA) > 0.0);
    check_xref(&one_line(ubuntu(), UZ_OKINA));
    match system_face_with_okina() {
        Some(f) => assert_eq!(extract(&one_line(f, UZ_OKINA)), UZ_OKINA),
        None => eprintln!("no system face with U+02BB on this machine; okina round trip skipped"),
    }
}

#[test]
fn mixed_scripts_use_fallback_per_character() {
    // The emoji face has no Latin or Cyrillic letters: they must come from the fallback, and the
    // measured width of a run of letters must equal the fallback's.
    let mixed = emoji_with_fallback();
    let letters = "ReportОтчётHisobot";
    let (a, b) = (text_width(mixed, 10.0, letters), text_width(ubuntu(), 10.0, letters));
    assert!((a - b).abs() < 0.01, "{a} vs {b}");
    let text = "Report: Отчёт 2026 / Hisobot";
    assert!(mixed.covers(text));
    assert_eq!(extract(&one_line(mixed, text)), text);
    // A character in neither face stays measurable and is not reported as covered.
    assert!(!mixed.covers("日本語"));
    assert!(text_width(mixed, 10.0, "日本語") > 0.0);
}

#[test]
fn embedded_widths_are_the_fonts_own() {
    let u = ubuntu();
    let digit = text_width(u, 1000.0, "0");
    let helv = text_width(Font::Helvetica, 1000.0, "0");
    assert!(digit > 300.0 && digit < 900.0, "digit width {digit}");
    assert!((digit - helv).abs() > 1.0, "must not silently use Helvetica metrics");
    // Proportional: 'i' is narrower than 'm'.
    assert!(text_width(u, 10.0, "i") < text_width(u, 10.0, "m"));
    // Additive, and linear in the size.
    let ab = text_width(u, 10.0, "Жя");
    assert!((ab - text_width(u, 10.0, "Ж") - text_width(u, 10.0, "я")).abs() < 0.01);
    assert!((text_width(u, 20.0, "Жя") - 2.0 * ab).abs() < 0.01);
    assert_eq!(text_width(u, 10.0, "\u{200B}\n"), 0.0);
}

#[test]
fn subset_is_small_and_has_valid_checksum() {
    let pdf = one_line(ubuntu(), "Привет");
    assert!(pdf.len() < epaint_default_fonts::UBUNTU_LIGHT.len() / 10, "subset PDF is {} bytes", pdf.len());
    // Find the FontFile2 stream and check the whole-file checksum rule (sum of words = 0xB1B0AFBA).
    let s = pdf.windows(9).position(|w| w == b"/Length1 ").unwrap();
    let len: usize = String::from_utf8_lossy(&pdf[s + 9..s + 24]).split(' ').next().unwrap().parse().unwrap();
    let start = pdf[s..].windows(7).position(|w| w == b"stream\n").unwrap() + s + 7;
    let font = &pdf[start..start + len];
    assert_eq!(&font[..4], &[0, 1, 0, 0]);
    let sum = font.chunks(4).fold(0u32, |a, c| {
        let mut w = [0u8; 4];
        w[..c.len()].copy_from_slice(c);
        a.wrapping_add(u32::from_be_bytes(w))
    });
    assert_eq!(sum, 0xB1B0_AFBA);
}

#[test]
fn standard_font_output_is_unchanged_by_registered_faces() {
    let _ = (ubuntu(), emoji_with_fallback());
    let mut d = PdfDoc::new();
    d.add_page(200.0, 100.0).text(10.0, 50.0, 12.0, Font::Helvetica, [0, 0, 0], "Hello");
    let pdf = d.finish();
    let s = String::from_utf8_lossy(&pdf);
    assert!(!s.contains("Type0") && !s.contains("ToUnicode"), "unused faces must cost nothing");
    assert!(s.contains("(Hello) Tj"));
}

#[test]
fn two_pages_share_one_font_object_and_rotation_works() {
    let mut d = PdfDoc::new();
    d.add_page(200.0, 100.0).text_rotated(10.0, 50.0, 12.0, ubuntu(), [1, 2, 3], "Привет", 0.5);
    d.add_page(200.0, 100.0).text(10.0, 50.0, 12.0, ubuntu(), [0, 0, 0], "мир");
    let pdf = d.finish();
    check_xref(&pdf);
    let s = String::from_utf8_lossy(&pdf);
    assert_eq!(s.matches("/Subtype /Type0").count(), 1);
    assert_eq!(s.matches("/FontFile2").count(), 1);
    assert_eq!(extract(&pdf), "Приветмир");
}

#[test]
fn damaged_fonts_are_rejected_without_panicking() {
    assert!(register_face(Vec::new(), 0, None).is_none());
    assert!(register_face(b"OTTO\0\0\0\0\0\0\0\0\0\0\0\0".to_vec(), 0, None).is_none());
    assert!(register_face(epaint_default_fonts::UBUNTU_LIGHT.to_vec(), 7, None).is_none());
    let good = epaint_default_fonts::UBUNTU_LIGHT;
    for cut in [4usize, 12, 40, 200, 1000, good.len() / 2] {
        assert!(ttf::Face::parse(good[..cut].to_vec(), 0).is_none(), "truncated at {cut}");
    }
    // Flipping bytes in the table directory / head must never panic (it may or may not parse).
    for at in (12..400).step_by(7) {
        let mut bad = good.to_vec();
        bad[at] ^= 0xFF;
        if let Some(f) = ttf::Face::parse(bad, 0) {
            let _ = f.glyph('Ж');
            let _ = f.subset(&[1u16, 2, 3].into_iter().collect());
        }
    }
    // A fallback that is not an embedded face is ignored.
    assert!(register_face(epaint_default_fonts::HACK_REGULAR.to_vec(), 0, Some(Font::Helvetica)).is_some());
}
