//! A barra de comando: arquivos, comandos, símbolos e listas curtas como a de branches.

use super::app::{Act, App, Tab, short_home, veil};
use super::icons::{self, Icon};
use super::{theme, widgets};
use crate::core::{css_emmet, emmet, update};
use crate::editor::document::Document;
use eframe::egui::{self, Align2, Id, Key, Modifiers, Ui, vec2};

const MAX_FILES: usize = 40;
const ROW: f32 = 32.0;

pub struct Entry {
    name: String,
    hint: String,
    icon: Option<Icon>,
    run: Act,
}

impl Entry {
    pub fn new(name: impl Into<String>, hint: &str, icon: Icon, run: impl FnOnce(&mut App) + 'static) -> Self {
        Self { name: name.into(), hint: hint.into(), icon: Some(icon), run: Box::new(run) }
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Mode {
    All,
    List,
    Symbols,
    Line,
}

pub struct Palette {
    mode: Mode,
    query: String,
    hint: String,
    entries: Vec<Entry>,
    /// Os que combinam com o que se digitou, na ordem em que aparecem.
    shown: Vec<usize>,
    selected: usize,
    scroll: bool,
    focus: bool,
    pub stale: bool,
}

impl Palette {
    fn new(mode: Mode, hint: &str, entries: Vec<Entry>) -> Self {
        Self { mode, query: String::new(), hint: hint.into(), entries, shown: Vec::new(), selected: 0, scroll: true, focus: true, stale: true }
    }
    pub fn list(hint: &str, entries: Vec<Entry>) -> Self {
        Self::new(Mode::List, hint, entries)
    }
    pub fn symbols(entries: Vec<Entry>) -> Self {
        Self::new(Mode::Symbols, "Ir para função, classe ou seletor", entries)
    }
    pub fn is_symbols(&self) -> bool {
        self.mode == Mode::Symbols
    }
    pub fn set_entries(&mut self, entries: Vec<Entry>) {
        self.entries = entries;
        self.stale = true;
    }
}

/// Minúsculas e sem acento: "configuracoes" acha "Configurações".
pub fn fold(text: &str) -> String {
    let plain = |c: char| match c {
        'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        c => c,
    };
    text.chars().flat_map(char::to_lowercase).map(plain).collect()
}

/// Quanto menor, melhor. None quando algum termo não aparece.
fn score(name: &str, extra: &str, query: &str) -> Option<usize> {
    let (name, extra) = (fold(name), fold(extra));
    let name = name.trim_start();
    if !query.split_whitespace().all(|term| name.contains(term) || extra.contains(term)) {
        return None;
    }
    Some(if name.starts_with(query) {
        0
    } else if name.contains(query) {
        1
    } else {
        2
    })
}

impl App {
    pub fn open_palette(&mut self) {
        self.language.close_popups();
        let commands = self.commands();
        self.palette = Some(Palette::new(Mode::All, "Ir para arquivo ou comando. Use @ para funções e : para linhas", commands));
        self.project_files();
    }

    pub fn open_go_to_line(&mut self) {
        let Some(doc) = self.active() else { return };
        let hint = format!("Linha, de 1 a {}", doc.buffer.line_count());
        self.palette = Some(Palette::new(Mode::Line, &hint, Vec::new()));
    }

    pub fn open_recent(&mut self) {
        let entries = self.settings.recent_folders.iter().filter(|f| Some(*f) != self.root.as_ref() && f.is_dir()).map(|folder| {
            let name = folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let hint = short_home(folder.parent().unwrap_or(folder));
            let folder = folder.clone();
            Entry::new(name, &hint, Icon::NewFolder, move |app| app.open_folder(&folder))
        });
        let entries = entries.collect();
        self.palette = Some(Palette::list("Abrir pasta recente", entries));
    }

    fn commands(&self) -> Vec<Entry> {
        let mut all: Vec<Entry> = Vec::new();
        let mut add = |name: &str, hint: &str, run: fn(&mut App)| all.push(Entry { name: name.into(), hint: hint.into(), icon: None, run: Box::new(run) });
        let on = |value: bool| if value { "Ligado" } else { "Desligado" };
        let s = &self.settings;
        if let Some(version) = self.updates.pending(s) {
            add("Atualizar a Aurora", &format!("Versão {version}"), App::install_update);
            add("Ver as novidades da versão nova", &format!("Versão {version}"), |a| a.open_url(update::RELEASES));
            add("Ignorar a versão nova", &format!("Versão {version}"), App::dismiss_update);
        }
        let running = self.capsule.is_running();
        if let Some((_, site)) = self.running_site() {
            add("Abrir site no navegador", &site, App::open_site);
        }
        if self.root.is_some() {
            add(if running { "Parar execução" } else { "Executar projeto" }, "F5", App::run_or_stop);
            add("Buscar no projeto", "Ctrl Shift F", App::open_search);
        }
        if self.is_web_page() {
            add("Abrir no navegador", if s.live_reload { "recarrega ao salvar" } else { "" }, App::open_in_browser);
        }
        if let Some(doc) = self.active() {
            add("Salvar arquivo", "Ctrl S", App::save_active);
            let path = doc.path.as_deref();
            if path.is_some_and(|p| emmet::supports(p) || css_emmet::supports(p)) {
                add("Expandir Emmet", "como ! ou ul>li", App::expand_emmet);
            }
            if self.active_is_svg() {
                add(if s.svg_preview { "Esconder a prévia do SVG" } else { "Mostrar a prévia do SVG" }, "", App::toggle_svg_preview);
            }
        }
        add("Abrir pasta", "Ctrl O", App::pick_folder);
        if s.recent_folders.iter().any(|f| Some(f) != self.root.as_ref()) {
            add("Abrir pasta recente", "", App::open_recent);
        }
        add("Trocar tema", if theme::current().dark { "Claro" } else { "Grafite" }, App::toggle_theme);
        add("Modo foco", "Ctrl .", App::toggle_focus_mode);
        add("Configurações", "Ctrl ,", |a| a.toggle_settings(None));
        add("Conectar o Claude Code à Aurora", "Configurações", |a| a.toggle_settings(Some(super::settings_panel::Section::Claude)));
        add("Quebrar linhas longas", &format!("{} · Alt Z", on(s.word_wrap)), App::toggle_wrap);
        add("Salvar sozinho", on(s.auto_save), |a| {
            a.settings.auto_save = !a.settings.auto_save;
            a.save_settings();
        });
        add("Recarregar o navegador ao salvar", on(s.live_reload), |a| {
            a.settings.live_reload = !a.settings.live_reload;
            a.save_settings();
        });
        if self.root.is_some() {
            add("Abrir Git", "Ctrl Shift G", App::toggle_git);
            if let Some(snapshot) = &self.git.snapshot {
                add("Enviar commits", "git push", App::push);
                add("Receber novidades", "git pull", App::pull);
                add("Trocar de branch", "", App::open_branches);
                add("Criar branch", "", App::create_branch);
                if !snapshot.remotes.is_empty() {
                    add("Trocar o endereço do remoto", "git remote set-url", App::change_remote);
                }
                add("Histórico de commits", "", App::open_history);
            }
            add(if self.debug.listening { "Parar de ouvir o servidor" } else { "Depurar páginas do servidor" }, "Apache", App::toggle_server_debug);
            add("Novo arquivo", "", |a| a.create(a.target_folder(), false));
            add("Nova pasta", "", |a| a.create(a.target_folder(), true));
            add("Definir comando de execução", &self.run_command().unwrap_or_default(), |a| a.ask_run_command(false));
        }
        add(if self.capsule.open { "Fechar terminal" } else { "Abrir terminal" }, "Ctrl J", App::toggle_terminal);
        add("Nova aba", "Ctrl N", App::new_untitled);
        add("Abrir outra janela", "", App::new_window);
        add("Procurar versão nova", &format!("Versão {}", update::CURRENT), |a| a.check_updates(true));
        add("Aviso de versão nova", on(s.check_for_updates), |a| {
            a.settings.check_for_updates = !a.settings.check_for_updates;
            a.save_settings();
        });
        if self.active_path().is_some() {
            add("Renomear arquivo", "F2 na lista", |a| {
                if let Some(path) = a.active_path() {
                    a.rename_path(path);
                }
            });
        }
        if self.active_id().is_some() {
            add("Fechar aba", "Ctrl W", App::close_active);
        }
        if self.picture.is_some() {
            add("Aproximar imagem", "Ctrl +", |a| a.zoom(1));
            add("Afastar imagem", "Ctrl -", |a| a.zoom(-1));
            add("Ajustar imagem à área", "Ctrl 0", |a| a.zoom(0));
        } else if let Some(doc) = self.active() {
            self.editing_commands(doc, &mut add);
        }
        all
    }

    fn editing_commands(&self, doc: &Document, add: &mut impl FnMut(&str, &str, fn(&mut App))) {
        add("Salvar como", "Ctrl Shift S", App::save_active_as);
        add("Salvar tudo", "", |a| {
            a.save_all();
        });
        add("Comentar ou descomentar linhas", "Ctrl ;", App::toggle_comment);
        add("Duplicar linha", "Shift Alt ↓", |a| a.edit(|d| d.duplicate(false)));
        add("Mover linha para cima", "Alt ↑", |a| a.edit(|d| d.move_lines(true)));
        add("Mover linha para baixo", "Alt ↓", |a| a.edit(|d| d.move_lines(false)));
        add("Apagar linha", "Ctrl Shift K", |a| a.edit(Document::delete_lines));
        add("Formatar arquivo", "Shift Alt F", App::format_document);
        if !doc.changes.is_empty() {
            add("Ver como era este trecho", "faixa colorida na margem", |a| {
                if let Some(line) = a.active().map(|d| d.buffer.line_of(d.buffer.caret)) {
                    a.show_before(line);
                }
            });
            add("Próximo trecho alterado", "Git", |a| a.move_to_change(true));
            add("Trecho alterado anterior", "Git", |a| a.move_to_change(false));
            add("Desfazer as mudanças da seleção", "volta ao último commit", App::revert_selection);
        }
        add("Ir para a linha", "Ctrl G", App::open_go_to_line);
        if doc.is_php() && doc.path.is_some() {
            add("Parar nesta linha só quando…", "condição", |a| {
                if let Some(line) = a.active().map(|d| d.buffer.line_of(d.buffer.caret)) {
                    a.edit_condition(line);
                }
            });
            add("Marcar ou tirar ponto de parada", "depuração", |a| {
                if let Some(line) = a.active().map(|d| d.buffer.line_of(d.buffer.caret)) {
                    a.toggle_breakpoint(line);
                }
            });
        }
        if self.debug.server.is_some() {
            add("Vigiar uma expressão", "depuração", App::ask_watch);
        }
        add("Ir para a definição", "F12", App::go_to_definition);
        add("Encontrar todos os usos", "Shift F12", App::find_uses);
        add("Renomear símbolo", "F2 no editor", App::rename_symbol);
        add("Mostrar sugestões", "Ctrl Espaço", |a| a.suggest(true));
        add("Mostrar problemas", "", |a| a.show_capsule(super::capsule::View::Problems));
        add("Aumentar fonte do editor", "Ctrl +", |a| a.zoom(1));
        add("Diminuir fonte do editor", "Ctrl -", |a| a.zoom(-1));
        add("Tamanho padrão da fonte", "Ctrl 0", |a| a.zoom(0));
        add("Procurar no arquivo", "Ctrl F", |a| a.open_find(false));
        add("Substituir no arquivo", "Ctrl H", |a| a.open_find(true));
        add("Ir para função, classe ou seletor", "Ctrl Shift O, ou @ aqui", App::open_symbols);
        add(if self.split { "Fechar o lado direito" } else { "Dividir o editor: dois arquivos lado a lado" }, "Ctrl \\", App::toggle_split);
        if self.split {
            add("Ir para o outro lado", "", |a| {
                a.side = 1 - a.side;
                a.focus_editor();
            });
        }
        add("Próximo resultado", "F3", |a| a.find_step(true));
        add("Resultado anterior", "Shift F3", |a| a.find_step(false));
    }

    /// Arquivos que combinam, com os abertos na frente quando nada foi digitado.
    fn file_entries(&mut self, query: &str) -> Vec<Entry> {
        let entry = |app: &App, path: &std::path::Path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let folder = path.parent().map(|f| app.relative(f)).unwrap_or_default();
            let path = path.to_owned();
            Entry { name, hint: folder, icon: None, run: Box::new(move |app| {
                app.open_file(&path);
            }) }
        };
        if query.is_empty() {
            let active = self.active_id();
            return self.tabs.iter().rev().filter(|t| Some(t.id()) != active).filter_map(Tab::path).take(6).map(|p| entry(self, p)).collect();
        }
        let Some(files) = self.project_files() else { return Vec::new() };
        let mut found: Vec<_> = files
            .iter()
            .filter_map(|path| {
                let name = path.file_name()?.to_string_lossy();
                Some((score(&name, &self.relative(path), query)?, name.len(), path))
            })
            .collect();
        found.sort();
        found.into_iter().take(MAX_FILES).map(|(.., path)| entry(self, path)).collect()
    }

    fn refresh_palette(&mut self) {
        let Some(mut palette) = self.palette.take() else { return };
        palette.stale = false;
        let query = fold(palette.query.trim());
        if palette.mode == Mode::All {
            if query.starts_with('@') {
                self.open_symbols();
                if let Some(symbols) = &mut self.palette {
                    symbols.query = palette.query.trim_start_matches('@').into();
                }
                return;
            }
            if query.starts_with(':') {
                self.open_go_to_line();
                return;
            }
            // Os arquivos ficam na frente dos comandos, e são trocados a cada letra.
            palette.entries = self.file_entries(&query);
            palette.entries.extend(self.commands());
        }
        let mut shown: Vec<(usize, usize)> =
            palette.entries.iter().enumerate().filter_map(|(i, e)| Some((score(&e.name, &e.hint, &query)?, i))).collect();
        if !query.is_empty() && palette.mode != Mode::Symbols {
            shown.sort();
        }
        palette.shown = shown.into_iter().map(|(_, i)| i).collect();
        (palette.selected, palette.scroll) = (0, true);
        self.palette = Some(palette);
    }

    pub fn palette_view(&mut self, ui: &mut Ui) {
        if self.palette.is_none() || self.dialog.is_some() {
            return;
        }
        if self.palette.as_ref().is_some_and(|p| p.stale) {
            self.refresh_palette();
        }
        let p = theme::current();
        let mut close = veil(ui, "veu-comando");
        let lines = self.active().map_or(0, |d| d.buffer.line_count());
        let Some(palette) = &mut self.palette else { return };
        let count = palette.shown.len();
        let mut chosen = None;
        ui.input_mut(|i| {
            close |= i.consume_key(Modifiers::NONE, Key::Escape);
            if i.consume_key(Modifiers::NONE, Key::Enter) {
                chosen = Some(palette.selected);
            }
            for (key, step) in [(Key::ArrowDown, 1), (Key::ArrowUp, count.saturating_sub(1)), (Key::PageDown, 8), (Key::PageUp, count.saturating_sub(8))] {
                if count > 0 && i.consume_key(Modifiers::NONE, key) {
                    palette.selected = (palette.selected + step) % count;
                    palette.scroll = true;
                }
            }
        });
        let screen = ui.ctx().content_rect();
        let width = 560f32.min(screen.width() - 30.0);
        let top = screen.top() + (screen.height() * 0.12).min(90.0);
        let at = egui::pos2(screen.center().x - width / 2.0, top);
        egui::Area::new(Id::unique("comando")).order(egui::Order::Foreground).fixed_pos(at).show(ui.ctx(), |ui| {
            widgets::pop_frame().show(ui, |ui| {
                ui.set_width(width - 16.0);
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    let (rect, _) = ui.allocate_exact_size(vec2(16.0, 32.0), egui::Sense::hover());
                    let response = ui.add(widgets::field(&mut palette.query, &palette.hint).font(theme::ui(14.0)));
                    icons::icon(ui.painter(), Icon::Search, egui::pos2(rect.center().x, response.rect.center().y), 13.0, p.muted);
                    if std::mem::take(&mut palette.focus) || !response.has_focus() {
                        response.request_focus();
                    }
                    palette.stale |= response.changed();
                });
                ui.spacing_mut().item_spacing.y = 0.0;
                if palette.mode == Mode::Line {
                    return;
                }
                if count == 0 {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.add_space(10.0);
                        ui.label(egui::RichText::new("Nada encontrado").color(p.muted).size(12.5));
                    });
                    ui.add_space(8.0);
                    return;
                }
                let height = (ROW * count as f32).min((screen.bottom() - top - 120.0).clamp(ROW * 3.0, ROW * 11.0));
                let mut area = egui::ScrollArea::vertical().max_height(height).min_scrolled_height(height).auto_shrink(false);
                if std::mem::take(&mut palette.scroll) {
                    area = area.vertical_scroll_offset((palette.selected as f32 * ROW - height / 2.0).max(0.0));
                }
                area.show_rows(ui, ROW, count, |ui, range| {
                    for i in range {
                        let entry = &palette.entries[palette.shown[i]];
                        let (row, response) = widgets::row(ui, ROW, i == palette.selected, &entry.name);
                        let used = widgets::text(ui.painter(), row.right_center() - vec2(10.0, 0.0), Align2::RIGHT_CENTER, &entry.hint, theme::ui(11.5), p.faint, row.width() * 0.45);
                        let file = palette.mode == Mode::All && entry.name.contains('.') && entry.icon.is_none();
                        let left = if file { 32.0 } else { 12.0 };
                        if file {
                            icons::file(ui.painter(), &entry.name, row.left_center() + vec2(18.0, 0.0), 16.0);
                        }
                        widgets::text(ui.painter(), row.left_center() + vec2(left, 0.0), Align2::LEFT_CENTER, &entry.name, theme::ui(13.0), p.ink, row.width() - used - left - 24.0);
                        if response.clicked() {
                            chosen = Some(i);
                        }
                    }
                });
            });
        });
        if let Some(i) = chosen {
            let mut palette = self.palette.take().unwrap();
            self.focus_editor();
            if palette.mode == Mode::Line {
                let line = palette.query.trim().trim_start_matches(':').parse::<usize>();
                if let Ok(line) = line {
                    self.go_to_line(line.clamp(1, lines.max(1)));
                }
            } else if let Some(at) = palette.shown.get(i) {
                (palette.entries.swap_remove(*at).run)(self);
            }
        } else if close {
            self.palette = None;
            self.focus_editor();
        }
    }

    fn go_to_line(&mut self, line: usize) {
        let side = self.side;
        if let Some(doc) = self.active_mut() {
            let at = doc.buffer.line_range(line - 1).start;
            doc.buffer.move_to(at, false);
            self.panes[side].reveal = crate::editor::view::Reveal::Center;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acha_sem_acento_e_pelo_caminho() {
        assert_eq!(score("Configurações", "", "configuracoes"), Some(0));
        assert_eq!(score("index.php", "src/public", "public index"), Some(2));
        assert_eq!(score("Abrir pasta", "", "pasta"), Some(1));
        assert_eq!(score("Abrir pasta", "", "git"), None);
    }
}
