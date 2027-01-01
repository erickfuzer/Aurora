//! A barra que flutua embaixo: Executar, o terminal, os problemas e as variáveis.

use super::app::{App, Dialog, Side, region};
use super::icons::{self, Icon};
use super::terminal::{self, Link, Notice, Terminal};
use super::{theme, widgets};
use crate::core::{process, run};
use crate::editor::view::severity_color;
use crate::link::dbgp::Step;
use crate::link::live;
use crate::link::lsp_models::Severity;
use eframe::egui::{self, Align2, Context, CornerRadius, CursorIcon, Id, Rect, Sense, Ui, pos2, vec2};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const BAR: f32 = 40.0;
const GRACE: Duration = Duration::from_millis(1500);
const STATUS: f32 = 6.0;

#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub enum View {
    Task,
    #[default]
    Shell,
    Problems,
    Variables,
}

type Exit = Box<dyn FnOnce(&mut App, i32)>;

pub struct Task {
    pub terminal: Terminal,
    pub command: String,
    /// O arquivo aberto ao executar: dá a página do site quando a aba atual não é PHP.
    started_at: Option<PathBuf>,
    exit: Option<Exit>,
}

pub struct Capsule {
    pub open: bool,
    pub height: f32,
    pub view: View,
    pub task: Option<Task>,
    pub shell: Option<Terminal>,
    serial: u64,
    task_serial: u64,
    shell_serial: u64,
}

impl Default for Capsule {
    fn default() -> Self {
        Self { open: false, height: 340.0, view: View::Shell, task: None, shell: None, serial: 0, task_serial: 0, shell_serial: 0 }
    }
}

impl Capsule {
    pub fn is_running(&self) -> bool {
        self.task.as_ref().is_some_and(|t| t.terminal.is_running())
    }
    fn visible(&mut self) -> Option<&mut Terminal> {
        match self.view {
            View::Task => self.task.as_mut().map(|t| &mut t.terminal),
            View::Shell => self.shell.as_mut(),
            _ => None,
        }
    }
    pub fn has_focus(&self, _ctx: &Context) -> bool {
        self.open
            && match self.view {
                View::Task => self.task.as_ref().is_some_and(|t| t.terminal.focused),
                View::Shell => self.shell.as_ref().is_some_and(|t| t.focused),
                _ => false,
            }
    }
    pub fn stop_all(&mut self) {
        self.task = None;
        self.shell = None;
        self.open = false;
    }
}

impl App {
    pub fn working_folder(&self) -> PathBuf {
        self.root.clone().or_else(std::env::home_dir).unwrap_or_else(|| "/".into())
    }

    fn start_terminal(&mut self, command: Option<&str>, folder: &Path, env: &[(String, String)], task: bool) -> Option<Terminal> {
        self.capsule.serial += 1;
        let serial = self.capsule.serial;
        let mail = self.mail.clone();
        let ctx = self.ctx.clone();
        let sink: terminal::Sink = Arc::new(move |notice| match notice {
            Notice::Changed => ctx.request_repaint(),
            Notice::Copy(text) => ctx.copy_text(text),
            Notice::Exited(code) => mail.send(move |app| app.terminal_exited(serial, code)),
        });
        let lines = ((self.capsule.height - BAR * 2.0) / 18.0) as usize;
        match Terminal::start(command, folder, env, 120, lines, sink) {
            Ok(mut terminal) => {
                terminal.focus = true;
                if task { self.capsule.task_serial = serial } else { self.capsule.shell_serial = serial }
                Some(terminal)
            }
            Err(_) => {
                self.status("Não foi possível iniciar este comando.");
                None
            }
        }
    }

    fn terminal_exited(&mut self, serial: u64, code: i32) {
        if serial == self.capsule.shell_serial {
            self.capsule.shell = None;
            if self.capsule.view == View::Shell {
                self.capsule.open = false;
                self.focus_editor();
            }
            return;
        }
        if serial != self.capsule.task_serial {
            return;
        }
        let Some(task) = &mut self.capsule.task else { return };
        task.terminal.print(&format!("\r\n\x1b[2mProcesso encerrado com código {code}.\x1b[0m\r\n"));
        let exit = task.exit.take();
        self.end_task_debug();
        self.status(if code == 0 { "Concluído".to_owned() } else { format!("Terminou com erro (código {code})") });
        if let Some(act) = exit {
            act(self, code);
        }
    }

    pub fn toggle_terminal(&mut self) {
        if self.capsule.open {
            self.capsule.open = false;
            self.focus_editor();
        } else {
            let view = if self.capsule.view == View::Task && self.capsule.task.is_none() { View::Shell } else { self.capsule.view };
            self.show_capsule(view);
        }
    }

    pub fn show_capsule(&mut self, view: View) {
        self.capsule.open = true;
        self.capsule.view = view;
        if view == View::Shell && self.capsule.shell.is_none() {
            let folder = self.working_folder();
            self.capsule.shell = self.start_terminal(None, &folder, &[], false);
        }
        if let Some(terminal) = self.capsule.visible() {
            terminal.focus = true;
        }
    }

    pub fn open_shell_at(&mut self, folder: &Path) {
        self.capsule.shell = self.start_terminal(None, folder, &[], false);
        self.show_capsule(View::Shell);
    }

    // Executar

    pub fn run_or_stop(&mut self) {
        if self.capsule.is_running() { self.stop_task() } else { self.run_project() }
    }

    pub fn run_command(&self) -> Option<String> {
        let root = self.root.as_ref()?;
        let saved = self.settings.run_commands.get(root).cloned();
        saved.or_else(|| run::detect(root, self.active_path().as_deref()))
    }

    pub fn run_project(&mut self) {
        if self.root.is_none() {
            return self.status("Abra uma pasta para executar.");
        }
        let Some(command) = self.run_command() else { return self.ask_run_command(true) };
        if run::needs_php(&command) && process::which("php").is_none() {
            return self.offer_php();
        }
        // O programa roda com o que está na tela, e não com a versão antiga do disco.
        let dirty: Vec<u64> = self.docs().filter(|d| d.path.is_some() && d.buffer.is_dirty()).map(|d| d.id).collect();
        for id in dirty {
            self.save_then(id, |_| {});
            if self.dialog.is_some() || self.doc(id).is_some_and(|d| d.buffer.is_dirty()) {
                return;
            }
        }
        if run::needs_php(&command) && !self.all_breakpoints().is_empty() {
            return self.run_debugging(command);
        }
        self.start_task(&command, None, &[], None);
    }

    pub fn ask_run_command(&mut self, run_after: bool) {
        let Some(root) = self.root.clone() else { return self.status("Abra uma pasta para executar.") };
        let current = self.run_command().unwrap_or_default();
        let body = "O comando roda na pasta do projeto, como npm run dev ou php -S localhost:8000. Deixe vazio para a Aurora escolher sozinha.";
        self.dialog = Some(Dialog::new("Comando de execução", body).input(current, |_| None).button(if run_after { "Executar" } else { "Salvar" }, move |app, value| {
            let value = value.trim().to_owned();
            if value.is_empty() {
                app.settings.run_commands.remove(&root);
            } else {
                app.settings.run_commands.insert(root, value);
            }
            app.save_settings();
            if run_after && app.run_command().is_some() {
                app.run_project();
            }
        }));
    }

    /// Mostra o comando e só o roda com um sim.
    pub fn offer_install(&mut self, title: &str, reason: &str, command: String, then: impl FnOnce(&mut App, i32) + 'static) {
        let body = format!("{reason} O comando vai rodar no terminal:\n\n{command}");
        self.dialog = Some(Dialog::new(title, body).button("Instalar", move |app, _| app.start_task(&command, None, &[], Some(Box::new(then)))));
    }

    fn offer_php(&mut self) {
        if process::which("pacman").is_none() {
            return self.status("Este projeto precisa do PHP. Instale o pacote php da sua distribuição.");
        }
        let reason = "Este projeto precisa do PHP, que não está neste computador.";
        self.offer_install("Instalar o PHP?", reason, "sudo pacman -S --needed php".into(), |app, code| {
            if code == 0 {
                app.status(if process::which("php").is_some() { "PHP instalado. Clique em Executar." } else { "Instalado, mas a Aurora não encontrou o PHP. Reabra a Aurora." });
            }
        });
    }

    /// `command` é o que aparece e define o site. `real` é o que roda de fato, com o preparo da depuração.
    pub fn start_task(&mut self, command: &str, real: Option<&str>, env: &[(String, String)], exit: Option<Exit>) {
        self.end_task_debug();
        self.launch(command, real, env, exit);
    }

    /// Como `start_task`, mas sem desligar uma depuração que acabou de ser preparada.
    pub fn launch(&mut self, command: &str, real: Option<&str>, env: &[(String, String)], exit: Option<Exit>) {
        self.capsule.task = None;
        let folder = self.working_folder();
        let Some(terminal) = self.start_terminal(Some(real.unwrap_or(command)), &folder, env, true) else { return };
        self.capsule.task = Some(Task { terminal, command: command.into(), started_at: self.active_path(), exit });
        self.show_capsule(View::Task);
        if let (Some(live), Some(site)) = (&self.live, run::site_url(command)) {
            live.set_source(live::Source::Server(site));
        }
    }

    pub fn stop_task(&mut self) {
        // Uma página parada na depuração seguraria o PHP, e o Ctrl C não chegaria nele.
        self.end_task_debug();
        let serial = self.capsule.task_serial;
        let Some(task) = self.capsule.task.as_ref().filter(|t| t.terminal.is_running()) else { return };
        task.terminal.write("\x03");
        for (wait, hard) in [(GRACE, false), (GRACE * 2, true)] {
            self.after(wait, move |app| {
                if app.capsule.task_serial == serial
                    && let Some(task) = app.capsule.task.as_ref().filter(|t| t.terminal.is_running())
                {
                    task.terminal.kill(hard);
                }
            });
        }
    }

    /// O comando em execução e o endereço do site dele.
    pub fn running_site(&self) -> Option<(String, String)> {
        let task = self.capsule.task.as_ref().filter(|t| t.terminal.is_running())?;
        Some((task.command.clone(), run::site_url(&task.command)?))
    }

    pub fn open_site(&mut self) {
        let Some((command, site)) = self.running_site() else { return };
        let file = self.active_path().filter(|p| run::is_php(p)).or_else(|| self.capsule.task.as_ref()?.started_at.clone());
        let path = run::site_page_path(&command, &self.working_folder(), file.as_deref());
        self.open_page(live::Source::Server(site), &path);
    }

    // Desenho

    pub fn capsule_view(&mut self, ui: &mut Ui, sheet: Rect) {
        let p = theme::current();
        let open = self.capsule.open;
        let t = ui.animate_bool_with_time(Id::unique("capsula-aberta"), open, 0.14);
        let tallest = (sheet.height() - 70.0).max(160.0);
        let size = vec2(
            egui::lerp(600f32.min(sheet.width() - 24.0)..=sheet.width() - 24.0, t),
            egui::lerp(BAR..=self.capsule.height.min(tallest), t),
        );
        let rect = Rect::from_min_size(pos2(sheet.center().x - size.x / 2.0, sheet.bottom() - 12.0 - size.y), size);
        // Cobre o editor: sem isto, o clique passaria para o texto atrás.
        ui.interact(rect, Id::unique("capsula"), Sense::click_and_drag());
        ui.painter().add(p.shadow.as_shape(rect, CornerRadius::same(20)));
        ui.painter().rect_filled(rect, CornerRadius::same(20), if t > 0.0 { p.capsule_solid } else { p.capsule });
        let bar = Rect::from_min_max(pos2(rect.left(), rect.bottom() - BAR), rect.max);
        if open && t > 0.95 {
            let top = Rect::from_min_size(rect.min, vec2(rect.width(), BAR));
            let grip = Rect::from_min_size(rect.min + vec2(20.0, -3.0), vec2(rect.width() - 40.0, 8.0));
            let response = ui.interact(grip, Id::unique("altura-capsula"), Sense::drag());
            if response.hovered() || response.dragged() {
                ui.set_cursor_icon(CursorIcon::ResizeVertical);
            }
            if let Some(pos) = response.interact_pointer_pos().filter(|_| response.dragged()) {
                self.capsule.height = (rect.bottom() - pos.y).clamp(160.0, tallest);
            }
            region(ui, top.shrink2(vec2(12.0, 7.0)), "capsula-abas", |ui| self.capsule_tabs(ui));
            let content = Rect::from_min_max(pos2(rect.left() + 12.0, top.bottom()), pos2(rect.right() - 12.0, bar.top() - 2.0));
            region(ui, content, "capsula-conteudo", |ui| self.capsule_content(ui));
        }
        region(ui, bar, "capsula-barra", |ui| self.capsule_bar(ui));
    }

    fn capsule_tabs(&mut self, ui: &mut Ui) {
        let p = theme::current();
        let count = self.language.problems.values().map(Vec::len).sum::<usize>();
        let problems = if count > 0 { format!("Problemas {count}") } else { "Problemas".into() };
        let mut chosen = None;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            for (view, label, shown) in [
                (View::Task, "Execução", self.capsule.task.is_some()),
                (View::Shell, "Terminal", true),
                (View::Problems, problems.as_str(), true),
                (View::Variables, "Variáveis", self.debug.server.is_some()),
            ] {
                if shown && widgets::tab(ui, label, self.capsule.view == view, p.capsule_ink, p.capsule_muted, p.capsule_mark).clicked() {
                    chosen = Some(view);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let info = match self.capsule.view {
                    View::Variables => self.debug.info.clone(),
                    View::Task => self.capsule.task.as_ref().map(|t| t.command.clone()).unwrap_or_default(),
                    _ => String::new(),
                };
                let width = ui.available_width() - 20.0;
                let used = widgets::measure(ui, &info, theme::mono(12.0)).min(width);
                let (place, _) = ui.allocate_exact_size(vec2(used.max(1.0), 20.0), Sense::hover());
                widgets::text(ui.painter(), place.right_center(), Align2::RIGHT_CENTER, &info, theme::mono(12.0), p.capsule_muted, width);
            });
        });
        if let Some(view) = chosen {
            self.show_capsule(view);
        }
    }

    fn capsule_content(&mut self, ui: &mut Ui) {
        let root = self.root.clone();
        let link = match self.capsule.view {
            View::Problems => return self.problems_view(ui),
            View::Variables => return self.variables_view(ui),
            _ => self.capsule.visible().and_then(|terminal| terminal::show(ui, terminal, root.as_deref())),
        };
        match link {
            Some(Link::File(path, line, column)) => {
                self.go_to(&path, line, column);
            }
            Some(Link::Url(url)) => self.open_url(&url),
            None => {}
        }
    }

    fn problems_view(&mut self, ui: &mut Ui) {
        let p = theme::current();
        let mut open = None;
        let all: Vec<(&PathBuf, &crate::link::lsp_models::Diagnostic)> = self.language.problems.iter().flat_map(|(path, list)| list.iter().map(move |d| (path, d))).collect();
        if all.is_empty() {
            ui.centered_and_justified(|ui| {
                let text = if self.docs().next().is_none() { "Os problemas dos arquivos abertos aparecem aqui." } else { "Nenhum problema nos arquivos abertos." };
                ui.label(egui::RichText::new(text).color(p.capsule_muted));
            });
            return;
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, 24.0, all.len(), |ui, range| {
            for (path, problem) in &all[range] {
                let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
                let response = response.on_hover_text(&problem.message);
                if response.hovered() {
                    ui.painter().rect_filled(row, CornerRadius::same(7), p.capsule_mark);
                }
                let color = match problem.severity {
                    Severity::Error => p.terminal_error,
                    Severity::Warning => p.terminal_warning,
                    other => theme::readable(severity_color(other), p.capsule_solid),
                };
                ui.painter().circle_filled(row.left_center() + vec2(10.0, 0.0), 3.5, color);
                let place = format!("{}:{}", self.relative(path), problem.span.start.line + 1);
                let used = widgets::text(ui.painter(), row.right_center() - vec2(8.0, 0.0), Align2::RIGHT_CENTER, &place, theme::mono(11.5), p.capsule_muted, row.width() * 0.4);
                let first = problem.message.lines().next().unwrap_or_default();
                widgets::text(ui.painter(), row.left_center() + vec2(22.0, 0.0), Align2::LEFT_CENTER, first, theme::ui(12.5), p.capsule_ink, row.width() - used - 46.0);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, first));
                if response.clicked() {
                    open = Some(((*path).clone(), problem.span.start.line + 1, problem.span.start.character + 1));
                }
            }
        });
        if let Some((path, line, column)) = open {
            self.go_to(&path, line, column);
        }
    }

    fn capsule_bar(&mut self, ui: &mut Ui) {
        let p = theme::current();
        let rect = ui.max_rect();
        let running = self.capsule.is_running();
        let label = if running { "Parar" } else { "Executar" };
        let pill = Rect::from_min_size(rect.min + vec2(4.0, 4.0), vec2(96.0, 32.0));
        let response = ui.interact(pill, Id::unique("executar"), Sense::click()).on_hover_text("F5");
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
        ui.painter().rect_filled(pill, CornerRadius::same(16), if response.hovered() { p.run.gamma_multiply(0.9) } else { p.run });
        let font = theme::font(theme::SEMIBOLD, 13.0);
        let width = widgets::measure(ui, label, font.clone()) + 15.0;
        let left = pill.center().x - width / 2.0;
        icons::icon(ui.painter(), if running { Icon::Stop } else { Icon::Play }, pos2(left + 4.0, pill.center().y), 10.0, p.run_ink);
        widgets::text(ui.painter(), pos2(left + 15.0, pill.center().y), Align2::LEFT_CENTER, label, font, p.run_ink, 90.0);
        if response.clicked() {
            self.run_or_stop();
        }

        let rest = Rect::from_min_max(pos2(pill.right() + 10.0, rect.top()), rect.max - vec2(6.0, 0.0));
        let mut left = rest.right();
        ui.scope_builder(egui::UiBuilder::new().max_rect(rest).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 1.0;
            let size = vec2(32.0, 32.0);
            let button = |ui: &mut Ui, icon, big, tip: &str| widgets::icon_button_in(ui, icon, big, size, p.capsule_ink, p.capsule_mark, tip).clicked();
            if button(ui, Icon::Contrast, 13.0, "Trocar o tema") {
                self.toggle_theme();
            }
            if button(ui, Icon::Focus, 13.0, "Modo foco (Ctrl .)") {
                self.toggle_focus_mode();
            }
            if button(ui, Icon::Terminal, 13.0, "Terminal (Ctrl J)") {
                self.toggle_terminal();
            }
            if let Some(doc) = self.active() {
                let caret = doc.buffer.caret;
                let line = doc.buffer.line_of(caret);
                let column = doc.buffer.text()[doc.buffer.line_range(line).start..caret].chars().count();
                let place = format!("Ln {}, Col {}", line + 1, column + 1);
                let selected = doc.buffer.selected().chars().count();
                let place = if selected > 0 { format!("{selected} letras, {place}") } else { place };
                let tip = format!("{}, {}. Clique para ir a uma linha (Ctrl G)", doc.encoding.label(), if doc.crlf { "CRLF" } else { "LF" });
                let width = widgets::measure(ui, &place, theme::mono(12.0));
                let (spot, response) = ui.allocate_exact_size(vec2(width + 10.0, 28.0), Sense::click());
                if response.hovered() {
                    ui.painter().rect_filled(spot, CornerRadius::same(7), p.capsule_mark);
                }
                widgets::text(ui.painter(), spot.center(), Align2::CENTER_CENTER, &place, theme::mono(12.0), p.capsule_muted, width + 2.0);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Ir para a linha"));
                if response.on_hover_text(tip).clicked() {
                    self.open_go_to_line();
                }
            }
            left = ui.min_rect().left();
        });

        let middle = Rect::from_min_max(rest.min, pos2(left - 6.0, rest.bottom()));
        ui.scope_builder(egui::UiBuilder::new().max_rect(middle).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
            ui.shrink_clip_rect(middle);
            ui.spacing_mut().item_spacing.x = 4.0;
            if self.debug.paused() {
                let deep = self.debug.pause.as_ref().is_some_and(|p| p.frames.len() > 1);
                for (icon, label, key, step, shown) in [
                    (Icon::Play, "Continuar", "F5", Step::Continue, true),
                    (Icon::StepOver, "Próxima linha", "F10", Step::Over, true),
                    (Icon::StepInto, "Entrar", "F11", Step::Into, true),
                    (Icon::StepOut, "Sair", "Shift F11", Step::Out, deep),
                ] {
                    if shown && icon_link(ui, icon, label).on_hover_text(key).clicked() {
                        self.debug_step(step);
                    }
                }
                return;
            }
            let fresh = self.status.as_ref().filter(|(_, at)| at.elapsed().as_secs_f32() < STATUS).map(|(text, _)| text.clone());
            if let Some(text) = fresh {
                let (spot, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
                widgets::text(ui.painter(), spot.left_center() + vec2(4.0, 0.0), Align2::LEFT_CENTER, &text, theme::ui(12.5), p.capsule_ink, spot.width() - 6.0);
                response.on_hover_text(text);
                return;
            }
            if let Some(version) = self.updates.pending(&self.settings)
                && icon_link(ui, Icon::Download, &format!("Atualizar para a {version}")).clicked()
            {
                self.install_update();
            }
            if let Some((_, site)) = self.running_site()
                && icon_link(ui, Icon::Globe, "Abrir site").on_hover_text(site).clicked()
            {
                self.open_site();
            }
            if self.debug.listening && icon_link(ui, Icon::Pause, "Ouvindo o servidor").clicked() {
                self.show_capsule(View::Variables);
            }
            let branch = self.git.snapshot.as_ref().map(|s| s.branch_label());
            if let Some(branch) = branch
                && icon_link(ui, Icon::Git, &branch).on_hover_text("Trocar de branch").clicked()
            {
                self.open_branches();
            }
            let count = self.language.count(Severity::Error);
            if count > 0 && !self.capsule.open {
                let label = if count == 1 { "1 erro".to_owned() } else { format!("{count} erros") };
                if widgets::link_on(ui, &label, p.terminal_error, p.capsule_mark).clicked() {
                    self.show_capsule(View::Problems);
                }
            }
            if let Some(server) = self.language.offer.filter(|_| !self.capsule.open)
                && icon_link(ui, Icon::Download, &format!("Sugestões de {}", server.name)).on_hover_text("Instalar o servidor desta linguagem").clicked()
            {
                self.install_server(server);
            }
        });
    }

    pub fn toggle_git(&mut self) {
        self.panel = if self.panel == Side::Git { Side::Tree } else { Side::Git };
        self.focus_mode = false;
        if self.panel == Side::Git { self.git.opened() } else { self.focus_editor() }
    }
}

/// Ícone e texto na cor da cápsula.
pub fn icon_link(ui: &mut Ui, icon: Icon, label: &str) -> egui::Response {
    let p = theme::current();
    let width = widgets::measure(ui, label, theme::ui(12.5));
    let (rect, response) = ui.allocate_exact_size(vec2(width + 31.0, 28.0), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(8), p.capsule_mark);
    }
    icons::icon(ui.painter(), icon, rect.left_center() + vec2(13.0, 0.0), 11.0, p.capsule_ink);
    widgets::text(ui.painter(), rect.left_center() + vec2(24.0, 0.0), Align2::LEFT_CENTER, label, theme::ui(12.5), p.capsule_ink, width + 2.0);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    response
}
