//! Depuração de PHP: pontos na margem, a linha parada e as variáveis na cápsula.

use super::app::{App, Dialog, region};
use super::capsule::{View, icon_link};
use super::icons::{self, Icon};
use super::{theme, widgets};
use crate::core::markup;
use crate::core::process;
use crate::editor::document::Document;
use crate::link::dbgp::{self, Breakpoints, DebugEvent, Debugger, Pause, Step, Variable};
use eframe::egui::{self, Align2, CornerRadius, Rect, Sense, Ui, ViewportCommand, pos2, vec2};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const ROW: f32 = 22.0;
const MAX_OUTPUT: usize = 20_000;

#[derive(Default)]
pub struct Debug {
    pub server: Option<Debugger>,
    /// Ouvindo um servidor de fora, como o Apache, e não só o Executar.
    pub listening: bool,
    pub pause: Option<Pause>,
    pub frame: usize,
    pub watches: Vec<String>,
    expanded: HashSet<String>,
    previous: HashMap<String, String>,
    pub output: String,
    pub held: String,
    output_started: bool,
    page_paused: bool,
    pub info: String,
    generation: u64,
}

impl Debug {
    pub fn paused(&self) -> bool {
        self.pause.is_some()
    }
    /// A linha parada neste arquivo, a partir de 0, e se é onde o programa está ou só quem chamou.
    pub fn line_in(&self, doc: &Document) -> Option<(usize, bool)> {
        let pause = self.pause.as_ref()?;
        let path = doc.path.as_ref()?;
        let chosen = pause.frames.get(self.frame)?;
        let (frame, top) = if chosen.path == *path { (chosen, self.frame == 0) } else { (pause.frames.first()?, true) };
        (frame.path == *path && frame.line > 0).then(|| (frame.line as usize - 1, top))
    }
}

impl App {
    pub fn all_breakpoints(&self) -> Breakpoints {
        let mut all = self.closed_breakpoints.clone();
        for doc in self.docs() {
            if let Some(path) = doc.path.as_ref().filter(|_| !doc.breakpoints.is_empty()) {
                all.insert(path.clone(), doc.breakpoints.clone());
            }
        }
        all.retain(|_, points| !points.is_empty());
        all
    }

    pub fn breakpoints_changed(&mut self) {
        self.save_session();
        if let Some(server) = &self.debug.server {
            server.set_breakpoints(self.all_breakpoints());
        }
    }

    /// `line` a partir de 0.
    pub fn toggle_breakpoint(&mut self, line: usize) {
        let Some(doc) = self.active_mut().filter(|d| d.is_php() && d.path.is_some()) else { return };
        let number = line as u32 + 1;
        if doc.breakpoints.remove(&number).is_none() {
            doc.breakpoints.insert(number, String::new());
            let range = doc.buffer.line_range(line);
            let text = doc.buffer.text();
            if !markup::in_php(text, range.start) && !text[range].contains("<?") {
                self.status(format!("A linha {number} é só HTML, sem PHP para parar. Na depuração, o ponto vai para a próxima linha com PHP."));
            }
        }
        self.breakpoints_changed();
    }

    pub fn edit_condition(&mut self, line: usize) {
        let Some(doc) = self.active().filter(|d| d.is_php() && d.path.is_some()) else {
            return self.status("Pontos de parada valem em arquivos PHP.");
        };
        let (id, number) = (doc.id, line as u32 + 1);
        let current = doc.breakpoints.get(&number).cloned().unwrap_or_default();
        let body = "Escreva uma condição em PHP, como $i == 5 ou $nome === 'Ana'. Deixe vazio para parar sempre.";
        self.dialog = Some(Dialog::new(format!("Parar na linha {number} só quando…"), body).input(current, |_| None).button("Salvar", move |app, value| {
            let value = value.trim().to_owned();
            app.status(if value.is_empty() { format!("A linha {number} para sempre.") } else { format!("A linha {number} para só quando {value}.") });
            if let Some(doc) = app.doc_mut(id) {
                doc.breakpoints.insert(number, value);
            }
            app.breakpoints_changed();
        }));
    }

    // Executar depurando

    pub fn run_debugging(&mut self, command: String) {
        self.status("Preparando a depuração...");
        self.mail.work(probe, move |app, found| match found {
            Probe::Loaded => app.start_debugging(&command, false),
            Probe::Installed => app.start_debugging(&command, true),
            Probe::Missing => app.offer_xdebug(command),
        });
    }

    fn offer_xdebug(&mut self, command: String) {
        let without = command.clone();
        if process::which("pacman").is_none() {
            let body = "Para parar nas linhas marcadas, a Aurora precisa do Xdebug, um complemento gratuito do PHP. Instale o pacote dele pela sua distribuição. O projeto ainda pode rodar normalmente.";
            self.dialog = Some(Dialog::new("Executar sem parar nas linhas?", body).button("Executar", move |app, _| app.start_task(&without, None, &[], None)));
            return;
        }
        let install = "sudo pacman -S --needed xdebug";
        let body = format!("Para parar nas linhas marcadas, a Aurora precisa do Xdebug, um complemento gratuito do PHP. A Aurora só o liga quando você executa por aqui. O comando vai rodar no terminal:\n\n{install}");
        self.dialog = Some(
            Dialog::new("Instalar o Xdebug?", body)
                .button("Instalar", move |app, _| {
                    let then = move |app: &mut App, code: i32| {
                        if code == 0 {
                            app.run_debugging(command);
                        }
                    };
                    app.start_task(install, None, &[], Some(Box::new(then)));
                })
                .button("Executar sem parar", move |app, _| app.start_task(&without, None, &[], None)),
        );
    }

    pub fn start_debugging(&mut self, command: &str, load: bool) {
        // Ouvindo o servidor, o Executar usa a mesma escuta: as páginas dos dois param, e nenhum desliga o outro.
        if self.debug.server.is_none() && !self.start_debugger(0) {
            return self.status("Não foi possível abrir a porta da depuração.");
        }
        let port = self.debug.server.as_ref().map_or(dbgp::SERVER_PORT, |s| s.port);
        let Some(folder) = write_ini(port, load) else {
            self.end_debug();
            return self.status("Não foi possível preparar a pasta da depuração.");
        };
        let scan = format!("{}:{}", std::env::var("PHP_INI_SCAN_DIR").unwrap_or_default(), folder.display());
        self.launch(command, None, &[("PHP_INI_SCAN_DIR".into(), scan)], None);
        if !self.capsule.is_running() {
            return self.end_task_debug();
        }
        self.debug.info = "Aguardando uma linha marcada".into();
        self.show_capsule(View::Variables);
        // O site só existe depois que o servidor sobe, e a parada só acontece quando alguém abre uma página.
        let generation = self.debug.generation;
        self.after(Duration::from_millis(800), move |app| {
            if app.debug.generation == generation && app.debug.server.is_some() {
                app.open_site();
            }
        });
    }

    fn start_debugger(&mut self, port: u16) -> bool {
        self.debug.generation += 1;
        let generation = self.debug.generation;
        let mail = self.mail.clone();
        let sink = Arc::new(move |event| mail.send(move |app| {
            if app.debug.generation == generation && app.debug.server.is_some() {
                app.debug_event(event);
            }
        }));
        let Ok(server) = Debugger::start(port, sink) else { return false };
        server.set_breakpoints(self.all_breakpoints());
        server.set_watches(self.debug.watches.clone());
        self.debug.server = Some(server);
        self.debug.previous.clear();
        true
    }

    #[cfg(test)]
    pub fn start_debugger_for_test(&mut self) {
        assert!(self.start_debugger(0));
    }

    /// Para de depurar o que o Executar abriu. Quem ouve o Apache continua ouvindo.
    pub fn end_task_debug(&mut self) {
        if !self.debug.listening {
            self.end_debug();
        }
    }

    pub fn end_debug(&mut self) {
        let watches = std::mem::take(&mut self.debug.watches);
        let generation = self.debug.generation + 1;
        self.debug = Debug { watches, generation, ..Debug::default() };
        if self.capsule.view == View::Variables {
            self.capsule.view = if self.capsule.task.is_some() { View::Task } else { View::Shell };
            if self.capsule.view == View::Shell && self.capsule.shell.is_none() {
                self.capsule.open = false;
            }
        }
    }

    // Páginas do Apache

    pub fn resume_server_debug(&mut self) {
        if self.settings.listen_to_server && !self.debug.listening {
            self.listen_to_server(false);
        }
    }

    pub fn toggle_server_debug(&mut self) {
        if self.debug.listening {
            self.end_debug();
            self.settings.listen_to_server = false;
            self.save_settings();
            return self.status("A Aurora parou de ouvir o servidor.");
        }
        self.listen_to_server(true);
    }

    fn listen_to_server(&mut self, explain: bool) {
        self.end_debug();
        if !self.start_debugger(dbgp::SERVER_PORT) {
            return self.status("Outro programa já ouve a porta 9003 do Xdebug, como outro editor depurando. Feche-o e tente de novo.");
        }
        self.debug.listening = true;
        self.debug.info = "Aguardando uma página do servidor".into();
        self.settings.listen_to_server = true;
        self.save_settings();
        if !explain {
            return;
        }
        let ini = server_ini();
        let text = format!("Ouvindo o servidor. Para o Apache parar nas linhas marcadas, o Xdebug precisa estar instalado e ligado para ele. Salve estas linhas em /etc/php/conf.d/99-aurora.ini, com sudo, e reinicie o Apache:\n\n{ini}\nPara desligar, apague esse arquivo.");
        self.dialog = Some(Dialog::new("Depurar páginas do servidor", text).button("Copiar as linhas", move |app, _| app.ctx.copy_text(ini)));
    }

    // Parado

    pub fn debug_event(&mut self, event: DebugEvent) {
        match event {
            DebugEvent::Paused(pause) => {
                self.start_page_output();
                self.debug.output_started = true;
                self.debug.held.clone_from(&pause.held);
                self.debug.page_paused = true;
                self.debug.frame = 0;
                let place = pause.frames.first().map(|f| (f.path.clone(), f.line as usize));
                self.debug.pause = Some(pause);
                if let Some((path, line)) = place.filter(|(path, _)| path.is_file()) {
                    self.go_to(&path, line, 1);
                }
                self.show_capsule(View::Variables);
                self.paused_info();
                // A pessoa está no navegador, olhando a página carregar: a Aurora precisa aparecer.
                self.ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                self.ctx.send_viewport_cmd(ViewportCommand::Focus);
                self.ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
            }
            DebugEvent::Resumed => {
                self.debug.previous.clear();
                if let Some(pause) = self.debug.pause.take() {
                    if let Some(frame) = pause.frames.first() {
                        remember(&frame.variables, &mut self.debug.previous);
                    }
                }
                self.debug.info = "Executando...".into();
            }
            DebugEvent::PageEnded => {
                self.debug.pause = None;
                self.debug.previous.clear();
                // Páginas sem ponto marcado passam o tempo todo, como o CSS de um site: não muda o aviso.
                if std::mem::take(&mut self.debug.page_paused) {
                    self.debug.info = "A página terminou. Recarregue no navegador para parar de novo".into();
                }
                self.debug.held.clear();
                self.debug.output_started = false;
            }
            DebugEvent::Output(text) => {
                self.start_page_output();
                self.debug.output_started = true;
                self.debug.output += &text;
                let extra = self.debug.output.len().saturating_sub(MAX_OUTPUT);
                if extra > 0 {
                    let cut = (extra..).find(|i| self.debug.output.is_char_boundary(*i)).unwrap();
                    self.debug.output.drain(..cut);
                }
            }
            DebugEvent::Moved(path, from, to) => {
                let moved = if let Some(doc) = self.doc_of_mut(&path) {
                    let fits = to >= 1 && to as usize <= doc.buffer.line_count();
                    doc.breakpoints.get(&from).cloned().filter(|_| fits).map(|condition| {
                        doc.breakpoints.remove(&from);
                        doc.breakpoints.entry(to).or_insert(condition);
                    })
                } else if let Some(points) = self.closed_breakpoints.get_mut(&path) {
                    points.remove(&from).map(|condition| {
                        points.entry(to).or_insert(condition);
                    })
                } else {
                    None
                };
                if moved.is_some() {
                    self.breakpoints_changed();
                    self.status(format!("O ponto da linha {from} foi para a {to}, a próxima com PHP: na {from} não há código para parar."));
                }
            }
        }
    }

    /// O texto da página anterior fica à vista até a nova escrever ou parar.
    fn start_page_output(&mut self) {
        if !self.debug.output_started {
            self.debug.output.clear();
            self.debug.held.clear();
        }
    }

    fn paused_info(&mut self) {
        let Some(frame) = self.debug.pause.as_ref().and_then(|p| p.frames.get(self.debug.frame)) else { return };
        let file = frame.path.file_name().unwrap_or_default().to_string_lossy();
        let inside = if self.debug.pause.as_ref().is_some_and(|p| p.frames.len() > 1) { format!(", em {}", frame.name) } else { String::new() };
        self.debug.info = if self.debug.frame > 0 {
            format!("Vendo quem chamou: {}, em {file}, linha {}", frame.name, frame.line)
        } else {
            format!("Parado em {file}, linha {}{inside}", frame.line)
        };
    }

    pub fn select_frame(&mut self, index: usize) {
        let Some(frame) = self.debug.pause.as_ref().and_then(|p| p.frames.get(index)) else { return };
        let (path, line) = (frame.path.clone(), frame.line as usize);
        self.debug.frame = index;
        if path.is_file() {
            self.go_to(&path, line, 1);
        }
        self.paused_info();
    }

    pub fn debug_step(&mut self, step: Step) {
        let Some(pause) = &self.debug.pause else { return };
        // No corpo principal não há de onde sair: o programa só correria até o fim, sem avisar.
        if matches!(step, Step::Out) && pause.frames.len() < 2 {
            return self.status("Esta linha não está dentro de uma função. Use Próxima linha ou Continuar.");
        }
        if let Some(server) = &self.debug.server {
            server.step(step);
        }
    }

    /// O valor do nome sob o mouse, no nível da pilha que está à vista.
    pub fn debug_tip(&self, doc: &Document, offset: usize) -> Option<String> {
        let frame = self.debug.pause.as_ref()?.frames.get(self.debug.frame)?;
        if doc.path.as_ref() != Some(&frame.path) {
            return None;
        }
        let line = doc.buffer.line_range(doc.buffer.line_of(offset));
        dbgp::value_at(&frame.variables, &doc.buffer.text()[line.clone()], offset - line.start).map(dbgp::describe)
    }

    // Vigiar

    pub fn ask_watch(&mut self) {
        let body = "Escreva uma expressão em PHP, como $total * 2 ou count($lista). O valor aparece em cima das variáveis a cada parada.";
        let check = |value: &str| value.trim().is_empty().then(|| "Escreva uma expressão.".to_owned());
        self.dialog = Some(Dialog::new("Vigiar expressão", body).input("", check).button("Vigiar", |app, value| app.watch(value.trim())));
    }

    pub fn watch(&mut self, expression: &str) {
        if !self.debug.watches.iter().any(|w| w == expression) {
            self.debug.watches.push(expression.into());
        }
        self.watches_changed();
        if self.debug.server.is_some() {
            self.show_capsule(View::Variables);
        }
    }

    fn watches_changed(&mut self) {
        self.save_session();
        if let Some(server) = &self.debug.server {
            server.set_watches(self.debug.watches.clone());
        }
    }

    // Painel

    pub fn variables_view(&mut self, ui: &mut Ui) {
        let p = theme::current();
        let mut rect = ui.max_rect();
        let page = format!("{}{}", self.debug.output, self.debug.held);
        if !page.is_empty() {
            let right = Rect::from_min_max(pos2(rect.right() - (rect.width() * 0.3).clamp(180.0, 360.0), rect.top()), rect.max);
            rect.max.x = right.left() - 12.0;
            region(ui, right, "saida-pagina", |ui| {
                ui.label(egui::RichText::new("O que a página escreveu").font(theme::font(theme::MEDIUM, 12.5)).color(p.capsule_ink));
                egui::ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(&page).font(theme::mono(12.0)).color(p.capsule_ink)).wrap().selectable(true));
                });
            });
        }
        let mut frame = None;
        if let Some(pause) = self.debug.pause.as_ref().filter(|p| p.frames.len() > 1) {
            let left = Rect::from_min_max(rect.min, pos2(rect.left() + (rect.width() * 0.3).clamp(160.0, 240.0), rect.bottom()));
            rect.min.x = left.right() + 14.0;
            region(ui, left, "chamadas", |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(egui::RichText::new("Chamadas").font(theme::font(theme::SEMIBOLD, 12.5)).color(p.capsule_ink));
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    for (i, call) in pause.frames.iter().enumerate() {
                        let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                        if i == self.debug.frame || response.hovered() {
                            ui.painter().rect_filled(row, CornerRadius::same(5), p.capsule_mark);
                        }
                        let place = format!("{}:{}", call.path.file_name().unwrap_or_default().to_string_lossy(), call.line);
                        let used = widgets::text(ui.painter(), row.right_center() - vec2(5.0, 0.0), Align2::RIGHT_CENTER, &place, theme::mono(11.0), p.capsule_muted, 120.0);
                        widgets::text(ui.painter(), row.left_center() + vec2(5.0, 0.0), Align2::LEFT_CENTER, &call.name, theme::mono(12.0), p.capsule_ink, row.width() - used - 18.0);
                        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &call.name));
                        if response.clicked() {
                            frame = Some(i);
                        }
                    }
                });
            });
        }
        let (mut remove, mut toggle, mut ask) = (None, None, false);
        region(ui, rect, "variaveis", |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ask = icon_link(ui, Icon::Plus, "Vigiar expressão").clicked();
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                let results = self.debug.pause.as_ref().map(|p| &p.watches);
                for watch in &self.debug.watches {
                    let found = results.and_then(|r| r.iter().find(|v| v.name == *watch)).cloned();
                    let value = if results.is_none() { "aparece na próxima parada" } else { "…" };
                    let found = found.unwrap_or_else(|| Variable { name: watch.clone(), full: format!("vigiar:{watch}"), value: value.into(), ..Variable::default() });
                    if variable_rows(ui, &found, 0, &self.debug.expanded, None, &mut toggle, true) {
                        remove = Some(watch.clone());
                    }
                }
                let Some(shown) = self.debug.pause.as_ref().and_then(|p| p.frames.get(self.debug.frame)) else {
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new("As variáveis aparecem aqui quando o programa parar em uma linha marcada. Abra a página no navegador.").color(p.capsule_muted).size(12.5));
                    return;
                };
                if shown.variables.is_empty() {
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new("Nenhuma variável nesta linha ainda.").color(p.capsule_muted).size(12.5));
                }
                // Na primeira parada tudo é novidade, e pintar tudo não diz nada.
                let previous = (!self.debug.previous.is_empty() && self.debug.frame == 0).then_some(&self.debug.previous);
                for variable in &shown.variables {
                    variable_rows(ui, variable, 0, &self.debug.expanded, previous, &mut toggle, false);
                }
            });
        });
        if let Some(index) = frame {
            self.select_frame(index);
        }
        if let Some(name) = toggle
            && !self.debug.expanded.remove(&name)
        {
            self.debug.expanded.insert(name);
        }
        if let Some(name) = remove {
            self.debug.watches.retain(|w| *w != name);
            self.watches_changed();
        }
        if ask {
            self.ask_watch();
        }
    }
}

/// Devolve se pediram para tirar a expressão vigiada.
fn variable_rows(
    ui: &mut Ui,
    variable: &Variable,
    depth: usize,
    expanded: &HashSet<String>,
    previous: Option<&HashMap<String, String>>,
    toggle: &mut Option<String>,
    watch: bool,
) -> bool {
    let p = theme::current();
    let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    let changed = previous.is_some_and(|old| old.get(&variable.full) != Some(&variable.value));
    if changed {
        ui.painter().rect_filled(row, CornerRadius::same(5), p.added.gamma_multiply(0.3));
    } else if response.hovered() {
        ui.painter().rect_filled(row, CornerRadius::same(5), p.capsule_mark);
    }
    let left = row.left() + 7.0 + depth as f32 * 14.0;
    let middle = row.center().y;
    let open = expanded.contains(&variable.full);
    if !variable.children.is_empty() {
        icons::icon(ui.painter(), if open { Icon::ChevronDown } else { Icon::ChevronRight }, pos2(left, middle), 9.0, p.capsule_ink);
    }
    let mut right = row.right() - 6.0;
    let mut remove = false;
    if watch {
        let x = Rect::from_center_size(pos2(right - 7.0, middle), vec2(18.0, 18.0));
        let closer = ui.interact(x, response.id.with("x"), Sense::click());
        closer.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Deixar de vigiar"));
        icons::icon(ui.painter(), Icon::Close, x.center(), 9.0, p.capsule_ink);
        remove = closer.clicked();
        right -= 22.0;
    }
    let used = widgets::text(ui.painter(), pos2(right, middle), Align2::RIGHT_CENTER, &variable.kind, theme::mono(11.0), p.capsule_muted, 140.0);
    let room = right - used - 10.0 - left - 10.0;
    let name = widgets::text(ui.painter(), pos2(left + 10.0, middle), Align2::LEFT_CENTER, &variable.name, theme::mono(12.5), p.capsule_muted, room * 0.5);
    let column = left + 10.0 + (name + 14.0).max(124.0);
    let value = variable.value.replace(['\n', '\r'], " ");
    widgets::text(ui.painter(), pos2(column, middle), Align2::LEFT_CENTER, &value, theme::mono(12.5), p.capsule_ink, right - used - 10.0 - column);
    if response.clicked() && !variable.children.is_empty() {
        *toggle = Some(variable.full.clone());
    }
    response.on_hover_ui(|ui| {
        ui.label(egui::RichText::new(dbgp::describe(variable)).font(theme::mono(12.0)));
    });
    if open {
        for child in &variable.children {
            variable_rows(ui, child, depth + 1, expanded, previous, toggle, false);
        }
    }
    remove
}

fn remember(variables: &[Variable], values: &mut HashMap<String, String>) {
    for variable in variables {
        values.insert(variable.full.clone(), variable.value.clone());
        remember(&variable.children, values);
    }
}

// Xdebug

enum Probe {
    Loaded,
    Installed,
    Missing,
}

fn probe() -> Probe {
    let code = r#"echo extension_loaded("xdebug") ? "sim" : ini_get("extension_dir");"#;
    let mut command = process::command("php");
    command.args(["-r", code]);
    let Ok(output) = process::run(command, None, Duration::from_secs(10)) else { return Probe::Missing };
    let text = String::from_utf8_lossy(&output.stdout);
    match text.trim() {
        "sim" => Probe::Loaded,
        folder if Path::new(folder).join("xdebug.so").is_file() => Probe::Installed,
        _ => Probe::Missing,
    }
}

fn settings_for(port: u16, load: bool) -> String {
    let extension = if load { "zend_extension=xdebug\n" } else { "" };
    format!("{extension}xdebug.mode=debug\nxdebug.start_with_request=yes\nxdebug.client_host=127.0.0.1\nxdebug.client_port={port}\n")
}

/// Uma configuração só para o que a Aurora executa: o PHP do sistema não muda.
fn write_ini(port: u16, load: bool) -> Option<PathBuf> {
    let folder = crate::link::instance::folder()?.join(format!("php-{}", std::process::id()));
    std::fs::create_dir_all(&folder).ok()?;
    std::fs::write(folder.join("99-aurora.ini"), format!("{}xdebug.log_level=0\n", settings_for(port, load))).ok()?;
    Some(folder)
}

fn server_ini() -> String {
    settings_for(dbgp::SERVER_PORT, true)
}
