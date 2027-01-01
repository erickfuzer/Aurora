//! As peças pequenas que se repetem: botões, linhas de lista e textos cortados no tamanho.

use super::icons::{self, Icon};
use super::theme;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Frame, Margin, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2,
    text::{LayoutJob, TextFormat, TextWrapping},
    vec2,
};

/// Uma linha de texto que termina em "…" quando não cabe. Devolve a largura usada.
pub fn text(painter: &Painter, pos: Pos2, align: Align2, text: &str, font: FontId, color: Color32, max: f32) -> f32 {
    let line = text.lines().next().unwrap_or_default();
    let mut job = LayoutJob::single_section(line.into(), TextFormat { font_id: font, color, ..Default::default() });
    job.wrap = TextWrapping { max_rows: 1, break_anywhere: true, ..TextWrapping::truncate_at_width(max.max(0.0)) };
    let galley = painter.layout_job(job);
    let width = galley.size().x;
    painter.galley(align.anchor_size(pos, galley.size()).min, galley, color);
    width
}

pub fn measure(ui: &Ui, text: &str, font: FontId) -> f32 {
    ui.painter().layout_no_wrap(text.into(), font, Color32::WHITE).size().x
}

fn hover_fill(ui: &Ui, rect: Rect, response: &Response, radius: u8, fill: Color32) {
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, CornerRadius::same(radius), fill);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(rect, CornerRadius::same(radius), Stroke::new(1.0, theme::current().accent), StrokeKind::Inside);
    }
}

fn named(response: Response, name: &str) -> Response {
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    response
}

pub fn icon_button(ui: &mut Ui, icon: Icon, size: f32, tip: &str) -> Response {
    icon_button_in(ui, icon, size, vec2(26.0, 26.0), theme::current().muted, theme::current().tint, tip)
}

pub fn icon_button_in(ui: &mut Ui, icon: Icon, size: f32, area: Vec2, color: Color32, hover: Color32, tip: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(area, Sense::click());
    hover_fill(ui, rect, &response, 7, hover);
    icons::icon(ui.painter(), icon, rect.center(), size, color);
    named(response.on_hover_text(tip), tip)
}

/// Texto que se clica, sem fundo até passar o mouse.
pub fn link(ui: &mut Ui, label: &str, color: Color32) -> Response {
    link_on(ui, label, color, theme::current().tint)
}

pub fn link_on(ui: &mut Ui, label: &str, color: Color32, hover: Color32) -> Response {
    let width = measure(ui, label, theme::ui(12.5));
    let (rect, response) = ui.allocate_exact_size(vec2(width + 14.0, 24.0), Sense::click());
    hover_fill(ui, rect, &response, 7, hover);
    text(ui.painter(), rect.center(), Align2::CENTER_CENTER, label, theme::ui(12.5), color, f32::INFINITY);
    named(response, label)
}

/// O botão cheio de uma ação principal.
pub fn primary(ui: &mut Ui, label: &str, enabled: bool, width: Option<f32>) -> Response {
    let p = theme::current();
    let size = vec2(width.unwrap_or_else(|| measure(ui, label, theme::font(theme::MEDIUM, 13.0)) + 32.0), 31.0);
    let (rect, response) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let fill = match (enabled, response.hovered()) {
        (false, _) => p.accent.gamma_multiply(0.4),
        (true, true) => p.accent.gamma_multiply(0.9),
        _ => p.accent,
    };
    ui.painter().rect_filled(rect, CornerRadius::same(16), fill);
    if response.has_focus() {
        ui.painter().rect_stroke(rect.shrink(2.0), CornerRadius::same(14), Stroke::new(1.0, p.on_accent), StrokeKind::Inside);
    }
    text(ui.painter(), rect.center(), Align2::CENTER_CENTER, label, theme::font(theme::MEDIUM, 13.0), p.on_accent, size.x - 8.0);
    named(response, label)
}

pub fn secondary(ui: &mut Ui, label: &str) -> Response {
    let p = theme::current();
    let width = measure(ui, label, theme::ui(13.0)) + 28.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 31.0), Sense::click());
    ui.painter().rect_filled(rect, CornerRadius::same(16), p.tint);
    hover_fill(ui, rect, &response, 16, p.tint);
    text(ui.painter(), rect.center(), Align2::CENTER_CENTER, label, theme::ui(13.0), p.ink, f32::INFINITY);
    named(response, label)
}

/// Uma opção entre várias, como Mudanças e Histórico.
pub fn tab(ui: &mut Ui, label: &str, selected: bool, ink: Color32, muted: Color32, mark: Color32) -> Response {
    let font = if selected { theme::font(theme::MEDIUM, 12.5) } else { theme::ui(12.5) };
    let width = measure(ui, label, font.clone()) + 20.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 25.0), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, CornerRadius::same(8), mark);
    }
    hover_fill(ui, rect, &response, 8, mark);
    text(ui.painter(), rect.center(), Align2::CENTER_CENTER, label, font, if selected { ink } else { muted }, f32::INFINITY);
    named(response, label)
}

/// O fundo de uma linha de lista, na largura toda.
pub fn row(ui: &mut Ui, height: f32, selected: bool, name: &str) -> (Rect, Response) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    row_background(ui, rect, &response, selected);
    let response = named(response, name);
    (rect, response)
}

pub fn row_background(ui: &Ui, rect: Rect, response: &Response, selected: bool) {
    if selected {
        ui.painter().rect_filled(rect, CornerRadius::same(7), theme::current().tint);
    }
    hover_fill(ui, rect, response, 7, theme::current().tint);
}

/// A caixa de um campo de texto.
pub fn field_frame() -> Frame {
    Frame::new().fill(theme::current().tint).corner_radius(CornerRadius::same(9)).inner_margin(Margin::symmetric(10, 6))
}

pub fn field<'t>(value: &'t mut String, hint: &str) -> egui::TextEdit<'t> {
    let hint = egui::RichText::new(hint).color(theme::current().faint);
    egui::TextEdit::singleline(value).hint_text(hint).frame(Frame::NONE).font(theme::ui(13.0)).desired_width(f32::INFINITY).align(Align2::LEFT_CENTER)
}

/// O quadro dos menus e janelinhas que flutuam.
pub fn pop_frame() -> Frame {
    let p = theme::current();
    Frame::new().fill(p.pop).corner_radius(CornerRadius::same(12)).stroke(Stroke::new(1.0, p.tint)).shadow(p.shadow).inner_margin(Margin::same(8))
}

pub fn switch(ui: &mut Ui, on: &mut bool, name: &str) -> Response {
    let p = theme::current();
    let (rect, mut response) = ui.allocate_exact_size(vec2(36.0, 20.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let t = ui.animate_bool(response.id, *on);
    ui.painter().rect_filled(rect, CornerRadius::same(10), p.tint.lerp_to_gamma(p.accent, t));
    if response.has_focus() {
        ui.painter().rect_stroke(rect.expand(2.0), CornerRadius::same(12), Stroke::new(1.0, p.accent), StrokeKind::Inside);
    }
    let x = egui::lerp(rect.left() + 10.0..=rect.right() - 10.0, t);
    ui.painter().circle_filled(Pos2::new(x, rect.center().y), 7.0, if *on { p.on_accent } else { p.muted });
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *on, name));
    response
}

pub fn checkbox(ui: &mut Ui, rect: Rect, on: bool, id: egui::Id, name: &str) -> Response {
    let p = theme::current();
    let response = ui.interact(rect.expand(4.0), id, Sense::click());
    ui.painter().rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.2, if response.hovered() { p.accent } else { p.muted }), StrokeKind::Inside);
    if on {
        icons::icon(ui.painter(), Icon::Check, rect.center(), rect.height() - 2.0, p.accent);
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, name));
    response
}

/// Um item de menu com o atalho à direita.
pub fn menu_item_wide(ui: &mut Ui, label: &str, shortcut: &str, width: f32) -> bool {
    let p = theme::current();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 27.0), Sense::click());
    hover_fill(ui, rect, &response, 7, p.tint);
    let used = text(ui.painter(), rect.right_center() - vec2(10.0, 0.0), Align2::RIGHT_CENTER, shortcut, theme::ui(11.5), p.faint, width);
    text(ui.painter(), rect.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, label, theme::ui(13.0), p.ink, width - used - 30.0);
    named(response, label).clicked()
}
