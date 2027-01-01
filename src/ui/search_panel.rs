//! Buscar e substituir no projeto inteiro. Os usos de um nome aparecem na mesma lista.

use super::app::{App, Dialog, Side};
use super::find::{options, select_all, submitted};
use super::icons::{self, Icon};
use super::{theme, widgets};
use crate::core::search::{self, Hit, Query, Results};
use crate::core::{files, text_file};
use eframe::egui::{self, Align2, Ui, vec2};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_millis(250);
pub const MAX_FILES: usize = 30_000;

enum Line {
    File(PathBuf, usize),
    Hit(usize),
}

#[derive(Default)]
pub struct SearchPanel {
    query: Query,
    with: String,
    replacing: bool,
    focus: bool,
    pub files: Option<Arc<Vec<PathBuf>>>,
    loading: bool,
    hits: Vec<Hit>,
    lines: Vec<Line>,
    closed: HashSet<PathBuf>,
    summary: String,
    uses: bool,
    due: Option<Instant>,
    cancel: Arc<AtomicBool>,
    request: u64,
}

impl SearchPanel {
    #[cfg(test)]
    pub fn has_results(&self) -> bool {
        !self.hits.is_empty()
    }

    fn rebuild(&mut self) {
        self.lines.clear();
        let mut counts: HashMap<&PathBuf, usize> = HashMap::new();
        self.hits.iter().for_each(|h| *counts.entry(&h.path).or_default() += 1);
        let mut last = None;
        for (i, hit) in self.hits.iter().enumerate() {
            if last != Some(&hit.path) {
                self.lines.push(Line::File(hit.path.clone(), counts[&hit.path]));
                last = Some(&hit.path);
            }
            if !self.closed.contains(&hit.path) {
                self.lines.push(Line::Hit(i));
            }
        }
    }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    if count == 1 { format!("1 {one}") } else { format!("{count} {many}") }
}

impl App {
    /// A lista de arquivos do projeto, lida fora da janela e guardada até algo mudar no disco.
    pub fn project_files(&mut self) -> Option<Arc<Vec<PathBuf>>> {
        if self.search.files.is_none() && !self.search.loading {
            let root = self.root.clone()?;
            self.search.loading = true;
            self.mail.work(move || files::find_files(&root, MAX_FILES), |app, list| {
                app.search.loading = false;
                app.search.files = Some(Arc::new(list));
                if let Some(palette) = &mut app.palette {
                    palette.stale = true;
                }
            });
        }
        self.search.files.clone()
    }

    pub fn open_search(&mut self) {
        if self.root.is_none() {
            return self.status("Abra uma pasta para buscar nela.");
        }
        let selected = self.active().map(|d| d.buffer.selected().to_owned()).filter(|s| !s.is_empty() && !s.contains('\n'));
        if let Some(text) = selected {
            self.search.query.text = text;
            self.search.due = Some(Instant::now());
        }
        self.search.uses = false;
        self.panel = Side::Search;
        self.focus_mode = false;
        self.search.focus = true;
    }

    pub fn show_uses(&mut self, word: &str, hits: Vec<Hit>) {
        let files = hits.iter().map(|h| &h.path).collect::<HashSet<_>>().len();
        self.search.cancel.store(true, Ordering::SeqCst);
        self.search.request += 1;
        self.search.summary = format!("{} de {word} em {}", plural(hits.len(), "uso", "usos"), plural(files, "arquivo", "arquivos"));
        self.search.hits = hits;
        self.search.uses = true;
        self.search.closed.clear();
        self.search.rebuild();
        self.panel = Side::Search;
        self.focus_mode = false;
    }

    fn open_texts(&self) -> HashMap<PathBuf, String> {
        self.docs().filter(|d| d.buffer.is_dirty()).filter_map(|d| Some((d.path.clone()?, d.buffer.text().to_owned()))).collect()
    }

    pub fn tick_search(&mut self) {
        let Some(due) = self.search.due else { return };
        if due.elapsed() < WAIT {
            return self.ctx.request_repaint_after(WAIT - due.elapsed());
        }
        let Some(files) = self.project_files() else { return };
        self.search.due = None;
        self.search.cancel.store(true, Ordering::SeqCst);
        self.search.cancel = Arc::default();
        self.search.request += 1;
        let (query, open, cancel, request) = (self.search.query.clone(), self.open_texts(), self.search.cancel.clone(), self.search.request);
        if query.text.is_empty() {
            self.search.hits.clear();
            self.search.summary.clear();
            return self.search.rebuild();
        }
        self.mail.work(move || search::search_project(&files, &query, &open, &cancel), move |app, results: Results| {
            if app.search.request != request {
                return;
            }
            app.search.summary = if results.invalid {
                "Expressão regular inválida.".into()
            } else if results.hits.is_empty() {
                "Nada encontrado.".into()
            } else {
                let more = if results.truncated { ". Mostrando só os primeiros" } else { "" };
                format!("{} em {}{more}", plural(results.hits.len(), "resultado", "resultados"), plural(results.files, "arquivo", "arquivos"))
            };
            app.search.hits = results.hits;
            app.search.closed.clear();
            app.search.rebuild();
        });
    }

    fn replace_everywhere(&mut self) {
        let Some(files) = self.search.files.clone() else { return };
        let (query, with, open) = (self.search.query.clone(), self.search.with.clone(), self.open_texts());
        let shown = with.clone();
        self.mail.work(move || search::plan_replace(&files, &query, &with, &open), move |app, plan| {
            if plan.is_empty() {
                return app.status("Nada para trocar.");
            }
            let total = plan.iter().map(|r| r.count).sum();
            let body = format!(
                "{} em {} por \"{shown}\". Nos arquivos abertos, Ctrl Z desfaz. Os fechados são gravados no disco.",
                plural(total, "troca", "trocas"),
                plural(plan.len(), "arquivo", "arquivos")
            );
            app.dialog = Some(Dialog::new("Trocar em todo o projeto?", body).button("Trocar todos", move |app, _| {
                let mut failed = 0;
                for change in plan {
                    if let Some(doc) = app.doc_of_mut(&change.path) {
                        doc.replace_all(&change.text);
                    } else if let Some(loaded) = &change.loaded {
                        // Se alguém mudou o arquivo enquanto a pergunta estava na tela, ele fica como está.
                        let same = std::fs::metadata(&change.path).and_then(|m| m.modified()).ok() == loaded.modified;
                        let saved = same && text_file::save(&change.path, &change.text, loaded.encoding, loaded.crlf).is_ok();
                        failed += usize::from(!saved);
                    }
                }
                app.search.due = Some(Instant::now());
                app.git.due = true;
                app.status(match failed {
                    0 => format!("{} feitas", plural(total, "troca", "trocas")),
                    n => format!("{} não puderam ser trocados: mudaram no disco ou são protegidos.", plural(n, "arquivo", "arquivos")),
                });
            }));
        });
    }

    pub fn search_view(&mut self, ui: &mut Ui) {
        let p = theme::current();
        ui.spacing_mut().item_spacing.y = 5.0;
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.set_height(28.0);
            ui.add_space(6.0);
            let title = if self.search.uses { "Usos" } else { "Buscar no projeto" };
            ui.label(egui::RichText::new(title).font(theme::font(theme::MEDIUM, 12.5)).color(p.muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::icon_button(ui, Icon::Close, 11.0, "Voltar aos arquivos").clicked() {
                    self.panel = Side::Tree;
                    self.focus_editor();
                }
            });
        });
        if !self.search.uses {
            let response = widgets::field_frame().show(ui, |ui| ui.add(widgets::field(&mut self.search.query.text, "Buscar"))).inner;
            if std::mem::take(&mut self.search.focus) {
                response.request_focus();
                select_all(ui, response.id, &self.search.query.text);
            }
            changed |= response.changed();
            if submitted(ui, &response) {
                changed = true;
                response.request_focus();
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                changed |= options(ui, &mut self.search.query);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::link(ui, if self.search.replacing { "Só buscar" } else { "Substituir" }, p.muted).clicked() {
                        self.search.replacing = !self.search.replacing;
                    }
                });
            });
            if self.search.replacing {
                widgets::field_frame().show(ui, |ui| ui.add(widgets::field(&mut self.search.with, "Trocar por")));
                let width = ui.available_width();
                if widgets::primary(ui, "Trocar todos", !self.search.hits.is_empty(), Some(width)).clicked() && !self.search.hits.is_empty() {
                    self.replace_everywhere();
                }
            }
        }
        if changed {
            self.search.due = Some(Instant::now());
        }
        if !self.search.summary.is_empty() {
            ui.add(egui::Label::new(egui::RichText::new(&self.search.summary).color(p.muted).size(12.0)).wrap());
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        let (mut open, mut toggle) = (None, None);
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, 24.0, self.search.lines.len(), |ui, range| {
            for line in &self.search.lines[range] {
                match line {
                    Line::File(path, count) => {
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        let (row, response) = widgets::row(ui, 24.0, false, &name);
                        let arrow = if self.search.closed.contains(path) { Icon::ChevronRight } else { Icon::ChevronDown };
                        icons::icon(ui.painter(), arrow, row.left_center() + vec2(9.0, 0.0), 9.0, p.muted);
                        icons::file(ui.painter(), &name, row.left_center() + vec2(25.0, 0.0), 15.0);
                        let used = widgets::text(ui.painter(), row.left_center() + vec2(38.0, 0.0), Align2::LEFT_CENTER, &name, theme::font(theme::MEDIUM, 12.5), p.ink, row.width() * 0.55);
                        let total = widgets::text(ui.painter(), row.right_center() - vec2(8.0, 0.0), Align2::RIGHT_CENTER, &count.to_string(), theme::ui(11.0), p.faint, 50.0);
                        let folder = path.parent().map(|f| self.relative(f)).unwrap_or_default();
                        let left = 46.0 + used;
                        widgets::text(ui.painter(), row.left_center() + vec2(left, 0.0), Align2::LEFT_CENTER, &folder, theme::ui(11.0), p.muted, row.width() - left - total - 16.0);
                        if response.clicked() {
                            toggle = Some(path.clone());
                        }
                    }
                    Line::Hit(i) => {
                        let hit = &self.search.hits[*i];
                        let (row, response) = widgets::row(ui, 24.0, false, &format!("Linha {}: {}{}{}", hit.line + 1, hit.before, hit.matched, hit.after));
                        let middle = row.left_center();
                        widgets::text(ui.painter(), middle + vec2(32.0, 0.0), Align2::RIGHT_CENTER, &(hit.line + 1).to_string(), theme::mono(11.0), p.faint, 40.0);
                        let mut x = 40.0;
                        for (text, color) in [(hit.before.as_str(), p.muted), (&hit.matched, p.accent), (&hit.after, p.muted)] {
                            let room = row.width() - x - 6.0;
                            if room > 8.0 && !text.is_empty() {
                                x += widgets::text(ui.painter(), middle + vec2(x, 0.0), Align2::LEFT_CENTER, text, theme::mono(12.0), color, room);
                            }
                        }
                        if response.clicked() {
                            open = Some(hit.clone());
                        }
                    }
                }
            }
        });
        if let Some(path) = toggle {
            if !self.search.closed.remove(&path) {
                self.search.closed.insert(path);
            }
            self.search.rebuild();
        }
        if let Some(hit) = open
            && self.go_to(&hit.path, hit.line + 1, 1)
            && let Some(doc) = self.active_mut()
        {
            let start = doc.buffer.line_range(hit.line).start;
            doc.buffer.select(start + hit.column.start, start + hit.column.end);
        }
    }
}
