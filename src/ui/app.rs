//! A janela: guarda o estado de tudo, e cada parte da tela fica no seu arquivo.

use super::capsule::Capsule;
use super::claude::Claude;
use super::debug::Debug;
use super::find::Find;
use super::git_panel::GitPanel;
use super::icons::{self, Icon};
use super::language::Language;
use super::palette::Palette;
use super::picture::Picture;
use super::search_panel::SearchPanel;
use super::settings_panel::Section;
use super::sidebar::Tree;
use super::widgets::{self, icon_button};
use super::{theme, updates::Updates};
use crate::core::settings::{self, Settings};
use crate::core::watch::Watcher;
use crate::editor::document::{Document, Typing};
use crate::editor::view::Pane;
use crate::link::live::LiveServer;
use eframe::egui::{
    self, Align2, Color32, Context, CornerRadius, CursorIcon, Id, Key, Modifiers, Pos2, Rect, ResizeDirection, Sense, Stroke, StrokeKind, Ui,
    UiBuilder, ViewportCommand, pos2, vec2,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const TITLE_HEIGHT: f32 = 40.0;
const WIDE_PANEL: f32 = 340.0;

pub type Job = Box<dyn FnOnce(&mut App) + Send>;
pub type Act = Box<dyn FnOnce(&mut App)>;

/// Leva resultados das outras threads para a janela.
#[derive(Clone)]
pub struct Mail {
    sender: mpsc::Sender<Job>,
    ctx: Context,
}

impl Mail {
    pub fn send(&self, job: impl FnOnce(&mut App) + Send + 'static) {
        let _ = self.sender.send(Box::new(job));
        self.ctx.request_repaint();
    }
    /// Faz o trabalho fora da janela e entrega o resultado nela.
    pub fn work<T: Send + 'static>(&self, job: impl FnOnce() -> T + Send + 'static, then: impl FnOnce(&mut App, T) + Send + 'static) {
        let mail = self.clone();
        std::thread::spawn(move || {
            let result = job();
            mail.send(move |app| then(app, result));
        });
    }
}

pub enum Tab {
    Text(Box<Document>),
    Picture(Box<Picture>),
}

impl Tab {
    pub fn id(&self) -> u64 {
        match self {
            Self::Text(doc) => doc.id,
            Self::Picture(picture) => picture.id,
        }
    }
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Text(doc) => doc.path.as_deref(),
            Self::Picture(picture) => Some(&picture.path),
        }
    }
    pub fn name(&self) -> String {
        match self {
            Self::Text(doc) => doc.name(),
            Self::Picture(picture) => picture.path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        }
    }
    pub fn dirty(&self) -> bool {
        matches!(self, Self::Text(doc) if doc.buffer.is_dirty())
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Side {
    Tree,
    Search,
    Git,
}

pub struct Item {
    pub label: String,
    pub hint: String,
    pub act: Option<Act>,
}

/// Um menu que flutua onde se clicou. Uma linha sem ação é um traço.
pub struct Menu {
    pub at: Pos2,
    pub items: Vec<Item>,
    opened: bool,
}

impl Menu {
    pub fn new(at: Pos2) -> Self {
        Self { at, items: Vec::new(), opened: false }
    }
    pub fn add(mut self, label: impl Into<String>, hint: &str, act: impl FnOnce(&mut App) + 'static) -> Self {
        self.items.push(Item { label: label.into(), hint: hint.into(), act: Some(Box::new(act)) });
        self
    }
    pub fn add_if(self, condition: bool, label: impl Into<String>, hint: &str, act: impl FnOnce(&mut App) + 'static) -> Self {
        if condition { self.add(label, hint, act) } else { self }
    }
    pub fn line(mut self) -> Self {
        if self.items.last().is_some_and(|i| i.act.is_some()) {
            self.items.push(Item { label: String::new(), hint: String::new(), act: None });
        }
        self
    }
}

type Check = Box<dyn Fn(&str) -> Option<String>>;
type Answer = Box<dyn FnOnce(&mut App, String)>;

/// Uma pergunta no meio da janela.
pub struct Dialog {
    pub title: String,
    pub body: String,
    pub input: Option<(String, Check)>,
    pub buttons: Vec<(String, Answer)>,
    shown: bool,
}

impl Dialog {
    pub fn new(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self { title: title.into(), body: body.into(), input: None, buttons: Vec::new(), shown: false }
    }
    pub fn input(mut self, value: impl Into<String>, check: impl Fn(&str) -> Option<String> + 'static) -> Self {
        self.input = Some((value.into(), Box::new(check)));
        self
    }
    /// O primeiro botão é o principal, e o Enter vale por ele.
    pub fn button(mut self, label: &str, act: impl FnOnce(&mut App, String) + 'static) -> Self {
        self.buttons.push((label.into(), Box::new(act)));
        self
    }
}

pub struct App {
    pub ctx: Context,
    pub mail: Mail,
    inbox: mpsc::Receiver<Job>,
    later: Vec<(Instant, Act)>,
    pub settings: Settings,
    pub settings_path: PathBuf,
    pub root: Option<PathBuf>,
    pub tabs: Vec<Tab>,
    next_id: u64,
    pub panes: [Pane; 2],
    pub split: bool,
    pub side: usize,
    split_at: f32,
    /// Uma imagem ocupa a área inteira, por cima dos dois lados.
    pub picture: Option<u64>,
    pub panel: Side,
    pub focus_mode: bool,
    pub tree: Tree,
    pub search: SearchPanel,
    pub git: GitPanel,
    pub capsule: Capsule,
    pub debug: Debug,
    pub language: Language,
    pub find: Find,
    pub palette: Option<Palette>,
    pub menu: Option<Menu>,
    pub dialog: Option<Dialog>,
    pub settings_open: Option<Section>,
    pub claude: Claude,
    pub updates: Updates,
    pub live: Option<LiveServer>,
    pub watcher: Option<Watcher>,
    pub status: Option<(String, Instant)>,
    /// Pontos de parada de arquivos fechados.
    pub closed_breakpoints: BTreeMap<PathBuf, BTreeMap<u32, String>>,
    pub color_picker: Option<super::colors::Picker>,
    pub before: Option<super::git_panel::Before>,
    pub sheet: Rect,
    tab_scroll: Option<u64>,
    closing: bool,
    shown_title: String,
    /// O que fazer quando um Salvar como terminar.
    pub saving: Vec<(u64, Act)>,
    /// As abas mudaram desde a última vez que foram guardadas.
    pub session_due: bool,
    pub preview: super::editing::Preview,
    /// Só o programa de verdade consulta a internet.
    pub online: bool,
}

impl App {
    pub fn new(ctx: &Context, settings_path: PathBuf) -> Self {
        let (sender, inbox) = mpsc::channel();
        let mail = Mail { sender, ctx: ctx.clone() };
        let settings = Settings::load(&settings_path);
        theme::install_fonts(ctx);
        theme::apply(ctx, &settings.theme);
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let language = Language::new(mail.clone());
        Self {
            ctx: ctx.clone(),
            mail,
            inbox,
            later: Vec::new(),
            settings,
            settings_path,
            root: None,
            tabs: Vec::new(),
            next_id: 1,
            panes: Default::default(),
            split: false,
            side: 0,
            split_at: 0.5,
            picture: None,
            panel: Side::Tree,
            focus_mode: false,
            tree: Tree::default(),
            search: SearchPanel::default(),
            git: GitPanel::default(),
            capsule: Capsule::default(),
            debug: Debug::default(),
            language,
            find: Find::default(),
            palette: None,
            menu: None,
            dialog: None,
            settings_open: None,
            claude: Claude::default(),
            updates: Updates::default(),
            live: None,
            watcher: None,
            status: None,
            closed_breakpoints: BTreeMap::new(),
            color_picker: None,
            before: None,
            sheet: Rect::ZERO,
            tab_scroll: None,
            closing: false,
            shown_title: String::new(),
            saving: Vec::new(),
            session_due: false,
            preview: Default::default(),
            online: false,
        }
    }

    // Abas

    pub fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }
    pub fn tab(&self, id: u64) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id() == id)
    }
    pub fn tab_of(&self, path: &Path) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.path() == Some(path))
    }
    pub fn doc(&self, id: u64) -> Option<&Document> {
        self.tabs.iter().find_map(|t| match t {
            Tab::Text(doc) if doc.id == id => Some(&**doc),
            _ => None,
        })
    }
    pub fn doc_mut(&mut self, id: u64) -> Option<&mut Document> {
        self.tabs.iter_mut().find_map(|t| match t {
            Tab::Text(doc) if doc.id == id => Some(&mut **doc),
            _ => None,
        })
    }
    pub fn docs(&self) -> impl Iterator<Item = &Document> {
        self.tabs.iter().filter_map(|t| if let Tab::Text(doc) = t { Some(&**doc) } else { None })
    }
    pub fn docs_mut(&mut self) -> impl Iterator<Item = &mut Document> {
        self.tabs.iter_mut().filter_map(|t| if let Tab::Text(doc) = t { Some(&mut **doc) } else { None })
    }
    pub fn doc_of_mut(&mut self, path: &Path) -> Option<&mut Document> {
        self.docs_mut().find(|d| d.path.as_deref() == Some(path))
    }
    pub fn active_id(&self) -> Option<u64> {
        self.picture.or(self.panes[self.side].doc)
    }
    /// O arquivo de texto em uso. None com uma imagem à frente.
    pub fn active(&self) -> Option<&Document> {
        self.doc(self.active_id()?)
    }
    pub fn active_mut(&mut self) -> Option<&mut Document> {
        self.doc_mut(self.active_id()?)
    }
    pub fn active_path(&self) -> Option<PathBuf> {
        self.tab(self.active_id()?)?.path().map(Path::to_owned)
    }

    pub fn typing(&self) -> Typing {
        Typing { tab: self.settings.indent_size, unit: self.settings.indent_unit(), pairs: self.settings.auto_close_pairs }
    }

    pub fn activate(&mut self, id: u64) {
        if self.tab(id).is_none() {
            return;
        }
        self.language.close_popups();
        self.before = None;
        self.color_picker = None;
        self.git.diff = None;
        self.tab_scroll = Some(id);
        self.session_due = true;
        if self.doc(id).is_some() {
            self.picture = None;
            let side = self.side;
            self.panes[side].doc = Some(id);
            self.panes[side].focus = true;
        } else {
            self.picture = Some(id);
        }
    }

    pub fn focus_editor(&mut self) {
        let side = self.side;
        self.panes[side].focus = true;
    }

    pub fn toggle_split(&mut self) {
        self.split = !self.split;
        if self.split {
            let current = self.panes[0].doc;
            let other = self.docs().map(|d| d.id).filter(|id| Some(*id) != current).last();
            self.panes[1].doc = other.or(current);
            self.side = 1;
        } else {
            let kept = self.panes[self.side].doc;
            self.panes[0].doc = kept.or(self.panes[0].doc);
            self.panes[1].doc = None;
            self.side = 0;
        }
        self.focus_editor();
    }

    pub fn open_beside(&mut self, path: &Path) {
        if !self.split {
            self.toggle_split();
        }
        self.side = 1;
        self.open_file(path);
    }

    pub fn status(&mut self, text: impl Into<String>) {
        self.status = Some((text.into(), Instant::now()));
        self.ctx.request_repaint_after(Duration::from_secs(6));
    }

    pub fn after(&mut self, delay: Duration, act: impl FnOnce(&mut App) + 'static) {
        self.later.push((Instant::now() + delay, Box::new(act)));
        self.ctx.request_repaint_after(delay + Duration::from_millis(5));
    }

    pub fn save_settings(&mut self) {
        // Outra janela pode ter guardado a sessão dela desde que esta leu o arquivo.
        let disk = Settings::load(&self.settings_path);
        for (folder, session) in disk.sessions {
            if Some(&folder) != self.root.as_ref() {
                self.settings.sessions.insert(folder, session);
            }
        }
        self.settings.save(&self.settings_path);
    }

    pub fn set_theme(&mut self, name: &str) {
        self.settings.theme = name.into();
        theme::apply(&self.ctx, name);
        self.save_settings();
    }
    pub fn toggle_theme(&mut self) {
        self.set_theme(if theme::current().dark { "claro" } else { "grafite" });
    }

    pub fn set_font(&mut self, size: f32) {
        self.settings.font_size = (size * 2.0).round().clamp(settings::MIN_FONT * 2.0, settings::MAX_FONT * 2.0) / 2.0;
        self.save_settings();
    }

    pub fn toggle_wrap(&mut self) {
        self.settings.word_wrap = !self.settings.word_wrap;
        self.save_settings();
        let on = self.settings.word_wrap;
        self.status(if on { "Quebra de linha ligada" } else { "Quebra de linha desligada" });
    }

    pub fn toggle_focus_mode(&mut self) {
        self.focus_mode = !self.focus_mode;
        self.focus_editor();
    }

    pub fn open_url(&mut self, url: &str) {
        if !(url.starts_with("http://") || url.starts_with("https://") || url.starts_with("file://")) || open::that_detached(url).is_err() {
            self.status("Não foi possível abrir o navegador.");
        }
    }

    /// O que cabe aparecer sobre um caminho: a parte dele dentro do projeto.
    pub fn relative(&self, path: &Path) -> String {
        let inside = self.root.as_deref().and_then(|root| path.strip_prefix(root).ok()).unwrap_or(path);
        inside.to_string_lossy().into_owned()
    }

    fn modal(&self) -> bool {
        self.dialog.is_some() || self.palette.is_some() || self.settings_open.is_some()
    }

    // Atalhos

    fn shortcuts(&mut self, ui: &Ui) {
        if self.dialog.is_some() {
            return;
        }
        let ctx = ui.ctx().clone();
        let take = |modifiers: Modifiers, key: Key| take_key(&ctx, modifiers, key);
        let (ctrl, shift, alt) = (Modifiers::CTRL, Modifiers::SHIFT, Modifiers::ALT);
        let in_terminal = self.capsule.has_focus(&ctx);
        if take(ctrl, Key::Comma) {
            return self.toggle_settings(None);
        }
        if self.settings_open.is_some() {
            if take(Modifiers::NONE, Key::Escape) {
                self.settings_open = None;
                self.focus_editor();
            }
            return;
        }
        // Dentro do terminal, as teclas com Ctrl são do programa. Ficam de fora as que levam de volta.
        if take(ctrl, Key::J) {
            return self.toggle_terminal();
        }
        if take(ctrl | shift, Key::F) {
            return self.open_search();
        }
        if take(ctrl | shift, Key::G) {
            return self.toggle_git();
        }
        if take(ctrl | shift, Key::O) {
            return self.open_symbols();
        }
        if take(Modifiers::NONE, Key::F5) {
            return if self.debug.paused() { self.debug_step(crate::link::dbgp::Step::Continue) } else { self.run_or_stop() };
        }
        if in_terminal || self.palette.is_some() {
            if self.palette.is_some() && take(ctrl, Key::K) {
                self.palette = None;
                self.focus_editor();
            }
            return;
        }
        for (modifiers, key, act) in [
            (ctrl, Key::K, App::open_palette as fn(&mut App)),
            (ctrl, Key::O, App::pick_folder),
            (ctrl, Key::N, App::new_untitled),
            (ctrl, Key::S, |a| a.save_active()),
            (ctrl | shift, Key::S, |a| a.save_active_as()),
            (ctrl, Key::W, |a| a.close_active()),
            (ctrl, Key::F, |a| a.open_find(false)),
            (ctrl, Key::H, |a| a.open_find(true)),
            (Modifiers::NONE, Key::F3, |a| a.find_step(true)),
            (shift, Key::F3, |a| a.find_step(false)),
            (ctrl, Key::Period, App::toggle_focus_mode),
            (ctrl, Key::G, App::open_go_to_line),
            (ctrl, Key::Backslash, App::toggle_split),
            (alt, Key::Z, App::toggle_wrap),
            (ctrl, Key::Plus, |a| a.zoom(1)),
            (ctrl, Key::Equals, |a| a.zoom(1)),
            (ctrl | shift, Key::Equals, |a| a.zoom(1)),
            (ctrl | shift, Key::Plus, |a| a.zoom(1)),
            (ctrl, Key::Minus, |a| a.zoom(-1)),
            (ctrl, Key::Num0, |a| a.zoom(0)),
            (ctrl, Key::Tab, |a| a.next_tab(true)),
            (ctrl | shift, Key::Tab, |a| a.next_tab(false)),
            (ctrl, Key::PageDown, |a| a.next_tab(true)),
            (ctrl, Key::PageUp, |a| a.next_tab(false)),
            (Modifiers::NONE, Key::F10, |a| a.debug_step(crate::link::dbgp::Step::Over)),
            (Modifiers::NONE, Key::F11, |a| a.debug_step(crate::link::dbgp::Step::Into)),
            (shift, Key::F11, |a| a.debug_step(crate::link::dbgp::Step::Out)),
            (Modifiers::NONE, Key::F12, App::go_to_definition),
            (shift, Key::F12, App::find_uses),
            (ctrl, Key::Space, |a| a.suggest(true)),
            (shift | alt, Key::F, App::format_document),
        ] {
            if take(modifiers, key) {
                act(self);
            }
        }
        if self.picture.is_some() {
            return;
        }
        let editing = self.panes.iter().enumerate().any(|(i, _)| ctx.memory(|m| m.has_focus(editor_id(i))));
        if take(Modifiers::NONE, Key::F2) {
            if editing { self.rename_symbol() } else { self.tree_rename_selected() }
        }
        if !editing {
            return;
        }
        // Edição de linhas: no ABNT2, a barra pede AltGr em alguns teclados, e o Ctrl ; também vale.
        if take(ctrl, Key::Slash) || take(ctrl, Key::Semicolon) {
            self.toggle_comment();
        }
        let (up, down) = (Key::ArrowUp, Key::ArrowDown);
        for (modifiers, key, act) in [
            (alt, up, (|d| d.move_lines(true)) as fn(&mut Document)),
            (alt, down, |d| d.move_lines(false)),
            (shift | alt, up, |d| d.duplicate(true)),
            (shift | alt, down, |d| d.duplicate(false)),
            (ctrl | shift, Key::K, |d| d.delete_lines()),
        ] {
            while take(modifiers, key) {
                self.edit(act);
            }
        }
    }

    /// Roda um comando de edição no arquivo em uso e mostra o cursor.
    pub fn edit(&mut self, act: impl FnOnce(&mut Document)) {
        if let Some(doc) = self.active_mut() {
            act(doc);
            let side = self.side;
            self.panes[side].reveal = crate::editor::view::Reveal::Near;
            self.language.close_popups();
        }
    }

    pub fn toggle_comment(&mut self) {
        let mut done = true;
        self.edit(|doc| done = doc.toggle_comment());
        if !done {
            self.status("Este tipo de arquivo não tem comentários.");
        }
    }

    pub fn zoom(&mut self, step: i32) {
        if let Some(id) = self.picture {
            for tab in &mut self.tabs {
                if let Tab::Picture(picture) = tab
                    && picture.id == id
                {
                    picture.step(step);
                }
            }
            return;
        }
        self.set_font(if step == 0 { settings::DEFAULT_FONT } else { self.settings.font_size + step as f32 });
    }

    fn next_tab(&mut self, forward: bool) {
        let count = self.tabs.len();
        if let Some(at) = self.tabs.iter().position(|t| Some(t.id()) == self.active_id()) {
            let next = if forward { (at + 1) % count } else { (at + count - 1) % count };
            self.activate(self.tabs[next].id());
        }
    }

    // Quadro

    pub fn frame(&mut self, ui: &mut Ui) {
        while let Ok(job) = self.inbox.try_recv() {
            job(self);
        }
        let now = Instant::now();
        let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.later).into_iter().partition(|(at, _)| *at <= now);
        self.later.extend(later);
        for (_, act) in due {
            act(self);
        }
        if let Some(next) = self.later.iter().map(|(at, _)| *at).min() {
            self.ctx.request_repaint_after(next.saturating_duration_since(now));
        }
        self.tick();
        self.language_keys(ui);
        self.shortcuts(ui);
        self.drops(ui);

        let p = theme::current();
        let full = ui.max_rect();
        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false));
        let round = if maximized { 0 } else { 10 };
        ui.painter().rect_filled(full, CornerRadius::same(round), p.ground);

        let (title, rest) = full.split_top_bottom_at_y(full.top() + TITLE_HEIGHT);
        region(ui, title, "titulo", |ui| self.title_bar(ui, maximized));
        let wide = self.panel != Side::Tree;
        let width = if self.focus_mode || (self.root.is_none() && !wide) {
            0.0
        } else if wide {
            self.settings.sidebar_width.max(WIDE_PANEL)
        } else {
            self.settings.sidebar_width
        };
        let width = width.min(full.width() * 0.5);
        if width > 0.0 {
            let side = Rect::from_min_max(rest.min, pos2(rest.left() + width, rest.bottom()));
            region(ui, side.shrink2(vec2(8.0, 0.0)), "lateral", |ui| match self.panel {
                Side::Tree => self.tree_panel(ui),
                Side::Search => self.search_view(ui),
                Side::Git => self.git_view(ui),
            });
            let grip = Rect::from_x_y_ranges(side.right() - 1.0..=side.right() + 5.0, rest.y_range());
            let response = ui.interact(grip, Id::unique("largura-lateral"), Sense::drag());
            if response.hovered() || response.dragged() {
                ui.set_cursor_icon(CursorIcon::ResizeHorizontal);
            }
            if let Some(pos) = response.interact_pointer_pos().filter(|_| response.dragged()) {
                self.settings.sidebar_width = (pos.x - rest.left()).clamp(if wide { WIDE_PANEL } else { 160.0 }, 520.0);
            }
            if response.drag_stopped() {
                self.save_settings();
            }
        }
        let sheet = Rect::from_min_max(pos2(rest.left() + width.max(8.0), rest.top()), rest.max - vec2(8.0, 8.0));
        self.sheet = sheet;
        ui.painter().rect_filled(sheet, CornerRadius::same(14), p.sheet);
        if p.dark {
            ui.painter().rect_stroke(sheet, CornerRadius::same(14), Stroke::new(1.0, Color32::from_white_alpha(13)), StrokeKind::Inside);
        }
        region(ui, sheet, "folha", |ui| self.sheet_view(ui));
        self.capsule_view(ui, sheet);

        self.find_view(ui);
        self.language_popups(ui);
        self.color_view(ui);
        self.before_view(ui);
        self.settings_view(ui);
        self.palette_view(ui);
        self.menu_view(ui);
        self.dialog_view(ui);
        self.drop_hint(ui, full);
        if !maximized {
            resize_edges(ui, full);
        }
        self.window_title(ui);
        if ui.input(|i| i.viewport().close_requested()) && !self.closing {
            ui.send_viewport_cmd(ViewportCommand::CancelClose);
            self.close_window();
        }
    }

    fn window_title(&mut self, ui: &Ui) {
        let folder = self.root.as_ref().and_then(|r| r.file_name()).map(|n| n.to_string_lossy().into_owned());
        let file = self.active_id().and_then(|id| self.tab(id)).map(Tab::name);
        let title = match (file, folder) {
            (Some(file), Some(folder)) => format!("{file} - {folder} - Aurora"),
            (Some(name), None) | (None, Some(name)) => format!("{name} - Aurora"),
            _ => "Aurora".into(),
        };
        if title != self.shown_title {
            self.shown_title = title.clone();
            ui.send_viewport_cmd(ViewportCommand::Title(title));
        }
    }

    /// Pergunta pelo que não foi salvo antes de fechar.
    pub fn close_window(&mut self) {
        let dirty: Vec<u64> = self.tabs.iter().filter(|t| t.dirty()).map(Tab::id).collect();
        let names: Vec<String> = dirty.iter().filter_map(|id| self.tab(*id)).map(Tab::name).collect();
        let quit = |app: &mut App| {
            app.closing = true;
            app.ctx.send_viewport_cmd(ViewportCommand::Close);
        };
        if dirty.is_empty() {
            return quit(self);
        }
        let body = format!("Há mudanças que ainda não foram salvas em {}.", names.join(", "));
        self.dialog = Some(
            Dialog::new("Salvar antes de fechar?", body)
                .button("Salvar", move |app, _| {
                    // Uma aba sem nome pede um lugar, e a janela só fecha depois.
                    if app.save_all() {
                        quit(app);
                    }
                })
                .button("Não salvar", move |app, _| quit(app)),
        );
    }

    pub fn shut_down(&mut self) {
        self.save_session();
        self.debug.server = None;
        self.capsule.stop_all();
        self.language.servers.stop();
        self.live = None;
        self.watcher = None;
    }

    fn title_bar(&mut self, ui: &mut Ui, maximized: bool) {
        let p = theme::current();
        let rect = ui.max_rect();
        let bar = ui.interact(rect, Id::unique("barra-titulo"), Sense::click_and_drag());
        if bar.drag_started_by(egui::PointerButton::Primary) {
            ui.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if bar.double_clicked() {
            ui.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }
        icons::logo(ui.painter(), pos2(rect.left() + 22.0, rect.center().y), 22.0);
        let name = ui.painter().text(pos2(rect.left() + 40.0, rect.center().y), Align2::LEFT_CENTER, "Aurora", theme::font(theme::SEMIBOLD, 13.5), p.ink);
        let folder = self.root.as_ref().and_then(|r| r.file_name()).map_or("Abrir pasta".to_owned(), |n| n.to_string_lossy().into_owned());
        let width = widgets::measure(ui, &folder, theme::ui(13.0)).min(220.0);
        let place = Rect::from_min_size(pos2(name.right() + 4.0, rect.center().y - 13.0), vec2(width + 28.0, 26.0));
        let response = ui.interact(place, Id::unique("pasta"), Sense::click()).on_hover_text("Trocar de pasta");
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Trocar de pasta"));
        widgets::row_background(ui, place, &response, false);
        widgets::text(ui.painter(), place.left_center() + vec2(6.0, 0.0), Align2::LEFT_CENTER, &folder, theme::ui(13.0), p.muted, 220.0);
        icons::icon(ui.painter(), Icon::ChevronDown, place.right_center() - vec2(11.0, 0.0), 11.0, p.muted);
        if response.clicked() {
            self.folder_menu(place.left_bottom() + vec2(0.0, 4.0));
        }

        let wanted = 400f32.min(rect.width() - 2.0 * (place.right() - rect.left()).max(150.0) - 20.0);
        if wanted > 140.0 {
            let search = Rect::from_center_size(rect.center(), vec2(wanted, 28.0));
            let response = ui.interact(search, Id::unique("barra-comando"), Sense::click());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Ir para arquivo ou comando"));
            ui.painter().rect_filled(search, CornerRadius::same(14), p.tint);
            if response.hovered() {
                ui.painter().rect_filled(search, CornerRadius::same(14), p.tint);
            }
            icons::icon(ui.painter(), Icon::Search, search.left_center() + vec2(17.0, 0.0), 13.0, p.muted);
            widgets::text(ui.painter(), search.left_center() + vec2(31.0, 0.0), Align2::LEFT_CENTER, "Ir para arquivo ou comando", theme::ui(12.5), p.muted, wanted - 100.0);
            let key = Rect::from_center_size(search.right_center() - vec2(28.0, 0.0), vec2(44.0, 19.0));
            ui.painter().rect_filled(key, CornerRadius::same(9), p.ground);
            widgets::text(ui.painter(), key.center(), Align2::CENTER_CENTER, "Ctrl K", theme::ui(11.0), p.ink, 60.0);
            if response.clicked() {
                self.open_palette();
            }
        }

        let buttons = Rect::from_min_max(pos2(rect.right() - 168.0, rect.top()), rect.max - vec2(6.0, 0.0));
        ui.scope_builder(UiBuilder::new().max_rect(buttons).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let size = vec2(26.0, 26.0);
            let button = |ui: &mut Ui, icon, big, tip: &str| widgets::icon_button_in(ui, icon, big, size, p.ink, p.tint, tip).clicked();
            // Os três botões seguem o desenho do Plasma: setas para minimizar e maximizar, e o X num círculo.
            ui.painter().circle_filled(buttons.right_center() - vec2(13.0, 0.0), 10.0, p.tint);
            if button(ui, Icon::Close, 10.0, "Fechar") {
                self.close_window();
            }
            if button(ui, if maximized { Icon::Restore } else { Icon::Maximize }, 12.0, if maximized { "Restaurar" } else { "Maximizar" }) {
                ui.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
            }
            if button(ui, Icon::Minimize, 12.0, "Minimizar") {
                ui.send_viewport_cmd(ViewportCommand::Minimized(true));
            }
            ui.add_space(8.0);
            if button(ui, Icon::Sliders, 15.0, "Configurações (Ctrl ,)") {
                self.toggle_settings(None);
            }
        });
    }

    fn folder_menu(&mut self, at: Pos2) {
        let mut menu = Menu::new(at);
        for folder in self.settings.recent_folders.iter().filter(|f| Some(*f) != self.root.as_ref() && f.is_dir()).take(settings::RECENT_LIMIT) {
            let name = folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let parent = short_home(folder.parent().unwrap_or(folder));
            let folder = folder.clone();
            menu = menu.add(name, &parent, move |app| app.open_folder(&folder));
        }
        menu = menu.line().add("Abrir outra pasta", "Ctrl O", |app| app.pick_folder());
        menu = menu.add_if(self.root.is_some(), "Abrir em outra janela", "", |app| app.new_window());
        menu = menu.add_if(self.root.is_some(), "Fechar a pasta", "", |app| app.close_folder());
        self.menu = Some(menu);
    }

    fn sheet_view(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        if self.tabs.is_empty() && self.git.diff.is_none() {
            return self.welcome(ui);
        }
        let (bar, body) = rect.split_top_bottom_at_y(rect.top() + 38.0);
        region(ui, bar.shrink2(vec2(10.0, 0.0)), "abas", |ui| self.tab_bar(ui));
        let body = Rect::from_min_max(body.min, body.max - vec2(0.0, if self.capsule.open { self.capsule.height + 24.0 } else { 0.0 }));
        if self.git.diff.is_some() {
            return region(ui, body, "comparacao", |ui| self.diff_view(ui));
        }
        if let Some(id) = self.picture {
            return region(ui, body, "imagem", |ui| {
                for tab in &mut self.tabs {
                    if let Tab::Picture(picture) = tab
                        && picture.id == id
                    {
                        picture.show(ui);
                    }
                }
            });
        }
        if let Some(svg) = self.svg_preview_area(body) {
            region(ui, svg, "previa", |ui| self.svg_view(ui));
            return self.editors(ui, Rect::from_min_max(body.min, pos2(svg.left() - 1.0, body.bottom())));
        }
        self.editors(ui, body);
    }

    fn editors(&mut self, ui: &mut Ui, body: Rect) {
        if !self.split {
            return region(ui, body, "editor-0", |ui| self.editor_view(ui, 0));
        }
        let x = body.left() + body.width() * self.split_at;
        let grip = Rect::from_x_y_ranges(x - 4.0..=x + 4.0, body.y_range());
        let response = ui.interact(grip, Id::unique("divisa"), Sense::click_and_drag());
        if response.hovered() || response.dragged() {
            ui.set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        if let Some(pos) = response.interact_pointer_pos().filter(|_| response.dragged()) {
            self.split_at = ((pos.x - body.left()) / body.width()).clamp(0.2, 0.8);
        }
        if response.double_clicked() {
            self.split_at = 0.5;
        }
        region(ui, Rect::from_min_max(body.min, pos2(x - 1.0, body.bottom())), "editor-0", |ui| self.editor_view(ui, 0));
        region(ui, Rect::from_min_max(pos2(x + 1.0, body.top()), body.max), "editor-1", |ui| self.editor_view(ui, 1));
        ui.painter().vline(x, body.y_range(), Stroke::new(1.0, theme::current().tint));
    }

    fn tab_bar(&mut self, ui: &mut Ui) {
        let p = theme::current();
        let rect = ui.max_rect();
        let active = self.active_id();
        let folder = self.active_path().and_then(|path| path.parent().map(|f| self.relative(f))).filter(|f| Some(Path::new(f)) != self.root.as_deref());
        let mut left = rect.right();
        ui.scope_builder(UiBuilder::new().max_rect(rect).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if let Some(folder) = folder.filter(|f| !f.is_empty()) {
                let width = widgets::measure(ui, &folder, theme::ui(12.5)).min(rect.width() * 0.25);
                let (place, _) = ui.allocate_exact_size(vec2(width + 8.0, 26.0), Sense::hover());
                widgets::text(ui.painter(), place.right_center(), Align2::RIGHT_CENTER, &folder, theme::ui(12.5), p.muted, width);
            }
            if self.active().is_some() && self.git.diff.is_none() {
                let tip = if self.split { "Fechar o lado direito (Ctrl \\)" } else { "Dois arquivos lado a lado (Ctrl \\)" };
                if icon_button(ui, Icon::Split, 14.0, tip).clicked() {
                    self.toggle_split();
                }
                if self.is_web_page() && icon_button(ui, Icon::Globe, 15.0, "Abrir no navegador").clicked() {
                    self.open_in_browser();
                }
                if self.active_is_svg() && widgets::link(ui, "Prévia", if self.settings.svg_preview { p.accent } else { p.muted }).clicked() {
                    self.toggle_svg_preview();
                }
            }
            if let Some(Tab::Picture(picture)) = self.picture.and_then(|id| self.tabs.iter_mut().find(|t| t.id() == id)) {
                picture.controls(ui);
            }
            left = ui.min_rect().left();
        });
        let area = Rect::from_min_max(rect.min, pos2(left - 8.0, rect.bottom()));
        let (mut open, mut close, mut menu) = (None, None, None);
        region(ui, area, "fileira", |ui| {
            egui::ScrollArea::horizontal().scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for tab in &self.tabs {
                        let current = Some(tab.id()) == active;
                        let other = self.split && self.panes.iter().any(|pane| pane.doc == Some(tab.id()));
                        let font = if current { theme::font(theme::SEMIBOLD, 13.0) } else { theme::ui(13.0) };
                        let name = tab.name();
                        let width = widgets::measure(ui, &name, font.clone()).min(240.0);
                        let (place, response) = ui.allocate_exact_size(vec2(width + 62.0, 28.0), Sense::click());
                        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, current, &name));
                        widgets::row_background(ui, place, &response, false);
                        icons::file(ui.painter(), &name, place.left_center() + vec2(16.0, 0.0), 16.0);
                        let ink = if current || other { p.ink } else { p.muted };
                        widgets::text(ui.painter(), place.left_center() + vec2(30.0, 0.0), Align2::LEFT_CENTER, &name, font, ink, width + 2.0);
                        let x = Rect::from_center_size(place.right_center() - vec2(15.0, 0.0), vec2(20.0, 20.0));
                        let closer = ui.interact(x, response.id.with("x"), Sense::click());
                        closer.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Fechar {name}")));
                        if closer.hovered() {
                            ui.painter().rect_filled(x, CornerRadius::same(6), p.tint);
                        }
                        if tab.dirty() && !closer.hovered() {
                            ui.painter().circle_filled(x.center(), 4.0, p.accent);
                        } else {
                            icons::icon(ui.painter(), Icon::Close, x.center(), 11.0, ink);
                        }
                        if closer.clicked() || response.middle_clicked() {
                            close = Some(tab.id());
                        } else if response.clicked() {
                            open = Some(tab.id());
                        } else if response.secondary_clicked() {
                            menu = Some((tab.id(), response.interact_pointer_pos().unwrap_or(place.left_bottom())));
                        }
                        if self.tab_scroll == Some(tab.id()) {
                            response.scroll_to_me(None);
                        }
                    }
                    self.tab_scroll = None;
                });
            });
        });
        if let Some(id) = open {
            self.activate(id);
        }
        if let Some(id) = close {
            self.close_tab(id);
        }
        if let Some((id, at)) = menu {
            self.tab_menu(id, at);
        }
    }

    fn tab_menu(&mut self, id: u64, at: Pos2) {
        let path = self.tab(id).and_then(|t| t.path().map(Path::to_owned));
        let mut menu = Menu::new(at)
            .add("Fechar", "Ctrl W", move |app| app.close_tab(id))
            .add_if(self.tabs.len() > 1, "Fechar as outras", "", move |app| {
                let others: Vec<u64> = app.tabs.iter().map(Tab::id).filter(|t| *t != id).collect();
                others.into_iter().for_each(|t| app.close_tab(t));
            })
            .add("Fechar todas", "", |app| {
                let all: Vec<u64> = app.tabs.iter().map(Tab::id).collect();
                all.into_iter().for_each(|t| app.close_tab(t));
            });
        if let Some(path) = path {
            let (a, b, c) = (path.clone(), path.clone(), path);
            menu = menu
                .line()
                .add("Abrir ao lado", "", move |app| app.open_beside(&a))
                .add("Copiar o caminho", "", move |app| app.ctx.copy_text(b.to_string_lossy().into_owned()))
                .add("Mostrar na pasta", "", move |app| app.show_in_folder(&c));
        }
        self.menu = Some(menu);
    }

    fn welcome(&mut self, ui: &mut Ui) {
        let p = theme::current();
        let rect = ui.max_rect();
        let recent: Vec<PathBuf> = self.settings.recent_folders.iter().filter(|f| Some(*f) != self.root.as_ref() && f.is_dir()).take(5).cloned().collect();
        let empty = self.root.is_none();
        let height = if empty { 230.0 + recent.len() as f32 * 34.0 } else { 150.0 };
        let middle = Rect::from_center_size(rect.center() - vec2(0.0, 30.0), vec2(380f32.min(rect.width() - 20.0), height));
        region(ui, middle, "inicio", |ui| {
            ui.vertical_centered(|ui| {
                let (logo, _) = ui.allocate_exact_size(vec2(72.0, 72.0), Sense::hover());
                icons::logo(ui.painter(), logo.center(), 72.0);
                ui.add_space(8.0);
                ui.label(egui::RichText::new(if empty { "Aurora" } else { "Nenhum arquivo aberto" }).font(theme::font(theme::SEMIBOLD, 18.0)));
                let hint = if empty { "Use Ctrl O ou arraste uma pasta para cá. Ctrl K mostra os comandos." } else { "Clique na lista ao lado, use Ctrl K ou arraste um arquivo para cá." };
                ui.label(egui::RichText::new(hint).color(p.muted).size(12.5));
                if !empty {
                    return;
                }
                ui.add_space(10.0);
                if widgets::primary(ui, "Abrir pasta", true, None).clicked() {
                    self.pick_folder();
                }
                if !recent.is_empty() {
                    ui.add_space(12.0);
                    ui.label(egui::RichText::new("Recentes").color(p.faint).size(12.0));
                }
                for folder in recent {
                    let name = folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    let (row, response) = widgets::row(ui, 30.0, false, &name);
                    icons::folder(ui.painter(), &name, false, row.left_center() + vec2(16.0, 0.0), 16.0);
                    let used = widgets::text(ui.painter(), row.left_center() + vec2(32.0, 0.0), Align2::LEFT_CENTER, &name, theme::ui(13.0), p.ink, 200.0);
                    let parent = short_home(folder.parent().unwrap_or(&folder));
                    widgets::text(ui.painter(), row.right_center() - vec2(10.0, 0.0), Align2::RIGHT_CENTER, &parent, theme::ui(11.5), p.faint, row.width() - used - 56.0);
                    if response.clicked() {
                        self.open_folder(&folder);
                    }
                }
            });
        });
    }

    // Por cima de tudo

    fn menu_view(&mut self, ui: &mut Ui) {
        let Some(menu) = &mut self.menu else { return };
        let mut chosen = None;
        let area = egui::Area::new(Id::unique("menu")).order(egui::Order::Foreground).fixed_pos(menu.at).constrain_to(ui.max_rect().shrink(6.0));
        let response = area.show(ui.ctx(), |ui| {
            widgets::pop_frame().inner_margin(egui::Margin::same(6)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                let widest = |f: fn(&Item) -> &str, font: egui::FontId| menu.items.iter().map(|i| widgets::measure(ui, f(i), font.clone())).fold(0.0, f32::max);
                let width = (widest(|i| &i.label, theme::ui(13.0)) + widest(|i| &i.hint, theme::ui(11.5)) + 50.0).clamp(190.0, 460.0);
                ui.set_width(width);
                egui::ScrollArea::vertical().max_height(ui.ctx().content_rect().height() - 40.0).show(ui, |ui| {
                    for (i, item) in menu.items.iter().enumerate() {
                        if item.act.is_none() {
                            let (line, _) = ui.allocate_exact_size(vec2(width, 7.0), Sense::hover());
                            ui.painter().hline(line.x_range().shrink(8.0), line.center().y, Stroke::new(1.0, theme::current().tint));
                        } else if widgets::menu_item_wide(ui, &item.label, &item.hint, width) {
                            chosen = Some(i);
                        }
                    }
                });
            });
        });
        let outside = menu.opened && ui.input(|i| i.pointer.any_pressed()) && !response.response.contains_pointer();
        menu.opened = true;
        if let Some(i) = chosen {
            let mut menu = self.menu.take().unwrap();
            if let Some(act) = menu.items.swap_remove(i).act {
                act(self);
            }
        } else if outside || ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.menu = None;
        }
    }

    fn dialog_view(&mut self, ui: &mut Ui) {
        let Some(dialog) = &mut self.dialog else { return };
        let p = theme::current();
        veil(ui, "veu-pergunta");
        let (enter, escape) = ui.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::Enter), i.consume_key(Modifiers::NONE, Key::Escape)));
        let error = dialog.input.as_ref().and_then(|(value, check)| check(value));
        let mut chosen = (enter && error.is_none() && !dialog.buttons.is_empty()).then_some(0);
        let mut cancel = escape;
        let area = egui::Area::new(Id::unique("pergunta")).order(egui::Order::Tooltip).anchor(Align2::CENTER_CENTER, vec2(0.0, -30.0));
        area.show(ui.ctx(), |ui| {
            widgets::pop_frame().inner_margin(egui::Margin::same(20)).show(ui, |ui| {
                ui.set_width(420.0);
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.label(egui::RichText::new(&dialog.title).font(theme::font(theme::SEMIBOLD, 15.0)));
                if !dialog.body.is_empty() {
                    ui.add(egui::Label::new(egui::RichText::new(&dialog.body).color(p.muted).size(13.0)).wrap().selectable(true));
                }
                if let Some((value, _)) = &mut dialog.input {
                    let response = widgets::field_frame().show(ui, |ui| ui.add(widgets::field(value, ""))).inner;
                    if !dialog.shown {
                        response.request_focus();
                        let id = response.id;
                        let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                        // No nome de um arquivo, a extensão fica de fora da seleção.
                        let end = value.rfind('.').filter(|i| *i > 0).unwrap_or(value.len());
                        let end = value[..end].chars().count();
                        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(end))));
                        state.store(ui.ctx(), id);
                    }
                    if let Some(error) = error.as_ref().filter(|_| !value.is_empty()) {
                        ui.label(egui::RichText::new(error).color(p.error).size(12.0));
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    for (i, (label, _)) in dialog.buttons.iter().enumerate() {
                        let clicked = if i == 0 { widgets::primary(ui, label, error.is_none(), None).clicked() } else { widgets::secondary(ui, label).clicked() };
                        if clicked {
                            chosen = Some(i);
                        }
                    }
                    cancel |= widgets::link(ui, if dialog.buttons.is_empty() { "Fechar" } else { "Cancelar" }, p.muted).clicked();
                });
            });
        });
        dialog.shown = true;
        if let Some(i) = chosen {
            let mut dialog = self.dialog.take().unwrap();
            let value = dialog.input.map(|(value, _)| value).unwrap_or_default();
            dialog.buttons.swap_remove(i).1(self, value);
        } else if cancel {
            self.dialog = None;
            self.focus_editor();
        }
    }

    fn drops(&mut self, ui: &Ui) {
        let paths: Vec<PathBuf> = ui.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_owned()).filter(|p| p.is_absolute()).collect());
        if !paths.is_empty() {
            self.open_paths(&paths);
        }
    }

    fn drop_hint(&self, ui: &Ui, full: Rect) {
        if ui.input(|i| i.raw.hovered_files.is_empty()) {
            return;
        }
        let p = theme::current();
        let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::unique("solte")));
        painter.rect_filled(full, 0.0, p.veil);
        painter.text(full.center(), Align2::CENTER_CENTER, "Solte para abrir", theme::font(theme::SEMIBOLD, 20.0), Color32::WHITE);
    }

    pub fn is_blocked(&self) -> bool {
        self.modal() || self.menu.is_some()
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.frame(ui);
    }
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }
    fn on_exit(&mut self) {
        self.shut_down();
    }
}

/// Tira a tecla do quadro se os modificadores forem exatamente estes: Ctrl F não pode valer por Ctrl Shift F.
pub fn take_key(ctx: &Context, modifiers: Modifiers, key: Key) -> bool {
    let wanted = (modifiers.ctrl, modifiers.shift, modifiers.alt);
    ctx.input_mut(|i| {
        let found = i.events.iter().position(|e| {
            matches!(e, egui::Event::Key { key: k, pressed: true, modifiers: m, .. } if *k == key && (m.ctrl, m.shift, m.alt) == wanted)
        });
        found.map(|at| i.events.remove(at)).is_some()
    })
}

pub fn editor_id(side: usize) -> Id {
    Id::unique(("editor", side))
}

/// Uma área da janela com limites próprios.
pub fn region<R>(ui: &mut Ui, rect: Rect, id: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope_builder(UiBuilder::new().id_salt(id).max_rect(rect), |ui| {
        ui.shrink_clip_rect(rect);
        add(ui)
    })
    .inner
}

/// Escurece a janela e segura os cliques. Devolve se clicaram nele.
pub fn veil(ui: &Ui, id: &str) -> bool {
    let rect = ui.ctx().content_rect();
    let order = if id == "veu-pergunta" { egui::Order::Foreground } else { egui::Order::Middle };
    egui::Area::new(Id::unique(id))
        .order(order)
        .fixed_pos(rect.min)
        .show(ui.ctx(), |ui| {
            let response = ui.allocate_rect(rect, Sense::click());
            ui.painter().rect_filled(rect, 10.0, theme::current().veil);
            response.clicked()
        })
        .inner
}

pub fn short_home(path: &Path) -> String {
    match std::env::home_dir().and_then(|home| path.strip_prefix(home).ok().map(Path::to_owned)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// A janela não tem a moldura do sistema: as bordas de arrastar são nossas.
fn resize_edges(ui: &Ui, full: Rect) {
    const EDGE: f32 = 5.0;
    let Some(pos) = ui.input(|i| i.pointer.latest_pos()).filter(|pos| full.contains(*pos)) else { return };
    let (left, right) = (pos.x < full.left() + EDGE, pos.x > full.right() - EDGE);
    let (top, bottom) = (pos.y < full.top() + EDGE, pos.y > full.bottom() - EDGE);
    let (direction, icon) = match (left, right, top, bottom) {
        (true, _, true, _) => (ResizeDirection::NorthWest, CursorIcon::ResizeNwSe),
        (_, true, true, _) => (ResizeDirection::NorthEast, CursorIcon::ResizeNeSw),
        (true, _, _, true) => (ResizeDirection::SouthWest, CursorIcon::ResizeNeSw),
        (_, true, _, true) => (ResizeDirection::SouthEast, CursorIcon::ResizeNwSe),
        (true, ..) => (ResizeDirection::West, CursorIcon::ResizeHorizontal),
        (_, true, ..) => (ResizeDirection::East, CursorIcon::ResizeHorizontal),
        (_, _, true, _) => (ResizeDirection::North, CursorIcon::ResizeVertical),
        (_, _, _, true) => (ResizeDirection::South, CursorIcon::ResizeVertical),
        _ => return,
    };
    ui.set_cursor_icon(icon);
    if ui.input(|i| i.pointer.primary_pressed()) {
        ui.send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}
