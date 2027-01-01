//! A tela do código: desenha as linhas que aparecem e cuida do teclado e do mouse.

use super::buffer::{Buffer, Kind, cell_width};
use super::document::{Document, Typing};
use super::syntax::Token;
use crate::core::css_colors;
use crate::core::diff::Mark;
use crate::link::lsp_models::Severity;
use crate::ui::theme::{self, Palette};
use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, Event, EventFilter, FontId, Galley, Id, Key, Modifiers, PointerButton, Pos2, Rect, Sense, Shape, Stroke,
    StrokeKind, Ui, Vec2, pos2,
    text::{CharIndex, LayoutJob, TextFormat},
    vec2,
};
use std::ops::Range;
use std::sync::Arc;

/// Uma linha maior que isto é desenhada só no pedaço que aparece.
const LONG_LINE: usize = 1000;
const SWATCH: f32 = 15.0;
const GUTTER: f32 = 66.0;
const BLINK: f64 = 0.53;

pub struct Style<'a> {
    pub font_size: f32,
    pub wrap: bool,
    pub typing: &'a Typing,
    /// A linha em que a depuração parou, e se é a do topo da pilha.
    pub paused: Option<(usize, bool)>,
    pub found: &'a [Range<usize>],
    pub found_current: Option<usize>,
    pub read_only: bool,
    /// Espaço livre embaixo, para a cápsula não cobrir a última linha.
    pub bottom: f32,
}

#[derive(Debug)]
pub enum Action {
    /// Uma letra entrou: pode abrir ou filtrar as sugestões.
    Typed(char),
    Erased,
    /// O cursor andou sem o texto mudar.
    Moved,
    Breakpoint(usize),
    Condition(usize),
    GitMark(usize),
    Color(css_colors::Match, Pos2),
    Definition(usize),
    /// O mouse parou numa posição do texto.
    Hover(usize, Pos2),
    HoverEnd,
    Context(Pos2),
    Escape,
}

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Reveal {
    #[default]
    None,
    Near,
    Center,
}

#[derive(Clone, Debug)]
enum Drag {
    None,
    Text(Range<usize>, u32),
    Lines(usize),
    Bar(f32),
}

/// Um lado do editor.
pub struct Pane {
    pub doc: Option<u64>,
    pub reveal: Reveal,
    pub focus: bool,
    /// A área do código no último quadro, sem a margem.
    pub area: Rect,
    pub row_height: f32,
    shown: Option<u64>,
    rows: Rows,
    star: Option<f32>,
    drag: Drag,
    clicks: (f64, Pos2, u32),
    blink: f64,
    preedit: String,
    hover: Option<(Pos2, f64, bool)>,
}

impl Default for Pane {
    fn default() -> Self {
        Self {
            doc: None,
            reveal: Reveal::None,
            focus: false,
            area: Rect::ZERO,
            row_height: 20.0,
            shown: None,
            rows: Rows::default(),
            star: None,
            drag: Drag::None,
            clicks: (0.0, Pos2::ZERO, 0),
            blink: 0.0,
            preedit: String::new(),
            hover: None,
        }
    }
}

/// Onde cada linha do texto cai na tela quando a quebra de linha está ligada.
#[derive(Default)]
struct Rows {
    key: (u64, u64, usize, usize),
    /// A linha e a posição em que cada linha da tela começa. Vazio sem quebra.
    list: Vec<(u32, u32)>,
    first: Vec<u32>,
    /// A maior linha, em colunas.
    widest: usize,
}

#[derive(Clone, Debug)]
struct Segment {
    line: usize,
    range: Range<usize>,
    first: bool,
}

impl Rows {
    fn update(&mut self, doc: &Document, columns: usize, tab: usize) {
        let key = (doc.id, doc.buffer.revision, columns, tab);
        if self.key == key && !(self.first.is_empty() && columns > 0) {
            return;
        }
        self.key = key;
        self.list.clear();
        self.first.clear();
        let buffer = &doc.buffer;
        if columns == 0 {
            let longest = (0..buffer.line_count()).max_by_key(|l| buffer.line_range(*l).len()).unwrap_or(0);
            self.widest = buffer.column(buffer.line_range(longest).end, tab);
            return;
        }
        for line in 0..buffer.line_count() {
            self.first.push(self.list.len() as u32);
            self.list.push((line as u32, 0));
            let text = buffer.line(line);
            if text.len() <= columns && !text.contains('\t') {
                continue;
            }
            breaks(text, columns, tab, |at| self.list.push((line as u32, at as u32)));
        }
    }

    fn count(&self, buffer: &Buffer) -> usize {
        if self.list.is_empty() { buffer.line_count() } else { self.list.len() }
    }

    fn segment(&self, buffer: &Buffer, row: usize) -> Segment {
        if self.list.is_empty() {
            return Segment { line: row, range: buffer.line_range(row), first: true };
        }
        let (line, start) = self.list[row];
        let whole = buffer.line_range(line as usize);
        let end = match self.list.get(row + 1) {
            Some((next, at)) if *next == line => whole.start + *at as usize,
            _ => whole.end,
        };
        Segment { line: line as usize, range: whole.start + start as usize..end, first: start == 0 }
    }

    fn row_of(&self, buffer: &Buffer, offset: usize) -> usize {
        let line = buffer.line_of(offset);
        if self.list.is_empty() {
            return line;
        }
        let first = self.first[line] as usize;
        let inside = (offset - buffer.line_range(line).start) as u32;
        let last = self.first.get(line + 1).map_or(self.list.len(), |f| *f as usize);
        first + self.list[first..last].partition_point(|(_, start)| *start <= inside) - 1
    }
}

/// Quebra depois do último espaço que cabe, ou no meio de uma palavra maior que a tela.
fn breaks(text: &str, columns: usize, tab: usize, mut add: impl FnMut(usize)) {
    let (mut column, mut start, mut space) = (0, 0, None);
    for (i, c) in text.char_indices() {
        let width = cell_width(c, column, tab);
        if column + width > columns && i > start {
            start = space.filter(|s| *s > start).unwrap_or(i);
            add(start);
            column = text[start..i].chars().fold(0, |column, c| column + cell_width(c, column, tab));
            space = None;
        }
        column += cell_width(c, column, tab);
        if c == ' ' || c == '\t' {
            space = Some(i + 1);
        }
    }
}

/// Um pedaço de linha pronto para desenhar e para achar posições.
struct Laid<'a> {
    galley: Arc<Galley>,
    text: &'a str,
    start: usize,
    /// Onde o pedaço começa, em pontos, quando a linha é longa demais para desenhar inteira.
    x: f32,
    tab: usize,
}

impl Laid<'_> {
    fn x_of(&self, offset: usize) -> f32 {
        let inside = offset.saturating_sub(self.start).min(self.text.len());
        let index = self.text[..self.text.floor_char_boundary(inside)].chars().fold(0, |column, c| column + glyphs(c, column, self.tab));
        self.x + self.galley.rows.first().map_or(0.0, |r| r.x_offset(CharIndex(index)))
    }

    fn offset_at(&self, x: f32) -> usize {
        let index = self.galley.rows.first().map_or(0, |r| r.char_at(x - self.x).0);
        let mut column = 0;
        for (i, c) in self.text.char_indices() {
            let width = glyphs(c, column, self.tab);
            // No meio de um Tab, vale o lado mais perto.
            if index < column + width.div_ceil(2) || (index < column + width && width == 1) {
                return self.start + i;
            }
            column += width;
        }
        self.start + self.text.len()
    }
}

fn glyphs(c: char, column: usize, tab: usize) -> usize {
    if c == '\t' { tab - column % tab } else { 1 }
}

fn token_style(token: Option<Token>, p: &Palette, size: f32) -> (FontId, Color32) {
    match token {
        None => (theme::mono(size), p.ink),
        Some(Token::Keyword) => (theme::font(theme::MONO_SEMIBOLD, size), p.keyword),
        Some(Token::Type) => (theme::font(theme::MONO_MEDIUM, size), p.kind),
        Some(Token::Function) => (theme::font(theme::MONO_MEDIUM, size), p.function),
        Some(Token::String) => (theme::mono(size), p.string),
        Some(Token::Number) => (theme::mono(size), p.number),
        Some(Token::Comment) => (theme::font(theme::COMMENT, size), p.muted),
        Some(Token::Punctuation) => (theme::mono(size), p.muted),
    }
}

/// O texto de um pedaço de linha com as cores. `colors` são os quadradinhos do CSS que começam nele.
pub fn colored(
    text: &str,
    inside: usize,
    spans: &[super::syntax::Span],
    colors: &[usize],
    size: f32,
    height: f32,
    tab: usize,
) -> LayoutJob {
    let p = theme::current();
    let mut job = LayoutJob { break_on_newline: false, ..Default::default() };
    job.wrap.max_width = f32::INFINITY;
    let mut cuts: Vec<usize> = vec![0, text.len()];
    let local = |at: u32| (at as usize).clamp(inside, inside + text.len()) - inside;
    cuts.extend(spans.iter().flat_map(|s| [local(s.start), local(s.end)]));
    cuts.extend(colors);
    cuts.sort_unstable();
    cuts.dedup();
    let mut column = 0;
    let mut shown = String::new();
    for pair in cuts.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        if !text.is_char_boundary(from) || !text.is_char_boundary(to) {
            continue;
        }
        let at = (inside + from) as u32;
        let token = spans.iter().find(|s| s.start <= at && at < s.end).map(|s| s.token);
        let (font_id, color) = token_style(token, p, size);
        shown.clear();
        for c in text[from..to].chars() {
            let width = glyphs(c, column, tab);
            if c == '\t' { shown.extend(std::iter::repeat_n(' ', width)) } else { shown.push(if c.is_control() { '·' } else { c }) }
            column += width;
        }
        let space = if colors.contains(&from) { SWATCH * size / 14.0 } else { 0.0 };
        job.append(&shown, space, TextFormat { font_id, color, line_height: Some(height), ..Default::default() });
    }
    job
}

struct Screen<'a> {
    style: &'a Style<'a>,
    /// O canto do código, já com a rolagem.
    origin: Pos2,
    height: f32,
    cell: f32,
    view: Rect,
}

impl Screen<'_> {
    fn lay<'d>(&self, ui: &Ui, doc: &'d Document, segment: &Segment) -> Laid<'d> {
        let buffer = &doc.buffer;
        let tab = self.style.typing.tab;
        let line_start = buffer.line_range(segment.line).start;
        let (mut range, mut x) = (segment.range.clone(), 0.0);
        if !self.style.wrap && range.len() > LONG_LINE {
            let first = ((self.view.left() - self.origin.x) / self.cell).max(0.0) as usize;
            let first = first.saturating_sub(20) / tab * tab;
            let last = first + (self.view.width() / self.cell) as usize + 60;
            range = buffer.offset_at(segment.line, first, tab)..buffer.offset_at(segment.line, last, tab);
            x = buffer.column(range.start, tab) as f32 * self.cell;
        }
        let text = &buffer.text()[range.clone()];
        let spans = doc.highlighter.as_ref().map_or(&[][..], |h| h.spans(segment.line));
        let from = doc.colors.partition_point(|c| c.range.start < range.start);
        let colors: Vec<usize> =
            doc.colors[from..].iter().take_while(|c| c.range.start < range.end).map(|c| c.range.start - range.start).collect();
        let job = colored(text, range.start - line_start, spans, &colors, self.style.font_size, self.height, tab);
        Laid { galley: ui.painter().layout_job(job), text, start: range.start, x, tab }
    }
}

pub fn row_height(font_size: f32) -> f32 {
    (font_size * 1.55).round()
}

pub fn show(ui: &mut Ui, id: Id, pane: &mut Pane, doc: &mut Document, style: &Style) -> Vec<Action> {
    let mut actions = Vec::new();
    let p = theme::current();
    let rect = ui.available_rect_before_wrap();
    let response = ui.interact(rect, id, Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::MultilineTextInput, true, format!("Editor de {}", doc.name())));
    let scale = style.font_size / 14.0;
    let gutter = (GUTTER * scale).round();
    let code = Rect::from_min_max(pos2(rect.left() + gutter, rect.top()), rect.max);
    let height = row_height(style.font_size);
    let cell = ui.fonts_mut(|f| f.glyph_width(&theme::mono(style.font_size), '0'));
    (pane.area, pane.row_height) = (code, height);

    let changed_doc = pane.shown != Some(doc.id);
    if changed_doc {
        pane.shown = Some(doc.id);
        pane.star = None;
        pane.drag = Drag::None;
        pane.preedit.clear();
    }
    if pane.focus {
        pane.focus = false;
        response.request_focus();
    }
    let focused = response.has_focus();
    if focused {
        let filter = EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true };
        ui.memory_mut(|m| m.set_focus_lock_filter(id_of(&response), filter));
    }

    let columns = if style.wrap { (((code.width() - 24.0) / cell) as usize).max(20) } else { 0 };
    pane.rows.update(doc, columns, style.typing.tab);
    let before = (doc.buffer.caret, doc.buffer.anchor, doc.buffer.revision);

    // Teclado
    if focused {
        let page = ((rect.height() - style.bottom) / height).floor().max(2.0) as isize - 1;
        keyboard(ui, id_of(&response), pane, doc, style, page, &mut actions);
    }

    // Mouse
    let screen = |doc: &Document| Screen {
        style,
        origin: pos2(code.left() - doc.scroll.x, rect.top() + 8.0 - doc.scroll.y),
        height,
        cell,
        view: code,
    };
    pane.rows.update(doc, columns, style.typing.tab);
    let offset_at = |ui: &Ui, pane: &Pane, doc: &Document, pos: Pos2| {
        let s = screen(doc);
        let row = ((pos.y - s.origin.y) / height).floor().max(0.0) as usize;
        let count = pane.rows.count(&doc.buffer);
        if row >= count {
            return doc.buffer.len();
        }
        let segment = pane.rows.segment(&doc.buffer, row);
        let laid = s.lay(ui, doc, &segment);
        let offset = laid.offset_at(pos.x - s.origin.x);
        // O fim de uma linha quebrada é o começo da outra: fica na que foi clicada.
        let wrapped = offset == segment.range.end && offset < doc.buffer.line_range(segment.line).end;
        if wrapped { doc.buffer.previous(offset) } else { offset }
    };
    let pointer = ui.input(|i| i.pointer.latest_pos()).filter(|_| response.contains_pointer() || response.dragged());
    let over_bar = |pos: Pos2| pos.x > rect.right() - 12.0;
    let line_at = |pane: &Pane, doc: &Document, pos: Pos2| {
        let row = ((pos.y - screen(doc).origin.y) / height).floor();
        (row >= 0.0 && (row as usize) < pane.rows.count(&doc.buffer)).then(|| pane.rows.segment(&doc.buffer, row as usize).line)
    };
    let content = pane.rows.count(&doc.buffer) as f32 * height + 16.0 + style.bottom;
    let max_scroll = vec2(if style.wrap { 0.0 } else { (pane.rows.widest as f32 * cell + 60.0 - code.width()).max(0.0) }, (content - rect.height()).max(0.0));
    let track = (rect.height() - 8.0).max(1.0);
    let handle = (rect.height() / content.max(1.0) * track).clamp(30.0, track);
    let (shift, command) = ui.input(|i| (i.modifiers.shift, i.modifiers.command));

    let pressed = ui.input(|i| i.pointer.button_pressed(PointerButton::Primary)) && response.is_pointer_button_down_on();
    if pressed && let Some(pos) = pointer {
        response.request_focus();
        ui.memory_mut(|m| m.interrupt_ime());
        pane.blink = ui.input(|i| i.time);
        if over_bar(pos) && max_scroll.y > 0.0 {
            let top = rect.top() + 4.0 + doc.scroll.y / max_scroll.y * (track - handle);
            pane.drag = Drag::Bar(if (top..top + handle).contains(&pos.y) { pos.y - top } else { handle / 2.0 });
        } else if pos.x < code.left() {
            if let Some(line) = line_at(pane, doc, pos) {
                let mark = rect.left() + gutter - 7.0 * scale;
                if (mark - 5.0..mark + 8.0).contains(&pos.x) && doc.marks.contains_key(&line) {
                    actions.push(Action::GitMark(line));
                } else if doc.is_php() && pos.x <= rect.left() + 42.0 * scale {
                    actions.push(Action::Breakpoint(line));
                } else {
                    let range = doc.buffer.line_range(line);
                    doc.buffer.select(range.start, (range.end + 1).min(doc.buffer.len()));
                    pane.drag = Drag::Lines(line);
                }
            }
        } else {
            let offset = offset_at(ui, pane, doc, pos);
            let time = ui.input(|i| i.time);
            let again = time - pane.clicks.0 < 0.4 && pane.clicks.1.distance(pos) < 5.0;
            pane.clicks = (time, pos, if again { pane.clicks.2 % 3 + 1 } else { 1 });
            if let Some(color) = swatch_at(ui, pane, doc, &screen(doc), pos) {
                actions.push(Action::Color(color, pos));
            } else if command && !shift {
                doc.buffer.move_to(offset, false);
                actions.push(Action::Definition(offset));
            } else {
                let range = match pane.clicks.2 {
                    1 => offset..offset,
                    2 => doc.buffer.token_at(offset),
                    _ => {
                        let line = doc.buffer.line_range(doc.buffer.line_of(offset));
                        line.start..(line.end + 1).min(doc.buffer.len())
                    }
                };
                if shift {
                    doc.buffer.move_to(offset, true);
                    pane.drag = Drag::Text(doc.buffer.anchor..doc.buffer.anchor, 1);
                } else {
                    doc.buffer.select(range.start, range.end);
                    pane.drag = Drag::Text(range, pane.clicks.2);
                }
            }
        }
    }
    if let Some(pos) = pointer.filter(|_| ui.input(|i| i.pointer.primary_down())) {
        match pane.drag.clone() {
            Drag::Bar(grab) => {
                let travel = (track - handle).max(1.0);
                doc.scroll.y = ((pos.y - grab - rect.top() - 4.0) / travel).clamp(0.0, 1.0) * max_scroll.y;
            }
            Drag::Text(from, clicks) if !pressed => {
                let offset = offset_at(ui, pane, doc, pos);
                let to = match clicks {
                    1 => offset..offset,
                    2 => doc.buffer.token_at(offset),
                    _ => {
                        let line = doc.buffer.line_range(doc.buffer.line_of(offset));
                        line.start..(line.end + 1).min(doc.buffer.len())
                    }
                };
                let (anchor, caret) = if to.start < from.start { (from.end, to.start) } else { (from.start, to.end.max(from.end)) };
                if (anchor, caret) != (doc.buffer.anchor, doc.buffer.caret) {
                    doc.buffer.select(anchor, caret);
                }
            }
            Drag::Lines(from) if !pressed => {
                let line = line_at(pane, doc, pos).unwrap_or(if pos.y < rect.top() { 0 } else { doc.buffer.line_count() - 1 });
                let (first, last) = (doc.buffer.line_range(from.min(line)), doc.buffer.line_range(from.max(line)));
                let end = (last.end + 1).min(doc.buffer.len());
                let (anchor, caret) = if line < from { (end, first.start) } else { (first.start, end) };
                doc.buffer.select(anchor, caret);
            }
            _ => {}
        }
        // Arrastar para fora rola, mais depressa quanto mais longe.
        if matches!(pane.drag, Drag::Text(..) | Drag::Lines(_)) {
            let over = |v: f32, low: f32, high: f32| (v - high).max(0.0) + (v - low).min(0.0);
            let push = vec2(over(pos.x, code.left(), code.right()), over(pos.y, rect.top(), rect.bottom() - style.bottom * 0.5));
            if push != Vec2::ZERO && matches!(pane.drag, Drag::Text(..)) || push.y != 0.0 {
                doc.scroll += push * 0.25;
                ui.ctx().request_repaint();
            }
        }
    }
    if ui.input(|i| i.pointer.primary_released()) && !matches!(pane.drag, Drag::None) {
        if matches!(pane.drag, Drag::Text(..) | Drag::Lines(_)) && doc.buffer.has_selection() {
            let text = doc.buffer.selected().to_owned();
            ui.send_cmd(egui::OutputCommand::TextSelectionSettled(text));
        }
        pane.drag = Drag::None;
    }
    if response.secondary_clicked()
        && let Some(pos) = response.interact_pointer_pos()
    {
        response.request_focus();
        if pos.x < code.left() {
            if doc.is_php()
                && let Some(line) = line_at(pane, doc, pos)
            {
                actions.push(Action::Condition(line));
            }
        } else {
            let offset = offset_at(ui, pane, doc, pos);
            let selection = doc.buffer.selection();
            if selection.is_empty() || !selection.contains(&offset) {
                doc.buffer.move_to(offset, false);
            }
            actions.push(Action::Context(pos));
        }
    }
    let middle = ui.input(|i| i.events.iter().find_map(|e| if let Event::MiddleClickPaste { pos, text } = e { Some((*pos, text.clone())) } else { None }));
    if let Some((pos, text)) = middle
        && code.contains(pos)
        && response.contains_pointer()
        && !style.read_only
    {
        response.request_focus();
        let offset = offset_at(ui, pane, doc, pos);
        doc.buffer.move_to(offset, false);
        doc.replace_selection(&text.replace("\r\n", "\n"), Kind::Other);
    }

    // Rolagem
    if response.contains_pointer() {
        let delta = ui.input(|i| i.smooth_scroll_delta());
        doc.scroll -= if shift && delta.x == 0.0 { vec2(delta.y, 0.0) } else { delta };
    }
    pane.rows.update(doc, columns, style.typing.tab);
    let now = (doc.buffer.caret, doc.buffer.anchor, doc.buffer.revision);
    let moved = now != before;
    if moved {
        pane.blink = ui.input(|i| i.time);
        doc.caret_moved();
        if matches!(pane.drag, Drag::None) && pane.reveal == Reveal::None {
            pane.reveal = Reveal::Near;
        }
        if now.2 == before.2 {
            actions.push(Action::Moved);
        }
    }
    let count = pane.rows.count(&doc.buffer);
    let max_scroll = vec2(max_scroll.x.max(0.0), (count as f32 * height + 16.0 + style.bottom - rect.height()).max(0.0));
    let caret_row = pane.rows.row_of(&doc.buffer, doc.buffer.caret);
    if pane.reveal != Reveal::None {
        let top = caret_row as f32 * height + 8.0;
        let visible = rect.height() - style.bottom;
        if pane.reveal == Reveal::Center && !(doc.scroll.y + height..doc.scroll.y + visible - height * 2.0).contains(&top) {
            doc.scroll.y = top - visible / 2.0;
        }
        doc.scroll.y = doc.scroll.y.min(top - height).max(top + height * 2.0 - visible);
        if !style.wrap {
            let x = {
                let s = screen(doc);
                s.lay(ui, doc, &pane.rows.segment(&doc.buffer, caret_row)).x_of(doc.buffer.caret)
            };
            doc.scroll.x = doc.scroll.x.min(x - cell * 4.0).max(x + cell * 6.0 - code.width());
        }
        pane.reveal = Reveal::None;
        ui.ctx().request_repaint();
    }
    let wide = if style.wrap { 0.0 } else { (pane.rows.widest as f32 * cell + 60.0 - code.width()).max(0.0) };
    doc.scroll = vec2(doc.scroll.x.clamp(0.0, wide), doc.scroll.y.clamp(0.0, max_scroll.y));

    // Desenho
    let s = screen(doc);
    let first = ((rect.top() - s.origin.y) / height).floor().max(0.0) as usize;
    let last = (((rect.bottom() - s.origin.y) / height).ceil().max(0.0) as usize).min(count);
    doc.refresh(pane.rows.segment(&doc.buffer, last.saturating_sub(1)).line);
    if !doc.highlighted && doc.highlighter.is_some() {
        ui.ctx().request_repaint();
    }
    let painter = ui.painter_at(rect);
    let inside = ui.painter_at(code);
    let selection = doc.buffer.selection();
    let caret_line = doc.buffer.line_of(doc.buffer.caret);
    let mut visible = Vec::new();
    for row in first..last {
        let segment = pane.rows.segment(&doc.buffer, row);
        let laid = s.lay(ui, doc, &segment);
        visible.push((s.origin.y + row as f32 * height, segment, laid));
    }

    let band = |range: &Range<usize>, segment: &Segment, laid: &Laid, y: f32, newline: bool| -> Option<Rect> {
        let (from, to) = (range.start.max(segment.range.start), range.end.min(segment.range.end));
        let past = newline && range.start <= segment.range.end && range.end > segment.range.end;
        if from > to || (from == to && !past) {
            return None;
        }
        let right = laid.x_of(to) + if past { cell * 0.6 } else { 0.0 };
        Some(Rect::from_min_max(pos2(s.origin.x + laid.x_of(from), y), pos2(s.origin.x + right, y + height)))
    };
    for (y, segment, laid) in &visible {
        if let Some((line, top)) = style.paused
            && line == segment.line
        {
            let fill = if top { p.accent.gamma_multiply(0.28) } else { p.tint };
            painter.rect_filled(Rect::from_min_size(pos2(code.left() - 4.0, *y), vec2(code.width(), height)), 4.0, fill);
        }
        if !selection.is_empty()
            && let Some(r) = band(&selection, segment, laid, *y, true)
        {
            inside.rect_filled(r, 2.0, p.selection);
        }
        let from = style.found.partition_point(|m| m.end <= segment.range.start);
        for (i, found) in style.found[from..].iter().enumerate().take_while(|(_, m)| m.start < segment.range.end.max(segment.range.start + 1)) {
            if let Some(r) = band(found, segment, laid, *y, false) {
                let current = style.found_current == Some(from + i);
                inside.rect_filled(r, 3.0, if current { p.accent.gamma_multiply(0.45) } else { p.find });
                inside.rect_stroke(r, 3.0, Stroke::new(1.0, if current { p.accent } else { p.find_border }), StrokeKind::Inside);
            }
        }
    }
    for (y, segment, laid) in &visible {
        inside.galley(pos2(s.origin.x + laid.x, *y), laid.galley.clone(), p.ink);
        let from = doc.colors.partition_point(|c| c.range.start < segment.range.start);
        for color in doc.colors[from..].iter().take_while(|c| c.range.start < segment.range.end) {
            let size = (style.font_size * 0.75).round();
            let x = s.origin.x + laid.x_of(color.range.start) - size - 3.0 * scale;
            paint_swatch(&inside, Rect::from_min_size(pos2(x, y + (height - size) / 2.0), Vec2::splat(size)), color.color);
        }
        for problem in &doc.problems {
            let mut range = problem.range.clone();
            if range.end <= segment.range.start && !range.is_empty() || range.start > segment.range.end {
                continue;
            }
            if range.is_empty() {
                range.end = range.start + 1;
            }
            if let Some(r) = band(&range, segment, laid, *y, range.start == segment.range.end) {
                wave(&inside, r, severity_color(problem.severity));
            }
        }
    }
    if command && let Some(pos) = pointer.filter(|pos| code.contains(*pos) && !over_bar(*pos)) {
        let offset = offset_at(ui, pane, doc, pos);
        let word = doc.buffer.word_at(offset);
        for (y, segment, laid) in &visible {
            if let Some(r) = (word.start < word.end).then(|| band(&word, segment, laid, *y, false)).flatten() {
                inside.hline(r.x_range(), r.bottom() - 3.0, Stroke::new(1.0, p.accent));
                ui.set_cursor_icon(CursorIcon::PointingHand);
            }
        }
    }

    // O cursor
    let caret_laid = s.lay(ui, doc, &pane.rows.segment(&doc.buffer, caret_row));
    let caret_at = pos2(s.origin.x + caret_laid.x_of(doc.buffer.caret), s.origin.y + caret_row as f32 * height);
    let caret_rect = Rect::from_min_size(caret_at + vec2(-1.0, height * 0.12), vec2(2.0, height * 0.76));
    if focused {
        let elapsed = ui.input(|i| i.time) - pane.blink;
        let window = ui.input(|i| i.focused);
        if window && (elapsed / BLINK) as u64 % 2 == 0 {
            inside.rect_filled(caret_rect, 1.0, p.accent);
        }
        if window {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(BLINK - elapsed.max(0.0) % BLINK + 0.005));
        }
        if !pane.preedit.is_empty() {
            let galley = inside.layout_no_wrap(pane.preedit.clone(), theme::mono(style.font_size), p.ink);
            let r = Rect::from_min_size(caret_at, vec2(galley.size().x, height));
            inside.rect_filled(r, 2.0, p.pop);
            inside.hline(r.x_range(), r.bottom() - 3.0, Stroke::new(1.0, p.accent));
            inside.galley(caret_at + vec2(0.0, (height - galley.size().y) / 2.0), galley, p.ink);
        }
        ui.output_mut(|o| {
            o.mutable_text_under_cursor = true;
            o.ime = Some(egui::output::IMEOutput {
                purpose: egui::IMEPurpose::Normal,
                rect: code,
                cursor_rect: caret_rect,
                should_interrupt_composition: false,
            });
        });
    }

    paint_gutter(ui, &painter, rect, scale, pane, doc, &s, &visible, caret_line, pointer);
    paint_bars(&painter, rect, doc, style, max_scroll, track, handle, pointer.is_some_and(over_bar) || matches!(pane.drag, Drag::Bar(_)));
    if wide > 0.0 {
        let track = code.width() - 16.0;
        let handle = (code.width() / (code.width() + wide) * track).max(30.0);
        let x = code.left() + doc.scroll.x / wide * (track - handle);
        let bar = Rect::from_min_size(pos2(x, rect.bottom() - 6.0), vec2(handle, 3.0));
        if doc.scroll.x > 0.0 {
            painter.rect_filled(bar, 2.0, p.faint.gamma_multiply(0.35));
        }
    }

    // O mouse parado
    if let Some(pos) = pointer.filter(|pos| response.hovered() && code.contains(*pos) && !over_bar(*pos)) {
        let time = ui.input(|i| i.time);
        if swatch_at(ui, pane, doc, &s, pos).is_some() {
            ui.set_cursor_icon(CursorIcon::PointingHand);
        } else if !command {
            ui.set_cursor_icon(CursorIcon::Text);
        }
        match &mut pane.hover {
            Some((at, since, told)) if at.distance(pos) < 2.0 => {
                let wait = 0.45 - (time - *since);
                if !*told && wait <= 0.0 && !ui.input(|i| i.pointer.any_down()) {
                    *told = true;
                    let row = ((pos.y - s.origin.y) / height).floor() as usize;
                    if let Some((_, segment, laid)) = visible.iter().find(|(y, ..)| (*y..y + height).contains(&pos.y))
                        && row < count
                        && pos.x - s.origin.x <= laid.x_of(segment.range.end) + cell
                    {
                        let offset = laid.offset_at(pos.x - s.origin.x - cell * 0.5);
                        actions.push(Action::Hover(offset, pos));
                    }
                } else if !*told {
                    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(wait.max(0.01)));
                }
            }
            hover => {
                if hover.as_ref().is_some_and(|h| h.2) {
                    actions.push(Action::HoverEnd);
                }
                *hover = Some((pos, time, false));
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(460));
            }
        }
    } else if pane.hover.take().is_some_and(|h| h.2) {
        actions.push(Action::HoverEnd);
    }
    actions
}

fn id_of(response: &egui::Response) -> Id {
    response.id
}

/// Onde uma posição do texto aparece, para pôr uma janelinha perto. A base da linha.
pub fn place(ui: &Ui, pane: &Pane, doc: &Document, style: &Style, offset: usize) -> Pos2 {
    let height = row_height(style.font_size);
    let cell = ui.fonts_mut(|f| f.glyph_width(&theme::mono(style.font_size), '0'));
    let origin = pos2(pane.area.left() - doc.scroll.x, pane.area.top() + 8.0 - doc.scroll.y);
    let screen = Screen { style, origin, height, cell, view: pane.area };
    let row = pane.rows.row_of(&doc.buffer, offset.min(doc.buffer.len())).min(pane.rows.count(&doc.buffer) - 1);
    let laid = screen.lay(ui, doc, &pane.rows.segment(&doc.buffer, row));
    pos2(origin.x + laid.x_of(offset), origin.y + (row + 1) as f32 * height)
}

fn swatch_at(ui: &Ui, pane: &Pane, doc: &Document, s: &Screen, pos: Pos2) -> Option<css_colors::Match> {
    if doc.colors.is_empty() {
        return None;
    }
    let row = ((pos.y - s.origin.y) / s.height).floor();
    if row < 0.0 || row as usize >= pane.rows.count(&doc.buffer) {
        return None;
    }
    let segment = pane.rows.segment(&doc.buffer, row as usize);
    let laid = s.lay(ui, doc, &segment);
    let width = SWATCH * s.style.font_size / 14.0;
    doc.colors.iter().filter(|c| segment.range.contains(&c.range.start)).find_map(|c| {
        let x = s.origin.x + laid.x_of(c.range.start);
        (x - width..x).contains(&pos.x).then(|| c.clone())
    })
}

pub fn severity_color(severity: Severity) -> Color32 {
    let p = theme::current();
    match severity {
        Severity::Error => p.error,
        Severity::Warning => p.number,
        _ => p.accent,
    }
}

fn wave(painter: &egui::Painter, r: Rect, color: Color32) {
    let y = r.bottom() - 3.0;
    let right = r.right().max(r.left() + 6.0).min(painter.clip_rect().right());
    let mut points = Vec::new();
    let mut x = r.left().max(painter.clip_rect().left());
    while x <= right {
        points.push(pos2(x, y + if points.len() % 2 == 0 { 1.0 } else { -1.0 }));
        x += 2.5;
    }
    painter.add(Shape::line(points, Stroke::new(1.2, color)));
}

pub fn paint_swatch(painter: &egui::Painter, r: Rect, color: css_colors::Color) {
    let p = theme::current();
    if color.a < 1.0 {
        let half = r.size() / 2.0;
        painter.rect_filled(r, 2.0, p.checker[0]);
        painter.rect_filled(Rect::from_min_size(r.min, half), 1.0, p.checker[1]);
        painter.rect_filled(Rect::from_min_size(r.center(), half), 1.0, p.checker[1]);
    }
    painter.rect_filled(r, 2.5, Color32::from_rgba_unmultiplied(color.r, color.g, color.b, (color.a * 255.0).round() as u8));
    painter.rect_stroke(r, 2.5, Stroke::new(1.0, p.ink.gamma_multiply(0.35)), StrokeKind::Inside);
}

fn star(center: Pos2, radius: f32, color: Color32) -> Shape {
    let waist = radius * 0.34;
    let points = (0..8)
        .map(|i| {
            let angle = std::f32::consts::FRAC_PI_4 * i as f32;
            let r = if i % 2 == 0 { radius } else { waist };
            center + vec2(angle.sin() * r, -angle.cos() * r)
        })
        .collect();
    Shape::Path(egui::epaint::PathShape { points, closed: true, fill: color, stroke: Stroke::NONE.into() })
}

#[allow(clippy::too_many_arguments)]
fn paint_gutter(
    ui: &Ui,
    painter: &egui::Painter,
    rect: Rect,
    scale: f32,
    pane: &mut Pane,
    doc: &Document,
    s: &Screen,
    visible: &[(f32, Segment, Laid)],
    caret_line: usize,
    pointer: Option<Pos2>,
) {
    let p = theme::current();
    let at = |x: f32| rect.left() + x * scale;
    let hovered = pointer.filter(|pos| doc.is_php() && pos.x <= at(42.0) && pos.x >= rect.left());
    for (y, segment, _) in visible {
        let middle = y + s.height / 2.0;
        if let Some(mark) = doc.marks.get(&segment.line) {
            let x = at(GUTTER - 7.0);
            match mark {
                Mark::DeletedAbove if segment.first => {
                    let size = 4.0 * scale;
                    let points = vec![pos2(x - 1.0, y - size), pos2(x - 1.0 + size, *y), pos2(x - 1.0, y + size)];
                    painter.add(Shape::convex_polygon(points, p.error, Stroke::NONE));
                }
                Mark::DeletedAbove => {}
                kind => {
                    let color = if *kind == Mark::Added { p.string } else { p.function };
                    painter.rect_filled(Rect::from_min_size(pos2(x, *y), vec2(2.5, s.height)), 0.0, color);
                }
            }
        }
        if !segment.first {
            continue;
        }
        let active = segment.line == caret_line;
        let font = if active { theme::font(theme::MONO_SEMIBOLD, 11.5 * scale) } else { theme::mono(11.5 * scale) };
        let color = if active { p.ink } else { p.faint };
        painter.text(pos2(at(40.0), middle), egui::Align2::RIGHT_CENTER, segment.line + 1, font, color);
        let point = doc.breakpoints.get(&(segment.line as u32 + 1));
        if let Some(condition) = point {
            painter.circle_filled(pos2(at(9.0), middle), 4.0 * scale, p.error);
            if !condition.is_empty() {
                let bar = |y: f32| painter.hline(at(9.0) - 2.0 * scale..=at(9.0) + 2.0 * scale, middle + y * scale, Stroke::new(1.0, p.sheet));
                bar(-1.0);
                bar(1.2);
            }
        } else if hovered.is_some_and(|pos| (*y..y + s.height).contains(&pos.y)) {
            painter.circle_filled(pos2(at(9.0), middle), 4.0 * scale, p.faint.gamma_multiply(0.5));
        }
    }
    if hovered.is_some() {
        ui.set_cursor_icon(CursorIcon::PointingHand);
    }

    // O fio desce do topo até a linha do cursor e chega nela devagar.
    let row = pane.rows.row_of(&doc.buffer, doc.buffer.line_range(caret_line).start);
    let target = row as f32 * s.height + s.height / 2.0;
    let current = pane.star.unwrap_or(target);
    let step = 1.0 - (1.0f32 - 0.22).powf(ui.input(|i| i.stable_dt).min(0.05) * 60.0);
    let next = if (target - current).abs() < 0.5 { target } else { current + (target - current) * step };
    pane.star = Some(next);
    if next != target {
        ui.ctx().request_repaint();
    }
    let end = s.origin.y + next;
    let x = at(52.0);
    let thread = Stroke::new(1.5, p.accent);
    if end > rect.top() {
        painter.vline(x, rect.top()..=(end - 5.0 * scale).min(rect.bottom()), thread);
        painter.add(star(pos2(x, end), 6.0 * scale, p.accent));
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_bars(painter: &egui::Painter, rect: Rect, doc: &Document, style: &Style, max: Vec2, track: f32, handle: f32, active: bool) {
    let p = theme::current();
    if max.y <= 0.0 {
        return;
    }
    let lines = doc.buffer.line_count() as f32;
    let mark = |line: usize, color: Color32| {
        let y = rect.top() + 4.0 + line as f32 / lines * track;
        painter.rect_filled(Rect::from_min_size(pos2(rect.right() - 10.0, y), vec2(7.0, 2.0)), 1.0, color);
    };
    for found in style.found.iter().take(1000) {
        mark(doc.buffer.line_of(found.start.min(doc.buffer.len())), p.find_border);
    }
    for problem in &doc.problems {
        if matches!(problem.severity, Severity::Error | Severity::Warning) {
            mark(doc.buffer.line_of(problem.range.start.min(doc.buffer.len())), severity_color(problem.severity));
        }
    }
    let width = if active { 7.0 } else { 4.0 };
    let top = rect.top() + 4.0 + doc.scroll.y / max.y * (track - handle);
    let bar = Rect::from_min_size(pos2(rect.right() - width - 3.0, top), vec2(width, handle));
    painter.rect_filled(bar, CornerRadius::same(4), p.faint.gamma_multiply(if active { 0.7 } else { 0.35 }));
}

fn keyboard(ui: &mut Ui, id: Id, pane: &mut Pane, doc: &mut Document, style: &Style, page: isize, actions: &mut Vec<Action>) {
    let events = ui.input(|i| i.events.clone());
    let tab = style.typing.tab;
    let owns_ime = ui.memory(|m| m.owns_ime_events(id));
    for event in events {
        match event {
            Event::Copy => copy(ui, doc, false),
            Event::Cut if !style.read_only => {
                copy(ui, doc, true);
                actions.push(Action::Erased);
            }
            Event::Paste(text) if !style.read_only => {
                doc.replace_selection(&text.replace("\r\n", "\n").replace('\r', "\n"), Kind::Other);
                actions.push(Action::Moved);
            }
            Event::Text(text) if !style.read_only && !text.is_empty() && text != "\n" && text != "\r" => {
                doc.type_text(&text, style.typing);
                actions.extend(text.chars().next_back().map(Action::Typed));
            }
            Event::Ime(ime) if owns_ime && !style.read_only => match ime {
                egui::ImeEvent::Preedit { text, .. } => pane.preedit = text,
                egui::ImeEvent::Commit(text) => {
                    pane.preedit.clear();
                    if !text.is_empty() && text != "\n" && text != "\r" {
                        doc.type_text(&text, style.typing);
                        actions.extend(text.chars().next_back().map(Action::Typed));
                    }
                }
                _ => {}
            },
            Event::Key { key, pressed: true, modifiers, .. } => {
                key_down(ui, pane, doc, style, page, tab, key, modifiers, actions);
            }
            _ => {}
        }
    }
}

fn copy(ui: &Ui, doc: &mut Document, cut: bool) {
    // Sem seleção, vale a linha inteira, como no VS Code.
    if !doc.buffer.has_selection() {
        let line = doc.buffer.line_range(doc.buffer.line_of(doc.buffer.caret));
        ui.copy_text(format!("{}\n", &doc.buffer.text()[line]));
        if cut {
            doc.delete_lines();
        }
        return;
    }
    ui.copy_text(doc.buffer.selected().to_owned());
    if cut {
        doc.replace_selection("", Kind::Other);
    }
}

#[allow(clippy::too_many_arguments)]
fn key_down(
    ui: &Ui,
    pane: &mut Pane,
    doc: &mut Document,
    style: &Style,
    page: isize,
    tab: usize,
    key: Key,
    modifiers: Modifiers,
    actions: &mut Vec<Action>,
) {
    let (shift, ctrl, alt) = (modifiers.shift, modifiers.command, modifiers.alt);
    let caret = doc.buffer.caret;
    let selection = doc.buffer.selection();
    if alt {
        return;
    }
    match key {
        Key::ArrowLeft if !shift && !ctrl && !selection.is_empty() => doc.buffer.move_to(selection.start, false),
        Key::ArrowRight if !shift && !ctrl && !selection.is_empty() => doc.buffer.move_to(selection.end, false),
        Key::ArrowLeft => {
            let to = if ctrl { doc.buffer.word_left(caret) } else { doc.buffer.previous(caret) };
            doc.buffer.move_to(to, shift);
        }
        Key::ArrowRight => {
            let to = if ctrl { doc.buffer.word_right(caret) } else { doc.buffer.next(caret) };
            doc.buffer.move_to(to, shift);
        }
        Key::ArrowUp | Key::ArrowDown if ctrl => {
            doc.scroll.y += if key == Key::ArrowUp { -pane.row_height } else { pane.row_height };
        }
        Key::ArrowUp => vertical(pane, doc, -1, shift, tab),
        Key::ArrowDown => vertical(pane, doc, 1, shift, tab),
        Key::PageUp if !ctrl => vertical(pane, doc, -page, shift, tab),
        Key::PageDown if !ctrl => vertical(pane, doc, page, shift, tab),
        Key::Home => {
            let to = if ctrl { 0 } else { doc.buffer.home(caret) };
            doc.buffer.move_to(to, shift);
        }
        Key::End => {
            let to = if ctrl { doc.buffer.len() } else { doc.buffer.line_range(doc.buffer.line_of(caret)).end };
            doc.buffer.move_to(to, shift);
        }
        Key::A if ctrl && !shift => {
            doc.buffer.select(0, doc.buffer.len());
            // Selecionar tudo não leva a tela para o fim.
            pane.reveal = Reveal::None;
            pane.blink = ui.input(|i| i.time);
        }
        Key::L if ctrl && !shift => {
            let (first, last) = (doc.buffer.line_of(selection.start), doc.buffer.line_of(selection.end));
            let end = (doc.buffer.line_range(last).end + 1).min(doc.buffer.len());
            doc.buffer.select(doc.buffer.line_range(first).start, end);
        }
        Key::Escape => {
            doc.end_snippet();
            if doc.buffer.has_selection() {
                doc.buffer.move_to(caret, false);
            }
            actions.push(Action::Escape);
        }
        _ if style.read_only => {}
        Key::Z if ctrl => {
            if shift { doc.redo() } else { doc.undo() }
            actions.push(Action::Moved);
        }
        Key::Y if ctrl => {
            doc.redo();
            actions.push(Action::Moved);
        }
        Key::Enter => {
            if ctrl {
                let line = doc.buffer.line_range(doc.buffer.line_of(caret));
                doc.buffer.move_to(line.end, false);
            }
            doc.enter(style.typing);
            actions.push(Action::Moved);
        }
        Key::Tab if !ctrl => {
            doc.tab(shift, style.typing);
            actions.push(Action::Moved);
        }
        Key::Backspace => {
            doc.backspace(ctrl, style.typing);
            actions.push(Action::Erased);
        }
        Key::Delete => {
            doc.delete(ctrl);
            actions.push(Action::Erased);
        }
        _ => {}
    }
}

/// Com a quebra de linha, subir e descer andam pelas linhas da tela.
fn vertical(pane: &Pane, doc: &mut Document, by: isize, extend: bool, tab: usize) {
    let rows = &pane.rows;
    if rows.list.is_empty() || rows.key.1 != doc.buffer.revision {
        return doc.buffer.vertical(by, extend, tab);
    }
    let buffer = &doc.buffer;
    let row = rows.row_of(buffer, buffer.caret);
    let here = rows.segment(buffer, row);
    let column = buffer.column(buffer.caret, tab) - buffer.column(here.range.start, tab);
    let target = row.saturating_add_signed(by);
    let offset = if by < 0 && row == 0 {
        0
    } else if target >= rows.list.len() && row == rows.list.len() - 1 {
        buffer.len()
    } else {
        let segment = rows.segment(buffer, target.min(rows.list.len() - 1));
        let base = buffer.column(segment.range.start, tab);
        let at = buffer.offset_at(segment.line, base + column, tab);
        let whole = buffer.line_range(segment.line).end;
        if at >= segment.range.end && segment.range.end < whole { buffer.previous(segment.range.end) } else { at }
    };
    doc.buffer.move_to(offset, extend);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(text: &str, columns: usize) -> Vec<String> {
        let loaded = crate::core::text_file::Loaded {
            text: text.into(),
            encoding: crate::core::text_file::Encoding::Utf8,
            crlf: false,
            modified: None,
        };
        let doc = Document::new(1, None, loaded);
        let mut rows = Rows::default();
        rows.update(&doc, columns, 4);
        let count = rows.count(&doc.buffer);
        for offset in 0..=text.len() {
            if text.is_char_boundary(offset) {
                let segment = rows.segment(&doc.buffer, rows.row_of(&doc.buffer, offset));
                assert!(segment.range.start <= offset && offset <= segment.range.end, "{offset} {segment:?}");
            }
        }
        (0..count).map(|r| text[rows.segment(&doc.buffer, r).range].to_owned()).collect()
    }

    #[test]
    fn quebra_entre_palavras() {
        assert_eq!(rows("um dois tres quatro\n\nfim", 9), ["um dois ", "tres ", "quatro", "", "fim"]);
        assert_eq!(rows("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(rows("\tção ção", 8), ["\tção ", "ção"]);
        assert_eq!(rows("sem quebra\nnada", 0), ["sem quebra", "nada"]);
    }
}
