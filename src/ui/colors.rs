//! O seletor que abre ao clicar no quadradinho de uma cor do CSS.

use super::app::App;
use super::{picture, theme, widgets};
use crate::core::css_colors::{Color, Format, Match};
use crate::core::edit::Edit;
use crate::editor::buffer::Kind;
use eframe::egui::{self, Color32, CornerRadius, Id, Mesh, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use std::ops::Range;

pub struct Picker {
    doc: u64,
    range: Range<usize>,
    /// O texto da cor quando o seletor abriu e a versão do arquivo depois da última troca.
    revision: u64,
    hsv: (f64, f64, f64),
    alpha: f64,
    format: Format,
    at: Pos2,
    opened: bool,
}

impl Picker {
    fn color(&self) -> Color {
        Color::from_hsv(self.hsv.0, self.hsv.1, self.hsv.2, self.alpha)
    }
}

fn to_color32(color: Color) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r, color.g, color.b, (color.a * 255.0).round() as u8)
}

fn gradient(ui: &Ui, rect: Rect, corners: [Color32; 4]) {
    let mut mesh = Mesh::default();
    for (pos, color) in [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()].into_iter().zip(corners) {
        mesh.colored_vertex(pos, color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().add(mesh);
}

/// Onde o mouse está dentro da área, de 0 a 1, e se ele a soltou agora.
fn drag(ui: &mut Ui, rect: Rect, name: &str) -> (Option<(f64, f64)>, bool) {
    let response = ui.interact(rect, ui.scope_id().with(name), Sense::click_and_drag());
    let held = response.is_pointer_button_down_on() || response.dragged();
    let pos = response.interact_pointer_pos().filter(|_| held || response.clicked());
    let inside = |p: Pos2| {
        let p = (p - rect.min) / rect.size();
        (f64::from(p.x.clamp(0.0, 1.0)), f64::from(p.y.clamp(0.0, 1.0)))
    };
    (pos.map(inside), response.clicked() || response.drag_stopped())
}

fn knob(ui: &Ui, at: Pos2) {
    ui.painter().circle_stroke(at, 6.0, Stroke::new(3.0, Color32::from_black_alpha(140)));
    ui.painter().circle_stroke(at, 6.0, Stroke::new(1.5, Color32::WHITE));
}

impl App {
    pub fn open_color(&mut self, id: u64, found: Match, at: Pos2) {
        let Some(revision) = self.doc(id).map(|d| d.buffer.revision) else { return };
        self.language.close_popups();
        let picker = Picker { doc: id, range: found.range, revision, hsv: found.color.to_hsv(), alpha: found.color.a, format: found.format, at, opened: false };
        self.color_picker = Some(picker);
    }

    /// Escreve a cor no lugar da que está no texto.
    fn write_color(&mut self) {
        let Some(mut picker) = self.color_picker.take() else { return };
        let text = picker.color().format(picker.format);
        if let Some(doc) = self.doc_mut(picker.doc).filter(|d| d.buffer.revision == picker.revision) {
            if doc.buffer.text()[picker.range.clone()] != text {
                let end = picker.range.start + text.len();
                doc.apply(&[Edit::new(picker.range.clone(), text)], Some((end, end)), Kind::Other);
                picker.range.end = end;
                picker.revision = doc.buffer.revision;
            }
            self.color_picker = Some(picker);
        }
    }

    pub fn color_view(&mut self, ui: &mut Ui) {
        let Some(picker) = &mut self.color_picker else { return };
        let p = theme::current();
        let (mut write, mut close) = (false, false);
        let area = egui::Area::new(Id::unique("cores")).order(egui::Order::Foreground).fixed_pos(picker.at + vec2(-10.0, 14.0)).constrain_to(self.sheet.shrink(8.0));
        let response = area.show(ui.ctx(), |ui| {
            widgets::pop_frame().inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                ui.set_width(220.0);
                ui.spacing_mut().item_spacing.y = 10.0;
                let pure = to_color32(Color::from_hsv(picker.hsv.0, 1.0, 1.0, 1.0));
                let (square, _) = ui.allocate_exact_size(vec2(220.0, 140.0), Sense::hover());
                gradient(ui, square, [Color32::WHITE, pure, pure, Color32::WHITE]);
                gradient(ui, square, [Color32::TRANSPARENT, Color32::TRANSPARENT, Color32::BLACK, Color32::BLACK]);
                let (at, done) = drag(ui, square, "quadro");
                if let Some((x, y)) = at {
                    (picker.hsv.1, picker.hsv.2) = (x, 1.0 - y);
                }
                write |= done;
                knob(ui, square.min + square.size() * vec2(picker.hsv.1 as f32, 1.0 - picker.hsv.2 as f32));

                let (hue, _) = ui.allocate_exact_size(vec2(220.0, 12.0), Sense::hover());
                for i in 0..6 {
                    let part = Rect::from_min_size(pos2(hue.left() + hue.width() / 6.0 * i as f32, hue.top()), vec2(hue.width() / 6.0, hue.height()));
                    let [a, b] = [i, i + 1].map(|i| to_color32(Color::from_hsv(f64::from(i) * 60.0, 1.0, 1.0, 1.0)));
                    gradient(ui, part, [a, b, b, a]);
                }
                let (at, done) = drag(ui, hue, "matiz");
                if let Some((x, _)) = at {
                    picker.hsv.0 = (x * 360.0).min(359.9);
                }
                write |= done;
                knob(ui, pos2(hue.left() + hue.width() * (picker.hsv.0 / 360.0) as f32, hue.center().y));

                let solid = to_color32(Color { a: 1.0, ..picker.color() });
                let (alpha, _) = ui.allocate_exact_size(vec2(220.0, 12.0), Sense::hover());
                picture::checker(ui, alpha);
                gradient(ui, alpha, [Color32::TRANSPARENT, solid, solid, Color32::TRANSPARENT]);
                let (at, done) = drag(ui, alpha, "opacidade");
                if let Some((x, _)) = at {
                    picker.alpha = (x * 100.0).round() / 100.0;
                }
                write |= done;
                knob(ui, pos2(alpha.left() + alpha.width() * picker.alpha as f32, alpha.center().y));

                ui.horizontal(|ui| {
                    let (sample, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
                    picture::checker(ui, sample);
                    ui.painter().rect_filled(sample, CornerRadius::same(4), to_color32(picker.color()));
                    ui.painter().rect_stroke(sample, CornerRadius::same(4), Stroke::new(1.0, p.tint), StrokeKind::Inside);
                    ui.add(egui::Label::new(egui::RichText::new(picker.color().format(picker.format)).font(theme::mono(11.5))).selectable(true).truncate());
                });
                ui.horizontal(|ui| {
                    if widgets::link(ui, "Trocar o formato", p.accent).clicked() {
                        picker.format = picker.format.next();
                        write = true;
                    }
                });
            });
        });
        let outside = picker.opened && ui.input(|i| i.pointer.any_pressed()) && !response.response.contains_pointer();
        picker.opened = true;
        close |= outside || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if write {
            self.write_color();
        }
        if close {
            self.color_picker = None;
        }
    }
}
