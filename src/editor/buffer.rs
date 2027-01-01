//! O texto de uma aba: linhas, cursor, seleção e desfazer. Todas as posições são em bytes.

use crate::core::edit::{self, Edit};
use std::ops::Range;
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthChar;

const MERGE_WINDOW: Duration = Duration::from_millis(1200);
const MAX_UNDO: usize = 2000;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Typing,
    Deleting,
    Other,
}

struct Change {
    at: usize,
    old: String,
    new: String,
}

struct Step {
    changes: Vec<Change>,
    before: (usize, usize),
    after: (usize, usize),
    /// O estado do texto antes e depois deste passo, para saber se ele é igual ao do disco.
    from: u64,
    to: u64,
    kind: Kind,
    when: Instant,
}

/// Linhas que saíram e entraram a partir de `first`. Quem guarda algo por linha acompanha por aqui.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineChange {
    pub first: usize,
    pub removed: usize,
    pub added: usize,
}

pub struct Buffer {
    text: String,
    starts: Vec<usize>,
    pub caret: usize,
    pub anchor: usize,
    /// A coluna que subir e descer tentam manter.
    goal: Option<usize>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    state: u64,
    next_state: u64,
    saved: u64,
    /// Muda a cada alteração do texto, inclusive desfazer.
    pub revision: u64,
    pub line_changes: Vec<LineChange>,
}

fn starts_of(text: &str) -> Vec<usize> {
    std::iter::once(0).chain(text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i + 1)).collect()
}

pub fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Buffer {
    pub fn new(text: String) -> Self {
        Self {
            starts: starts_of(&text),
            text,
            caret: 0,
            anchor: 0,
            goal: None,
            undo: Vec::new(),
            redo: Vec::new(),
            state: 0,
            next_state: 1,
            saved: 0,
            revision: 0,
            line_changes: Vec::new(),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn len(&self) -> usize {
        self.text.len()
    }
    pub fn line_count(&self) -> usize {
        self.starts.len()
    }
    pub fn line_of(&self, offset: usize) -> usize {
        self.starts.partition_point(|s| *s <= offset) - 1
    }
    /// Sem a quebra de linha.
    pub fn line_range(&self, line: usize) -> Range<usize> {
        let line = line.min(self.starts.len() - 1);
        self.starts[line]..self.starts.get(line + 1).map_or(self.text.len(), |next| next - 1)
    }
    pub fn line(&self, line: usize) -> &str {
        &self.text[self.line_range(line)]
    }
    pub fn is_dirty(&self) -> bool {
        self.state != self.saved
    }
    pub fn mark_saved(&mut self) {
        self.saved = self.state;
    }
    /// O arquivo sumiu ou nunca existiu: só salvar resolve.
    pub fn mark_unsaved(&mut self) {
        self.saved = u64::MAX;
    }
    #[cfg(test)]
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn selection(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }
    pub fn selected(&self) -> &str {
        &self.text[self.selection()]
    }
    pub fn has_selection(&self) -> bool {
        self.caret != self.anchor
    }

    /// Ajusta para o começo de uma letra dentro do texto.
    pub fn clamp(&self, offset: usize) -> usize {
        self.text.floor_char_boundary(offset.min(self.text.len()))
    }
    pub fn select(&mut self, anchor: usize, caret: usize) {
        self.anchor = self.clamp(anchor);
        self.caret = self.clamp(caret);
        self.goal = None;
    }
    pub fn move_to(&mut self, offset: usize, extend: bool) {
        self.caret = self.clamp(offset);
        if !extend {
            self.anchor = self.caret;
        }
        self.goal = None;
    }

    fn replace_raw(&mut self, at: usize, old_len: usize, new: &str) {
        let first = self.line_of(at);
        let last = self.line_of(at + old_len);
        self.text.replace_range(at..at + old_len, new);
        let added: Vec<usize> = new.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| at + i + 1).collect();
        let count = added.len();
        self.starts.splice(first + 1..last + 1, added);
        if new.len() != old_len {
            for start in &mut self.starts[first + 1 + count..] {
                *start = *start + new.len() - old_len;
            }
        }
        self.line_changes.push(LineChange { first, removed: last - first + 1, added: count + 1 });
    }

    /// Aplica as edições, em ordem e sem sobreposição, como um passo só do desfazer.
    pub fn apply(&mut self, edits: &[Edit], selection: Option<(usize, usize)>, kind: Kind) {
        let edits: Vec<&Edit> = edits.iter().filter(|e| self.text[e.range.clone()] != e.text).collect();
        let before = (self.anchor, self.caret);
        let owned: Vec<Edit> = edits.iter().map(|e| (*e).clone()).collect();
        let after = selection.unwrap_or_else(|| (edit::shift(self.anchor, &owned, true), edit::shift(self.caret, &owned, true)));
        if !edits.is_empty() {
            let mut changes: Vec<Change> = Vec::with_capacity(edits.len());
            // De trás para frente, para uma edição não deslocar a próxima.
            for edit in edits.iter().rev() {
                let old = self.text[edit.range.clone()].to_owned();
                self.replace_raw(edit.range.start, old.len(), &edit.text);
                changes.push(Change { at: edit.range.start, old, new: edit.text.clone() });
            }
            self.redo.clear();
            let from = self.state;
            self.state = self.next_state;
            self.next_state += 1;
            self.revision += 1;
            self.push(Step { changes, before, after, from, to: self.state, kind, when: Instant::now() });
        }
        self.select(after.0, after.1);
    }

    fn push(&mut self, step: Step) {
        // Digitar em sequência vira um passo só por palavra.
        if let Some(last) = self.undo.last_mut()
            && last.kind == step.kind
            && step.kind != Kind::Other
            && last.to != self.saved
            && last.after == step.before
            && step.when - last.when < MERGE_WINDOW
            && let ([old], [new]) = (&mut last.changes[..], &step.changes[..])
        {
            let merged = match step.kind {
                Kind::Typing if new.old.is_empty() && new.at == old.at + old.new.len() => {
                    let starts_word = new.new.chars().next().is_some_and(is_word) && !old.new.ends_with(is_word);
                    let plain = !new.new.contains('\n') && !starts_word;
                    if plain {
                        old.new.push_str(&new.new);
                    }
                    plain
                }
                Kind::Deleting if new.new.is_empty() && old.new.is_empty() && new.at + new.old.len() == old.at => {
                    old.at = new.at;
                    old.old.insert_str(0, &new.old);
                    true
                }
                Kind::Deleting if new.new.is_empty() && old.new.is_empty() && new.at == old.at => {
                    old.old.push_str(&new.old);
                    true
                }
                _ => false,
            };
            if merged {
                (last.after, last.to, last.when) = (step.after, step.to, step.when);
                return;
            }
        }
        self.undo.push(step);
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(step) = self.undo.pop() else { return false };
        for change in step.changes.iter().rev() {
            self.replace_raw(change.at, change.new.len(), &change.old);
        }
        self.state = step.from;
        self.revision += 1;
        self.select(step.before.0, step.before.1);
        self.redo.push(step);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(step) = self.redo.pop() else { return false };
        for change in &step.changes {
            self.replace_raw(change.at, change.old.len(), &change.new);
        }
        self.state = step.to;
        self.revision += 1;
        self.select(step.after.0, step.after.1);
        self.undo.push(step);
        true
    }

    /// Troca a seleção, ou escreve no cursor.
    #[cfg(test)]
    pub fn insert(&mut self, text: &str, kind: Kind) {
        let range = self.selection();
        let end = range.start + text.len();
        let kind = if range.is_empty() { kind } else { Kind::Other };
        self.apply(&[Edit::new(range, text)], Some((end, end)), kind);
    }

    /// O texto do disco no lugar deste, com o cursor perto de onde estava e sem perder o desfazer.
    pub fn reload(&mut self, text: &str) {
        let prefix = self.text.bytes().zip(text.bytes()).take_while(|(a, b)| a == b).count();
        let prefix = self.text.floor_char_boundary(prefix).min(text.floor_char_boundary(prefix));
        let limit = (self.text.len() - prefix).min(text.len() - prefix);
        let mut suffix = self.text.bytes().rev().zip(text.bytes().rev()).take(limit).take_while(|(a, b)| a == b).count();
        while !self.text.is_char_boundary(self.text.len() - suffix) || !text.is_char_boundary(text.len() - suffix) {
            suffix -= 1;
        }
        let edit = Edit::new(prefix..self.text.len() - suffix, &text[prefix..text.len() - suffix]);
        self.apply(&[edit], None, Kind::Other);
        self.mark_saved();
    }

    // Movimento

    pub fn previous(&self, offset: usize) -> usize {
        self.text[..offset].chars().next_back().map_or(0, |c| offset - c.len_utf8())
    }
    pub fn next(&self, offset: usize) -> usize {
        self.text[offset..].chars().next().map_or(offset, |c| offset + c.len_utf8())
    }

    /// 0 espaço, 1 palavra, 2 símbolo.
    fn class(c: char) -> u8 {
        if c.is_whitespace() { 0 } else if is_word(c) { 1 } else { 2 }
    }

    pub fn word_left(&self, offset: usize) -> usize {
        let mut chars = self.text[..offset].char_indices().rev().peekable();
        if chars.peek().is_some_and(|(_, c)| *c == '\n') {
            return offset - 1;
        }
        let mut at = offset;
        while let Some((i, _)) = chars.next_if(|(_, c)| Self::class(*c) == 0 && *c != '\n') {
            at = i;
        }
        let Some(class) = chars.peek().map(|(_, c)| Self::class(*c)).filter(|c| *c != 0) else { return at };
        while let Some((i, _)) = chars.next_if(|(_, c)| Self::class(*c) == class) {
            at = i;
        }
        at
    }

    pub fn word_right(&self, offset: usize) -> usize {
        let mut chars = self.text[offset..].char_indices().map(|(i, c)| (offset + i + c.len_utf8(), c)).peekable();
        let Some(first) = chars.peek().map(|(_, c)| *c) else { return offset };
        if first == '\n' {
            return offset + 1;
        }
        let mut at = offset;
        let class = Self::class(first);
        while let Some((end, _)) = chars.next_if(|(_, c)| Self::class(*c) == class && *c != '\n') {
            at = end;
        }
        while let Some((end, _)) = chars.next_if(|(_, c)| Self::class(*c) == 0 && *c != '\n') {
            at = end;
        }
        at
    }

    pub fn word_at(&self, offset: usize) -> Range<usize> {
        let start = self.text[..offset].char_indices().rev().take_while(|(_, c)| is_word(*c)).last().map_or(offset, |(i, _)| i);
        let end = self.text[offset..].chars().take_while(|c| is_word(*c)).map(char::len_utf8).sum::<usize>() + offset;
        start..end
    }

    /// O trecho que dois cliques selecionam: a palavra, os espaços ou os símbolos dali.
    pub fn token_at(&self, offset: usize) -> Range<usize> {
        let line = self.line_range(self.line_of(offset));
        let at = if offset == line.end && offset > line.start { self.previous(offset) } else { offset };
        let Some(class) = self.text[at..line.end].chars().next().map(Self::class) else { return at..at };
        let start = self.text[line.start..at].char_indices().rev().take_while(|(_, c)| Self::class(*c) == class).last();
        let end = self.text[at..line.end].chars().take_while(|c| Self::class(*c) == class).map(char::len_utf8).sum::<usize>();
        start.map_or(at, |(i, _)| line.start + i)..at + end
    }

    /// Primeiro o começo do texto da linha; já nele, o começo da linha.
    pub fn home(&self, offset: usize) -> usize {
        let line = self.line_range(self.line_of(offset));
        let text = line.start + edit::indent_of(&self.text[line.clone()]).len();
        if offset == text { line.start } else { text }
    }

    pub fn vertical(&mut self, lines: isize, extend: bool, tab: usize) {
        let line = self.line_of(self.caret);
        let goal = self.goal.unwrap_or_else(|| self.column(self.caret, tab));
        let target = line.saturating_add_signed(lines);
        let offset = if lines < 0 && line == 0 {
            0
        } else if target >= self.line_count() && line == self.line_count() - 1 {
            self.len()
        } else {
            self.offset_at(target.min(self.line_count() - 1), goal, tab)
        };
        self.move_to(offset, extend);
        self.goal = Some(goal);
    }

    /// A coluna na tela, a partir de 0, contando o Tab pelo tamanho dele.
    pub fn column(&self, offset: usize, tab: usize) -> usize {
        let start = self.starts[self.line_of(offset)];
        self.text[start..offset].chars().fold(0, |column, c| column + cell_width(c, column, tab))
    }

    pub fn offset_at(&self, line: usize, column: usize, tab: usize) -> usize {
        let range = self.line_range(line);
        let mut at = 0;
        for (i, c) in self.text[range.clone()].char_indices() {
            let width = cell_width(c, at, tab);
            if at + width > column {
                return range.start + i;
            }
            at += width;
        }
        range.end
    }
}

pub fn cell_width(c: char, column: usize, tab: usize) -> usize {
    if c == '\t' { tab - column % tab } else { c.width().unwrap_or(1) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(buffer: &Buffer) {
        assert_eq!(buffer.starts, starts_of(&buffer.text));
    }

    #[test]
    fn desfaz_por_palavra_e_sabe_o_que_esta_salvo() {
        let mut b = Buffer::new("a\n".into());
        for c in "foo bar".chars() {
            b.insert(&c.to_string(), Kind::Typing);
        }
        assert_eq!(b.text(), "foo bara\n");
        b.mark_saved();
        b.insert("x", Kind::Typing);
        assert!(b.is_dirty());
        b.undo();
        assert!(!b.is_dirty());
        b.undo();
        assert_eq!(b.text(), "foo a\n");
        assert!(b.is_dirty());
        b.undo();
        assert_eq!((b.text(), b.can_undo()), ("a\n", false));
        while b.redo() {}
        assert_eq!(b.text(), "foo barxa\n");
        check(&b);
    }

    #[test]
    fn edicoes_ao_acaso_mantem_as_linhas_e_voltam() {
        // Um gerador simples e sempre igual: a falha se repete.
        let mut seed = 7u64;
        let mut random = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n.max(1)
        };
        let original = "ção\nlinha\n\nfim".to_owned();
        let mut b = Buffer::new(original.clone());
        let pieces = ["", "x", "é\n", "\n\n", "abc", "\t"];
        for _ in 0..600 {
            let (one, two) = (b.clamp(random(b.len() + 1)), b.clamp(random(b.len() + 1)));
            let (start, end) = (one.min(two), one.max(two).min(one.min(two) + 6));
            let end = b.clamp(end).max(start);
            let mut edits = vec![Edit::new(start..end, pieces[random(pieces.len())])];
            if end < b.len() {
                edits.push(Edit::new(b.next(end)..b.next(end), pieces[random(pieces.len())]));
            }
            let expected = edit::apply(b.text(), &edits);
            b.apply(&edits, None, [Kind::Other, Kind::Typing, Kind::Deleting][random(3)]);
            assert_eq!(b.text(), expected);
            check(&b);
            if random(5) == 0 {
                b.undo();
                check(&b);
            }
        }
        let last = b.text().to_owned();
        while b.undo() {}
        assert_eq!(b.text(), original);
        while b.redo() {}
        assert_eq!(b.text(), last);
        check(&b);
    }

    #[test]
    fn anda_por_palavra_linha_e_coluna() {
        let mut b = Buffer::new("  foo(bar)\n\tção x\n".into());
        assert_eq!([b.word_right(0), b.word_right(2), b.word_right(5), b.word_right(10)], [2, 5, 6, 11]);
        assert_eq!([b.word_left(10), b.word_left(9), b.word_left(5), b.word_left(11)], [9, 6, 2, 10]);
        assert_eq!((b.home(7), b.home(2), b.word_at(7), b.token_at(10)), (2, 0, 6..9, 9..10));
        b.move_to(9, false);
        b.vertical(1, false, 4);
        assert_eq!(b.column(b.caret, 4), 9);
        b.vertical(5, false, 4);
        b.vertical(-1, false, 4);
        assert_eq!(b.line_of(b.caret), 1);
        assert_eq!(b.offset_at(1, 2, 4), 11);
    }

    #[test]
    fn recarrega_sem_perder_o_lugar() {
        let mut b = Buffer::new("um\ndois\ntrês\n".into());
        b.move_to(b.text().find("três").unwrap(), false);
        b.reload("zero\num\ndois\ntrês\n");
        assert_eq!((b.line_of(b.caret), b.is_dirty()), (3, false));
        b.undo();
        assert!(b.is_dirty());
        b.reload("é");
        b.reload("è");
        assert_eq!(b.text(), "è");
    }
}
