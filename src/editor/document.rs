//! Um arquivo aberto: o texto e tudo o que anda junto com ele quando se edita.

use super::buffer::{Buffer, Kind};
use super::syntax::Highlighter;
use crate::core::css_colors;
use crate::core::diff::{self, Mark};
use crate::core::edit::{self, Comment, Edit};
use crate::core::emmet;
use crate::core::snippet::Snippet;
use crate::core::text_file::{Encoding, Loaded};
use crate::link::lsp_models::{Diagnostic, Severity, to_range};
use eframe::egui::Vec2;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// Acima disto, as marcas do Git e as cores do CSS ficam de fora, para digitar sem espera.
const MAX_DERIVED: usize = 3_000_000;

#[derive(Clone, Debug)]
pub struct Problem {
    pub range: Range<usize>,
    pub severity: Severity,
    pub message: String,
}

/// Um trecho com campos: o Tab pula entre eles, e o campo repetido acompanha o que se digita.
struct Session {
    fields: Vec<(u32, Range<usize>)>,
    order: Vec<u32>,
    position: usize,
    whole: Range<usize>,
}

/// O que as Configurações dizem sobre digitar.
#[derive(Clone)]
pub struct Typing {
    pub tab: usize,
    pub unit: String,
    pub pairs: bool,
}

pub struct Document {
    pub id: u64,
    pub path: Option<PathBuf>,
    /// O número de uma aba sem nome.
    pub number: usize,
    pub buffer: Buffer,
    pub encoding: Encoding,
    pub crlf: bool,
    pub modified: Option<SystemTime>,
    /// O arquivo mudou no disco enquanto havia algo não salvo aqui.
    pub changed_outside: bool,
    pub highlighter: Option<Highlighter>,
    pub highlighted: bool,
    /// Como o arquivo está no último commit. None quando o Git não o conhece.
    pub base: Option<Arc<str>>,
    pub changes: Vec<diff::Change>,
    pub marks: HashMap<usize, Mark>,
    pub colors: Vec<css_colors::Match>,
    pub problems: Vec<Problem>,
    /// As linhas, a partir de 1, em que a depuração para, com a condição ou um texto vazio.
    pub breakpoints: BTreeMap<u32, String>,
    pub breakpoints_moved: bool,
    pub scroll: Vec2,
    pub edited_at: Instant,
    /// Até onde o servidor de linguagem já sabe do texto.
    pub sent_revision: u64,
    derived: Option<(u64, usize)>,
    base_version: usize,
    session: Option<Session>,
    /// Onde estão os fechamentos que a Aurora pôs: só eles pulam ao digitar de novo.
    closers: Vec<usize>,
    closer_line: usize,
}

impl Document {
    pub fn new(id: u64, path: Option<PathBuf>, loaded: Loaded) -> Self {
        let buffer = Buffer::new(loaded.text);
        let highlighter = path.as_deref().and_then(|p| Highlighter::new(p, &buffer));
        Self {
            id,
            path,
            number: 0,
            buffer,
            encoding: loaded.encoding,
            crlf: loaded.crlf,
            modified: loaded.modified,
            changed_outside: false,
            highlighter,
            highlighted: false,
            base: None,
            changes: Vec::new(),
            marks: HashMap::new(),
            colors: Vec::new(),
            problems: Vec::new(),
            breakpoints: BTreeMap::new(),
            breakpoints_moved: false,
            scroll: Vec2::ZERO,
            edited_at: Instant::now(),
            sent_revision: 0,
            derived: None,
            base_version: 0,
            session: None,
            closers: Vec::new(),
            closer_line: 0,
        }
    }

    pub fn name(&self) -> String {
        match &self.path {
            Some(path) => path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            None if self.number > 1 => format!("Sem nome {}", self.number),
            None => "Sem nome".into(),
        }
    }

    pub fn is_php(&self) -> bool {
        self.path.as_deref().is_some_and(crate::core::run::is_php)
    }

    /// O arquivo ganhou outro nome: a linguagem pode ter mudado.
    pub fn set_path(&mut self, path: PathBuf) {
        self.highlighter = Highlighter::new(&path, &self.buffer);
        self.highlighted = false;
        self.derived = None;
        self.path = Some(path);
    }

    pub fn set_base(&mut self, base: Option<Arc<str>>) {
        if self.base != base {
            self.base = base;
            self.base_version += 1;
        }
    }

    pub fn set_problems(&mut self, list: &[Diagnostic]) {
        let text = self.buffer.text();
        self.problems = list
            .iter()
            .map(|d| Problem { range: to_range(text, d.span), severity: d.severity, message: d.message.clone() })
            .collect();
    }

    /// As cores, as marcas do Git e os quadradinhos do CSS. Roda uma vez por quadro e só trabalha se algo mudou.
    pub fn refresh(&mut self, last_visible: usize) {
        self.drain();
        if !self.highlighted
            && let Some(highlighter) = &mut self.highlighter
        {
            self.highlighted = highlighter.advance(&self.buffer, last_visible, Duration::from_millis(5));
        }
        let key = (self.buffer.revision, self.base_version);
        if self.derived == Some(key) {
            return;
        }
        self.derived = Some(key);
        let text = self.buffer.text();
        let small = text.len() <= MAX_DERIVED;
        self.changes = match &self.base {
            Some(base) if small && base.len() <= MAX_DERIVED => diff::compare(&diff::lines(base), &diff::lines(text)),
            _ => Vec::new(),
        };
        self.marks = diff::marks(&self.changes, self.buffer.line_count());
        self.colors = match &self.path {
            Some(path) if small => css_colors::find(text, path),
            _ => Vec::new(),
        };
    }

    fn drain(&mut self) {
        for change in std::mem::take(&mut self.buffer.line_changes) {
            if let Some(highlighter) = &mut self.highlighter {
                highlighter.edited(change);
            }
            self.highlighted = false;
            if change.removed != change.added && !self.breakpoints.is_empty() {
                let place = |line: u32| {
                    let line = line as usize - 1;
                    let moved = if line < change.first {
                        line
                    } else if line >= change.first + change.removed {
                        line + change.added - change.removed
                    } else {
                        line.min(change.first + change.added - 1)
                    };
                    moved as u32 + 1
                };
                let moved: BTreeMap<_, _> = self.breakpoints.iter().map(|(line, c)| (place(*line), c.clone())).collect();
                self.breakpoints_moved |= moved != self.breakpoints;
                self.breakpoints = moved;
            }
        }
    }

    // Edição

    /// Toda mudança passa por aqui, para os campos, os erros e os pares andarem junto com o texto.
    pub fn apply(&mut self, edits: &[Edit], selection: Option<(usize, usize)>, kind: Kind) {
        let (edits, selection) = self.mirrored(edits, selection);
        let moved = |range: &Range<usize>, grow: bool| {
            let start = edit::shift(range.start, &edits, !grow);
            start..edit::shift(range.end, &edits, grow).max(start)
        };
        if let Some(session) = &mut self.session {
            let current = session.order[session.position];
            for (index, range) in &mut session.fields {
                *range = moved(range, *index == current);
            }
            session.whole = moved(&session.whole, true);
        }
        self.problems.iter_mut().for_each(|p| p.range = moved(&p.range, false));
        self.closers.iter_mut().for_each(|c| *c = edit::shift(*c, &edits, true));
        self.buffer.apply(&edits, selection, kind);
        self.touched();
    }

    fn touched(&mut self) {
        self.edited_at = Instant::now();
        self.drain();
        self.caret_moved();
    }

    /// Escrever num campo repetido escreve também nos outros.
    fn mirrored(&self, edits: &[Edit], selection: Option<(usize, usize)>) -> (Vec<Edit>, Option<(usize, usize)>) {
        let plain = (edits.to_vec(), selection);
        let (Some(session), [edit]) = (&self.session, edits) else { return plain };
        let current = session.order[session.position];
        let twins: Vec<_> = session.fields.iter().filter(|(i, _)| *i == current).map(|(_, r)| r.clone()).collect();
        let Some(home) = twins.iter().find(|r| r.start <= edit.range.start && edit.range.end <= r.end) else { return plain };
        let text = self.buffer.text();
        if twins.len() < 2 || twins.iter().any(|t| text[t.clone()] != text[home.clone()]) {
            return plain;
        }
        let mut all: Vec<Edit> = twins
            .iter()
            .map(|t| Edit::new(edit.range.start - home.start + t.start..edit.range.end - home.start + t.start, edit.text.clone()))
            .collect();
        all.sort_by_key(|e| e.range.start);
        let before = all.iter().filter(|e| e.range.start < edit.range.start).count();
        let push = |offset: usize| offset + before * edit.text.len() - before * edit.range.len();
        (all, selection.map(|(a, c)| (push(a), push(c))))
    }

    /// Sair da linha larga os pares, e sair do trecho encerra os campos.
    pub fn caret_moved(&mut self) {
        let caret = self.buffer.caret;
        if !self.closers.is_empty() && self.buffer.line_of(caret) != self.closer_line {
            self.closers.clear();
        }
        if self.session.as_ref().is_some_and(|s| caret < s.whole.start || caret > s.whole.end) {
            self.session = None;
        }
    }

    pub fn replace_selection(&mut self, text: &str, kind: Kind) {
        let range = self.buffer.selection();
        let end = range.start + text.len();
        let kind = if range.is_empty() { kind } else { Kind::Other };
        self.apply(&[Edit::new(range, text)], Some((end, end)), kind);
    }

    pub fn undo(&mut self) {
        self.session = None;
        self.closers.clear();
        if self.buffer.undo() {
            self.touched();
        }
    }
    pub fn redo(&mut self) {
        self.session = None;
        self.closers.clear();
        if self.buffer.redo() {
            self.touched();
        }
    }

    pub fn reload(&mut self, loaded: Loaded) {
        self.session = None;
        self.closers.clear();
        self.buffer.reload(&loaded.text);
        (self.encoding, self.crlf, self.modified) = (loaded.encoding, loaded.crlf, loaded.modified);
        self.changed_outside = false;
        self.touched();
    }

    fn pairs(&self, typing: &Typing) -> bool {
        typing.pairs && edit::pairs_supported(self.path.as_deref())
    }

    /// Uma letra digitada, com os pares que se fecham sozinhos.
    pub fn type_text(&mut self, text: &str, typing: &Typing) {
        let mut chars = text.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return self.replace_selection(text, Kind::Typing);
        };
        let caret = self.buffer.caret;
        if self.pairs(typing) {
            let closer = edit::closer_for(c);
            if self.buffer.has_selection() {
                if let Some(closer) = closer {
                    let range = self.buffer.selection();
                    let edits = [Edit::insert(range.start, c), Edit::insert(range.end, closer)];
                    let inside = (range.start + c.len_utf8(), range.end + c.len_utf8());
                    return self.apply(&edits, Some(inside), Kind::Other);
                }
            } else if self.take_closer(caret, c) {
                self.buffer.move_to(caret + c.len_utf8(), false);
                return;
            } else if let Some(closer) = closer
                && edit::should_close(self.buffer.text(), caret, c)
            {
                let inside = caret + c.len_utf8();
                self.apply(&[Edit::insert(caret, format!("{c}{closer}"))], Some((inside, inside)), Kind::Typing);
                self.closers.push(inside);
                self.closer_line = self.buffer.line_of(inside);
                return;
            }
        }
        let line = self.buffer.line_range(self.buffer.line_of(caret));
        let before = &self.buffer.text()[line.start..caret];
        // O fechamento de um bloco volta um recuo quando é o primeiro da linha.
        if matches!(c, '}' | ']' | ')') && !self.buffer.has_selection() && !before.is_empty() && before.trim().is_empty() {
            let keep = before.strip_suffix(&typing.unit).map_or(0, str::len);
            let end = line.start + keep + 1;
            return self.apply(&[Edit::new(line.start + keep..caret, c)], Some((end, end)), Kind::Other);
        }
        self.replace_selection(text, Kind::Typing);
        let caret = self.buffer.caret;
        if c == '>'
            && typing.pairs
            && self.path.as_deref().is_some_and(emmet::supports)
            && let Some(closing) = edit::tag_to_close(self.buffer.text(), caret)
        {
            self.apply(&[Edit::insert(caret, closing)], Some((caret, caret)), Kind::Typing);
        }
    }

    fn take_closer(&mut self, at: usize, c: char) -> bool {
        let found = self.buffer.text()[at..].starts_with(c) && self.closers.contains(&at);
        self.closers.retain(|o| !found || *o != at);
        found
    }

    pub fn backspace(&mut self, word: bool, typing: &Typing) {
        if self.buffer.has_selection() {
            return self.replace_selection("", Kind::Other);
        }
        let caret = self.buffer.caret;
        let mut start = if word { self.buffer.word_left(caret) } else { self.buffer.previous(caret) };
        let mut end = caret;
        if !word {
            let opener = self.buffer.text()[start..caret].chars().next();
            if let Some(closer) = opener.and_then(edit::closer_for)
                && self.take_closer(caret, closer)
            {
                end += closer.len_utf8();
            }
            let line = self.buffer.line_range(self.buffer.line_of(caret));
            let before = &self.buffer.text()[line.start..caret];
            // No recuo de espaços, apaga de um nível em vez de um espaço.
            if !before.is_empty() && before.bytes().all(|b| b == b' ') && typing.unit.starts_with(' ') {
                start = line.start + (before.len() - 1) / typing.tab * typing.tab;
            }
        }
        if start < end {
            self.apply(&[Edit::new(start..end, "")], Some((start, start)), Kind::Deleting);
        }
    }

    pub fn delete(&mut self, word: bool) {
        if self.buffer.has_selection() {
            return self.replace_selection("", Kind::Other);
        }
        let caret = self.buffer.caret;
        let end = if word { self.buffer.word_right(caret) } else { self.buffer.next(caret) };
        if caret < end {
            self.apply(&[Edit::new(caret..end, "")], Some((caret, caret)), Kind::Deleting);
        }
    }

    pub fn enter(&mut self, typing: &Typing) {
        let range = self.buffer.selection();
        let text = self.buffer.text();
        let line = self.buffer.line_range(self.buffer.line_of(range.start));
        let indent = edit::indent_of(&text[line.start..range.start]).to_owned();
        let supported = edit::pairs_supported(self.path.as_deref());
        if range.is_empty() && supported && edit::opens_on_enter(text, range.start) {
            let middle = format!("\n{indent}{}", typing.unit);
            let caret = range.start + middle.len();
            return self.apply(&[Edit::insert(range.start, format!("{middle}\n{indent}"))], Some((caret, caret)), Kind::Other);
        }
        let before = text[line.start..range.start].trim_end();
        let python = self.path.as_deref().is_some_and(|p| matches!(edit::extension(p).as_str(), "py" | "pyw" | "yml" | "yaml"));
        let deeper = supported && (before.ends_with(['{', '[', '(']) || (python && before.ends_with(':')));
        let extra = if deeper { typing.unit.as_str() } else { "" };
        // O espaço que sobraria no começo da linha de baixo já vem do recuo.
        let end = if indent.is_empty() { range.end } else { range.end + text[range.end..].len() - text[range.end..].trim_start_matches([' ', '\t']).len() };
        let fresh = format!("\n{indent}{extra}");
        let caret = range.start + fresh.len();
        self.apply(&[Edit::new(range.start..end, fresh)], Some((caret, caret)), Kind::Other);
    }

    pub fn tab(&mut self, back: bool, typing: &Typing) {
        if self.move_in_snippet(back) {
            return;
        }
        let selection = self.buffer.selection();
        let many = self.buffer.line_of(selection.start) != self.buffer.line_of(selection.end);
        if back || many {
            let block = edit::lines_of(self.buffer.text(), selection);
            let edits = if back {
                edit::outdent_lines(self.buffer.text(), block, typing.tab)
            } else {
                edit::indent_lines(self.buffer.text(), block, &typing.unit)
            };
            return self.apply(&edits, None, Kind::Other);
        }
        let text = if typing.unit == "\t" {
            "\t".to_owned()
        } else {
            " ".repeat(typing.tab - self.buffer.column(selection.start, typing.tab) % typing.tab)
        };
        self.replace_selection(&text, Kind::Typing);
    }

    fn block(&self) -> Range<usize> {
        edit::lines_of(self.buffer.text(), self.buffer.selection())
    }

    pub fn comment_style(&self) -> Option<Comment> {
        let block = self.block();
        let first = block.start + edit::indent_of(&self.buffer.text()[block.clone()]).len();
        edit::comment_at(self.path.as_deref()?, self.buffer.text(), first)
    }

    pub fn toggle_comment(&mut self) -> bool {
        let Some(style) = self.comment_style() else { return false };
        let edits = edit::toggle_comment(self.buffer.text(), self.block(), style);
        self.apply(&edits, None, Kind::Other);
        true
    }

    pub fn duplicate(&mut self, up: bool) {
        let block = self.block();
        let edit = edit::duplicate(self.buffer.text(), block);
        let by = if up { 0 } else { edit.text.len() };
        let selection = (self.buffer.anchor + by, self.buffer.caret + by);
        self.apply(&[edit], Some(selection), Kind::Other);
    }

    pub fn move_lines(&mut self, up: bool) {
        if let Some((edit, by)) = edit::move_lines(self.buffer.text(), self.block(), up) {
            let selection = (self.buffer.anchor.saturating_add_signed(by), self.buffer.caret.saturating_add_signed(by));
            self.apply(&[edit], Some(selection), Kind::Other);
        }
    }

    pub fn delete_lines(&mut self) {
        let block = self.block();
        let end = (block.end + 1).min(self.buffer.len());
        let start = if end == block.end { block.start.saturating_sub(1) } else { block.start };
        self.apply(&[Edit::new(start..end, "")], Some((start, start)), Kind::Other);
    }

    // Trechos com campos

    pub fn insert_snippet(&mut self, range: Range<usize>, snippet: &Snippet) {
        self.session = None;
        let start = range.start;
        let end = start + snippet.text.len();
        self.apply(&[Edit::new(range, snippet.text.clone())], Some((end, end)), Kind::Other);
        let order = snippet.order();
        if order.is_empty() {
            return;
        }
        let fields = snippet.stops.iter().map(|s| (s.index, start + s.offset..start + s.offset + s.len)).collect();
        self.session = Some(Session { fields, order, position: 0, whole: start..end });
        self.select_field(0);
    }

    fn select_field(&mut self, position: usize) {
        let Some(session) = &mut self.session else { return };
        session.position = position;
        let current = session.order[position];
        if let Some((_, range)) = session.fields.iter().find(|(i, _)| *i == current) {
            self.buffer.select(range.start, range.end);
        }
        // O $0 é o fim: dali em diante, o Tab volta a ser o de sempre.
        if current == 0 {
            self.session = None;
        }
    }

    /// true quando o Tab andou entre os campos.
    fn move_in_snippet(&mut self, back: bool) -> bool {
        self.caret_moved();
        let Some(session) = &self.session else { return false };
        match (session.position, back) {
            (0, true) => {}
            (at, true) => self.select_field(at - 1),
            (at, false) if at + 1 < session.order.len() => self.select_field(at + 1),
            _ => {
                self.session = None;
                return false;
            }
        }
        true
    }

    #[cfg(test)]
    pub fn in_snippet(&self) -> bool {
        self.session.is_some()
    }
    pub fn end_snippet(&mut self) {
        self.session = None;
    }

    // Git

    /// Desfaz os trechos mudados entre as linhas, inclusive. Devolve quantos eram.
    pub fn revert_lines(&mut self, first: usize, last: usize) -> usize {
        self.refresh(0);
        let Some(base) = self.base.clone() else { return 0 };
        let count = self.buffer.line_count();
        let chosen: Vec<_> = self.changes.iter().filter(|c| diff::touches(c, first, last, count)).cloned().collect();
        if !chosen.is_empty() {
            let text = diff::revert(&base, self.buffer.text(), &chosen);
            self.replace_all(&text);
        }
        chosen.len()
    }

    /// Outro texto inteiro no lugar deste, num passo só de desfazer, com o cursor perto de onde estava.
    pub fn replace_all(&mut self, text: &str) {
        let old = diff::lines(self.buffer.text());
        let new = diff::lines(text);
        let at = |lines: &[&str], whole: &str, line: usize| lines.get(line).map_or(whole.len(), |l| l.as_ptr() as usize - whole.as_ptr() as usize);
        let current = self.buffer.text();
        let edits: Vec<Edit> = diff::compare(&old, &new)
            .into_iter()
            .map(|c| {
                // No fim do arquivo não há linha seguinte: a quebra de cima entra no trecho.
                let tail = c.old.end == old.len() || c.new.end == new.len();
                let back = usize::from(tail && c.old.start > 0 && c.new.start > 0);
                let inner = |lines: &[&str], whole: &str, r: &Range<usize>| {
                    let start = if back == 1 { at(lines, whole, r.start - 1) + lines[r.start - 1].len() } else { at(lines, whole, r.start) };
                    start..at(lines, whole, r.end).max(start)
                };
                Edit::new(inner(&old, current, &c.old), &text[inner(&new, text, &c.new)])
            })
            .collect();
        if edit_result(current, &edits) == text {
            self.apply(&edits, None, Kind::Other);
        } else {
            let caret = self.buffer.caret.min(text.len());
            self.apply(&[Edit::new(0..self.buffer.len(), text)], Some((caret, caret)), Kind::Other);
        }
    }

    pub fn directory(&self) -> Option<&Path> {
        self.path.as_deref()?.parent()
    }
}

fn edit_result(text: &str, edits: &[Edit]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for e in edits {
        if e.range.start < at {
            return String::new();
        }
        out.push_str(&text[at..e.range.start]);
        out.push_str(&e.text);
        at = e.range.end;
    }
    out + &text[at..]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::snippet;

    fn open(name: &str, text: &str) -> Document {
        let loaded = Loaded { text: text.into(), encoding: Encoding::Utf8, crlf: false, modified: None };
        let mut doc = Document::new(1, Some(name.into()), loaded);
        doc.buffer.move_to(text.len(), false);
        doc
    }
    fn typing() -> Typing {
        Typing { tab: 4, unit: "    ".into(), pairs: true }
    }
    fn write(doc: &mut Document, text: &str) {
        for c in text.chars() {
            if c == '\n' { doc.enter(&typing()) } else { doc.type_text(&c.to_string(), &typing()) }
        }
    }

    #[test]
    fn pares_fecham_pulam_e_somem() {
        let mut doc = open("a.js", "");
        write(&mut doc, "f(\"x\")");
        assert_eq!((doc.buffer.text(), doc.buffer.caret), ("f(\"x\")", 6));
        write(&mut doc, "[");
        doc.backspace(false, &typing());
        assert_eq!(doc.buffer.text(), "f(\"x\")");
        // O parêntese que a pessoa escreveu é dela: digitar outro não pula.
        let mut doc = open("a.js", "a)");
        doc.buffer.move_to(1, false);
        write(&mut doc, ")");
        assert_eq!(doc.buffer.text(), "a))");
        let mut doc = open("a.js", "nome");
        doc.buffer.select(0, 4);
        write(&mut doc, "\"");
        assert_eq!((doc.buffer.text(), doc.buffer.selected()), ("\"nome\"", "nome"));
        let mut doc = open("a.html", "");
        write(&mut doc, "<p>oi");
        assert_eq!(doc.buffer.text(), "<p>oi</p>");
        let mut doc = open("a.txt", "");
        write(&mut doc, "(\"");
        assert_eq!(doc.buffer.text(), "(\"");
    }

    #[test]
    fn enter_e_recuo() {
        let mut doc = open("a.js", "");
        write(&mut doc, "if (a) {\nb();\nc();");
        assert_eq!(doc.buffer.text(), "if (a) {\n    b();\n    c();\n}");
        let mut doc = open("a.js", "x {\n    ");
        write(&mut doc, "}");
        assert_eq!(doc.buffer.text(), "x {\n}");
        let mut doc = open("a.py", "");
        write(&mut doc, "def f():\npass");
        assert_eq!(doc.buffer.text(), "def f():\n    pass");
        doc.enter(&typing());
        doc.backspace(false, &typing());
        assert_eq!(doc.buffer.text(), "def f():\n    pass\n");
        doc.buffer.select(0, doc.buffer.len() - 1);
        doc.tab(false, &typing());
        assert_eq!(doc.buffer.text(), "    def f():\n        pass\n");
        doc.tab(true, &typing());
        assert_eq!(doc.buffer.text(), "def f():\n    pass\n");
    }

    #[test]
    fn campos_repetidos_andam_juntos() {
        let mut doc = open("a.js", "");
        let parsed = snippet::parse("for (let ${1:i} = 0; $1 < ${2:n}; $1++) {$0}", &|_| None, None);
        doc.insert_snippet(0..0, &parsed);
        assert_eq!(doc.buffer.selected(), "i");
        write(&mut doc, "col");
        assert_eq!(doc.buffer.text(), "for (let col = 0; col < n; col++) {}");
        assert_eq!(doc.buffer.caret, 12);
        doc.tab(false, &typing());
        assert_eq!(doc.buffer.selected(), "n");
        doc.tab(true, &typing());
        assert_eq!(doc.buffer.selected(), "col");
        doc.tab(false, &typing());
        doc.tab(false, &typing());
        assert!(!doc.in_snippet());
        assert_eq!(doc.buffer.caret, doc.buffer.len() - 1);
        while doc.buffer.can_undo() {
            doc.undo();
        }
        assert_eq!(doc.buffer.text(), "");
    }

    #[test]
    fn marcas_do_git_e_pontos_acompanham() {
        let mut doc = open("a.php", "a\nb\nc\nd\n");
        doc.set_base(Some("a\nb\nc\nd\n".into()));
        doc.breakpoints.insert(3, String::new());
        doc.buffer.move_to(1, false);
        doc.enter(&typing());
        write(&mut doc, "novo");
        doc.refresh(0);
        assert_eq!(doc.marks.get(&1), Some(&Mark::Added));
        assert_eq!(doc.breakpoints.keys().collect::<Vec<_>>(), [&4]);
        assert_eq!(doc.revert_lines(1, 1), 1);
        assert_eq!(doc.buffer.text(), "a\nb\nc\nd\n");
        assert!(doc.breakpoints_moved);
    }

    #[test]
    fn trocar_o_texto_todo_mexe_so_no_que_mudou() {
        for (old, new) in [("a\nb\nc", "a\nx\nc"), ("a\nb", "a\nb\nc"), ("a\nb\nc", "a"), ("", "a\n"), ("a\n", ""), ("a\nb\n", "b\n"), ("a", "b\nc\n")] {
            let mut doc = open("a.js", old);
            doc.replace_all(new);
            assert_eq!(doc.buffer.text(), new, "{old:?}");
            doc.undo();
            assert_eq!(doc.buffer.text(), old);
        }
        let mut doc = open("a.js", "um\ndois\ntres\n");
        doc.buffer.move_to(4, false);
        doc.replace_all("zero\num\ndois\ntres\n");
        assert_eq!(doc.buffer.caret, 9);
    }

    #[test]
    fn linhas_inteiras() {
        let mut doc = open("a.js", "a\nb\nc");
        doc.buffer.move_to(2, false);
        doc.move_lines(true);
        assert_eq!((doc.buffer.text(), doc.buffer.caret), ("b\na\nc", 0));
        doc.duplicate(false);
        assert_eq!((doc.buffer.text(), doc.buffer.caret), ("b\nb\na\nc", 2));
        assert!(doc.toggle_comment());
        assert_eq!(doc.buffer.text(), "b\n// b\na\nc");
        doc.delete_lines();
        assert_eq!(doc.buffer.text(), "b\na\nc");
        doc.buffer.move_to(doc.buffer.len(), false);
        doc.delete_lines();
        assert_eq!(doc.buffer.text(), "b\na");
    }
}
