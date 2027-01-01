//! Trechos no formato do VS Code, o mesmo dos servidores de linguagem: $1, ${1:nome}, ${1|a,b|}, $0, variáveis
//! como $TM_FILENAME_BASE e \$ para um cifrão de verdade. Um leitor só para o Emmet, os atalhos e as sugestões.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{LazyLock, OnceLock};

use fancy_regex::{Captures, Regex, RegexBuilder};

use super::edit::extension;
use super::markup;

/// Um campo do trecho já escrito: 0 é onde o cursor termina. O mesmo número em vários lugares é o mesmo campo,
/// e o que se digita num aparece nos outros.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    pub index: u32,
    pub offset: usize,
    pub len: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snippet {
    pub text: String,
    pub stops: Vec<Stop>,
}

impl Snippet {
    /// A ordem do Tab: 1, 2, 3... e o 0 por último.
    pub fn order(&self) -> Vec<u32> {
        let mut order: Vec<u32> = self.stops.iter().map(|s| s.index).collect();
        order.sort_by_key(|i| i.wrapping_sub(1));
        order.dedup();
        order
    }
}

#[derive(Clone, Debug)]
enum Part {
    Text(String),
    Field(u32, Option<Vec<Part>>),
    Choice(u32, String),
    Variable(String, Option<Vec<Part>>, Option<Transform>),
}

/// Como o corpo se adapta ao arquivo: o Tab vira o recuo escolhido, e cada linha nova ganha o recuo da linha
/// em que o trecho entrou.
pub struct Layout<'a> {
    pub indent: &'a str,
    pub leading: &'a str,
}

pub fn parse(body: &str, variables: &dyn Fn(&str) -> Option<String>, layout: Option<&Layout>) -> Snippet {
    let mut body = body.replace("\r\n", "\n");
    if let Some(layout) = layout {
        body = body.replace('\t', layout.indent).replace('\n', &format!("\n{}", layout.leading));
    }
    let mut at = 0;
    let parts = parse_parts(&body, &mut at, None, 0);
    // O texto de um campo repetido vem do primeiro que tem texto, em qualquer ordem.
    let mut defaults = HashMap::new();
    collect_defaults(&parts, &mut defaults);
    let mut snippet = Snippet::default();
    render(&parts, &mut snippet, &defaults, variables, 0);
    snippet
}

const MAX_DEPTH: usize = 20;

fn parse_parts(s: &str, at: &mut usize, stop: Option<char>, depth: usize) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut text = String::new();
    while let Some(c) = s[*at..].chars().next() {
        if stop == Some(c) {
            break;
        }
        let rest = &s[*at..];
        if c == '\\' && rest[1..].starts_with(['$', '}', '\\', ',', '|']) {
            text.push(rest.as_bytes()[1] as char);
            *at += 2;
            continue;
        }
        if c == '$' && depth < MAX_DEPTH && let Some((part, end)) = parse_dollar(s, *at, depth) {
            if !text.is_empty() {
                parts.push(Part::Text(std::mem::take(&mut text)));
            }
            parts.push(part);
            *at = end;
            continue;
        }
        text.push(c);
        *at += c.len_utf8();
    }
    if !text.is_empty() {
        parts.push(Part::Text(text));
    }
    parts
}

/// O fim da sequência de caracteres aceitos.
fn span(s: &str, from: usize, accept: impl Fn(char) -> bool) -> usize {
    s[from..].find(|c| !accept(c)).map_or(s.len(), |i| from + i)
}

fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}
fn is_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// A parte que começa no cifrão em `at`, e onde ela termina. None: é um cifrão comum.
fn parse_dollar(s: &str, at: usize, depth: usize) -> Option<(Part, usize)> {
    let next = s[at + 1..].chars().next()?;
    if next.is_ascii_digit() {
        let end = span(s, at + 1, |c| c.is_ascii_digit());
        return Some((Part::Field(s[at + 1..end].parse().ok()?, None), end));
    }
    if is_name_start(next) {
        let end = span(s, at + 1, is_name);
        return Some((Part::Variable(s[at + 1..end].into(), None, None), end));
    }
    if next != '{' {
        return None;
    }
    let start = at + 2;
    let inner = |from: usize| {
        let mut k = from;
        let parts = parse_parts(s, &mut k, Some('}'), depth + 1);
        (k < s.len()).then_some((parts, k + 1))
    };
    let first = s[start..].chars().next()?;
    if first.is_ascii_digit() {
        let end = span(s, start, |c| c.is_ascii_digit());
        let index = s[start..end].parse().ok()?;
        return match s[end..].chars().next()? {
            '}' => Some((Part::Field(index, None), end + 1)),
            ':' => inner(end + 1).map(|(parts, k)| (Part::Field(index, Some(parts)), k)),
            '|' => {
                let close = end + 1 + s[end + 1..].find("|}")?;
                let options = &s[end + 1..close];
                let mut escaped = false;
                let mut choice = String::new();
                for c in options.chars() {
                    match c {
                        _ if escaped => {
                            choice.push(c);
                            escaped = false;
                        }
                        '\\' => escaped = true,
                        ',' => break,
                        _ => choice.push(c),
                    }
                }
                Some((Part::Choice(index, choice), close + 2))
            }
            _ => None,
        };
    }
    if !is_name_start(first) {
        return None;
    }
    let end = span(s, start, is_name);
    let name = s[start..end].to_owned();
    match s[end..].chars().next()? {
        '}' => Some((Part::Variable(name, None, None), end + 1)),
        ':' => inner(end + 1).map(|(parts, k)| (Part::Variable(name, Some(parts), None), k)),
        // ${NOME/regex/formato/opções}, como o quote do Markdown, que põe "> " em cada linha selecionada.
        '/' => match Transform::parse(s, end) {
            Some((change, k)) => Some((Part::Variable(name, None, Some(change)), k)),
            // Expressão que não dá para entender: vale o valor da variável, sem mudar nada.
            None => {
                let mut escaped = false;
                let close = s[end..].char_indices().find(|(_, c)| {
                    let found = !escaped && *c == '}';
                    escaped = !escaped && *c == '\\';
                    found
                });
                close.map(|(i, _)| (Part::Variable(name, None, None), end + i + 1))
            }
        },
        _ => None,
    }
}

fn collect_defaults(parts: &[Part], defaults: &mut HashMap<u32, Vec<Part>>) {
    for part in parts {
        match part {
            Part::Field(index, Some(inner)) if !inner.is_empty() => {
                defaults.entry(*index).or_insert_with(|| inner.clone());
                collect_defaults(inner, defaults);
            }
            Part::Choice(index, first) => {
                defaults.entry(*index).or_insert_with(|| vec![Part::Text(first.clone())]);
            }
            Part::Variable(_, Some(inner), _) => collect_defaults(inner, defaults),
            _ => {}
        }
    }
}

/// As variáveis do VS Code: sem valor, somem do texto, em vez de virar "$TM_SELECTED_TEXT".
fn is_known_variable(name: &str) -> bool {
    ["TM_", "CURRENT_", "BLOCK_COMMENT_", "WORKSPACE_"].iter().any(|p| name.starts_with(p))
        || matches!(name, "CLIPBOARD" | "UUID" | "LINE_COMMENT" | "RANDOM" | "RANDOM_HEX")
}

fn render(parts: &[Part], out: &mut Snippet, defaults: &HashMap<u32, Vec<Part>>, variables: &dyn Fn(&str) -> Option<String>, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    for part in parts {
        match part {
            Part::Text(text) => out.text += text,
            Part::Field(index, own) => {
                let offset = out.text.len();
                // Um campo repetido sem texto próprio mostra o texto do outro, como o $i de um for.
                let shared = || defaults.get(index).filter(|_| *index != 0);
                if let Some(content) = own.as_ref().or_else(shared) {
                    render(content, out, defaults, variables, depth + 1);
                }
                out.stops.push(Stop { index: *index, offset, len: out.text.len() - offset });
            }
            Part::Choice(index, first) => {
                out.stops.push(Stop { index: *index, offset: out.text.len(), len: first.len() });
                out.text += first;
            }
            Part::Variable(name, default, change) => {
                let value = variables(name);
                // Como no VS Code, a transformação vale até sem valor: o quote sem seleção vira "> ".
                match (change, value, default) {
                    (Some(change), value, _) => out.text += &change.apply(&value.unwrap_or_default()),
                    (None, Some(value), _) => out.text += &value,
                    (None, None, Some(default)) => render(default, out, defaults, variables, depth + 1),
                    // Desconhecida: no PHP, um $nome que o servidor esqueceu de escapar é a variável dele.
                    (None, None, None) if !is_known_variable(name) => {
                        out.text.push('$');
                        out.text += name;
                    }
                    _ => {}
                }
            }
        }
    }
}

/// ${NOME/regex/formato/opções}. O formato aceita $1, ${1}, ${1:/upcase} e afins, ${1:+se}, ${1:?se:senão},
/// ${1:-senão} e ${1:senão}.
#[derive(Clone, Debug)]
struct Transform {
    pattern: Regex,
    global: bool,
    format: Vec<Piece>,
}

#[derive(Clone, Debug)]
enum Piece {
    Text(String),
    Group { index: usize, case: Option<String>, yes: Option<String>, no: Option<String> },
}

impl Transform {
    /// `slash` é a primeira "/", logo depois do nome. Devolve também a posição depois da "}" que fecha.
    fn parse(s: &str, slash: usize) -> Option<(Self, usize)> {
        let mut chars = s[slash + 1..].char_indices().map(|(i, c)| (slash + 1 + i, c)).peekable();
        let mut pattern = String::new();
        loop {
            match chars.next()?.1 {
                '/' => break,
                // \/ é a barra dentro da regex; as outras barras invertidas são da própria regex.
                '\\' => {
                    let next = chars.next()?.1;
                    if next != '/' {
                        pattern.push('\\');
                    }
                    pattern.push(next);
                }
                c => pattern.push(c),
            }
        }

        let mut k = chars.peek()?.0;
        let mut format = Vec::new();
        let mut text = String::new();
        loop {
            let c = s[k..].chars().next()?;
            if c == '/' {
                break;
            }
            if c == '\\' {
                let next = s[k + 1..].chars().next()?;
                text.push(next);
                k += 1 + next.len_utf8();
            } else if c == '$' && let Some((group, end)) = Self::parse_group(s, k) {
                if !text.is_empty() {
                    format.push(Piece::Text(std::mem::take(&mut text)));
                }
                format.push(group);
                k = end;
            } else {
                text.push(c);
                k += c.len_utf8();
            }
        }
        if !text.is_empty() {
            format.push(Piece::Text(text));
        }
        let close = k + s[k..].find('}')?;
        let options = &s[k + 1..close];
        // O trecho pode vir de um servidor de linguagem: uma regex lenta não pode travar a digitação.
        let pattern = RegexBuilder::new(&pattern)
            .case_insensitive(options.contains('i'))
            .multi_line(options.contains('m'))
            .dot_matches_new_line(options.contains('s'))
            .backtrack_limit(100_000)
            .build()
            .ok()?;
        Some((Self { pattern, global: options.contains('g'), format }, close + 1))
    }

    fn parse_group(s: &str, at: usize) -> Option<(Piece, usize)> {
        let plain = |index| Piece::Group { index, case: None, yes: None, no: None };
        let digit = |c: char| c.is_ascii_digit();
        if s[at + 1..].starts_with(digit) {
            let end = span(s, at + 1, digit);
            return Some((plain(s[at + 1..end].parse().ok()?), end));
        }
        let start = at + 2;
        if !s[at + 1..].starts_with('{') || !s[start..].starts_with(digit) {
            return None;
        }
        let end = span(s, start, digit);
        let index = s[start..end].parse().ok()?;
        if s[end..].starts_with('}') {
            return Some((plain(index), end + 1));
        }
        let rest = s[end..].strip_prefix(':')?;
        if let Some(case) = rest.strip_prefix('/') {
            let close = case.find('}')?;
            return Some((Piece::Group { index, case: Some(case[..close].into()), yes: None, no: None }, end + 2 + close + 1));
        }
        let kind = rest.chars().next()?;
        let mut k = end + 1 + usize::from(matches!(kind, '+' | '?' | '-'));
        let mut read = |stops: &[char]| {
            let mut value = String::new();
            while let Some(c) = s[k..].chars().next().filter(|c| !stops.contains(c)) {
                k += c.len_utf8();
                value.push(if c == '\\' && let Some(next) = s[k..].chars().next() {
                    k += next.len_utf8();
                    next
                } else {
                    c
                });
            }
            (value, s[k..].chars().next().is_some().then_some(k))
        };
        let (first, _) = read(if kind == '?' { &[':', '}'] } else { &['}'] });
        let (yes, no) = match kind {
            '+' => (Some(first), None),
            '?' => {
                let (second, _) = read(&['}']);
                (Some(first), Some(second.strip_prefix(':').unwrap_or(&second).to_owned()))
            }
            _ => (None, Some(first)),
        };
        s[k..].starts_with('}').then_some((Piece::Group { index, case: None, yes, no }, k + 1))
    }

    fn apply(&self, value: &str) -> String {
        let mut matched = false;
        let limit = if self.global { 0 } else { 1 };
        let replaced = self.pattern.try_replacen(value, limit, |groups: &Captures<str>| {
            matched = true;
            self.replace(Some(groups))
        });
        let Ok(replaced) = replaced.map(|r| r.into_owned()) else { return value.to_owned() };
        // Sem nenhuma correspondência, o VS Code ainda usa os "senão" do formato.
        if !matched && self.format.iter().any(|p| matches!(p, Piece::Group { no: Some(_), .. })) {
            return self.replace(None);
        }
        replaced
    }

    fn replace(&self, groups: Option<&Captures<str>>) -> String {
        let mut result = String::new();
        for piece in &self.format {
            match piece {
                Piece::Text(text) => result += text,
                Piece::Group { index, case, yes, no } => {
                    let value = groups.and_then(|g| g.get(*index)).map_or("", |m| m.as_str());
                    result += &match (case.as_deref(), yes, no) {
                        (Some("upcase"), ..) => value.to_uppercase(),
                        (Some("downcase"), ..) => value.to_lowercase(),
                        (Some("capitalize"), ..) => capitalize(value),
                        (Some("pascalcase"), ..) => words(value, false),
                        (Some("camelcase"), ..) => words(value, true),
                        (_, Some(yes), _) if !value.is_empty() => yes.clone(),
                        (_, _, Some(no)) if value.is_empty() => no.clone(),
                        _ => value.to_owned(),
                    };
                }
            }
        }
        result
    }
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or(String::new(), |c| c.to_uppercase().chain(chars).collect())
}

fn words(text: &str, camel: bool) -> String {
    let words: Vec<&str> = text.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return text.to_owned();
    }
    words
        .iter()
        .enumerate()
        .map(|(i, w)| if camel && i == 0 { w[..1].to_ascii_lowercase() + &w[1..] } else { capitalize(w) })
        .collect()
}

// Os atalhos que o VS Code traz de fábrica, copiados dos arquivos dele (licença MIT, em assets/snippets).
// CSS, Python, Go, Rust e JSON não têm nenhum lá: nelas, quem ajuda é o Emmet ou o servidor de linguagem.

#[derive(Clone, Debug)]
pub struct Entry {
    pub prefix: String,
    pub body: String,
    pub name: String,
}

pub fn library(language: &str) -> &'static [Entry] {
    macro_rules! files {
        ($($name:literal),*) => {
            [$(($name, include_str!(concat!("../../assets/snippets/", $name, ".code-snippets")))),*]
        };
    }
    static TABLE: LazyLock<HashMap<&str, (&str, OnceLock<Vec<Entry>>)>> = LazyLock::new(|| {
        files!("php", "javascript", "typescript", "markdown", "csharp", "c", "cpp")
            .into_iter()
            .map(|(name, text)| (name, (text, OnceLock::new())))
            .collect()
    });
    TABLE.get(language).map_or(&[], |(text, entries)| entries.get_or_init(|| load(text)))
}

fn load(text: &str) -> Vec<Entry> {
    let Ok(serde_json::Value::Object(root)) = serde_json::from_str(&strip_json(text)) else { return Vec::new() };
    let strings = |value: &serde_json::Value| -> Vec<String> {
        match value {
            serde_json::Value::Array(items) => items.iter().filter_map(|i| i.as_str().map(Into::into)).collect(),
            other => other.as_str().map(Into::into).into_iter().collect(),
        }
    };
    let mut entries = Vec::new();
    for (name, value) in root {
        let body = strings(&value["body"]).join("\n");
        // "keyval,kvp" no PHP: dois prefixos numa string só.
        for prefix in strings(&value["prefix"]).iter().flat_map(|p| p.split(',')).map(str::trim).filter(|p| !p.is_empty()) {
            entries.push(Entry { prefix: prefix.into(), body: body.clone(), name: name.clone() });
        }
    }
    entries
}

/// Tira os comentários e as vírgulas sobrando, que os arquivos do VS Code aceitam e o JSON não.
pub fn strip_json(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        if quoted {
            result.push(c);
            match c {
                '\\' => result.extend(chars.next()),
                '"' => quoted = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('/', Some('/')) => while chars.next_if(|c| *c != '\n').is_some() {},
            ('/', Some('*')) => {
                let mut last = ' ';
                for c in chars.by_ref().skip(1) {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            ('}' | ']', _) => {
                let kept = result.trim_end().len();
                if result[..kept].ends_with(',') {
                    result.truncate(kept - 1);
                }
                result.push(c);
            }
            _ => {
                quoted = c == '"';
                result.push(c);
            }
        }
    }
    result
}

/// A linguagem dos atalhos no cursor: PHP dentro de <?php, JavaScript dentro de <script>.
pub fn language_at(path: &Path, text: &str, offset: usize) -> Option<&'static str> {
    let script = || markup::in_script(text, offset).then_some("javascript");
    match extension(path).as_str() {
        "php" | "phtml" if markup::in_php(text, offset) => Some("php"),
        "php" | "phtml" | "html" | "htm" | "vue" | "svelte" => script(),
        "js" | "mjs" | "cjs" | "jsx" => Some("javascript"),
        "ts" | "tsx" | "mts" | "cts" => Some("typescript"),
        "md" | "markdown" => Some("markdown"),
        "cs" => Some("csharp"),
        "c" | "h" => Some("c"),
        "cpp" | "hpp" | "cc" | "cxx" | "hh" => Some("cpp"),
        _ => None,
    }
}

/// Onde começa a palavra logo antes do cursor, que escolhe os atalhos. Depois de "$", "." ou "->" é um nome do
/// código, como uma variável do PHP ou um método, e ali atalho nenhum faz sentido.
pub fn word_before(text: &str, caret: usize) -> Option<usize> {
    let before = text[..caret].trim_end_matches(|c: char| c.is_alphanumeric() || c == '_');
    let before = before.strip_suffix('#').unwrap_or(before);
    (!before.ends_with(['$', '.', '>', ':', '\\'])).then_some(before.len())
}

/// Como no VS Code: as letras digitadas aparecem em ordem no prefixo, e a primeira bate. "fe" acha "foreach".
pub fn matches(prefix: &str, word: &str) -> bool {
    let mut letters = prefix.chars().flat_map(char::to_lowercase);
    let mut wanted = word.chars().flat_map(char::to_lowercase);
    match wanted.next() {
        None => true,
        first => letters.next() == first && wanted.all(|w| letters.any(|c| c == w)),
    }
}

/// Os atalhos da linguagem para a palavra digitada, os que começam por ela primeiro.
pub fn matching(language: &str, word: &str) -> Vec<&'static Entry> {
    let mut found: Vec<&Entry> = library(language).iter().filter(|e| matches(&e.prefix, word)).collect();
    let word = word.to_lowercase();
    found.sort_by_cached_key(|e| {
        let prefix = e.prefix.to_lowercase();
        (!prefix.starts_with(&word), prefix)
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(body: &str) -> String {
        parse(body, &|name| (name == "TM_SELECTED_TEXT").then(|| "a\nb".into()), None).text
    }

    #[test]
    fn campos_variaveis_e_escapes() {
        let s = parse("for ($${1:i} = 0; $$1 < ${2|n,m|}; $$1++) { $0 }", &|_| None, None);
        assert_eq!(s.text, "for ($i = 0; $i < n; $i++) {  }");
        assert_eq!(s.order(), [1, 2, 0]);
        assert_eq!(s.stops.iter().filter(|s| s.index == 1).count(), 3);
        assert_eq!(text(r"\$a \} $nome ${TM_FILENAME}"), "$a } $nome ");
        assert_eq!(text("${1:a ${2:b}}"), "a b");
        assert_eq!(text("${nada:padrão} ${1:aberto"), "padrão ${1:aberto");
        assert_eq!(text("$ 10"), "$ 10");
    }

    #[test]
    fn transformacoes() {
        assert_eq!(text("${TM_SELECTED_TEXT/^/> /gm}"), "> a\n> b");
        assert_eq!(text("${TM_SELECTED_TEXT/(.*)\\n(.*)/${1:/upcase}-$2/}"), "A-b");
        assert_eq!(text("${TM_SELECTED_TEXT/(x)?.*/${1:?sim:não}/s}"), "não");
        assert_eq!(text("${CLIPBOARD/(x)/${1:-vazio}/}"), "vazio");
        assert_eq!(words("minha-classe boa", false), "MinhaClasseBoa");
        assert_eq!(words("minha-classe", true), "minhaClasse");
    }

    #[test]
    fn recuo_do_arquivo() {
        let layout = Layout { indent: "  ", leading: "    " };
        assert_eq!(parse("a {\n\t$0\n}", &|_| None, Some(&layout)).text, "a {\n      \n    }");
    }

    #[test]
    fn biblioteca_do_vscode() {
        for (language, prefix) in [
            ("php", "foreach"), ("php", "keyval"), ("php", "kvp"), ("javascript", "log"), ("javascript", "forof"),
            ("typescript", "ctor"), ("markdown", "bold"), ("csharp", "#region"), ("c", "#region"), ("cpp", "#endregion"),
        ] {
            assert!(library(language).iter().any(|e| e.prefix == prefix), "{language} {prefix}");
        }
        for (prefix, word, expected) in
            [("foreach", "fe", true), ("foreach", "FOR", true), ("foreach", "ef", false), ("foreach", "oreach", false), ("if", "", true)]
        {
            assert_eq!(matches(prefix, word), expected, "{prefix} {word}");
        }
        assert_eq!(matching("php", "for")[0].prefix, "for");
    }

    #[test]
    fn linguagem_e_palavra_no_cursor() {
        let at = |file: &str, text: &str| language_at(Path::new(file), text, text.len());
        assert_eq!(at("a.php", "<?php\n"), Some("php"));
        assert_eq!(at("a.php", "<p>"), None);
        assert_eq!(at("a.html", "<script>\n"), Some("javascript"));
        assert_eq!(at("a.css", ""), None);
        for (t, expected) in [("  fo", Some(2)), ("#reg", Some(0)), ("", Some(0)), ("$fo", None), ("$a->fo", None), ("ação", Some(0))] {
            assert_eq!(word_before(t, t.len()), expected, "{t}");
        }
    }

    #[test]
    fn todo_atalho_pode_ser_lido() {
        for language in ["php", "javascript", "typescript", "markdown", "csharp", "c", "cpp"] {
            for entry in library(language) {
                let s = parse(&entry.body, &|_| None, None);
                assert!(s.stops.iter().all(|f| s.text.get(f.offset..f.offset + f.len).is_some()), "{}", entry.name);
            }
        }
    }
}
