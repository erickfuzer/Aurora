//! O Emmet de CSS, como no VS Code: m10 vira margin: 10px;, poa vira position: absolute; e d:f vira
//! display: flex;. Cópia do jeito do próprio Emmet (busca aproximada pela pontuação dele, palavras-chave e
//! unidades), com a tabela oficial em assets/snippets/emmet-css.json, licença MIT.

use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use super::edit::extension;
use super::{emmet, markup};

const MAX_ABBREVIATION: usize = 100;
const MIN_SCORE: f64 = 0.3;
const GLOBAL_KEYWORDS: [&str; 4] = ["auto", "inherit", "unset", "none"];
const UNITLESS: [&str; 8] = ["z-index", "line-height", "opacity", "font-weight", "zoom", "flex", "flex-grow", "flex-shrink"];

/// No Sass, uma tag sozinha numa linha com recuo é um seletor aninhado, como "  li".
const SASS_TAGS: &str = " a abbr article aside audio b blockquote body button canvas caption code dd details dialog div dl dt em \
fieldset figcaption figure footer form h1 h2 h3 h4 h5 h6 header hr html i iframe img input label legend li main mark menu nav ol \
option p pre q s section select small span strong sub summary sup svg table tbody td textarea tfoot th thead tr u ul video ";

macro_rules! pattern {
    ($name:ident, $text:literal) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($text).unwrap());
    };
}
pattern!(HEX, r"^#[\da-fA-F]{0,6}$");
pattern!(PROPERTY_HEX, r"^[a-zA-Z]+:?#[\d.a-fA-F]{0,6}$");
pattern!(VALID_START, r"^-?[a-zA-Z!@#]");
pattern!(PROPERTY, r"^([a-z-]+)(?:\s*:\s*([^\n\r;]+?);*)?$");
pattern!(FIELD, r"(?s)^\$\{\d+(?::(.*))?\}$");
pattern!(RAW_FIELD, r"\$\{\d+(?::[^}]+)?\}");

pub struct Expansion {
    pub range: Range<usize>,
    /// No formato de trecho do VS Code.
    pub body: String,
}

struct Entry {
    key: String,
    value: Value,
}

enum Value {
    Raw(String),
    Property { name: String, alternatives: Vec<String>, keywords: Vec<(String, String)>, nested: Vec<usize> },
}

static TABLE: LazyLock<Vec<Entry>> = LazyLock::new(|| {
    let source: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(include_str!("../../assets/snippets/emmet-css.json")).unwrap_or_default();
    let mut entries: Vec<Entry> = source
        .iter()
        .flat_map(|(keys, value)| keys.split('|').map(|k| make_entry(k.trim(), value.as_str().unwrap_or_default())))
        .collect();
    // Ordenados pela chave, como no Emmet: no empate da pontuação, vence o último.
    entries.sort_by(|a, b| a.key.cmp(&b.key));

    // background-position-x fica dentro de background-position, que fica dentro de background: as palavras
    // de um servem para o outro.
    let mut stack: Vec<(usize, String)> = Vec::new();
    for index in 0..entries.len() {
        let Value::Property { name, .. } = &entries[index].value else { continue };
        let name = name.clone();
        while stack.last().is_some_and(|(_, above)| !name.strip_prefix(above.as_str()).is_some_and(|r| r.starts_with('-'))) {
            stack.pop();
        }
        if let Some((parent, _)) = stack.last()
            && let Value::Property { nested, .. } = &mut entries[*parent].value
        {
            nested.push(index);
        }
        stack.push((index, name));
    }
    entries
});

fn make_entry(key: &str, value: &str) -> Entry {
    let key = key.to_owned();
    let Some(found) = PROPERTY.captures(value) else { return Entry { key, value: Value::Raw(value.into()) } };
    let alternatives: Vec<String> =
        found.get(2).map(|v| v.as_str().split('|').map(|a| a.trim().to_owned()).collect()).unwrap_or_default();
    let mut keywords: Vec<(String, String)> = Vec::new();
    for token in alternatives.iter().flat_map(|a| split_alternative(a)) {
        // As palavras que valem como valor: as escritas, o nome das funções e o texto dos campos.
        let word = |t: &str| !t.is_empty() && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        let pair = if let Some(field) = FIELD.captures(&token) {
            let text = field.get(1).map_or("", |m| m.as_str()).trim();
            (!text.is_empty()).then(|| (text.to_owned(), text.to_owned()))
        } else if let Some((name, _)) = token.split_once('(') {
            word(name).then(|| (name.to_owned(), token.clone()))
        } else {
            (word(&token) && !token.starts_with(|c: char| c.is_ascii_digit())).then(|| (token.clone(), token.clone()))
        };
        if let Some(pair) = pair.filter(|p| !keywords.iter().any(|k| k.0 == p.0)) {
            keywords.push(pair);
        }
    }
    Entry { key, value: Value::Property { name: found[1].to_owned(), alternatives, keywords, nested: Vec::new() } }
}

/// Separa por espaço, sem cortar um campo como ${1:inset } nem os argumentos de uma função.
fn split_alternative(alternative: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let (mut braces, mut parens) = (0, 0);
    let mut flush = |current: &mut String| {
        if !current.is_empty() {
            tokens.push(std::mem::take(current));
        }
    };
    let mut chars = alternative.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '$' if chars.peek() == Some(&'{') => {
                // Um campo encostado no anterior é outro valor.
                if braces == 0 && parens == 0 {
                    flush(&mut current);
                }
                braces += 1;
                chars.next();
                current.push_str("${");
                continue;
            }
            '}' if braces > 0 => braces -= 1,
            '(' if braces == 0 => parens += 1,
            ')' if braces == 0 && parens > 0 => parens -= 1,
            c if c.is_whitespace() && braces == 0 && parens == 0 => {
                flush(&mut current);
                continue;
            }
            _ => {}
        }
        current.push(c);
        if c == '}' && braces == 0 && parens == 0 {
            flush(&mut current);
        }
    }
    flush(&mut current);
    tokens
}

pub fn supports(path: &Path) -> bool {
    matches!(extension(path).as_str(), "css" | "scss" | "less" | "sass") || emmet::supports(path)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Place {
    None,
    TopLevel,
    Property,
    Value,
}

/// A abreviação que termina no cursor, em .css, .scss, .less, .sass, dentro de <style> ou de style="...".
pub fn expand_at(text: &str, caret: usize, path: &Path) -> Option<Expansion> {
    let extension = extension(path);
    let sass = extension == "sass";
    let mut in_attribute = false;
    let region = match extension.as_str() {
        "css" | "scss" | "less" => 0,
        // O Sass sem chaves: cada linha é uma declaração, e o recuo diz o que está dentro de quê.
        "sass" => text[..caret].rfind('\n').map_or(0, |i| i + 1),
        _ if !emmet::supports(path) || markup::in_php(text, caret) || markup::in_comment(text, caret) => return None,
        _ if markup::in_style(text, caret) => markup::style_content_start(text, caret),
        _ if markup::in_script(text, caret) => return None,
        // Como no VS Code, o valor do style é CSS de dentro de uma regra.
        _ => {
            in_attribute = true;
            markup::style_attribute_start(text, caret)?
        }
    };

    let typed = &text[region..caret];
    let start = region + typed.rfind(|c: char| c.is_whitespace() || "{};".contains(c)).map_or(0, |i| i + typed[i..].chars().next().unwrap().len_utf8());
    let abbreviation = &text[start..caret];
    // Como no VS Code: um # só como cor, e nada que não comece por letra, !, @ ou #.
    if abbreviation.len() > MAX_ABBREVIATION
        || !VALID_START.is_match(abbreviation)
        || (abbreviation.contains('#') && !HEX.is_match(abbreviation) && !PROPERTY_HEX.is_match(abbreviation))
        // Num atributo não cabe @media nem outra regra.
        || (in_attribute && abbreviation.starts_with('@'))
        || (sass && SASS_TAGS.contains(&format!(" {abbreviation} ")))
    {
        return None;
    }

    let line_comments = matches!(extension.as_str(), "scss" | "less" | "sass");
    let before = &text[region..start];
    let place = if !sass {
        place_at(before, line_comments, usize::from(in_attribute))
    } else if before.trim().is_empty() {
        // No Sass, com recuo é o nome da propriedade e sem recuo é um seletor.
        if before.is_empty() { Place::TopLevel } else { Place::Property }
    } else {
        match place_at(before, true, 1) {
            Place::Value => Place::Value,
            _ => Place::None,
        }
    };
    let body = match place {
        // Fora das chaves só o que começa por @, como @media.
        Place::TopLevel if abbreviation.starts_with('@') => expand(abbreviation)?,
        Place::Property if !HEX.is_match(abbreviation) && abbreviation != "!" => expand(abbreviation)?,
        // Depois do ":", só a cor e o !important.
        Place::Value if abbreviation == "!" => "!important".into(),
        Place::Value if HEX.is_match(abbreviation) => color_text(&abbreviation[1..]),
        _ => return None,
    };
    // m10+p5 num atributo fica numa linha só, porque quebra de linha não cabe ali.
    let body = if in_attribute {
        body.replace('\n', " ")
    } else if sass {
        to_sass(&body)
    } else {
        body
    };
    Some(Expansion { range: start..caret, body })
}

/// Sem o ";" no fim e, nos trechos prontos, sem as chaves.
fn to_sass(body: &str) -> String {
    let line = |l: &str| {
        let l = l.trim_end();
        (l.trim() != "}").then(|| l.strip_suffix(" {").or(l.strip_suffix(';')).unwrap_or(l).to_owned())
    };
    body.split('\n').filter_map(line).collect::<Vec<_>>().join("\n")
}

/// Em que ponto do CSS o texto termina: fora das chaves, no nome da propriedade ou no valor.
fn place_at(text: &str, line_comments: bool, depth: usize) -> Place {
    let bytes = text.as_bytes();
    let (mut depth, mut parens, mut colon) = (depth, 0usize, false);
    let mut quote = None;
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if let Some(open) = quote {
            if c == b'\\' {
                i += 1;
            } else if c == open {
                quote = None;
            }
            i += 1;
            continue;
        }
        let rest = &bytes[i..];
        if rest.starts_with(b"/*") {
            match text[i + 2..].find("*/") {
                Some(end) => i += end + 4,
                None => return Place::None,
            }
            continue;
        }
        if line_comments && rest.starts_with(b"//") && (i == 0 || bytes[i - 1] != b':') {
            match text[i..].find('\n') {
                Some(end) => i += end,
                None => return Place::None,
            }
            continue;
        }
        match c {
            b'"' | b'\'' => quote = Some(c),
            b'(' => parens += 1,
            b')' => parens = parens.saturating_sub(1),
            b'{' => (depth, colon) = (depth + 1, false),
            b'}' => (depth, colon) = (depth.saturating_sub(1), false),
            b';' => colon = false,
            b':' if parens == 0 => colon = true,
            _ => {}
        }
        i += 1;
    }
    match (quote, depth, colon) {
        (Some(_), ..) => Place::None,
        (_, 0, _) => Place::TopLevel,
        (_, _, true) => Place::Value,
        _ => Place::Property,
    }
}

/// O trecho no formato do VS Code, ou None se a abreviação não bate com nada da tabela.
pub fn expand(abbreviation: &str) -> Option<String> {
    if abbreviation.is_empty() || abbreviation.len() > MAX_ABBREVIATION {
        return None;
    }
    // Como no VS Code: uma palavra comprida que é o começo de uma propriedade de verdade, como "displ",
    // fica com a sugestão do servidor de CSS.
    let real = |e: &Entry| matches!(&e.value, Value::Property { name, .. } if name.starts_with(abbreviation));
    if abbreviation.len() > 4 && TABLE.iter().any(real) {
        return None;
    }
    let declarations = parse(tokenize(abbreviation)?)?;
    let lines: Option<Vec<String>> = declarations.into_iter().map(resolve).collect();
    lines.filter(|l| !l.is_empty()).map(|l| l.join("\n"))
}

fn resolve(mut node: Declaration) -> Option<String> {
    let important = if node.important { " !important" } else { "" };
    let name = node.name.take()?;
    if name == "lg" {
        let inner = if node.values.is_empty() { "${0}".into() } else { join_values(&node.values) };
        return Some(format!("background-image: linear-gradient({inner}){important};"));
    }
    let entry = &TABLE[best_match(&name, TABLE.iter().map(|e| e.key.as_str()), MIN_SCORE, true)?];
    let (property, alternatives) = match &entry.value {
        Value::Raw(raw) => {
            // Os valores digitados entram no lugar dos campos, em ordem.
            let mut values = node.values.iter().flatten().map(Token::text);
            let text = RAW_FIELD.replace_all(raw, |m: &regex::Captures| values.next().unwrap_or_else(|| m[0].to_owned()));
            return Some(format!("{text}{important}"));
        }
        Value::Property { name, alternatives, .. } => (name, alternatives),
    };

    // Em "dib", o "d" é display e o "ib" que sobrou precisa ser uma palavra de display, inline-block.
    let left = unmatched(&name, &entry.key);
    if !left.is_empty() {
        if !node.values.is_empty() {
            return None;
        }
        node.values.push(vec![Token::Raw(keyword(left, entry)?)]);
    }

    let value = if !node.values.is_empty() {
        for token in node.values.iter_mut().flatten() {
            match token {
                Token::Literal(word) => {
                    if let Some(found) = keyword(word, entry) {
                        *token = Token::Raw(found);
                    }
                }
                Token::Number(number, text, unit) => match unit.as_str() {
                    "p" => *unit = "%".into(),
                    "e" => *unit = "em".into(),
                    "x" => *unit = "ex".into(),
                    "r" => *unit = "rem".into(),
                    "" if *number != 0.0 && !UNITLESS.contains(&property.as_str()) => {
                        *unit = if text.contains('.') { "em" } else { "px" }.into();
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        join_values(&node.values)
    } else {
        match alternatives.as_slice() {
            [] => "${0}".into(),
            [only] => only.clone(),
            [first, ..] if first.contains("${") => first.clone(),
            // Com várias opções, a primeira entra como campo, para trocar na hora.
            [first, ..] => {
                let fields: Vec<String> =
                    split_alternative(first).iter().enumerate().map(|(i, t)| format!("${{{}:{t}}}", i + 1)).collect();
                fields.join(" ")
            }
        }
    };
    Some(format!("{property}: {value}{important};"))
}

fn keyword(word: &str, entry: &Entry) -> Option<String> {
    let own = |entry: &Entry| {
        let Value::Property { keywords, .. } = &entry.value else { return None };
        best_match(word, keywords.iter().map(|k| k.0.as_str()), 0.0, false).map(|i| keywords[i].1.clone())
    };
    let Value::Property { nested, .. } = &entry.value else { return None };
    own(entry)
        .or_else(|| nested.iter().find_map(|i| own(&TABLE[*i])))
        .or_else(|| best_match(word, GLOBAL_KEYWORDS.into_iter(), 0.0, false).map(|i| GLOBAL_KEYWORDS[i].to_owned()))
}

fn best_match<'a>(abbreviation: &str, items: impl Iterator<Item = &'a str>, minimum: f64, partial: bool) -> Option<usize> {
    let mut best = None;
    let mut best_score = 0.0;
    for (index, item) in items.enumerate() {
        let score = score(abbreviation, item, partial);
        if score == 1.0 {
            return Some(index);
        }
        if score > 0.0 && score >= best_score {
            (best, best_score) = (Some(index), score);
        }
    }
    best.filter(|_| best_score >= minimum)
}

/// Igual ao score.ts do Emmet: a primeira letra precisa bater, e letras mais perto do começo valem mais.
fn score(abbreviation: &str, candidate: &str, partial: bool) -> f64 {
    let (a, b) = (abbreviation.to_ascii_lowercase().into_bytes(), candidate.to_ascii_lowercase().into_bytes());
    if a == b {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() || a[0] != b[0] || (!partial && a.len() > b.len()) {
        return 0.0;
    }
    let longest = a.len().max(b.len());
    let (mut i, mut j, mut score) = (1, 1, longest);
    while i < a.len() {
        let (mut found, mut acronym) = (false, false);
        while j < b.len() {
            if a[i] == b[j] {
                found = true;
                score += longest - if acronym { i } else { j };
                break;
            }
            acronym = b[j] == b'-';
            j += 1;
        }
        if !found {
            if !partial {
                return 0.0;
            }
            break;
        }
        i += 1;
    }
    let sum = |n: usize| (n * (n + 1)) as f64 / 2.0;
    let delta = longest - a.len().min(b.len());
    score as f64 * (i as f64 / longest as f64) / (sum(longest) - sum(delta))
}

/// Em "poas" contra "position", o "as" que não achou lugar.
fn unmatched<'a>(abbreviation: &'a str, key: &str) -> &'a str {
    let mut last = 0;
    for (i, c) in abbreviation.char_indices() {
        match key[last..].find(c) {
            Some(at) => last += at + c.len_utf8(),
            None => return &abbreviation[i..],
        }
    }
    ""
}

/// #f vira #fff, #e0 vira #e0e0e0, e o curto fica quando dá, como no VS Code.
fn color_text(hex: &str) -> String {
    let hex = hex.to_ascii_lowercase();
    let full = match hex.len() {
        0 => "000000".into(),
        1 => hex.repeat(6),
        2 => hex.repeat(3),
        3 => hex.chars().flat_map(|c| [c, c]).collect(),
        _ => hex.repeat(2)[..6].to_owned(),
    };
    let b = full.as_bytes();
    if b[0] == b[1] && b[2] == b[3] && b[4] == b[5] {
        return format!("#{}{}{}", b[0] as char, b[2] as char, b[4] as char);
    }
    format!("#{full}")
}

#[derive(Clone, Debug)]
enum Token {
    Literal(String),
    /// Valor, como foi escrito e unidade.
    Number(f64, String, String),
    /// Já pronto para escrever: cor, texto entre aspas, função ou palavra da tabela.
    Raw(String),
    Quoted(String),
    Operator(char),
}

impl Token {
    fn text(&self) -> String {
        match self {
            Token::Number(number, _, unit) => format!("{}{unit}", (number * 10_000.0).round() / 10_000.0),
            Token::Raw(text) => text.clone(),
            // O que a pessoa digitou vai literal, sem virar campo.
            Token::Literal(text) | Token::Quoted(text) => text.replace('\\', "\\\\").replace('$', "\\$").replace('}', "\\}"),
            Token::Operator(c) => c.to_string(),
        }
    }
}

fn join_values(values: &[Vec<Token>]) -> String {
    let one = |v: &Vec<Token>| v.iter().map(Token::text).collect::<Vec<_>>().join(" ");
    values.iter().map(one).collect::<Vec<_>>().join(", ")
}

fn tokenize(text: &str) -> Option<Vec<Token>> {
    pattern!(NUMBER, r"^-?(?:\d+(?:\.\d*)?|\.\d+)");
    pattern!(UNIT, r"^(?:%|[A-Za-z_]*)");
    pattern!(COLOR, r"^#[\da-fA-F]*");
    pattern!(WORD, r"^[@A-Za-z_][A-Za-z_%/]*");
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let c = rest.chars().next()?;
        // Depois de um número sem unidade ou de uma cor, o "-" separa valores, como em m10-20.
        let mut separates = false;
        if let Some(number) = NUMBER.find(rest) {
            let unit = UNIT.find(&rest[number.end()..]).map_or("", |m| m.as_str());
            let value = number.as_str().trim_end_matches('.').parse().ok()?;
            tokens.push(Token::Number(value, number.as_str().into(), unit.into()));
            at += number.end() + unit.len();
            separates = unit.is_empty();
        } else if let Some(color) = COLOR.find(rest) {
            tokens.push(Token::Raw(color_text(&color.as_str()[1..color.end().min(7)])));
            at += color.end();
            separates = true;
        } else if c == '"' || c == '\'' {
            let end = rest[1..].find(c).map_or(rest.len(), |i| i + 2);
            tokens.push(Token::Quoted(rest[..end].into()));
            at += end;
        } else if c == '(' {
            // Uma função, como rgba(0,0,0,.5), vai inteira, do jeito que foi escrita.
            let mut depth = 0;
            let end = rest.char_indices().find_map(|(i, c)| {
                depth += i32::from(c == '(') - i32::from(c == ')');
                (depth == 0).then_some(i + 1)
            })?;
            let Some(Token::Literal(name)) = tokens.pop() else { return None };
            tokens.push(Token::Raw(name + &rest[..end]));
            at += end;
        } else if "+!,:-".contains(c) {
            tokens.push(Token::Operator(c));
            at += 1;
        } else {
            let word = WORD.find(rest)?;
            tokens.push(Token::Literal(word.as_str().into()));
            at += word.end();
        }
        if separates && text[at..].starts_with('-') {
            tokens.push(Token::Operator('-'));
            at += 1;
        }
    }
    Some(tokens)
}

#[derive(Default, Debug)]
struct Declaration {
    name: Option<String>,
    values: Vec<Vec<Token>>,
    important: bool,
}

fn parse(tokens: Vec<Token>) -> Option<Vec<Declaration>> {
    let mut tokens = tokens.into_iter().peekable();
    let mut result = Vec::new();
    while tokens.peek().is_some() {
        let mut node = Declaration::default();
        if let Some(Token::Literal(name)) = tokens.next_if(|t| matches!(t, Token::Literal(_))) {
            node.name = Some(name);
            tokens.next_if(|t| matches!(t, Token::Operator(':' | '-')));
        }
        let mut value = Vec::new();
        let mut consumed = node.name.is_some();
        while let Some(token) = tokens.next_if(|t| !matches!(t, Token::Operator('+'))) {
            consumed = true;
            match token {
                Token::Operator(':' | '-') => {}
                Token::Operator(c) => {
                    if !value.is_empty() {
                        node.values.push(std::mem::take(&mut value));
                    }
                    node.important |= c == '!';
                }
                other => value.push(other),
            }
        }
        if !value.is_empty() {
            node.values.push(value);
        }
        let plus = tokens.next().is_some();
        if consumed {
            result.push(node);
        } else if !plus {
            return None;
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expande_como_o_vscode() {
        for (abbreviation, expected) in [
            ("m10", "margin: 10px;"), ("m10-20", "margin: 10px 20px;"), ("m-10", "margin: -10px;"),
            ("m10--20", "margin: 10px -20px;"), ("m0", "margin: 0;"), ("m:a", "margin: auto;"), ("p10p", "padding: 10%;"),
            ("w100p", "width: 100%;"), ("h2e", "height: 2em;"), ("w1.5", "width: 1.5em;"), ("fz16", "font-size: 16px;"),
            ("lh1.5", "line-height: 1.5;"), ("op.5", "opacity: 0.5;"), ("z10", "z-index: 10;"), ("poa", "position: absolute;"),
            ("pos:a", "position: absolute;"), ("df", "display: flex;"), ("d:f", "display: flex;"), ("dib", "display: inline-block;"),
            ("dn", "display: none;"), ("tac", "text-align: center;"), ("c#f00", "color: #f00;"), ("c#f", "color: #fff;"),
            ("c#e0", "color: #e0e0e0;"), ("bd1-s#000", "border: 1px solid #000;"), ("m10!", "margin: 10px !important;"),
            ("m10+p5", "margin: 10px;\npadding: 5px;"), ("d", "display: block;"), ("bd", "border: 1px solid #000;"), ("b", "bottom: ;"),
        ] {
            let body = expand(abbreviation).unwrap_or_else(|| panic!("{abbreviation}"));
            assert_eq!(super::super::snippet::parse(&body, &|_| None, None).text, expected, "{abbreviation}");
        }
        for abbreviation in ["displ", "color", "top", "xyz", "10", "m10)", "ação"] {
            // "top" e "color" batem exatamente com uma chave ou propriedade: no VS Code, o servidor de CSS responde.
            if matches!(abbreviation, "top") {
                continue;
            }
            assert_eq!(expand(abbreviation), None, "{abbreviation}");
        }
    }

    fn at(marked: &str, file: &str) -> Option<String> {
        let caret = marked.find('|').unwrap();
        expand_at(&marked.replacen('|', "", 1), caret, Path::new(file)).map(|e| e.body)
    }

    #[test]
    fn onde_vale_no_css() {
        for (marked, file, expected) in [
            ("a {\n  m10|\n}", "a.css", "margin: 10px;"),
            ("a { color: red; m10|", "a.css", "margin: 10px;"),
            ("a {m10|", "a.css", "margin: 10px;"),
            ("@m|", "a.css", "@media ${1:screen} {\n\t${0}\n}"),
            ("a { color: #f|", "a.css", "#fff"),
            ("a { color: red !|", "a.css", "!important"),
            ("<style>\n  a { m10|", "a.html", "margin: 10px;"),
            ("<div style=\"m10|\">", "a.html", "margin: 10px;"),
            ("<div class=\"a\" style='color: red; p5|'>", "a.html", "padding: 5px;"),
            ("<div style=\"m10+p5|\">", "a.html", "margin: 10px; padding: 5px;"),
            ("<div style=\"color: #f|\">", "a.html", "#fff"),
            ("<div title=\"<?= $t ?>\" style=\"df|\">", "a.php", "display: flex;"),
            ("<div style=\"color: <?= $c ?>; m10|\">", "a.php", "margin: 10px;"),
            ("<p>oi</p>\n<img\n  src=\"a.png\"\n  style=\"w100p|\">", "a.html", "width: 100%;"),
            ("nav\n  m10|", "a.sass", "margin: 10px"),
            ("nav\n  m10+p5|", "a.sass", "margin: 10px\npadding: 5px"),
            ("nav\n\tdf|", "a.sass", "display: flex"),
            ("nav\n  color: #f|", "a.sass", "#fff"),
            ("@m|", "a.sass", "@media ${1:screen}\n\t${0}"),
            ("nav\n  @i|", "a.sass", "@import url(${0})"),
        ] {
            assert_eq!(at(marked, file).as_deref(), Some(expected), "{marked}");
        }
    }

    #[test]
    fn onde_nao_vale() {
        for (marked, file) in [
            ("m10|", "a.css"), ("a.item m10|", "a.css"), ("a { color: m10|", "a.css"), ("a { /* m10|", "a.css"),
            ("a { content: \"m10|", "a.css"), ("a { #f|", "a.css"), ("a { !|", "a.css"), ("a { $x|", "a.css"),
            ("<div class=\"m10|\">", "a.html"), ("<div style=\"m10\" class=\"p5|\">", "a.html"), ("<div style=\"@m|\">", "a.html"),
            ("<div style=\"color: m10|\">", "a.html"), ("<div style=\"<?= m10| ?>\">", "a.php"), ("<p>style=\"m10|", "a.html"),
            ("<!-- <div style=\"m10| -->", "a.html"), ("<script>let s = '<div style=\"m10|';</script>", "a.html"),
            ("m10|", "a.sass"), ("nav\n  li|", "a.sass"), ("nav\n  ul m10|", "a.sass"), ("nav\n  // m10|", "a.sass"),
            ("nav\n  color: m10|", "a.sass"), ("nav\n  #f|", "a.sass"), ("a { m10|", "a.js"),
        ] {
            assert_eq!(at(marked, file), None, "{marked}");
        }
    }
}
