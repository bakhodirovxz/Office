//! Brief notices over the window's bottom edge: shown once, gone after a few seconds or when
//! closed. Used to say a presentation's fonts aren't installed when it is first opened.

use egui::{Align2, CornerRadius, Margin, Stroke, vec2};

use crate::SlideApp;
use crate::icons::{self, Icon};
use crate::theme::{self, Tokens};

/// How long a toast stays, in milliseconds.
const SHOW_MS: f64 = 8000.0;

pub struct Toast {
    pub text: String,
    pub at: f64,
}

/// The notice for fonts a presentation uses that aren't installed, or `None` when all are.
pub fn missing_fonts_message(fonts: &[String]) -> Option<String> {
    let template = match fonts {
        [] => return None,
        [_] => "{a} isn't installed on this computer. Text that uses it is shown in a similar font.",
        [_, _] => "{a} and {b} aren't installed on this computer. Text that uses them is shown in a similar font.",
        [_, _, _] => "{a}, {b} and {c} aren't installed on this computer. Text that uses them is shown in a similar font.",
        _ => "{a}, {b}, {c} and {n} more aren't installed on this computer. Text that uses them is shown in a similar font.",
    };
    let name = |i: usize| fonts.get(i).map_or("", String::as_str);
    Some(
        crate::i18n::t(template)
            .replace("{a}", name(0))
            .replace("{b}", name(1))
            .replace("{c}", name(2))
            .replace("{n}", &fonts.len().saturating_sub(3).to_string()),
    )
}

/// Toast the active presentation's missing fonts, once per opened document.
pub fn note_missing_fonts(app: &mut SlideApp) {
    let Some(d) = app.session.active() else { return };
    if !app.fonts_noted.insert(d.uid) {
        return;
    }
    if let Some(text) = missing_fonts_message(&d.missing_fonts) {
        app.toast = Some(Toast { text, at: crate::now_ms() });
    }
}

pub fn show(app: &mut SlideApp, ctx: &egui::Context) {
    let Some(toast) = &app.toast else { return };
    if crate::now_ms() - toast.at > SHOW_MS {
        app.toast = None;
        return;
    }
    let t = Tokens::get(ctx);
    let text = toast.text.clone();
    let mut close = false;
    egui::Area::new(egui::Id::new("toast")).anchor(Align2::CENTER_BOTTOM, vec2(0.0, -44.0)).order(egui::Order::Foreground).show(ctx, |ui| {
        egui::Frame::NONE
            .fill(t.card)
            .stroke(Stroke::new(1.0, t.card_border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(14, 10))
            .shadow(egui::epaint::Shadow { offset: [0, 2], blur: 8, spread: 0, color: t.shadow })
            .show(ui, |ui| {
                // A narrow window (a phone in the desktop UI, deckcraft/0190): wrap inside the window, beside the close button.
                let fit = (ctx.content_rect().width() - 28.0 - 16.0).min(520.0);
                ui.set_max_width(fit);
                ui.horizontal(|ui| {
                    ui.scope(|ui| {
                        ui.set_max_width(fit - 28.0);
                        ui.add(egui::Label::new(egui::RichText::new(&text).font(theme::font(13.0)).color(t.text)).wrap());
                    });
                    let (r, resp) = ui.allocate_exact_size(vec2(20.0, 20.0), egui::Sense::click());
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Close"));
                    if resp.hovered() {
                        ui.painter().rect_filled(r, CornerRadius::same(4), t.hover);
                    }
                    icons::paint(ui.painter(), r.shrink(3.0), Icon::Close, t.text_dim, false);
                    if resp.on_hover_text(crate::i18n::t("Close")).clicked() {
                        close = true;
                    }
                });
            });
    });
    if close {
        app.toast = None;
    } else {
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_names_the_fonts() {
        let f = |v: &[&str]| missing_fonts_message(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(f(&[]), None);
        assert_eq!(f(&["Aptos"]).unwrap(), "Aptos isn't installed on this computer. Text that uses it is shown in a similar font.");
        assert!(f(&["Aptos", "Sora"]).unwrap().starts_with("Aptos and Sora aren't installed"));
        assert!(f(&["A", "B", "C"]).unwrap().starts_with("A, B and C aren't"));
        assert!(f(&["A", "B", "C", "D", "E"]).unwrap().starts_with("A, B, C and 2 more aren't"));
    }

    #[test]
    fn engine_count_templates_are_matched_and_other_messages_pass_through() {
        for tpl in deckcraft_engine::cmd::file::MESSAGE_TEMPLATES {
            let text = tpl.replace("{n}", "12").replace("{m}", "3");
            assert_eq!(crate::localize_message(text.clone()), text);
            assert_eq!(crate::fill_template(tpl, &text.replace("12", "x")), None);
        }
        assert_eq!(crate::localize_message("Saved".into()), "Saved");
    }
}
