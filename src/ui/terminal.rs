//! O terminal: um programa de verdade do outro lado, lido pelo alacritty_terminal e desenhado aqui.

use super::theme;
use crate::core::search;
use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::tty::{self, Shell};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Processor, Rgb};
use eframe::egui::{
    self, Color32, CursorIcon, Event, EventFilter, Key, Modifiers, PointerButton, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2,
    text::{LayoutJob, TextFormat},
    vec2,
};
use regex::Regex;
use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::Duration;

const FONT: f32 = 13.0;
const LINE: f32 = 18.0;
const HISTORY: usize = 10_000;
const RUNNING: i32 = i32::MIN;

/// O que o terminal conta para a janela.
pub enum Notice {
    Changed,
    Exited(i32),
    Copy(String),
}
pub type Sink = Arc<dyn Fn(Notice) + Send + Sync>;

#[derive(Clone)]
struct Proxy {
    sender: Arc<OnceLock<EventLoopSender>>,
    sink: Sink,
    exit: Arc<AtomicI32>,
    size: Arc<Mutex<WindowSize>>,
}

impl EventListener for Proxy {
    fn send_event(&self, event: TermEvent) {
        let write = |text: String| {
            if let Some(sender) = self.sender.get() {
                let _ = sender.send(Msg::Input(Cow::Owned(text.into_bytes())));
            }
        };
        match event {
            TermEvent::PtyWrite(text) => write(text),
            TermEvent::ColorRequest(index, format) => {
                let c = match index {
                    0..=255 => theme::indexed(index as u8),
                    257 => theme::current().capsule_solid,
                    _ => theme::current().capsule_ink,
                };
                write(format(Rgb { r: c.r(), g: c.g(), b: c.b() }));
            }
            TermEvent::TextAreaSizeRequest(format) => write(format(*self.size.lock().unwrap())),
            TermEvent::ClipboardStore(_, text) => (self.sink)(Notice::Copy(text)),
            TermEvent::ChildExit(status) => {
                let code = status.code().unwrap_or(-1);
                self.exit.store(code, Ordering::SeqCst);
                (self.sink)(Notice::Exited(code));
            }
            TermEvent::Wakeup | TermEvent::MouseCursorDirty | TermEvent::CursorBlinkingChange => (self.sink)(Notice::Changed),
            _ => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Grid {
    columns: usize,
    lines: usize,
}
impl Dimensions for Grid {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.columns
    }
}

pub struct Terminal {
    term: Arc<FairMutex<Term<Proxy>>>,
    sender: EventLoopSender,
    exit: Arc<AtomicI32>,
    size: Arc<Mutex<WindowSize>>,
    grid: Grid,
    pid: i32,
    wheel: f32,
    dragging: bool,
    reported: Option<(usize, usize)>,
    pub focused: bool,
    preedit: String,
    pub focus: bool,
}

unsafe extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
}

impl Terminal {
    /// Sem comando, abre o shell do usuário.
    pub fn start(command: Option<&str>, folder: &Path, extra: &[(String, String)], columns: usize, lines: usize, sink: Sink) -> std::io::Result<Self> {
        let grid = Grid { columns: columns.max(20), lines: lines.max(3) };
        let window = WindowSize { num_lines: grid.lines as u16, num_cols: grid.columns as u16, cell_width: 8, cell_height: LINE as u16 };
        let mut env: HashMap<String, String> = extra.iter().cloned().collect();
        env.insert("TERM".into(), "xterm-256color".into());
        env.insert("COLORTERM".into(), "truecolor".into());
        env.insert("TERM_PROGRAM".into(), "Aurora".into());
        env.insert("PATH".into(), crate::core::process::full_path().to_string_lossy().into_owned());
        let options = tty::Options {
            shell: command.map(|c| Shell::new("/bin/sh".into(), vec!["-c".into(), c.into()])),
            working_directory: Some(folder.to_owned()),
            drain_on_exit: true,
            env,
        };
        let pty = tty::new(&options, window, 0)?;
        let pid = pty.child().id() as i32;
        let (exit, size) = (Arc::new(AtomicI32::new(RUNNING)), Arc::new(Mutex::new(window)));
        let proxy = Proxy { sender: Arc::default(), sink, exit: exit.clone(), size: size.clone() };
        let config = Config { scrolling_history: HISTORY, ..Default::default() };
        let term = Arc::new(FairMutex::new(Term::new(config, &grid, proxy.clone())));
        let events = EventLoop::new(term.clone(), proxy.clone(), pty, true, false)?;
        let sender = events.channel();
        let _ = proxy.sender.set(sender.clone());
        events.spawn();
        Ok(Self {
            term,
            sender,
            exit,
            size,
            grid,
            pid,
            wheel: 0.0,
            dragging: false,
            reported: None,
            focused: false,
            preedit: String::new(),
            focus: true,
        })
    }

    pub fn is_running(&self) -> bool {
        self.exit.load(Ordering::SeqCst) == RUNNING
    }

    pub fn write(&self, text: impl Into<Vec<u8>>) {
        let _ = self.sender.send(Msg::Input(Cow::Owned(text.into())));
    }

    /// Escreve na tela sem passar pelo programa.
    pub fn print(&self, text: &str) {
        let mut parser: Processor = Processor::new();
        parser.advance(&mut *self.term.lock(), text.as_bytes());
    }

    /// Encerra à força o programa e os filhos dele.
    pub fn kill(&self, hard: bool) {
        if self.is_running() && self.pid > 1 {
            // SAFETY: chamada simples do sistema, no grupo que nasceu com este terminal.
            unsafe { kill(-self.pid, if hard { 9 } else { 15 }) };
        }
    }

    fn resize(&mut self, columns: usize, lines: usize) {
        let grid = Grid { columns: columns.max(20), lines: lines.max(3) };
        if grid == self.grid {
            return;
        }
        self.grid = grid;
        let window = WindowSize { num_lines: grid.lines as u16, num_cols: grid.columns as u16, cell_width: 8, cell_height: LINE as u16 };
        *self.size.lock().unwrap() = window;
        self.term.lock().resize(grid);
        let _ = self.sender.send(Msg::Resize(window));
    }

    /// As últimas linhas escritas, sem as vazias do fim.
    pub fn tail(&self, lines: usize) -> String {
        let term = self.term.lock();
        let bottom = term.grid().cursor.point.line.0;
        let top = (bottom - lines as i32 + 1).max(-(term.grid().history_size() as i32));
        term.bounds_to_string(Point::new(Line(top), Column(0)), Point::new(Line(bottom), term.last_column())).trim_end().to_owned()
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.kill(false);
        let _ = self.sender.send(Msg::Shutdown);
    }
}

pub enum Link {
    File(PathBuf, usize, usize),
    Url(String),
}

fn color_of(color: Color, bold: bool, ink: Color32) -> Option<Color32> {
    Some(match color {
        Color::Spec(c) => Color32::from_rgb(c.r, c.g, c.b),
        Color::Indexed(i) => theme::indexed(if bold && i < 8 { i + 8 } else { i }),
        Color::Named(name) => match name as usize {
            i @ 0..16 => theme::current().ansi[if bold && i < 8 { i + 8 } else { i }],
            i if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&i) => {
                theme::current().ansi[i - NamedColor::DimBlack as usize].gamma_multiply(0.7)
            }
            _ if matches!(name, NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::Cursor) => ink,
            _ if name == NamedColor::DimForeground => ink.gamma_multiply(0.7),
            _ => return None,
        },
    })
}

#[derive(Clone, PartialEq)]
struct Look {
    color: Color32,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

/// Um trecho de letras comuns com a mesma cara.
struct Run {
    column: usize,
    text: String,
    look: Look,
}

/// O terminal na área livre. Devolve o link clicado.
pub fn show(ui: &mut Ui, terminal: &mut Terminal, root: Option<&Path>) -> Option<Link> {
    let p = theme::current();
    let rect = ui.available_rect_before_wrap();
    let response = ui.allocate_rect(rect, Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Terminal, true, "Terminal"));
    let font = theme::mono(FONT);
    let cell = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
    terminal.resize((rect.width() / cell) as usize, (rect.height() / LINE) as usize);
    let (columns, lines) = (terminal.grid.columns, terminal.grid.lines);

    if terminal.focus {
        terminal.focus = false;
        response.request_focus();
    }
    let focused = response.has_focus() && ui.input(|i| i.focused);
    let mode = *terminal.term.lock().mode();
    if focused != terminal.focused {
        terminal.focused = focused;
        if mode.contains(TermMode::FOCUS_IN_OUT) {
            terminal.write(if focused { "\x1b[I" } else { "\x1b[O" });
        }
    }
    if response.has_focus() {
        let filter = EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true };
        ui.memory_mut(|m| m.set_focus_lock_filter(response.id, filter));
        keyboard(ui, terminal, mode);
    }

    // Mouse
    let pointer = ui.input(|i| i.pointer.latest_pos()).filter(|_| response.contains_pointer() || response.dragged());
    let place = |pos: Pos2| {
        let x = ((pos.x - rect.left()) / cell).max(0.0);
        let column = (x as usize).min(columns - 1);
        let row = (((pos.y - rect.top()) / LINE).max(0.0) as usize).min(lines - 1);
        (column, row, if x.fract() < 0.5 { Side::Left } else { Side::Right })
    };
    let (shift, command) = ui.input(|i| (i.modifiers.shift, i.modifiers.command));
    let reports = mode.intersects(TermMode::MOUSE_MODE) && !shift;
    let mut link = None;
    let mut hovered: Option<(usize, Range<usize>)> = None;

    if let Some(pos) = pointer {
        let (column, row, side) = place(pos);
        let delta = if response.contains_pointer() { ui.input(|i| i.smooth_scroll_delta().y) } else { 0.0 };
        terminal.wheel += delta;
        let notches = (terminal.wheel / LINE).trunc();
        terminal.wheel -= notches * LINE;
        let notches = notches as i32;
        if notches != 0 {
            if mode.intersects(TermMode::MOUSE_MODE) {
                let button = if notches > 0 { 64 } else { 65 };
                // Um dente da roda vale três linhas aqui, mas um aviso só para o programa.
                for _ in 0..(notches.abs() + 2) / 3 {
                    terminal.write(mouse_code(mode, button, column, row, true));
                }
            } else if mode.contains(TermMode::ALT_SCREEN) {
                let arrow = key_code(if notches > 0 { Key::ArrowUp } else { Key::ArrowDown }, Modifiers::NONE, mode).unwrap_or_default();
                terminal.write(arrow.repeat(notches.unsigned_abs() as usize));
            } else {
                terminal.term.lock().scroll_display(Scroll::Delta(notches));
            }
        }

        let pressed = |button| ui.input(|i| i.pointer.button_pressed(button)) && response.contains_pointer();
        let released = |button| ui.input(|i| i.pointer.button_released(button));
        if pressed(PointerButton::Primary) || pressed(PointerButton::Middle) || pressed(PointerButton::Secondary) {
            response.request_focus();
        }
        if reports {
            for (button, code) in [(PointerButton::Primary, 0), (PointerButton::Middle, 1), (PointerButton::Secondary, 2)] {
                if pressed(button) {
                    terminal.write(mouse_code(mode, code, column, row, true));
                }
                if released(button) {
                    terminal.write(mouse_code(mode, code, column, row, false));
                }
            }
            let down = ui.input(|i| i.pointer.primary_down());
            let motion = mode.contains(TermMode::MOUSE_MOTION) || (mode.contains(TermMode::MOUSE_DRAG) && down);
            if motion && terminal.reported != Some((column, row)) && terminal.reported.is_some() {
                terminal.write(mouse_code(mode, if down { 32 } else { 35 }, column, row, true));
            }
            terminal.reported = Some((column, row));
        } else {
            let mut term = terminal.term.lock();
            let offset = term.grid().display_offset() as i32;
            let point = Point::new(Line(row as i32 - offset), Column(column));
            if pressed(PointerButton::Primary) {
                let clicks = ui.input(|i| i.pointer.button_triple_clicked(PointerButton::Primary)) as u8 * 2
                    + ui.input(|i| i.pointer.button_double_clicked(PointerButton::Primary)) as u8;
                let kind = match clicks {
                    0 => SelectionType::Simple,
                    1 => SelectionType::Semantic,
                    _ => SelectionType::Lines,
                };
                match &mut term.selection {
                    Some(selection) if shift => selection.update(point, side),
                    selection => *selection = Some(Selection::new(kind, point, side)),
                }
                terminal.dragging = true;
            } else if terminal.dragging && ui.input(|i| i.pointer.primary_down()) {
                if let Some(selection) = &mut term.selection {
                    selection.update(point, side);
                }
                let scroll = if pos.y < rect.top() { 1 } else { -((pos.y > rect.bottom()) as i32) };
                if scroll != 0 {
                    term.scroll_display(Scroll::Delta(scroll));
                    ui.ctx().request_repaint_after(Duration::from_millis(40));
                }
            }
            if response.double_clicked() || response.triple_clicked() {
                let kind = if response.triple_clicked() { SelectionType::Lines } else { SelectionType::Semantic };
                term.selection = Some(Selection::new(kind, point, side));
            }
            if released(PointerButton::Primary) && terminal.dragging {
                terminal.dragging = false;
                match term.selection_to_string().filter(|t| !t.is_empty()) {
                    Some(text) => ui.send_cmd(egui::OutputCommand::TextSelectionSettled(text)),
                    None => term.selection = None,
                }
            }
        }
        if (!reports || command) && !terminal.dragging && response.contains_pointer() {
            let text = row_text(&terminal.term.lock(), row);
            if let Some((range, target)) = link_at(&text, column, root) {
                ui.set_cursor_icon(CursorIcon::PointingHand);
                if response.clicked() {
                    link = Some(target);
                }
                hovered = Some((row, range));
            }
        }
        if hovered.is_none() && !reports {
            ui.set_cursor_icon(CursorIcon::Text);
        }
    }
    let middle = ui.input(|i| i.events.iter().find_map(|e| if let Event::MiddleClickPaste { pos, text } = e { Some((*pos, text.clone())) } else { None }));
    if let Some((_, text)) = middle.filter(|(pos, _)| rect.contains(*pos) && !reports) {
        paste(terminal, mode, &text);
    }

    // Desenho
    let painter = ui.painter_at(rect.expand(1.0));
    let term = terminal.term.lock();
    let content = term.renderable_content();
    let offset = content.display_offset as i32;
    let at = |column: usize, row: usize| pos2(rect.left() + column as f32 * cell, rect.top() + row as f32 * LINE);
    let solid = p.capsule_solid;
    let mut runs: Vec<Vec<Run>> = (0..lines).map(|_| Vec::new()).collect();
    let mut special = Vec::new();
    let mut last_fill: Option<(usize, usize, usize, Color32)> = None;
    let flush = |fill: Option<(usize, usize, usize, Color32)>| {
        if let Some((row, from, to, color)) = fill {
            painter.rect_filled(Rect::from_min_max(at(from, row), at(to, row + 1)), 0.0, color);
        }
    };
    for indexed in content.display_iter {
        let (point, cell_data) = (indexed.point, indexed.cell);
        let row = (point.line.0 + offset) as usize;
        if row >= lines || cell_data.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        let flags = cell_data.flags;
        let bold = flags.contains(Flags::BOLD);
        let mut ink = color_of(cell_data.fg, bold, p.capsule_ink).unwrap_or(solid);
        let mut ground = color_of(cell_data.bg, false, p.capsule_ink);
        if flags.contains(Flags::INVERSE) {
            (ink, ground) = (ground.unwrap_or(solid), Some(ink));
        }
        let column = point.column.0;
        let span = if flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
        let drawn = cell_data.c as u32;
        let is_shape = (0x2500..=0x259F).contains(&drawn);
        if !is_shape || ground.is_some() {
            ink = theme::readable(ink, ground.unwrap_or(solid));
        }
        if flags.contains(Flags::DIM) {
            ink = ink.gamma_multiply(0.75);
        }
        let selected = content.selection.is_some_and(|s| s.contains(point));
        let fill = if selected { Some(p.terminal_selection) } else { None };
        for color in [ground, fill].into_iter().flatten() {
            match &mut last_fill {
                Some((r, _, to, c)) if *r == row && *to == column && *c == color && !(ground.is_some() && fill.is_some()) => *to += span,
                last => {
                    flush(last.take());
                    *last = Some((row, column, column + span, color));
                }
            }
        }
        if flags.contains(Flags::HIDDEN) || (cell_data.c == ' ' && !flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT)) || cell_data.c == '\t' {
            continue;
        }
        if is_shape {
            special.push((column, row, drawn, ink));
            continue;
        }
        let linked = hovered.as_ref().is_some_and(|(r, range)| *r == row && range.contains(&column));
        let look = Look {
            color: ink,
            bold,
            italic: flags.contains(Flags::ITALIC),
            underline: flags.intersects(Flags::ALL_UNDERLINES) || linked,
            strike: flags.contains(Flags::STRIKEOUT),
        };
        let list = &mut runs[row];
        let plain = cell_data.c.is_ascii();
        match list.last_mut() {
            Some(run) if plain && run.look == look && run.text.is_ascii() && run.column + run.text.len() == column => run.text.push(cell_data.c),
            _ => {
                let mut text = cell_data.c.to_string();
                text.extend(cell_data.zerowidth().into_iter().flatten());
                list.push(Run { column, text, look });
            }
        }
    }
    flush(last_fill);
    for (column, row, rune, color) in special {
        let r = Rect::from_min_size(at(column, row), vec2(cell, LINE));
        draw_shape(&painter, r, rune, color);
    }
    for (row, list) in runs.into_iter().enumerate() {
        for run in list {
            let family = match (run.look.bold, run.look.italic) {
                (true, _) => theme::font(theme::MONO_SEMIBOLD, FONT),
                (_, true) => theme::font(theme::COMMENT, FONT),
                _ => font.clone(),
            };
            let line = |on: bool| if on { Stroke::new(1.0, run.look.color) } else { Stroke::NONE };
            let format = TextFormat {
                font_id: family,
                color: run.look.color,
                line_height: Some(LINE),
                underline: line(run.look.underline),
                strikethrough: line(run.look.strike),
                ..Default::default()
            };
            let mut job = LayoutJob::single_section(run.text, format);
            job.wrap.max_width = f32::INFINITY;
            painter.galley(at(run.column, row), painter.layout_job(job), run.look.color);
        }
    }

    let cursor = content.cursor;
    let row = cursor.point.line.0 + offset;
    if cursor.shape != CursorShape::Hidden && row >= 0 && (row as usize) < lines {
        let corner = at(cursor.point.column.0, row as usize);
        let block = Rect::from_min_size(corner, vec2(cell, LINE)).shrink2(vec2(0.0, 1.0));
        if !focused {
            painter.rect_stroke(block, 2.0, Stroke::new(1.0, p.run), StrokeKind::Inside);
        } else {
            match cursor.shape {
                CursorShape::Beam => drop(painter.rect_filled(Rect::from_min_size(block.min, vec2(2.0, block.height())), 0.0, p.run)),
                CursorShape::Underline => {
                    painter.rect_filled(Rect::from_min_size(block.left_bottom() - vec2(0.0, 2.0), vec2(cell, 2.0)), 0.0, p.run);
                }
                _ => {
                    painter.rect_filled(block, 2.0, p.run);
                    let under = &term.grid()[cursor.point];
                    if under.c != ' ' {
                        painter.text(corner + vec2(0.0, LINE / 2.0), egui::Align2::LEFT_CENTER, under.c, font.clone(), p.run_ink);
                    }
                }
            }
        }
        if !terminal.preedit.is_empty() {
            painter.text(corner + vec2(0.0, LINE / 2.0), egui::Align2::LEFT_CENTER, &terminal.preedit, font.clone(), p.capsule_ink);
        }
        if response.has_focus() {
            ui.output_mut(|o| {
                o.mutable_text_under_cursor = true;
                o.ime = Some(egui::output::IMEOutput {
                    purpose: egui::IMEPurpose::Terminal,
                    rect,
                    cursor_rect: block,
                    should_interrupt_composition: false,
                });
            });
        }
    }
    let history = term.grid().history_size();
    if offset > 0 && history > 0 {
        let handle = (lines as f32 / (history + lines) as f32 * rect.height()).max(24.0);
        let top = rect.top() + (1.0 - offset as f32 / history as f32) * (rect.height() - handle);
        painter.rect_filled(Rect::from_min_size(pos2(rect.right() - 4.0, top), vec2(4.0, handle)), 2.0, p.capsule_muted.gamma_multiply(0.5));
    }
    link
}

fn row_text(term: &Term<Proxy>, row: usize) -> String {
    let line = Line(row as i32 - term.grid().display_offset() as i32);
    let text = &term.grid()[line];
    (0..term.columns()).map(|c| text[Column(c)].c).collect()
}

/// O link embaixo do mouse: um arquivo com linha, como os dos erros, ou um endereço.
fn link_at(text: &str, column: usize, root: Option<&Path>) -> Option<(Range<usize>, Link)> {
    static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"https?://[^\s"'<>`│]+"#).unwrap());
    let columns = |range: Range<usize>| text[..range.start].chars().count()..text[..range.end].chars().count();
    if let Some(found) = URL.find_iter(text).find(|m| columns(m.range()).contains(&column)) {
        let url = found.as_str().trim_end_matches(['.', ',', ')', ';', ':', ']']);
        return Some((columns(found.start()..found.start() + url.len()), Link::Url(url.to_owned())));
    }
    search::error_links(text).into_iter().find_map(|link| {
        let range = columns(link.range.clone());
        let path = range.contains(&column).then(|| search::resolve_link(&link.path, root)).flatten()?;
        Some((range, Link::File(path, link.line, link.column)))
    })
}

fn paste(terminal: &Terminal, mode: TermMode, text: &str) {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if mode.contains(TermMode::BRACKETED_PASTE) {
        // Uma colagem não pode fechar o próprio aviso e passar o resto como digitado.
        terminal.write(format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")));
    } else {
        terminal.write(text);
    }
    terminal.term.lock().scroll_display(Scroll::Bottom);
}

fn keyboard(ui: &Ui, terminal: &mut Terminal, mode: TermMode) {
    let (events, alt) = ui.input(|i| (i.events.clone(), i.modifiers.alt));
    let copy = |clear: bool| {
        let mut term = terminal.term.lock();
        let text = term.selection_to_string().filter(|t| !t.is_empty());
        if clear && text.is_some() {
            term.selection = None;
        }
        text
    };
    let mut wrote = false;
    for event in events {
        match event {
            // Com algo selecionado, Ctrl C copia. Sem seleção, é o sinal de parar de sempre.
            Event::Copy => match copy(true) {
                Some(text) => ui.copy_text(text),
                None => terminal.write("\x03"),
            },
            Event::Cut => terminal.write("\x18"),
            Event::Paste(text) => paste(terminal, mode, &text),
            // O Claude Code lê a imagem da área de transferência quando recebe o Ctrl V.
            Event::PasteImage(_) => terminal.write("\x16"),
            Event::Text(text) => {
                terminal.write(if alt { format!("\x1b{text}") } else { text });
                wrote = true;
            }
            Event::Ime(egui::ImeEvent::Preedit { text, .. }) => terminal.preedit = text,
            Event::Ime(egui::ImeEvent::Commit(text)) => {
                terminal.preedit.clear();
                terminal.write(text);
                wrote = true;
            }
            Event::Key { key, pressed: true, modifiers, .. } => {
                if modifiers.command && modifiers.shift && matches!(key, Key::C | Key::V) {
                    if key == Key::C {
                        if let Some(text) = copy(false) {
                            ui.copy_text(text);
                        }
                    } else {
                        ui.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                    }
                } else if modifiers.shift && matches!(key, Key::PageUp | Key::PageDown) && !mode.contains(TermMode::ALT_SCREEN) {
                    terminal.term.lock().scroll_display(if key == Key::PageUp { Scroll::PageUp } else { Scroll::PageDown });
                } else if let Some(code) = key_code(key, modifiers, mode) {
                    terminal.write(code);
                    wrote = true;
                }
            }
            _ => {}
        }
    }
    if wrote {
        let mut term = terminal.term.lock();
        term.selection = None;
        term.scroll_display(Scroll::Bottom);
    }
}

/// O que cada tecla manda ao programa. As letras vêm pelo texto digitado.
fn key_code(key: Key, modifiers: Modifiers, mode: TermMode) -> Option<String> {
    let (shift, alt, control) = (modifiers.shift, modifiers.alt, modifiers.ctrl);
    let parameter = 1 + shift as u8 + 2 * alt as u8 + 4 * control as u8;
    let arrow = |last: char| match (parameter, mode.contains(TermMode::APP_CURSOR)) {
        (1, true) => format!("\x1bO{last}"),
        (1, false) => format!("\x1b[{last}"),
        _ => format!("\x1b[1;{parameter}{last}"),
    };
    let tilde = |code: u8| if parameter == 1 { format!("\x1b[{code}~") } else { format!("\x1b[{code};{parameter}~") };
    let function = |last: char| if parameter == 1 { format!("\x1bO{last}") } else { format!("\x1b[1;{parameter}{last}") };
    Some(match key {
        // Esc antes do Enter é como os programas reconhecem "quebrar a linha sem enviar".
        Key::Enter => if shift || alt { "\x1b\r" } else { "\r" }.into(),
        Key::Backspace => if control { "\x08" } else if alt { "\x1b\x7f" } else { "\x7f" }.into(),
        Key::Tab => if shift { "\x1b[Z" } else { "\t" }.into(),
        Key::Escape => "\x1b".into(),
        Key::ArrowUp => arrow('A'),
        Key::ArrowDown => arrow('B'),
        Key::ArrowRight => arrow('C'),
        Key::ArrowLeft => arrow('D'),
        Key::Home => arrow('H'),
        Key::End => arrow('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F1 => function('P'),
        Key::F2 => function('Q'),
        Key::F3 => function('R'),
        Key::F4 => function('S'),
        Key::F5 => tilde(15),
        Key::F6 => tilde(17),
        Key::F7 => tilde(18),
        Key::F8 => tilde(19),
        Key::F9 => tilde(20),
        Key::F10 => tilde(21),
        Key::F11 => tilde(23),
        Key::F12 => tilde(24),
        _ if control && !alt => {
            let letter = key.name().as_bytes();
            let code = match key {
                Key::Space => 0,
                Key::OpenBracket => 0x1B,
                Key::Backslash => 0x1C,
                Key::CloseBracket => 0x1D,
                Key::Slash | Key::Minus => 0x1F,
                _ if letter.len() == 1 && letter[0].is_ascii_uppercase() => letter[0] - b'A' + 1,
                _ => return None,
            };
            (code as char).to_string()
        }
        _ => return None,
    })
}

fn mouse_code(mode: TermMode, button: u8, column: usize, row: usize, down: bool) -> Vec<u8> {
    if mode.contains(TermMode::SGR_MOUSE) {
        return format!("\x1b[<{button};{};{}{}", column + 1, row + 1, if down { 'M' } else { 'm' }).into_bytes();
    }
    // O formato antigo guarda a posição em um byte só, e não passa da coluna 223.
    let button = if down { button } else { 3 };
    vec![0x1B, b'[', b'M', 32 + button, 32 + (column + 1).min(223) as u8, 32 + (row + 1).min(223) as u8]
}

/// Blocos e linhas do Unicode desenhados à mão: os da fonte não se encostam, e os desenhos ficariam listrados.
fn draw_shape(painter: &egui::Painter, r: Rect, rune: u32, color: Color32) {
    let part = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(r.min + vec2(x * r.width(), y * r.height()), vec2(w * r.width(), h * r.height()));
    let fill = |r: Rect, strength: f32| {
        painter.rect_filled(r, 0.0, color.gamma_multiply(strength));
    };
    let eighth = |n: u32| n as f32 / 8.0;
    match rune {
        0x2580 => fill(part(0.0, 0.0, 1.0, 0.5), 1.0),
        0x2581..=0x2588 => fill(part(0.0, 1.0 - eighth(rune - 0x2580), 1.0, eighth(rune - 0x2580)), 1.0),
        0x2589..=0x258F => fill(part(0.0, 0.0, eighth(0x2590 - rune), 1.0), 1.0),
        0x2590 => fill(part(0.5, 0.0, 0.5, 1.0), 1.0),
        0x2591..=0x2593 => fill(r, (rune - 0x2590) as f32 * 0.25),
        0x2594 => fill(part(0.0, 0.0, 1.0, 0.125), 1.0),
        0x2595 => fill(part(0.875, 0.0, 0.125, 1.0), 1.0),
        0x2596..=0x259F => {
            // Cada bit é um quarto: cima-esquerda, cima-direita, baixo-esquerda, baixo-direita.
            let quarters = [0b0100, 0b1000, 0b0001, 0b1101, 0b1001, 0b0111, 0b1011, 0b0010, 0b0110, 0b1110][(rune - 0x2596) as usize];
            for (bit, (x, y)) in [(0.0, 0.0), (0.5, 0.0), (0.0, 0.5), (0.5, 0.5)].into_iter().enumerate() {
                if quarters >> bit & 1 == 1 {
                    fill(part(x, y, 0.5, 0.5), 1.0);
                }
            }
        }
        _ => {
            let Some((sides, width)) = box_sides(rune) else {
                let font = theme::mono(FONT);
                painter.text(r.center(), egui::Align2::CENTER_CENTER, char::from_u32(rune).unwrap_or(' '), font, color);
                return;
            };
            let snap = |v: f32| v.floor() + 0.5;
            let (x, y) = (snap(r.center().x), snap(r.center().y));
            let stroke = Stroke::new(width, color);
            let half = width / 2.0;
            let [left, right, up, down] = sides;
            if left || right {
                painter.hline(if left { r.left() } else { x - half }..=if right { r.right() } else { x + half }, y, stroke);
            }
            if up || down {
                painter.vline(x, if up { r.top() } else { y - half }..=if down { r.bottom() } else { y + half }, stroke);
            }
        }
    }
}

/// Para que lados uma linha de caixa vai: esquerda, direita, cima, baixo. E a grossura dela.
fn box_sides(rune: u32) -> Option<([bool; 4], f32)> {
    let sides = |s: &str| ["e", "d", "c", "b"].map(|side| s.contains(side));
    Some(match rune {
        0x2500 | 0x2504 | 0x2508 | 0x254C => (sides("ed"), 1.0),
        0x2501 | 0x2505 | 0x2509 | 0x254D => (sides("ed"), 2.0),
        0x2502 | 0x2506 | 0x250A | 0x254E => (sides("cb"), 1.0),
        0x2503 | 0x2507 | 0x250B | 0x254F => (sides("cb"), 2.0),
        0x250C..=0x254B => {
            let (first, name) = [(0x250C, "db"), (0x2510, "eb"), (0x2514, "dc"), (0x2518, "ec"), (0x251C, "dcb"), (0x2524, "ecb"), (0x252C, "edb"), (0x2534, "edc"), (0x253C, "edcb")]
                .into_iter()
                .rev()
                .find(|(start, _)| rune >= *start)?;
            let heavy = match first { 0x250C..0x251C => rune - first == 3, 0x253C => rune == 0x254B, _ => rune - first == 7 };
            (sides(name), if heavy { 2.0 } else { 1.0 })
        }
        0x2550 => (sides("ed"), 2.0),
        0x2551 => (sides("cb"), 2.0),
        0x2552..=0x2554 => (sides("db"), 2.0),
        0x2555..=0x2557 => (sides("eb"), 2.0),
        0x2558..=0x255A => (sides("dc"), 2.0),
        0x255B..=0x255D => (sides("ec"), 2.0),
        0x255E..=0x2560 => (sides("dcb"), 2.0),
        0x2561..=0x2563 => (sides("ecb"), 2.0),
        0x2564..=0x2566 => (sides("edb"), 2.0),
        0x2567..=0x2569 => (sides("edc"), 2.0),
        0x256A..=0x256C => (sides("edcb"), 2.0),
        0x256D => (sides("db"), 1.0),
        0x256E => (sides("eb"), 1.0),
        0x256F => (sides("ec"), 1.0),
        0x2570 => (sides("dc"), 1.0),
        0x2574 => (sides("e"), 1.0),
        0x2575 => (sides("c"), 1.0),
        0x2576 => (sides("d"), 1.0),
        0x2577 => (sides("b"), 1.0),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn start(command: &str) -> (Terminal, mpsc::Receiver<i32>) {
        let (send, receive) = mpsc::channel();
        let sink: Sink = Arc::new(move |notice| {
            if let Notice::Exited(code) = notice {
                let _ = send.send(code);
            }
        });
        (Terminal::start(Some(command), Path::new("/"), &[("AURORA_X".into(), "oi".into())], 80, 24, sink).unwrap(), receive)
    }

    #[test]
    fn roda_um_programa_e_conta_o_fim() {
        let (terminal, exit) = start("echo ação $AURORA_X; pwd; read x; echo veio $x; exit 3");
        terminal.write("tecla\r");
        assert_eq!(exit.recv_timeout(Duration::from_secs(10)).unwrap(), 3);
        for _ in 0..200 {
            if terminal.tail(50).contains("veio") {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let text = terminal.tail(50);
        assert!(text.contains("ação oi\n/\n") && text.contains("veio tecla"), "{text}");
        assert!(!terminal.is_running());
        terminal.print("\r\nfim\r\n");
        assert!(terminal.tail(5).ends_with("fim"));
    }

    #[test]
    fn encerra_os_filhos() {
        let (terminal, exit) = start("sleep 60 & sleep 60; echo nunca");
        std::thread::sleep(Duration::from_millis(100));
        terminal.kill(false);
        assert!(exit.recv_timeout(Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn teclas_e_mouse() {
        let none = TermMode::NONE;
        let code = |key, modifiers| key_code(key, modifiers, none);
        assert_eq!(code(Key::C, Modifiers::CTRL).unwrap(), "\x03");
        assert_eq!(code(Key::ArrowUp, Modifiers::NONE).unwrap(), "\x1b[A");
        assert_eq!(key_code(Key::ArrowUp, Modifiers::NONE, TermMode::APP_CURSOR).unwrap(), "\x1bOA");
        assert_eq!(code(Key::ArrowLeft, Modifiers::CTRL).unwrap(), "\x1b[1;5D");
        assert_eq!(code(Key::Enter, Modifiers::SHIFT).unwrap(), "\x1b\r");
        // AltGr chega como texto, e as letras também.
        assert_eq!(code(Key::Q, Modifiers::CTRL | Modifiers::ALT), None);
        assert_eq!(code(Key::A, Modifiers::NONE), None);
        assert_eq!(mouse_code(TermMode::SGR_MOUSE, 64, 0, 4, true), b"\x1b[<64;1;5M");
    }

    #[test]
    fn links_no_texto() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("a.rs"), "").unwrap();
        let (range, link) = link_at("ação --> a.rs:3:7", 10, Some(folder.path())).unwrap();
        assert!(range.contains(&10));
        assert!(matches!(link, Link::File(path, 3, 7) if path.ends_with("a.rs")));
        assert!(matches!(link_at("veja http://localhost:8000/.", 8, None).unwrap().1, Link::Url(u) if u == "http://localhost:8000/"));
        assert!(link_at("nada aqui", 3, None).is_none());
    }

    #[test]
    fn caixas_tem_os_lados_certos() {
        assert_eq!(box_sides(0x2518).unwrap(), ([true, false, true, false], 1.0));
        assert_eq!(box_sides(0x253C).unwrap().0, [true; 4]);
        assert_eq!(box_sides(0x256D).unwrap().0, [false, true, false, true]);
        assert!(box_sides(0x2571).is_none());
    }
}
