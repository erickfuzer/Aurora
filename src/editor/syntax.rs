//! As cores do código. Cada linha guarda o estado em que a leitura terminou: mudar uma linha relê dali
//! só até o ponto em que o estado volta a ser o mesmo.

use super::buffer::{Buffer, LineChange};
use crate::core::edit::extension;
use std::path::Path;
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};

/// Uma linha maior que isto é um arquivo gerado: fica sem cor, para não travar.
const MAX_LINE: usize = 4000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Token {
    Keyword,
    Type,
    Function,
    String,
    Number,
    Comment,
    Punctuation,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Span {
    pub start: u32,
    pub end: u32,
    pub token: Token,
}

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

struct Names {
    comment_mark: [Scope; 2],
    embedded: [Scope; 2],
    rules: Vec<(Scope, Option<Token>)>,
    operator: Scope,
}

static NAMES: LazyLock<Names> = LazyLock::new(|| {
    let scope = |name| Scope::new(name).unwrap();
    use Token::*;
    // A ordem vale: o nome mais específico vem antes do geral.
    let rules = [
        ("comment", Some(Comment)),
        ("string", Some(String)),
        ("constant.character.escape", Some(String)),
        ("markup.inline.raw", Some(String)),
        ("markup.raw", Some(String)),
        ("constant.numeric", Some(Number)),
        ("constant.character", Some(Number)),
        ("keyword", Some(Keyword)),
        ("storage", Some(Keyword)),
        ("constant.language", Some(Keyword)),
        ("markup.heading", Some(Keyword)),
        // Variáveis ficam na cor normal do texto, para o código não virar um arco-íris.
        ("entity.name.variable", None),
        ("entity.name.function", Some(Function)),
        ("support.function", Some(Function)),
        ("variable.function", Some(Function)),
        ("entity.other.attribute-name", Some(Function)),
        ("entity", Some(Type)),
        ("support.class", Some(Type)),
        ("support.type", Some(Type)),
        ("punctuation", Some(Punctuation)),
    ];
    Names {
        comment_mark: [scope("punctuation.definition.comment"), scope("punctuation.definition.string")],
        embedded: [scope("meta.interpolation"), scope("meta.embedded")],
        rules: rules.into_iter().map(|(name, token)| (scope(name), token)).collect(),
        operator: scope("keyword.operator"),
    }
});

fn classify(stack: &[Scope], first: char) -> Option<Token> {
    let names = &*NAMES;
    // O escopo mais específico vem por último, então a leitura começa pelo fim.
    for scope in stack.iter().rev() {
        if names.comment_mark.iter().any(|m| m.is_prefix_of(*scope)) {
            continue;
        }
        if names.embedded.iter().any(|m| m.is_prefix_of(*scope)) {
            return None;
        }
        // Operadores escritos como palavra, como new e typeof, contam como palavra-chave.
        if names.operator.is_prefix_of(*scope) {
            return Some(if first.is_alphabetic() { Token::Keyword } else { Token::Punctuation });
        }
        if let Some((_, token)) = names.rules.iter().find(|(name, _)| name.is_prefix_of(*scope)) {
            return *token;
        }
    }
    None
}

#[derive(Clone, PartialEq)]
struct State {
    parse: ParseState,
    scopes: ScopeStack,
}

#[derive(Default)]
struct Line {
    spans: Vec<Span>,
    /// Como a leitura terminou nesta linha.
    after: Option<Box<State>>,
}

pub struct Highlighter {
    syntax: &'static SyntaxReference,
    lines: Vec<Line>,
    /// Daqui para trás está tudo certo.
    valid: usize,
    /// A última linha alterada à espera de leitura: depois dela, um estado igual ao de antes encerra.
    changed: usize,
}

fn syntax_for(path: &Path, first_line: &str) -> Option<&'static SyntaxReference> {
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    let extension = match extension(path).as_str() {
        "jsonc" | "json5" | "webmanifest" => "json".into(),
        "phtml" => "php".into(),
        "mts" | "cts" => "ts".into(),
        "jsx" | "cjs" => "js".into(),
        "htm" => "html".into(),
        "axaml" | "csproj" | "slnx" => "xml".into(),
        "zsh" => "sh".to_owned(),
        other => other.to_owned(),
    };
    let set = &*SYNTAXES;
    set.find_syntax_by_extension(&name)
        .or_else(|| name.starts_with(".env").then(|| set.find_syntax_by_extension("env")).flatten())
        .or_else(|| (!extension.is_empty()).then(|| set.find_syntax_by_extension(&extension)).flatten())
        .or_else(|| set.find_syntax_by_first_line(first_line))
        .filter(|s| s.name != "Plain Text")
}

impl Highlighter {
    pub fn new(path: &Path, buffer: &Buffer) -> Option<Self> {
        let syntax = syntax_for(path, buffer.line(0))?;
        let lines = (0..buffer.line_count()).map(|_| Line::default()).collect();
        Some(Self { syntax, lines, valid: 0, changed: 0 })
    }

    pub fn spans(&self, line: usize) -> &[Span] {
        self.lines.get(line).map_or(&[], |l| &l.spans)
    }

    pub fn edited(&mut self, change: LineChange) {
        let end = (change.first + change.removed).min(self.lines.len());
        let last = end.saturating_sub(1);
        // O estado do fim da última linha trocada segue na nova última: é com ele que a releitura se compara.
        let after = self.lines.get_mut(last).and_then(|l| l.after.take());
        // As cores antigas ficam na tela até a releitura, que costuma vir no mesmo quadro.
        let keep = std::mem::take(&mut self.lines[change.first].spans);
        let mut fresh: Vec<Line> = (0..change.added).map(|_| Line::default()).collect();
        fresh[0].spans = keep;
        fresh[change.added - 1].after = after;
        self.lines.splice(change.first..end, fresh);
        let moved = if self.changed >= end { self.changed + change.added - (end - change.first) } else { self.changed };
        self.changed = moved.max(change.first + change.added - 1);
        self.valid = self.valid.min(change.first);
    }

    /// Lê até a linha pedida, e segue enquanto houver tempo. Devolve true quando terminou o arquivo.
    pub fn advance(&mut self, buffer: &Buffer, wanted: usize, budget: Duration) -> bool {
        debug_assert_eq!(self.lines.len(), buffer.line_count());
        if self.valid >= self.lines.len() {
            return true;
        }
        let start = Instant::now();
        let mut state = match self.valid.checked_sub(1).and_then(|l| self.lines[l].after.clone()) {
            Some(state) => *state,
            None => State { parse: ParseState::new(self.syntax), scopes: ScopeStack::new() },
        };
        // Um arquivo enorme aberto no fim não pode segurar a janela: as linhas de longe esperam a vez.
        let hard = budget * 4;
        let mut text = String::new();
        while self.valid < self.lines.len() {
            let spent = start.elapsed();
            if spent > hard || (spent > budget && self.valid > wanted) {
                return false;
            }
            let index = self.valid;
            text.clear();
            text.push_str(buffer.line(index));
            text.push('\n');
            let spans = if text.len() > MAX_LINE { Vec::new() } else { read_line(&mut state, &text) };
            let line = &mut self.lines[index];
            line.spans = spans;
            self.valid += 1;
            let same = line.after.as_deref() == Some(&state);
            if !same {
                line.after = Some(Box::new(state.clone()));
            } else if index >= self.changed {
                // Dali em diante nada mudou: pula para a primeira linha que nunca foi lida.
                let unread = self.lines[index..].iter().position(|l| l.after.is_none());
                self.valid = unread.map_or(self.lines.len(), |i| index + i);
                match self.valid.checked_sub(1).and_then(|l| self.lines[l].after.clone()) {
                    Some(next) if self.valid < self.lines.len() => state = *next,
                    _ => {}
                }
            }
        }
        self.changed = 0;
        true
    }
}

fn read_line(state: &mut State, text: &str) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let Ok(ops) = state.parse.parse_line(text, &SYNTAXES) else { return spans };
    let end = text.len() - 1;
    let mut add = |range: std::ops::Range<usize>, scopes: &ScopeStack| {
        let range = range.start.min(end)..range.end.min(end);
        let Some(first) = text[range.clone()].trim_start().chars().next() else { return };
        let Some(token) = classify(scopes.as_slice(), first) else { return };
        match spans.last_mut() {
            Some(last) if last.token == token && last.end == range.start as u32 => last.end = range.end as u32,
            _ => spans.push(Span { start: range.start as u32, end: range.end as u32, token }),
        }
    };
    let mut at = 0;
    for (offset, op) in &ops {
        if *offset > at {
            add(at..*offset, &state.scopes);
            at = *offset;
        }
        let _ = state.scopes.apply(op);
    }
    add(at..text.len(), &state.scopes);
    spans
}

/// As cores de um texto inteiro, para a comparação do Git. Para no tempo dado.
pub fn highlight_all(path: &Path, buffer: &Buffer, budget: Duration) -> Option<Highlighter> {
    let mut highlighter = Highlighter::new(path, buffer)?;
    highlighter.advance(buffer, 0, budget);
    Some(highlighter)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::buffer::Kind;

    const FOREVER: Duration = Duration::from_secs(20);

    fn tokens(path: &str, text: &str, line: usize) -> Vec<(String, Token)> {
        let buffer = Buffer::new(text.into());
        let highlighter = highlight_all(Path::new(path), &buffer, FOREVER).unwrap();
        let text = buffer.line(line);
        highlighter.spans(line).iter().map(|s| (text[s.start as usize..s.end as usize].to_owned(), s.token)).collect()
    }

    #[test]
    fn cores_do_php() {
        let found = tokens("a.php", "<?php\n$a = count($b) + 12; // oi 'x'\nfinal class Catalogo {}\n$s = 'é';", 1);
        let has = |text: &str, token| found.iter().any(|(t, k)| t.trim() == text && *k == token);
        assert!(has("count", Token::Function) && has("12", Token::Number) && has("// oi 'x'", Token::Comment), "{found:?}");
        assert!(!found.iter().any(|(t, _)| t.trim() == "a"));
        let class = tokens("a.php", "<?php\nfinal class Catalogo {}", 1);
        assert!(class.contains(&("Catalogo".into(), Token::Type)) && class.iter().any(|(t, k)| t.contains("class") && *k == Token::Keyword), "{class:?}");
    }

    #[test]
    fn linguagens_do_dia_a_dia() {
        for name in ["a.html", "a.css", "a.scss", "a.js", "a.ts", "a.tsx", "a.jsx", "a.json", "a.md", "a.py", "a.rs", "a.go", "a.c", "a.cpp", "a.cs",
            "a.sh", "a.fish", "a.sql", "a.yml", "a.toml", "a.xml", "a.java", "a.lua", "a.rb", "a.vue", "Dockerfile", "Makefile", ".env.local", "a.ini", "a.diff"] {
            assert!(syntax_for(Path::new(name), "").is_some(), "sem cores para {name}");
        }
        assert!(syntax_for(Path::new("a.txt"), "").is_none());
        assert!(syntax_for(Path::new("script"), "#!/bin/bash").is_some());
    }

    #[test]
    fn editar_da_o_mesmo_que_ler_de_novo() {
        let path = Path::new("a.js");
        let text = "const a = 1;\n/* x\n y */ let b = `t ${a}\n fim`;\nfunction f() { return 'z'; }\n".repeat(4);
        let mut buffer = Buffer::new(text);
        let mut highlighter = Highlighter::new(path, &buffer).unwrap();
        assert!(highlighter.advance(&buffer, usize::MAX, FOREVER));
        let (pieces, mut seed) = (["/*", "*/", "`", "\n", "x\ny", "'", "", "}"], 3usize);
        for round in 0..200 {
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345) % (1 << 31);
            let start = buffer.clamp(seed / 7 % buffer.len());
            let end = buffer.clamp(start + seed / 11 % 5).max(start);
            buffer.select(start, end);
            buffer.insert(pieces[seed / 13 % pieces.len()], Kind::Other);
            if round % 9 == 0 {
                buffer.undo();
            }
            for change in std::mem::take(&mut buffer.line_changes) {
                highlighter.edited(change);
            }
            // Às vezes a leitura fica pela metade, como num quadro curto.
            if round % 3 != 0 {
                highlighter.advance(&buffer, if round % 2 == 0 { usize::MAX } else { 3 }, if round % 2 == 0 { FOREVER } else { Duration::ZERO });
            }
            if round % 6 == 2 {
                assert!(highlighter.advance(&buffer, usize::MAX, FOREVER));
                let fresh = highlight_all(path, &buffer, FOREVER).unwrap();
                for line in 0..buffer.line_count() {
                    assert_eq!(highlighter.spans(line), fresh.spans(line), "rodada {round}, linha {line}: {:?}", buffer.line(line));
                }
            }
        }
    }
}
