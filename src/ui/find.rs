//! Procurar e substituir no arquivo aberto.

use super::app::App;
use super::icons::Icon;
use super::{theme, widgets};
use crate::core::search::{self, Query};
use crate::editor::view::Reveal;
use eframe::egui::{self, Id, Key, Modifiers, Response, Ui, vec2};
use std::ops::Range;

#[derive(Default)]
pub struct Find {
    pub open: bool,
    replacing: bool,
    pub query: Query,
    with: String,
    pub matches: Vec<Range<usize>>,
    pub current: Option<usize>,
    invalid: bool,
    truncated: bool,
    focus: bool,
    /// O arquivo e a versão em que os resultados valem.
    searched: Option<(u64, u64, Query)>,
}

/// As três opções da busca. Devolve se alguma mudou.
pub fn options(ui: &mut Ui, query: &mut Query) -> bool {
    let p = theme::current();
    let mut changed = false;
    for (label, tip, on) in [("Aa", "Diferenciar maiúsculas", &mut query.match_case), ("ab", "Palavra inteira", &mut query.whole_word), (".*", "Expressão regular", &mut query.regex)] {
        if widgets::tab(ui, label, *on, p.accent, p.muted, p.tint).on_hover_text(tip).clicked() {
            *on = !*on;
            changed = true;
        }
    }
    changed
}

/// O Enter num campo de uma linha tira o foco dele: aqui ele repete a busca.
pub fn submitted(ui: &Ui, response: &Response) -> bool {
    response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

impl App {
    pub fn open_find(&mut self, replace: bool) {
        let Some(doc) = self.active() else { return };
        let selected = doc.buffer.selected();
        if !selected.is_empty() && !selected.contains('\n') {
            self.find.query.text = selected.into();
        }
        self.find.open = true;
        self.find.replacing = replace;
        self.find.focus = true;
        self.find.searched = None;
        self.update_find(true);
    }

    pub fn close_find(&mut self) {
        self.find.open = false;
        self.find.matches.clear();
        self.find.searched = None;
        self.focus_editor();
    }

    /// Refaz os resultados quando o texto ou a busca mudam.
    fn update_find(&mut self, jump: bool) {
        let Some(doc) = self.active() else { return };
        let key = (doc.id, doc.buffer.revision, self.find.query.clone());
        if self.find.searched.as_ref() == Some(&key) {
            return;
        }
        let found = search::find_all(doc.buffer.text(), &self.find.query);
        let from = doc.buffer.selection().start;
        self.find.current = search::index_from(&found.matches, from);
        (self.find.matches, self.find.invalid, self.find.truncated) = (found.matches, found.invalid, found.truncated);
        self.find.searched = Some(key);
        if jump {
            self.select_found();
        }
    }

    fn select_found(&mut self) {
        let Some(range) = self.find.current.and_then(|i| self.find.matches.get(i)).cloned() else { return };
        let side = self.side;
        if let Some(doc) = self.active_mut() {
            doc.buffer.select(range.start, range.end);
            self.panes[side].reveal = Reveal::Center;
        }
    }

    pub fn find_step(&mut self, forward: bool) {
        if self.find.query.text.is_empty() {
            return self.open_find(false);
        }
        self.find.open = true;
        self.update_find(false);
        let Some(doc) = self.active() else { return };
        let range = doc.buffer.selection();
        let at_match = self.find.matches.contains(&range);
        self.find.current = if forward {
            search::index_from(&self.find.matches, if at_match { range.end.max(range.start + 1) } else { range.start })
        } else {
            search::index_before(&self.find.matches, range.start)
        };
        self.select_found();
    }

    fn replace(&mut self, all: bool) {
        self.update_find(false);
        let Some(doc) = self.active() else { return };
        let selection = doc.buffer.selection();
        let only = (!all).then(|| selection.clone());
        if !all && !self.find.matches.contains(&selection) {
            return self.find_step(true);
        }
        let edits = search::replacements(doc.buffer.text(), &self.find.query, &self.find.with, only.as_ref());
        if edits.is_empty() {
            return;
        }
        let count = edits.len();
        let end = edits[0].range.start + edits[0].text.len();
        self.edit(|doc| doc.apply(&edits, (!all).then_some((end, end)), crate::editor::buffer::Kind::Other));
        if all {
            self.status(if count == 1 { "1 troca feita".into() } else { format!("{count} trocas feitas") });
        } else {
            self.find_step(true);
        }
    }

    pub fn find_view(&mut self, ui: &mut Ui) {
        if !self.find.open || self.active().is_none() || self.git.diff.is_some() {
            return;
        }
        let p = theme::current();
        let mut changed = false;
        let (mut step, mut close, mut replace) = (None, false, None);
        let count = match (self.find.query.text.is_empty(), self.find.invalid, self.find.matches.len(), self.find.current) {
            (true, ..) => String::new(),
            (_, true, ..) => "expressão inválida".into(),
            (_, _, 0, _) => "nada".into(),
            (_, _, n, Some(i)) => format!("{} de {n}{}", i + 1, if self.find.truncated { "+" } else { "" }),
            (_, _, n, None) => n.to_string(),
        };
        let pane = self.panes[self.side].area;
        let width = 470f32.min(pane.width() - 20.0);
        let area = egui::Area::new(Id::unique("procurar")).order(egui::Order::Middle).fixed_pos(pane.right_top() + vec2(-width - 24.0, 4.0));
        area.show(ui.ctx(), |ui| {
            widgets::pop_frame().inner_margin(egui::Margin::same(7)).show(ui, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing = vec2(3.0, 5.0);
                let room = (width - 268.0).max(100.0);
                ui.horizontal(|ui| {
                    let arrow = if self.find.replacing { Icon::ChevronDown } else { Icon::ChevronRight };
                    if widgets::icon_button(ui, arrow, 11.0, "Substituir (Ctrl H)").clicked() {
                        self.find.replacing = !self.find.replacing;
                    }
                    let response = widgets::field_frame().show(ui, |ui| ui.add(widgets::field(&mut self.find.query.text, "Procurar").desired_width(room))).inner;
                    if std::mem::take(&mut self.find.focus) {
                        response.request_focus();
                        select_all(ui, response.id, &self.find.query.text);
                    }
                    changed |= response.changed();
                    if submitted(ui, &response) {
                        step = Some(!ui.input(|i| i.modifiers.shift));
                        response.request_focus();
                    }
                    changed |= options(ui, &mut self.find.query);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = widgets::icon_button(ui, Icon::Close, 11.0, "Fechar (Esc)").clicked();
                        if widgets::icon_button(ui, Icon::ChevronDown, 11.0, "Próximo (F3)").clicked() {
                            step = Some(true);
                        }
                        if widgets::icon_button(ui, Icon::ChevronUp, 11.0, "Anterior (Shift F3)").clicked() {
                            step = Some(false);
                        }
                    });
                });
                if self.find.replacing {
                    ui.horizontal(|ui| {
                        ui.add_space(29.0);
                        let response = widgets::field_frame().show(ui, |ui| ui.add(widgets::field(&mut self.find.with, "Trocar por").desired_width(room))).inner;
                        if submitted(ui, &response) {
                            replace = Some(false);
                            response.request_focus();
                        }
                        if widgets::link(ui, "Trocar", p.accent).clicked() {
                            replace = Some(false);
                        }
                        if widgets::link(ui, "Trocar todos", p.accent).clicked() {
                            replace = Some(true);
                        }
                    });
                }
                if !count.is_empty() {
                    ui.horizontal(|ui| {
                        ui.add_space(32.0);
                        ui.label(egui::RichText::new(&count).color(p.muted).size(11.5));
                    });
                }
            });
        });
        self.update_find(changed);
        if let Some(forward) = step {
            self.find_step(forward);
        }
        if let Some(all) = replace {
            self.replace(all);
        }
        if close || (!self.is_blocked() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))) {
            self.close_find();
        }
    }
}

pub fn select_all(ui: &Ui, id: Id, text: &str) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(text.chars().count()))));
    state.store(ui.ctx(), id);
}
