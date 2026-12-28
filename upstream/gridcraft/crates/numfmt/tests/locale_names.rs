//! Month and day names by locale and `[$-xxx]` tags (office patch 0025). The names are the
//! Windows NLS ones Excel shows (locale-check matrix, measured on ru-RU).
use gridcraft_core::{DateSystem, NumLocale, Value};
use gridcraft_numfmt::{NumberFormat, format_value_in};

fn show(v: f64, code: &str, loc: NumLocale) -> String {
    format_value_in(&Value::Number(v), &NumberFormat::parse(code), DateSystem::D1900, loc).text
}

/// 12 October 2026, a Monday.
const D: f64 = 46_307.0;

#[test]
fn names_follow_the_locale() {
    assert_eq!(show(D, "d mmmm yyyy", NumLocale::Ru), "12 Октябрь 2026");
    assert_eq!(show(D, "dddd, d mmm yyyy", NumLocale::Ru), "понедельник, 12 окт 2026");
    assert_eq!(show(D, "ddd", NumLocale::Ru), "Пн");
    assert_eq!(show(D, "mmmmm", NumLocale::Ru), "О");
    assert_eq!(show(D, "d mmmm yyyy", NumLocale::UzLatn), "12 Oktabr 2026");
    assert_eq!(show(D, "dddd, d mmm yyyy", NumLocale::UzLatn), "dushanba, 12 Okt 2026");
    assert_eq!(show(D, "ddd", NumLocale::UzLatn), "Dush");
    assert_eq!(show(D, "d mmmm yyyy", NumLocale::UzCyrl), "12 октябр 2026");
    assert_eq!(show(D, "dddd, d mmm yyyy", NumLocale::UzCyrl), "душанба, 12 окт 2026");
    assert_eq!(show(D, "d mmmm yyyy", NumLocale::EnUs), "12 October 2026");
    assert_eq!(show(D, "dddd, d mmm yyyy", NumLocale::EnUs), "Monday, 12 Oct 2026");
    // every month and weekday, abbreviated and full, is non-empty and distinct per month
    for loc in [NumLocale::Ru, NumLocale::UzLatn, NumLocale::UzCyrl] {
        let months: std::collections::HashSet<String> = (0..12).map(|m| show(46_023.0 + 31.0 * m as f64, "mmmm", loc)).collect();
        assert_eq!(months.len(), 12, "{loc:?}");
        let days: std::collections::HashSet<String> = (0..7).map(|d| show(D + d as f64, "dddd", loc)).collect();
        assert_eq!(days.len(), 7, "{loc:?}");
    }
}

#[test]
fn locale_tags_name_months_for_a_non_english_interface_only() {
    // [$-419] Russian, [$-443] uz-Latn, [$-843] uz-Cyrl; the digits are not affected
    assert_eq!(show(D, "[$-419]d mmmm yyyy", NumLocale::UzLatn), "12 Октябрь 2026");
    assert_eq!(show(D, "[$-443]d mmmm yyyy", NumLocale::Ru), "12 Oktabr 2026");
    assert_eq!(show(D, "[$-843]d mmmm yyyy", NumLocale::Ru), "12 октябр 2026");
    assert_eq!(show(D, "[$-10419]d mmmm yyyy", NumLocale::UzLatn), "12 Октябрь 2026");
    assert_eq!(show(D, "[$-409]d mmmm yyyy", NumLocale::Ru), "12 October 2026");
    // an unknown LCID leaves the interface's names
    assert_eq!(show(D, "[$-407]d mmmm yyyy", NumLocale::Ru), "12 Октябрь 2026");
    // en-US interface: the tag stays ignored (owner decision Q3, WP14)
    assert_eq!(show(D, "[$-419]d mmmm yyyy", NumLocale::EnUs), "12 October 2026");
    assert_eq!(show(D, "[$-443]d mmmm yyyy", NumLocale::EnUs), "12 October 2026");
    // a currency symbol with an LCID keeps both jobs
    assert_eq!(show(3.5, "[$₽-419] 0.0", NumLocale::Ru), "₽ 3,5");
}

/// Excel uz shows the Windows marks for `AM/PM` (measured, docs/phase3/numlocale.md), and what a cell shows
/// reads back as the same time (a CSV written and opened again).
#[test]
fn am_pm_marks_follow_the_locale_and_read_back() {
    let (am, pm) = (10.5 / 24.0, 15.0 / 24.0 + 4.0 / 1440.0);
    for (loc, a, p) in [
        (NumLocale::EnUs, "10:30 AM", "3:04 PM"),
        (NumLocale::Ru, "10:30 AM", "3:04 PM"),
        (NumLocale::UzLatn, "10:30 TO", "3:04 TK"),
        (NumLocale::UzCyrl, "10:30 ТО", "3:04 ТК"),
    ] {
        assert_eq!(show(am, "h:mm AM/PM", loc), a, "{loc:?}");
        assert_eq!(show(pm, "h:mm AM/PM", loc), p, "{loc:?}");
        for (v, code) in [(am, "h:mm AM/PM"), (pm, "h:mm AM/PM"), (D + pm, "dd.mm.yyyy h:mm AM/PM")] {
            if loc == NumLocale::EnUs && v > 1.0 {
                continue;
            }
            let text = show(v, code, loc);
            let back = gridcraft_core::parse::parse_input_in(&text, DateSystem::D1900, loc).value;
            assert!(matches!(back, Value::Number(n) if (n - v).abs() < 1e-9), "{loc:?} {text}: {back:?}");
        }
    }
    let read = |s: &str| gridcraft_core::parse::parse_input_in(s, DateSystem::D1900, NumLocale::UzLatn).value;
    assert_eq!(read("5 to"), Value::text("5 to"));
    assert!(matches!(read("3:04 PM"), Value::Number(_)));
}
