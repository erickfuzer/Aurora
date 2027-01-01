//! Sugestões, erros, definição, usos, renomear e formatar, com o servidor de cada linguagem.

use super::app::{App, Dialog, Mail, take_key};
use super::icons::Icon;
use super::palette::{Entry, Palette};
use super::{theme, widgets};
use crate::core::snippet::{self, Layout, Snippet};
use crate::core::{css_emmet, edit, emmet, search};
use crate::editor::buffer::is_word;
use crate::editor::view;
use crate::link::lsp::{Languages, LspEvent, Server};
use crate::link::lsp_models::{self as models, Completion, Diagnostic, Severity, Symbol};
use eframe::egui::{self, Align2, Id, Key, Modifiers, Pos2, Ui, vec2};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const MAX_ITEMS: usize = 300;
const ROW: f32 = 24.0;
const SYNC: Duration = Duration::from_millis(120);
const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_TIP: usize = 1500;

type Reply = Box<dyn FnOnce(&mut App, Result<Value, String>)>;

enum Item {
    Server(Completion),
    Emmet(emmet::Suggestion),
    Css(Range<usize>, String),
    Library(&'static snippet::Entry),
}

struct Popup {
    doc: u64,
    start: usize,
    server: Vec<Completion>,
    items: Vec<Item>,
    selected: usize,
    scroll: bool,
}

pub struct Tip {
    text: String,
    at: Pos2,
}

pub struct Language {
    pub servers: Languages,
    pub problems: BTreeMap<PathBuf, Vec<Diagnostic>>,
    /// O servidor que falta para o arquivo em uso.
    pub offer: Option<&'static Server>,
    offer_for: Option<PathBuf>,
    waiting: HashMap<u64, Reply>,
    popup: Option<Popup>,
    tip: Option<Tip>,
    hover: u64,
}

impl Language {
    pub fn new(mail: Mail) -> Self {
        let servers = Languages::new(Arc::new(move |event| mail.send(move |app| app.language_event(event))));
        Self { servers, problems: BTreeMap::new(), offer: None, offer_for: None, waiting: HashMap::new(), popup: None, tip: None, hover: 0 }
    }
    pub fn clear(&mut self) {
        self.problems.clear();
        self.waiting.clear();
        self.close_popups();
        (self.offer, self.offer_for) = (None, None);
    }
    pub fn close_popups(&mut self) {
        self.popup = None;
        self.tip = None;
        self.hover += 1;
    }
    pub fn count(&self, severity: Severity) -> usize {
        self.problems.values().flatten().filter(|d| d.severity == severity).count()
    }
}

impl App {
    fn language_event(&mut self, event: LspEvent) {
        match event {
            LspEvent::Ready(server) => self.language.servers.ready(server),
            LspEvent::Diagnostics(path, list) => {
                if let Some(doc) = self.doc_of_mut(&path) {
                    doc.set_problems(&list);
                    self.language.problems.insert(path, list);
                }
            }
            LspEvent::Response { id, result } => {
                if let Some(reply) = self.language.waiting.remove(&id) {
                    reply(self, result);
                }
            }
            LspEvent::Closed { server, generation } => {
                if let Some(name) = self.language.servers.server_closed(server, generation) {
                    self.status(format!("O servidor de {name} não está respondendo."));
                }
            }
        }
    }

    fn wait(&mut self, id: Option<u64>, reply: impl FnOnce(&mut App, Result<Value, String>) + 'static) {
        let Some(id) = id else { return };
        self.language.waiting.insert(id, Box::new(reply));
        self.after(TIMEOUT, move |app| {
            if let Some(reply) = app.language.waiting.remove(&id) {
                reply(app, Err("O servidor não respondeu a tempo.".into()));
            }
        });
    }

    pub fn language_opened(&mut self, id: u64) {
        let Some(doc) = self.doc_mut(id) else { return };
        let Some(path) = doc.path.clone() else { return };
        doc.sent_revision = doc.buffer.revision;
        let text = doc.buffer.text().to_owned();
        self.language.servers.opened(&path, &text);
        self.language.offer_for = None;
    }

    /// Conta aos servidores o que mudou, um instante depois da última tecla.
    pub fn sync_language(&mut self) {
        let active = self.active_path();
        if active != self.language.offer_for {
            self.language.offer = active.as_deref().and_then(|p| self.language.servers.missing(p));
            self.language.offer_for = active;
        }
        let changed: Vec<(u64, bool)> =
            self.docs().filter(|d| d.path.is_some() && d.sent_revision != d.buffer.revision).map(|d| (d.id, d.edited_at.elapsed() >= SYNC)).collect();
        for (id, ready) in changed {
            if ready { self.send_text(id) } else { self.ctx.request_repaint_after(SYNC) }
        }
    }

    fn send_text(&mut self, id: u64) {
        let Some(doc) = self.doc_mut(id).filter(|d| d.sent_revision != d.buffer.revision) else { return };
        doc.sent_revision = doc.buffer.revision;
        if let Some(path) = doc.path.clone() {
            let text = doc.buffer.text().to_owned();
            self.language.servers.changed(&path, &text);
        }
    }

    /// O arquivo em uso, já com o texto de agora no servidor, se ele souber fazer isto.
    fn ask(&mut self, capability: &str) -> Option<(u64, PathBuf)> {
        let doc = self.active()?;
        let (id, path) = (doc.id, doc.path.clone()?);
        if !self.language.servers.supports(&path, capability) {
            return None;
        }
        self.send_text(id);
        Some((id, path))
    }

    pub fn install_server(&mut self, server: &'static Server) {
        if self.capsule.is_running() {
            return self.status("Pare o programa em execução antes de instalar.");
        }
        let reason = "Isto traz sugestões e erros no código.";
        self.offer_install(&format!("Instalar suporte a {}?", server.name), reason, server.install_command(), move |app, code| {
            if code != 0 || !server.installed() {
                return;
            }
            let ids: Vec<u64> = app.docs().map(|d| d.id).collect();
            ids.into_iter().for_each(|id| app.language_opened(id));
            app.status(format!("Suporte a {} instalado", server.name));
        });
    }

    // Sugestões

    fn variable(&self, name: &str) -> Option<String> {
        let doc = self.active()?;
        let path = doc.path.as_deref();
        let text = |s: &std::ffi::OsStr| s.to_string_lossy().into_owned();
        match name {
            "TM_SELECTED_TEXT" => doc.buffer.has_selection().then(|| doc.buffer.selected().to_owned()),
            "TM_FILENAME" => path?.file_name().map(text),
            "TM_FILENAME_BASE" => path?.file_stem().map(text),
            "TM_DIRECTORY" => path?.parent().map(|p| text(p.as_os_str())),
            "TM_FILEPATH" => path.map(|p| text(p.as_os_str())),
            "TM_LINE_NUMBER" => Some((doc.buffer.line_of(doc.buffer.caret) + 1).to_string()),
            "TM_LINE_INDEX" => Some(doc.buffer.line_of(doc.buffer.caret).to_string()),
            "WORKSPACE_NAME" => self.root.as_ref()?.file_name().map(text),
            "CURRENT_YEAR" => {
                // Dias desde 1970, com a média de um ano gregoriano: erra só na virada do ano.
                Some((1970 + crate::core::git::now() / 31_556_952).to_string())
            }
            _ => None,
        }
    }

    /// Lê um corpo de trecho já no recuo do arquivo, a partir da linha do cursor.
    fn snippet_here(&self, body: &str) -> Snippet {
        let indent = self.settings.indent_unit();
        let line = self.active().map(|d| d.buffer.line(d.buffer.line_of(d.buffer.caret))).unwrap_or_default();
        let leading = &line[..line.len() - line.trim_start().len()];
        snippet::parse(body, &|name| self.variable(name), Some(&Layout { indent: &indent, leading }))
    }

    /// O que a Aurora sugere sem servidor: o Emmet de HTML e de CSS e os atalhos de cada linguagem.
    fn local_items(&self, explicit: bool) -> Vec<Item> {
        let mut items = Vec::new();
        let Some(doc) = self.active() else { return items };
        let (text, caret) = (doc.buffer.text(), doc.buffer.caret);
        let Some(path) = doc.path.as_deref() else { return items };
        if doc.buffer.has_selection() && !explicit {
            return items;
        }
        if emmet::supports(path) {
            items.extend(emmet::suggestions(text, caret, path, &self.settings.indent_unit(), true).into_iter().map(Item::Emmet));
        }
        if css_emmet::supports(path) && let Some(found) = css_emmet::expand_at(text, caret, path) {
            items.push(Item::Css(found.range, found.body));
        }
        let Some(language) = snippet::language_at(path, text, caret) else { return items };
        if language == "markdown" && !explicit {
            return items;
        }
        let Some(start) = snippet::word_before(text, caret) else { return items };
        if (start == caret && !explicit) || edit::in_string_or_comment(text, start) {
            return items;
        }
        items.extend(snippet::matching(language, &text[start..caret]).into_iter().map(Item::Library));
        items
    }

    pub fn suggest(&mut self, explicit: bool) {
        let Some(doc) = self.active() else { return };
        let (id, caret) = (doc.id, doc.buffer.caret);
        let line = doc.buffer.line_of(caret);
        let at = models::from_offset(doc.buffer.text(), caret);
        // O que já se sabe aparece na hora; o que o servidor disser entra na lista quando chegar.
        self.show_suggestions(Vec::new(), explicit);
        let Some((_, path)) = self.ask("completionProvider") else {
            if explicit && self.language.popup.is_none() {
                self.status("Nenhuma sugestão aqui.");
            }
            return;
        };
        let request = self.language.servers.completion(&path, at);
        self.wait(request, move |app, result| {
            let Ok(result) = result else { return };
            // A pessoa pode ter continuado digitando, trocado de aba ou saído da palavra.
            let same = app.active().is_some_and(|d| d.id == id && d.buffer.caret >= caret && d.buffer.line_of(d.buffer.caret) == line);
            if same {
                app.show_suggestions(models::completion(&result), explicit);
            }
        });
    }

    fn show_suggestions(&mut self, server: Vec<Completion>, explicit: bool) {
        let Some(doc) = self.active() else { return };
        let (id, caret, text) = (doc.id, doc.buffer.caret, doc.buffer.text());
        let word = text[..caret].char_indices().rev().take_while(|(_, c)| is_word(*c) || *c == '$').last().map_or(caret, |(i, _)| i);
        let start = server.iter().find_map(|c| c.replace).map_or(word, |span| models::to_offset(text, span.start).min(caret));
        let typed = text[start..caret].to_lowercase();
        let mut items = self.local_items(explicit);
        let score = |c: &Completion| {
            let (label, filter) = (c.label.to_lowercase(), c.filter.to_lowercase());
            if filter.starts_with(&typed) || label.starts_with(&typed) { Some(0) } else if filter.contains(&typed) { Some(1) } else { None }
        };
        let mut ranked: Vec<(i32, &Completion)> = server.iter().filter_map(|c| Some((score(c)?, c))).collect();
        ranked.sort_by(|a, b| (a.0, &a.1.sort).cmp(&(b.0, &b.1.sort)));
        items.extend(ranked.into_iter().take(MAX_ITEMS).map(|(_, c)| Item::Server(c.clone())));
        // Uma lista que só repete a palavra inteira não ajuda.
        let useless = matches!(&items[..], [Item::Server(only)] if only.insert.text == text[start..caret]);
        self.language.popup = (!items.is_empty() && !useless).then(|| Popup { doc: id, start, server, items, selected: 0, scroll: true });
    }

    pub fn typed(&mut self, c: char) {
        self.language.tip = None;
        if let Some(popup) = self.language.popup.take()
            && !popup.server.is_empty()
            && (is_word(c) || c == '$')
            && self.active().is_some_and(|d| d.id == popup.doc && d.buffer.caret > popup.start)
        {
            return self.show_suggestions(popup.server, false);
        }
        let Some(path) = self.active_path() else { return };
        let triggers = self.language.servers.triggers(&path);
        if (is_word(c) && !c.is_numeric()) || c == '$' || triggers.contains(&c) {
            self.suggest(false);
        } else {
            self.show_suggestions(Vec::new(), false);
        }
    }

    pub fn erased(&mut self) {
        self.language.tip = None;
        if let Some(popup) = self.language.popup.take()
            && self.active().is_some_and(|d| d.id == popup.doc && d.buffer.caret > popup.start)
        {
            self.show_suggestions(popup.server, false);
        }
    }

    fn accept_suggestion(&mut self) {
        let Some(mut popup) = self.language.popup.take() else { return };
        if popup.selected >= popup.items.len() {
            return;
        }
        let item = popup.items.swap_remove(popup.selected);
        let Some(doc) = self.active().filter(|d| d.id == popup.doc) else { return };
        let (text, caret) = (doc.buffer.text(), doc.buffer.caret);
        let mut again = false;
        let (range, snippet) = match item {
            Item::Emmet(found) => (found.range, found.snippet),
            Item::Css(range, body) => (range, self.snippet_here(&body)),
            Item::Library(entry) => {
                let start = snippet::word_before(text, caret).unwrap_or(caret);
                let selected = doc.buffer.selection();
                (start.min(selected.start)..caret.max(selected.end), self.snippet_here(&entry.body))
            }
            Item::Server(found) => {
                again = found.again;
                // O fim vale para o texto de quando a lista foi pedida: o que se digitou depois entra junto.
                let after = found.replace.map_or(0, |span| {
                    let line = doc.buffer.line_range(doc.buffer.line_of(caret)).end;
                    let asked = models::to_offset(text, span.end).min(line);
                    asked.saturating_sub(caret)
                });
                (popup.start..caret + after, found.insert)
            }
        };
        self.edit(|doc| doc.insert_snippet(range, &snippet));
        if again {
            self.suggest(false);
        }
    }

    pub fn expand_emmet(&mut self) {
        let Some(doc) = self.active() else { return };
        let Some(path) = doc.path.as_deref() else { return };
        let (text, caret) = (doc.buffer.text(), doc.buffer.caret);
        let found = emmet::expand_at(text, caret, path, &self.settings.indent_unit()).map(|s| (s.range, s.snippet));
        let found = found.or_else(|| css_emmet::expand_at(text, caret, path).map(|e| (e.range, self.snippet_here(&e.body))));
        match found {
            Some((range, snippet)) => self.edit(|doc| doc.insert_snippet(range, &snippet)),
            None => self.status("Escreva uma abreviação antes, como ul>li*3 ou m10."),
        }
    }

    /// Com a lista aberta, as setas, o Enter e o Tab são dela.
    pub fn language_keys(&mut self, ui: &Ui) {
        if self.language.popup.is_none() || self.is_blocked() {
            return;
        }
        let ctx = ui.ctx();
        let take = |key| take_key(ctx, Modifiers::NONE, key);
        if take(Key::Enter) || take(Key::Tab) {
            return self.accept_suggestion();
        }
        if take(Key::Escape) {
            return self.language.popup = None;
        }
        let Some(popup) = &mut self.language.popup else { return };
        let count = popup.items.len();
        for (key, step) in [(Key::ArrowDown, 1), (Key::ArrowUp, count - 1), (Key::PageDown, 8.min(count - 1)), (Key::PageUp, count - 8.min(count - 1))] {
            if take(key) {
                popup.selected = (popup.selected + step) % count;
                popup.scroll = true;
            }
        }
    }

    pub fn language_popups(&mut self, ui: &mut Ui) {
        self.tip_view(ui);
        let side = self.side;
        let typing = self.typing();
        let (Some(popup), false) = (&self.language.popup, self.is_blocked()) else { return };
        let (Some(doc), pane) = (self.doc(popup.doc), &self.panes[side]) else { return };
        if pane.doc != Some(popup.doc) {
            return self.language.popup = None;
        }
        let p = theme::current();
        let at = view::place(ui, pane, doc, &self.editor_style(&typing, None), popup.start.min(doc.buffer.caret));
        if !pane.area.expand(4.0).contains(at) {
            return;
        }
        let height = ROW * popup.items.len().min(9) as f32;
        let below = at.y + height + 20.0 < self.sheet.bottom() - 60.0;
        let at = if below { at + vec2(-8.0, 4.0) } else { at - vec2(8.0, height + pane.row_height + 20.0) };
        let mut clicked = None;
        let (selected, scroll) = (popup.selected, popup.scroll);
        egui::Area::new(Id::unique("sugestoes")).order(egui::Order::Foreground).fixed_pos(at).constrain_to(self.sheet.shrink(6.0)).show(ui.ctx(), |ui| {
            widgets::pop_frame().inner_margin(egui::Margin::same(5)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.set_width(330.0);
                let mut area = egui::ScrollArea::vertical().max_height(height).min_scrolled_height(height).auto_shrink(false);
                if scroll {
                    area = area.vertical_scroll_offset((selected as f32 * ROW - height / 2.0).max(0.0));
                }
                area.show_rows(ui, ROW, popup.items.len(), |ui, range| {
                    for i in range {
                        let (label, hint) = describe(&popup.items[i]);
                        let (row, response) = widgets::row(ui, ROW, i == selected, label);
                        let used = widgets::text(ui.painter(), row.right_center() - vec2(8.0, 0.0), Align2::RIGHT_CENTER, &hint, theme::ui(11.0), p.faint, 130.0);
                        widgets::text(ui.painter(), row.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, label, theme::mono(12.5), p.ink, row.width() - used - 26.0);
                        if response.clicked() {
                            clicked = Some(i);
                        }
                    }
                });
                if let Some(text) = popup.items.get(selected).and_then(preview) {
                    ui.add_space(5.0);
                    let text: String = text.lines().take(7).collect::<Vec<_>>().join("\n").chars().take(400).collect();
                    ui.add(egui::Label::new(egui::RichText::new(text).color(p.muted).font(theme::ui(11.5))).wrap());
                }
            });
        });
        if let Some(popup) = &mut self.language.popup {
            popup.scroll = false;
            if let Some(i) = clicked {
                popup.selected = i;
                self.accept_suggestion();
                self.focus_editor();
            }
        }
    }

    // Dica ao parar o mouse

    pub fn hovered(&mut self, id: u64, offset: usize, at: Pos2) {
        self.language.hover += 1;
        let request = self.language.hover;
        let Some(doc) = self.doc(id).filter(|_| self.language.popup.is_none()) else { return };
        // Durante uma parada, o valor é o que a pessoa quer ver, e ele já está aqui.
        if let Some(text) = self.debug_tip(doc, offset) {
            return self.language.tip = Some(Tip { text, at });
        }
        let found = doc.problems.iter().filter(|p| p.range.contains(&offset) || p.range.start == offset);
        let problems: Vec<String> = found.map(|p| p.message.clone()).collect();
        let (path, position) = (doc.path.clone(), models::from_offset(doc.buffer.text(), offset));
        self.language.tip = (!problems.is_empty()).then(|| Tip { text: problems.join("\n\n"), at });
        let Some(path) = path.filter(|p| self.language.servers.supports(p, "hoverProvider")) else { return };
        self.send_text(id);
        let asked = self.language.servers.hover(&path, position);
        self.wait(asked, move |app, result| {
            let Some(text) = result.ok().as_ref().and_then(models::hover).filter(|_| app.language.hover == request) else { return };
            let text = problems.iter().map(String::as_str).chain([text.as_str()]).collect::<Vec<_>>().join("\n\n");
            app.language.tip = Some(Tip { text, at });
        });
    }

    pub fn hover_end(&mut self) {
        self.language.tip = None;
        self.language.hover += 1;
    }

    fn tip_view(&mut self, ui: &Ui) {
        let Some(tip) = self.language.tip.as_ref().filter(|_| !self.is_blocked()) else { return };
        let area = egui::Area::new(Id::unique("dica")).order(egui::Order::Tooltip).fixed_pos(tip.at + vec2(4.0, 18.0)).interactable(false);
        area.constrain_to(self.sheet.shrink(6.0)).show(ui.ctx(), |ui| {
            widgets::pop_frame().show(ui, |ui| {
                ui.set_max_width(520.0);
                let text: String = tip.text.chars().take(MAX_TIP).collect();
                ui.add(egui::Label::new(egui::RichText::new(text).font(theme::mono(12.0))).wrap());
            });
        });
    }

    // Definição, usos, renomear e formatar

    pub fn go_to_definition(&mut self) {
        if let Some(offset) = self.active().map(|d| d.buffer.caret) {
            self.definition_at(offset);
        }
    }

    pub fn definition_at(&mut self, offset: usize) {
        let Some(at) = self.active().map(|d| models::from_offset(d.buffer.text(), offset)) else { return };
        let Some((_, path)) = self.ask("definitionProvider") else {
            return self.status("Ir para a definição não está disponível neste arquivo.");
        };
        let request = self.language.servers.definition(&path, at);
        self.wait(request, |app, result| match result.as_ref().map(models::definition) {
            Ok(Some(found)) => app.go_to_position(&found.path, found.span.start),
            Ok(None) => app.status("Nenhuma definição aqui. Ponha o cursor no nome de uma função."),
            Err(error) => app.status(error.clone()),
        });
    }

    /// As posições do servidor contam unidades de UTF-16, e não letras.
    pub fn go_to_position(&mut self, path: &Path, at: models::Position) {
        if self.go_to(path, at.line + 1, 1)
            && let Some(doc) = self.active_mut()
        {
            let offset = models::to_offset(doc.buffer.text(), at);
            doc.buffer.move_to(offset, false);
        }
    }

    fn word_at_caret(&self) -> Option<String> {
        let doc = self.active()?;
        let range = doc.buffer.token_at(doc.buffer.caret);
        let word = doc.buffer.text()[range].trim().to_owned();
        word.chars().any(is_word).then_some(word)
    }

    pub fn find_uses(&mut self) {
        let Some(word) = self.word_at_caret() else { return self.status("Ponha o cursor no nome de uma função ou variável.") };
        let Some(at) = self.active().map(|d| models::from_offset(d.buffer.text(), d.buffer.caret)) else { return };
        let Some((_, path)) = self.ask("referencesProvider") else {
            return self.status("Encontrar os usos não está disponível neste arquivo.");
        };
        let request = self.language.servers.references(&path, at);
        self.wait(request, move |app, result| {
            let found = match result {
                Ok(result) => models::references(&result),
                Err(error) => return app.status(error),
            };
            if found.is_empty() {
                return app.status(format!("Nenhum uso de {word} encontrado."));
            }
            let mut texts: HashMap<PathBuf, String> = HashMap::new();
            let mut hits = Vec::new();
            for place in found {
                let text = texts.entry(place.path.clone()).or_insert_with(|| app.text_of(&place.path).unwrap_or_default());
                let range = models::to_range(text, place.span);
                let line = text[..range.start].rfind('\n').map_or(0, |i| i + 1);
                let content = text[line..].lines().next().unwrap_or_default();
                let column = range.start - line..(range.end - line).min(content.len());
                hits.push(search::make_hit(&place.path, place.span.start.line, content, column));
            }
            app.show_uses(&word, hits);
        });
    }

    /// O texto de um arquivo como ele está agora, na aba ou no disco.
    pub fn text_of(&self, path: &Path) -> Option<String> {
        let open = self.docs().find(|d| d.path.as_deref() == Some(path)).map(|d| d.buffer.text().to_owned());
        open.or_else(|| crate::core::text_file::load(path).ok().map(|l| l.text))
    }

    pub fn rename_symbol(&mut self) {
        let Some(word) = self.word_at_caret() else { return self.status("Coloque o cursor sobre um nome para renomear.") };
        let Some(at) = self.active().map(|d| models::from_offset(d.buffer.text(), d.buffer.caret)) else { return };
        let Some((_, path)) = self.ask("renameProvider") else {
            return self.status("O servidor desta linguagem não oferece renomear símbolo.");
        };
        let check = |value: &str| value.trim().is_empty().then(|| "Digite um nome.".to_owned());
        let body = "Todas as referências no projeto serão atualizadas.";
        self.dialog = Some(Dialog::new(format!("Renomear {word}"), body).input(word, check).button("Renomear", move |app, name| {
            let request = app.language.servers.rename(&path, at, name.trim());
            app.wait(request, |app, result| {
                let changes = match result {
                    Ok(result) => models::workspace_edit(&result),
                    Err(_) => return app.status("Não foi possível renomear este símbolo."),
                };
                // Um arquivo fora do projeto, como o de uma biblioteca, nunca é mudado.
                let root = app.root.clone();
                let mut done = 0;
                for (path, edits) in changes.into_iter().filter(|(p, _)| root.as_ref().is_some_and(|r| p.starts_with(r))) {
                    let Some(text) = app.text_of(&path) else { continue };
                    match app.apply_text(&path, &models::to_edits(&text, &edits)) {
                        Ok(()) => done += 1,
                        Err(error) => return app.status(error),
                    }
                }
                app.status(match done {
                    0 => "Não foi possível renomear este símbolo.".into(),
                    1 => "Renomeado em 1 arquivo".to_owned(),
                    n => format!("Renomeado em {n} arquivos"),
                });
            });
        }));
    }

    pub fn format_document(&mut self) {
        let Some((id, path)) = self.ask("documentFormattingProvider") else {
            return self.status("O servidor desta linguagem não formata este arquivo.");
        };
        let revision = self.doc(id).map(|d| d.buffer.revision);
        let request = self.language.servers.format(&path, self.settings.indent_size, !self.settings.indent_with_tabs);
        self.wait(request, move |app, result| {
            let edits = match result {
                Ok(result) => models::text_edits(&result),
                Err(error) => return app.status(error),
            };
            let Some(doc) = app.doc_mut(id).filter(|d| Some(d.buffer.revision) == revision) else { return };
            let edits = models::to_edits(doc.buffer.text(), &edits);
            if edits.is_empty() {
                return app.status("O arquivo já está formatado.");
            }
            let mut text = doc.buffer.text().to_owned();
            edits.iter().rev().for_each(|e| text.replace_range(e.range.clone(), &e.text));
            doc.replace_all(&text);
            app.status("Arquivo formatado");
        });
    }

    // Funções, classes e seletores

    pub fn open_symbols(&mut self) {
        let Some(doc) = self.active() else { return self.status("Abra um arquivo para ver as funções dele.") };
        let local = local_symbols(doc.path.as_deref(), doc.buffer.text());
        self.palette = Some(Palette::symbols(symbol_entries(doc.path.as_deref(), &local)));
        let Some((id, path)) = self.ask("documentSymbolProvider") else { return };
        let request = self.language.servers.symbols(&path);
        self.wait(request, move |app, result| {
            let found = result.as_ref().map(models::symbols).unwrap_or_default();
            if !found.is_empty() && app.active().is_some_and(|d| d.id == id) {
                let entries = symbol_entries(Some(&path), &found);
                if let Some(palette) = app.palette.as_mut().filter(|p| p.is_symbols()) {
                    palette.set_entries(entries);
                }
            }
        });
    }
}

fn describe(item: &Item) -> (&str, String) {
    match item {
        Item::Server(c) => (&c.label, c.detail.clone().unwrap_or_else(|| kind_name(None, c.kind, true).into())),
        Item::Emmet(s) => (&s.label, "Emmet".into()),
        Item::Css(_, body) => (body.lines().next().unwrap_or_default(), "Emmet".into()),
        Item::Library(entry) => (&entry.prefix, "Trecho".into()),
    }
}

fn preview(item: &Item) -> Option<String> {
    match item {
        Item::Server(c) => c.documentation.clone().or_else(|| c.detail.clone().filter(|d| d.len() > 20)),
        Item::Emmet(s) => Some(s.snippet.text.clone()),
        Item::Css(..) => None,
        Item::Library(entry) => Some(entry.name.clone()),
    }
}

/// Os números dos tipos são outros nas sugestões e na lista de símbolos.
fn kind_name(path: Option<&Path>, kind: u64, completion: bool) -> &'static str {
    if completion {
        return match kind {
            2 => "método",
            3 => "função",
            4 => "construtor",
            5 | 10 => "propriedade",
            6 => "variável",
            7 => "classe",
            8 => "interface",
            9 => "módulo",
            13 => "enum",
            14 => "palavra",
            15 => "trecho",
            17 => "arquivo",
            21 => "constante",
            22 => "estrutura",
            _ => "",
        };
    }
    let extension = path.map(edit::extension).unwrap_or_default();
    if matches!(extension.as_str(), "css" | "scss" | "sass" | "less") {
        return if kind == 13 { "variável" } else { "seletor" };
    }
    match kind {
        2 => "módulo",
        3 => "namespace",
        5 => "classe",
        6 => "método",
        7 => "propriedade",
        8 if matches!(extension.as_str(), "html" | "htm" | "php" | "vue" | "svelte") => "tag",
        8 => "campo",
        9 => "construtor",
        10 => "enum",
        11 => "interface",
        12 => "função",
        13 => "variável",
        14 => "constante",
        15 => "título",
        22 => "item",
        23 => "estrutura",
        26 => "tipo",
        _ => "nome",
    }
}

fn symbol_entries(path: Option<&Path>, symbols: &[Symbol]) -> Vec<Entry> {
    let entry = |s: &Symbol| {
        let at = s.at;
        let hint = format!("{} · linha {}", kind_name(path, s.kind, false), at.line + 1);
        Entry::new(format!("{}{}", "   ".repeat(s.depth), s.name), &hint, Icon::ChevronRight, move |app: &mut App| {
            if let Some(path) = app.active_path() {
                app.go_to_position(&path, at);
            } else if let Some(doc) = app.active_mut() {
                let offset = models::to_offset(doc.buffer.text(), at);
                doc.buffer.move_to(offset, false);
            }
        })
    };
    symbols.iter().map(entry).collect()
}

/// Sem servidor, as linhas que declaram algo já servem para andar pelo arquivo.
fn local_symbols(path: Option<&Path>, text: &str) -> Vec<Symbol> {
    use std::sync::LazyLock;
    static CODE: LazyLock<regex::Regex> = LazyLock::new(|| {
        let pattern = r"^(\s*)(?:(?:export|default|public|private|protected|static|abstract|final|async|readonly|pub(?:\([a-z]+\))?|unsafe|const)\s+)*(function|fn|def|func|class|struct|enum|interface|trait|mod|type|impl)\b\*?\s+&?([\w$:<>.]+)";
        regex::Regex::new(pattern).unwrap()
    });
    let extension = path.map(edit::extension).unwrap_or_default();
    let mut found = Vec::new();
    let mut fenced = false;
    for (line, content) in text.lines().enumerate() {
        let mut add = |name: &str, kind: u64, column: usize, depth: usize| {
            let character = content[..column].encode_utf16().count();
            found.push(Symbol { name: name.trim().into(), detail: None, kind, at: models::Position { line, character }, depth, container: None });
        };
        match extension.as_str() {
            "css" | "scss" | "sass" | "less" => {
                if let Some(name) = content.trim_end().strip_suffix('{') {
                    let indent = content.len() - content.trim_start().len();
                    add(name, 5, indent, usize::from(indent > 0));
                }
            }
            "md" | "markdown" => {
                fenced ^= content.trim_start().starts_with("```");
                let level = content.bytes().take_while(|b| *b == b'#').count();
                if !fenced && (1..=6).contains(&level) && content[level..].starts_with(' ') {
                    add(&content[level..], 15, level + 1, level - 1);
                }
            }
            _ => {
                if let Some(found) = CODE.captures(content) {
                    let name = found.get(3).unwrap();
                    let kind = match &found[2] {
                        "function" | "fn" | "def" | "func" => 12,
                        "struct" => 23,
                        "enum" => 10,
                        "interface" | "trait" => 11,
                        "mod" => 2,
                        "type" => 26,
                        _ => 5,
                    };
                    add(name.as_str(), kind, name.start(), usize::from(!found[1].is_empty()));
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lista_as_declaracoes_sem_servidor() {
        let names = |file: &str, text: &str| -> Vec<(String, usize)> {
            local_symbols(Some(Path::new(file)), text).into_iter().map(|s| (s.name, s.at.line)).collect()
        };
        let php = "<?php\nfinal class Catalogo {\n    public static function total(): int {}\n}\n$x = 'class nada';\n";
        assert_eq!(names("a.php", php), [("Catalogo".into(), 1), ("total".into(), 2)]);
        assert_eq!(names("a.css", ".a {\n}\n@media x {\n  b {\n"), [(".a".into(), 0), ("@media x".into(), 2), ("b".into(), 3)]);
        assert_eq!(names("a.md", "# Um\n```\n# não\n```\n## Dois\n"), [("Um".into(), 0), ("Dois".into(), 4)]);
        assert_eq!(names("a.rs", "pub(crate) async fn abre<T>() {}"), [("abre<T>".into(), 0)]);
    }
}
