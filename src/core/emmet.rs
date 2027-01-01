//! Abreviações de HTML, como ul>li*3. Feito aqui, sem servidor: a sugestão precisa aparecer na hora, e isto
//! funciona sem Node e sem internet. Os atalhos com nome, como a:link e !, vêm da tabela oficial do Emmet
//! (assets/snippets/emmet-html.json, licença MIT), a mesma do VS Code.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use super::edit::{closer_for, extension, indent_of, line_at};
use super::markup;
use super::snippet::{Snippet, Stop};

const MAX_ABBREVIATION: usize = 500;
const MAX_ELEMENTS: usize = 1000;
const MAX_DEPTH: usize = 10;
const MAX_SUGGESTIONS: usize = 50;

// Os campos da tabela, como ${1:style}, viram marcas fora do texto comum, para o leitor não confundir
// a chave do campo com a do texto nem o $ com o da numeração.
const FIELD_OPEN: char = '\u{E000}';
const FIELD_SEPARATOR: char = '\u{E001}';
const FIELD_CLOSE: char = '\u{E002}';
/// Atributo sem valor, como o disabled de button:d.
const BOOLEAN: &str = "\u{E003}";

const KNOWN: &str = " a abbr address area article aside audio b base bdi bdo blockquote body br button canvas caption cite code \
col colgroup data datalist dd del details dfn dialog div dl dt em embed fieldset figcaption figure footer form h1 h2 h3 h4 h5 h6 \
head header hgroup hr html i iframe img input ins kbd label legend li link main map mark menu meta meter nav noscript object ol \
optgroup option output p picture pre progress q rp rt ruby s samp script search section select slot small source span strong style \
sub summary sup svg table tbody td template textarea tfoot th thead time title tr track u ul var video wbr ";
const VOID: &str = " area base br col embed hr img input link meta source track wbr param ";
const INLINE: &str = " a abbr b bdi bdo br button cite code data del dfn em i img input ins kbd label mark q s samp select small \
span strong sub sup textarea time u var wbr ";

fn within(list: &str, name: &str) -> bool {
    !name.contains(' ') && list.contains(&format!(" {name} "))
}

pub fn is_void_tag(name: &str) -> bool {
    within(VOID, &name.to_lowercase())
}

/// Cada chave pode ter apelidos, como "opt|option". O título e a língua da página vêm em português.
static TABLE: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    let field = Regex::new(r"\$\{(\d+)(?::([^}]*))?\}").unwrap();
    let source: BTreeMap<String, String> =
        serde_json::from_str(include_str!("../../assets/snippets/emmet-html.json")).unwrap_or_default();
    let mut table = BTreeMap::new();
    for (keys, value) in source {
        let value = value.replace("${lang}", "pt-BR").replace("${charset}", "UTF-8").replace("${1:Document}", "${1:Documento}");
        let value = field.replace_all(&value, |m: &regex::Captures| {
            format!("{FIELD_OPEN}{}{FIELD_SEPARATOR}{}{FIELD_CLOSE}", &m[1], m.get(2).map_or("", |g| g.as_str()))
        });
        for key in keys.split('|') {
            table.insert(key.trim().to_owned(), value.to_string());
        }
    }
    table
});

pub fn supports(path: &Path) -> bool {
    matches!(extension(path).as_str(), "html" | "htm" | "php" | "phtml" | "vue" | "svelte")
}

/// O trecho a substituir e o que entra no lugar.
#[derive(Clone, Debug)]
pub struct Suggestion {
    pub label: String,
    pub range: Range<usize>,
    pub snippet: Snippet,
}

/// O que a lista mostra, como no VS Code: a abreviação digitada e, depois dela, as chaves da tabela que
/// começam pelo último nome, como a:link e a:mail para "a:", ou !!! para "!".
pub fn suggestions(text: &str, caret: usize, path: &Path, indent: &str, with_table: bool) -> Vec<Suggestion> {
    let mut found = Vec::new();
    if !supports(path) || caret == 0 {
        return found;
    }
    let line = line_at(text, caret);
    let end = past_closers(text, line.start, caret);
    let Some(start) = find_start(&text[line.start..end]).map(|i| line.start + i) else { return found };
    if !is_plain_markup(text, start) {
        return found;
    }
    let abbreviation = &text[start..end];
    let leading = indent_of(&text[line.clone()]);
    let alone = start == line.start + leading.len();
    let mut add = |label: &str| {
        // A página inicial só faz sentido sozinha na linha.
        if (label == "!" || label == "html:5") && !alone {
            return;
        }
        if let Some(snippet) = expand(label, indent, leading) {
            found.push(Suggestion { label: label.into(), range: start..end, snippet });
        }
    };
    add(abbreviation);
    // Só para um nome sozinho: "ul>li" não bate com chave nenhuma.
    if with_table && abbreviation.chars().all(|c| c.is_ascii_alphanumeric() || ":!-".contains(c)) {
        let keys = TABLE.range(abbreviation.to_owned()..).map(|(key, _)| key);
        for key in keys.take_while(|k| k.starts_with(abbreviation)).filter(|k| *k != abbreviation).take(MAX_SUGGESTIONS) {
            add(key);
        }
    }
    found
}

/// A abreviação que termina no cursor, ou None se ali não há abreviação.
pub fn expand_at(text: &str, caret: usize, path: &Path, indent: &str) -> Option<Suggestion> {
    suggestions(text, caret, path, indent, false).into_iter().next()
}

/// O fechamento automático deixa o cursor antes do que a própria abreviação precisa, como em div{oi|}.
fn past_closers(text: &str, line_start: usize, caret: usize) -> usize {
    let mut open: Vec<char> = Vec::new();
    for c in text[line_start..caret].chars() {
        match open.last() {
            Some(top @ ('"' | '\'')) => {
                if c == *top {
                    open.pop();
                }
            }
            Some(top) if c == *top => {
                open.pop();
            }
            _ => open.extend(closer_for(c)),
        }
    }
    let mut end = caret;
    while let Some(closer) = open.pop() {
        if !text[end..].starts_with(closer) {
            break;
        }
        end += closer.len_utf8();
    }
    end
}

/// Só vale no começo da linha ou logo depois de uma tag: assim, "Olá mundo" nunca vira <mundo>.
fn find_start(line: &str) -> Option<usize> {
    let mut depth = 0;
    let mut start = 0;
    for (i, c) in line.char_indices().rev() {
        match c {
            ']' | '}' | ')' => depth += 1,
            '[' | '{' | '(' => {
                depth -= 1;
                if depth < 0 {
                    return None;
                }
            }
            c if depth == 0 && c.is_whitespace() => {
                start = i + c.len_utf8();
                break;
            }
            '<' if depth == 0 => {
                // Em <div>ul>li, o primeiro ">" fecha a tag, e a abreviação vem depois dele.
                start = i + line[i..].find('>')? + 1;
                break;
            }
            _ => {}
        }
    }
    if depth != 0 || start >= line.len() {
        return None;
    }
    let before = line[..start].trim_end();
    (before.is_empty() || before.ends_with('>')).then_some(start)
}

pub fn is_plain_markup(text: &str, offset: usize) -> bool {
    let before = &text[..offset];
    !markup::in_php(text, offset)
        && !markup::in_comment(text, offset)
        && !markup::in_style(text, offset)
        && !markup::in_script(text, offset)
        // Dentro de uma tag, como no valor de um atributo.
        && before.rfind('<') <= before.rfind('>')
}

pub fn expand(abbreviation: &str, indent: &str, leading: &str) -> Option<Snippet> {
    if abbreviation.len() > MAX_ABBREVIATION || abbreviation.contains(|c| ('\u{E000}'..='\u{E003}').contains(&c)) {
        return None;
    }
    let nodes = Parser { text: abbreviation, at: 0, stack: &mut Vec::new(), trusted: false }.parse()?;
    let mut count = 0;
    let elements = instantiate(&nodes, None, 0, &mut count)?;
    if elements.is_empty() {
        return None;
    }
    let mut writer = Writer { indent, leading, out: Snippet::default(), field: 1 };
    for (i, element) in elements.iter().enumerate() {
        if i > 0 {
            writer.new_line(0);
        }
        writer.write(element, 0);
    }
    Some(writer.out)
}

#[derive(Clone, Default)]
struct Node {
    name: Option<String>,
    attributes: Vec<(String, String)>,
    text: Option<String>,
    repeat: Option<usize>,
    group: bool,
    self_closing: bool,
    /// O nome veio da tabela, como acronym, que a lista de tags conhecidas não tem.
    trusted: bool,
    /// Veio de um atalho: os filhos que a pessoa escreveu entram no elemento mais fundo dele.
    alias: bool,
    children: Vec<Node>,
}

struct Element {
    name: Option<String>,
    attributes: Vec<(String, String)>,
    text: Option<String>,
    self_closing: bool,
    children: Vec<Element>,
}

/// A árvore da abreviação, com cada repetição já aberta em elementos de verdade.
fn instantiate(nodes: &[Node], parent: Option<&str>, number: usize, count: &mut usize) -> Option<Vec<Element>> {
    let mut result = Vec::new();
    for node in nodes {
        for i in 1..=node.repeat.unwrap_or(1) {
            // O $ vale o número da repetição mais próxima.
            let current = if node.repeat.is_some() { i } else { number };
            *count += 1;
            if *count > MAX_ELEMENTS {
                return None;
            }
            if node.group {
                result.extend(instantiate(&node.children, parent, current, count)?);
                continue;
            }
            let only_text = node.attributes.is_empty() && node.text.is_some();
            let name = match &node.name {
                Some(name) => Some(numbered(name, current)),
                None if only_text => None,
                None => Some(implicit_name(parent).to_owned()),
            };
            if name.as_ref().is_some_and(|n| !node.trusted && !within(KNOWN, n) && !n.contains('-')) {
                return None;
            }
            result.push(Element {
                children: instantiate(&node.children, name.as_deref(), current, count)?,
                attributes: if name.is_some() { merge_attributes(node, current) } else { Vec::new() },
                text: node.text.as_ref().map(|t| numbered(t, current)),
                self_closing: node.self_closing,
                name,
            });
        }
    }
    Some(result)
}

fn implicit_name(parent: Option<&str>) -> &'static str {
    match parent {
        Some("ul" | "ol" | "menu") => "li",
        Some("table" | "thead" | "tbody" | "tfoot") => "tr",
        Some("tr") => "td",
        Some("select" | "optgroup" | "datalist") => "option",
        Some("picture") => "source",
        Some("colgroup") => "col",
        Some("dl") => "dt",
        Some(parent) if within(INLINE, parent) => "span",
        _ => "div",
    }
}

/// Os da tabela vêm primeiro e os da pessoa depois. O mesmo atributo repetido fica no lugar do primeiro,
/// com o último valor, e as classes se somam.
fn merge_attributes(node: &Node, number: usize) -> Vec<(String, String)> {
    let mut attributes: Vec<(String, String)> = Vec::new();
    for (name, value) in &node.attributes {
        let value = numbered(value, number);
        match attributes.iter_mut().find(|(existing, _)| existing == name) {
            None => attributes.push((name.clone(), value)),
            Some((_, old)) if name == "class" && !old.is_empty() && !value.is_empty() => *old += &format!(" {value}"),
            Some((_, old)) => *old = value,
        }
    }
    attributes
}

/// $ vira o número, e $$ completa com zeros, como 01 e 02.
fn numbered(text: &str, number: usize) -> String {
    if number == 0 {
        return text.to_owned();
    }
    let mut result = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('$') {
        result += &rest[..at];
        let after = rest[at..].trim_start_matches('$');
        let width = rest.len() - at - after.len();
        result += &format!("{number:0width$}");
        rest = after;
    }
    result + rest
}

struct Writer<'a> {
    indent: &'a str,
    leading: &'a str,
    out: Snippet,
    field: u32,
}

impl Writer<'_> {
    fn new_line(&mut self, level: usize) {
        self.out.text.push('\n');
        self.out.text += self.leading;
        self.out.text += &self.indent.repeat(level);
    }

    fn empty_field(&mut self) {
        self.out.stops.push(Stop { index: self.field, offset: self.out.text.len(), len: 0 });
        self.field += 1;
    }

    /// Como no Emmet: cada valor numera os campos dele a partir do contador, que depois passa do maior.
    fn value(&mut self, value: &str) {
        let mut next = self.field;
        for (i, piece) in value.split(FIELD_OPEN).enumerate() {
            let parts = if i == 0 { None } else { piece.split_once(FIELD_SEPARATOR) };
            let Some((index, (placeholder, rest))) = parts.and_then(|(n, r)| Some((n, r.split_once(FIELD_CLOSE)?))) else {
                self.out.text += piece;
                continue;
            };
            let index = self.field + index.parse::<u32>().unwrap_or(0);
            self.out.stops.push(Stop { index, offset: self.out.text.len(), len: placeholder.len() });
            self.out.text += placeholder;
            self.out.text += rest;
            next = next.max(index + 1);
        }
        self.field = next;
    }

    fn write(&mut self, element: &Element, level: usize) {
        let Some(name) = &element.name else {
            self.value(element.text.as_deref().unwrap_or_default());
            return;
        };
        self.out.text += &format!("<{name}");
        for (attribute, value) in &element.attributes {
            self.out.text += &format!(" {attribute}");
            if value == BOOLEAN {
                continue;
            }
            self.out.text += "=\"";
            if value.is_empty() {
                self.empty_field();
            } else {
                self.value(value);
            }
            self.out.text.push('"');
        }
        self.out.text.push('>');
        if element.self_closing || within(VOID, name) {
            return;
        }

        if let Some(text) = &element.text {
            self.value(text);
        }
        if element.children.is_empty() {
            if element.text.is_none() && name == "body" {
                // O corpo vazio da página abre uma linha para o cursor, como no VS Code.
                self.new_line(level + 1);
                self.empty_field();
                self.new_line(level);
            } else if element.text.is_none() {
                self.empty_field();
            }
        } else if fits_on_one_line(element) {
            for child in &element.children {
                self.write(child, level);
            }
        } else {
            // O head e o body ficam rentes ao html, sem recuo, como no VS Code.
            let inner = if name == "html" { level } else { level + 1 };
            for child in &element.children {
                self.new_line(inner);
                self.write(child, inner);
            }
            self.new_line(level);
        }
        self.out.text += &format!("</{name}>");
    }
}

/// Poucos elementos em linha continuam juntos, como li>a. A partir de três, um por linha.
fn fits_on_one_line(element: &Element) -> bool {
    element.children.len() < 3
        && element.children.iter().all(|child| match &child.name {
            None => true,
            Some(name) => within(INLINE, name) && (child.children.is_empty() || fits_on_one_line(child)),
        })
}

/// Lê a abreviação. Qualquer coisa fora do formato cancela tudo, e nada é sugerido.
/// "trusted" é o texto de um atalho da tabela, que pode ter campos e nomes de tag antigos.
struct Parser<'a> {
    text: &'a str,
    at: usize,
    stack: &'a mut Vec<String>,
    trusted: bool,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.text[self.at..].chars().next()
    }

    fn eat(&mut self, c: char) -> bool {
        let found = self.peek() == Some(c);
        if found {
            self.at += c.len_utf8();
        }
        found
    }

    fn take(&mut self, accept: impl Fn(char) -> bool) -> &str {
        let start = self.at;
        self.at += self.text[start..].find(|c| !accept(c)).unwrap_or(self.text.len() - start);
        &self.text[start..self.at]
    }

    fn until(&mut self, close: char) -> Option<String> {
        let length = self.text[self.at..].find(close)?;
        let value = self.text[self.at..self.at + length].to_owned();
        self.at += length + close.len_utf8();
        Some(value)
    }

    fn parse(mut self) -> Option<Vec<Node>> {
        let nodes = self.chain(0)?;
        (self.at == self.text.len()).then_some(nodes)
    }

    fn chain(&mut self, depth: usize) -> Option<Vec<Node>> {
        // Uma lista por nível aberto com ">". Ao subir, a lista vira os filhos do último elemento de cima.
        let mut levels: Vec<Vec<Node>> = vec![Vec::new()];
        fn close(levels: &mut Vec<Vec<Node>>) {
            let children = levels.pop().unwrap_or_default();
            if let Some(mut parent) = levels.last_mut().and_then(|l| l.last_mut()) {
                while parent.alias && !parent.children.is_empty() {
                    parent = parent.children.last_mut().unwrap();
                }
                parent.children = children;
            }
        }
        loop {
            let item = self.item(depth)?;
            let group = item.group && !item.alias;
            levels.last_mut()?.push(item);
            match self.peek() {
                None | Some(')') => break,
                Some('>') if !group => {
                    self.at += 1;
                    levels.push(Vec::new());
                }
                Some('+') => self.at += 1,
                Some('^') => {
                    while self.eat('^') {
                        if levels.len() > 1 {
                            close(&mut levels);
                        }
                    }
                }
                _ => return None,
            }
        }
        while levels.len() > 1 {
            close(&mut levels);
        }
        levels.pop()
    }

    fn item(&mut self, depth: usize) -> Option<Node> {
        // Cada parêntese é uma chamada: milhares deles derrubariam o programa.
        if depth > 50 {
            return None;
        }
        let mut node = if self.eat('(') {
            let children = self.chain(depth + 1)?;
            if !self.eat(')') {
                return None;
            }
            Node { group: true, children, ..Default::default() }
        } else {
            let element = self.element()?;
            self.resolve(element)?
        };
        if self.eat('*') {
            node.repeat = Some(self.repeat()?);
        }
        Some(node)
    }

    fn repeat(&mut self) -> Option<usize> {
        self.take(|c| c.is_ascii_digit()).parse().ok().filter(|n| (1..=MAX_ELEMENTS).contains(n))
    }

    fn element(&mut self) -> Option<Node> {
        let mut node = Node { trusted: self.trusted, name: self.name(), ..Default::default() };
        let mut any = node.name.is_some();
        loop {
            match self.peek() {
                Some('.') => {
                    self.at += 1;
                    let class = self.part()?;
                    node.attributes.push(("class".into(), class));
                }
                Some('#') => {
                    self.at += 1;
                    let id = self.part()?;
                    node.attributes.push(("id".into(), id));
                }
                Some('[') => {
                    self.at += 1;
                    self.attributes(&mut node)?;
                }
                Some('{') => {
                    self.at += 1;
                    node.text = Some(self.until('}')?);
                }
                Some('/') if any => {
                    self.at += 1;
                    node.self_closing = true;
                }
                // Em qualquer ordem: li*2{x} e li{x}*2 são a mesma coisa.
                Some('*') if any => {
                    self.at += 1;
                    node.repeat = Some(self.repeat()?);
                }
                _ => return any.then_some(node),
            }
            any = true;
        }
    }

    /// Troca um nome da tabela, como a:link, pelo que ele quer dizer: os atributos e o texto da pessoa vão para
    /// o atalho, e um atalho que cita a si mesmo, como "img", para ali.
    fn resolve(&mut self, node: Node) -> Option<Node> {
        let Some(snippet) = node.name.as_ref().and_then(|name| TABLE.get(name)).filter(|s| !self.stack.contains(s)) else {
            return Some(node);
        };
        if self.stack.len() >= MAX_DEPTH {
            return None;
        }
        self.stack.push(snippet.clone());
        let parsed = Parser { text: snippet, at: 0, stack: self.stack, trusted: true }.parse();
        self.stack.pop();
        let mut nodes = parsed?;
        for top in &mut nodes {
            top.attributes.extend(node.attributes.iter().cloned());
            top.text = node.text.clone().or(top.text.take());
            top.repeat = node.repeat.or(top.repeat);
            top.self_closing |= node.self_closing;
            top.alias = true;
        }
        if nodes.len() == 1 {
            return nodes.pop();
        }
        Some(Node { group: true, trusted: true, alias: true, children: nodes, ..Default::default() })
    }

    /// Só minúsculas: com maiúscula é texto, como "Olá" ou "Usuario". O "!" e o "!!!" são da tabela.
    fn name(&mut self) -> Option<String> {
        match self.peek()? {
            '!' => Some(self.take(|c| c == '!').to_owned()),
            'a'..='z' => Some(self.take(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-:$".contains(c)).to_owned()),
            _ => None,
        }
    }

    fn part(&mut self) -> Option<String> {
        self.peek().filter(|c| c.is_ascii_alphabetic() || "_-$".contains(*c))?;
        Some(self.take(|c| c.is_ascii_alphanumeric() || "_-$:".contains(c)).to_owned())
    }

    fn attributes(&mut self, node: &mut Node) -> Option<()> {
        loop {
            self.take(|c| c == ' ');
            if self.eat(']') {
                return Some(());
            }
            let name = self.take(|c| c.is_ascii_alphanumeric() || "-_:@".contains(c)).to_owned();
            if name.is_empty() {
                return None;
            }
            let value = if self.eat('=') {
                match self.peek()? {
                    quote @ ('"' | '\'') => {
                        self.at += 1;
                        self.until(quote)?
                    }
                    _ => self.take(|c| c != ' ' && c != ']').to_owned(),
                }
            } else if self.eat('.') {
                // [disabled.]: o atributo sozinho, sem ="".
                BOOLEAN.to_owned()
            } else {
                String::new()
            };
            node.attributes.push((name, value));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(abbreviation: &str) -> String {
        expand(abbreviation, "    ", "").unwrap_or_else(|| panic!("{abbreviation} não expandiu")).text
    }

    #[test]
    fn elementos_simples() {
        for (abbreviation, expected) in [
            ("div", "<div></div>"),
            (".cartao", "<div class=\"cartao\"></div>"),
            ("#topo", "<div id=\"topo\"></div>"),
            ("p.a.b#c", "<p class=\"a b\" id=\"c\"></p>"),
            ("a", "<a href=\"\"></a>"),
            ("a.link", "<a href=\"\" class=\"link\"></a>"),
            ("a[href=#]", "<a href=\"#\"></a>"),
            ("a[href=\"x y\" target=_blank]", "<a href=\"x y\" target=\"_blank\"></a>"),
            ("div[data-x]", "<div data-x=\"\"></div>"),
            ("p{Olá mundo}", "<p>Olá mundo</p>"),
            ("{só texto}", "só texto"),
            ("img", "<img src=\"\" alt=\"\">"),
            ("br", "<br>"),
            ("input", "<input type=\"text\">"),
            ("input:email", "<input type=\"email\" name=\"\" id=\"\">"),
            ("input[type=password]", "<input type=\"password\">"),
            ("btn", "<button></button>"),
            ("link:css", "<link rel=\"stylesheet\" href=\"style.css\">"),
            ("script:src", "<script src=\"\"></script>"),
            ("meu-componente", "<meu-componente></meu-componente>"),
        ] {
            assert_eq!(out(abbreviation), expected, "{abbreviation}");
        }
    }

    #[test]
    fn estrutura() {
        for (abbreviation, expected) in [
            ("ul>li*3", "<ul>\n    <li></li>\n    <li></li>\n    <li></li>\n</ul>"),
            ("div.cartao>h2+p", "<div class=\"cartao\">\n    <h2></h2>\n    <p></p>\n</div>"),
            ("h1+p", "<h1></h1>\n<p></p>"),
            ("div>p^span", "<div>\n    <p></p>\n</div>\n<span></span>"),
            ("div>p^^^^span", "<div>\n    <p></p>\n</div>\n<span></span>"),
            ("(dt+dd)*2", "<dt></dt>\n<dd></dd>\n<dt></dt>\n<dd></dd>"),
            ("div>(header+main)", "<div>\n    <header></header>\n    <main></main>\n</div>"),
            ("li.item$*2{Item $}", "<li class=\"item1\">Item 1</li>\n<li class=\"item2\">Item 2</li>"),
            ("p#a$$*2", "<p id=\"a01\"></p>\n<p id=\"a02\"></p>"),
            ("li*2>a{L$}", "<li><a href=\"\">L1</a></li>\n<li><a href=\"\">L2</a></li>"),
            ("h$*2", "<h1></h1>\n<h2></h2>"),
            ("ul>.x", "<ul>\n    <li class=\"x\"></li>\n</ul>"),
            ("select>.x", "<select name=\"\" id=\"\">\n    <option class=\"x\"></option>\n</select>"),
            ("tr>.x", "<tr>\n    <td class=\"x\"></td>\n</tr>"),
            ("span>.x", "<span><span class=\"x\"></span></span>"),
            ("div>.x", "<div>\n    <div class=\"x\"></div>\n</div>"),
            ("p>a+span", "<p><a href=\"\"></a><span></span></p>"),
            ("p>b*3", "<p>\n    <b></b>\n    <b></b>\n    <b></b>\n</p>"),
        ] {
            assert_eq!(out(abbreviation), expected, "{abbreviation}");
        }
        assert_eq!(out("li.a*2{x}"), out("li{x}.a*2"));
    }

    #[test]
    fn campos() {
        let s = expand("a+p", "    ", "").unwrap();
        assert_eq!(s.stops.iter().map(|s| s.offset).collect::<Vec<_>>(), [9, 11, 19]);
        assert!(expand("p{oi}", "    ", "").unwrap().stops.is_empty());
        let css = expand("link:css", "    ", "").unwrap();
        let first = css.stops.iter().find(|s| s.index == css.order()[0]).unwrap();
        assert_eq!(&css.text[first.offset..first.offset + first.len], "style");
        assert_eq!(expand("inp*2", "    ", "").unwrap().order().len(), 6);
    }

    #[test]
    fn pagina_inicial() {
        let page = expand("!", "    ", "").unwrap();
        assert_eq!(
            page.text,
            "<!DOCTYPE html>\n<html lang=\"pt-BR\">\n<head>\n    <meta charset=\"UTF-8\">\n    \
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\">\n    <title>Documento</title>\n\
</head>\n<body>\n    \n</body>\n</html>"
        );
        let fields: Vec<&str> = page
            .order()
            .iter()
            .map(|i| page.stops.iter().find(|s| s.index == *i).unwrap())
            .map(|s| &page.text[s.offset..s.offset + s.len])
            .collect();
        assert_eq!(fields, ["device-width", "1.0", "Documento", ""]);
        assert_eq!(expand("ul>li", "\t", "  ").unwrap().text, "<ul>\n  \t<li></li>\n  </ul>");
    }

    #[test]
    fn atalhos_da_tabela() {
        for (abbreviation, expected) in [
            ("!!!", "<!DOCTYPE html>"),
            ("a:link", "<a href=\"http://\"></a>"),
            ("a:mail", "<a href=\"mailto:\"></a>"),
            ("a:blank", "<a href=\"http://\" target=\"_blank\" rel=\"noopener noreferrer\"></a>"),
            ("a:tel", "<a href=\"tel:+\"></a>"),
            ("c", "<!--  -->"),
            ("inp", "<input type=\"text\" name=\"\" id=\"\">"),
            ("input:p", "<input type=\"password\" name=\"\" id=\"\">"),
            ("input:submit", "<input type=\"submit\" value=\"\">"),
            ("btn:s", "<button type=\"submit\"></button>"),
            ("btn:d", "<button disabled></button>"),
            ("select:d", "<select name=\"\" id=\"\" disabled></select>"),
            ("link:favicon", "<link rel=\"shortcut icon\" href=\"favicon.ico\" type=\"image/x-icon\">"),
            ("meta:vp", "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\">"),
            ("meta:edge", "<meta http-equiv=\"X-UA-Compatible\" content=\"ie=edge\">"),
            ("form:post", "<form action=\"\" method=\"post\"></form>"),
            ("textarea", "<textarea name=\"\" id=\"\"></textarea>"),
            ("opt", "<option value=\"\"></option>"),
            ("acronym", "<acronym title=\"\"></acronym>"),
            ("param", "<param name=\"\" value=\"\">"),
            ("script:module", "<script type=\"module\" src=\"\"></script>"),
            ("ri:a", "<picture>\n    <source media=\"(min-width: )\" srcset=\"\">\n    <img src=\"\" alt=\"\">\n</picture>"),
            ("a:link.x", "<a href=\"http://\" class=\"x\"></a>"),
            ("form:post>input:t", "<form action=\"\" method=\"post\"><input type=\"text\" name=\"\" id=\"\"></form>"),
            ("a:link*2", "<a href=\"http://\"></a>\n<a href=\"http://\"></a>"),
        ] {
            assert_eq!(out(abbreviation), expected, "{abbreviation}");
        }
    }

    #[test]
    fn texto_que_nao_e_abreviacao_e_recusado() {
        for text in [
            "", "Olá", "Div", "texto", "usuario.nome", "www.site.com", "3", "1.5", ".5", "p.", "ul>", "ul>li*", "ul>li*0", "ul>li*x",
            "(a", "a)", "(a)>b", "a[href", "a{oi", "a b", "input:", "foo:bar", "$a", "div*1001", "div*100>p*100",
        ] {
            assert!(expand(text, "    ", "").is_none(), "{text}");
        }
        assert!(expand(&format!("div{}", ".a".repeat(300)), "", "").is_none());
        assert!(expand(&format!("{}a{}", "(".repeat(200), ")".repeat(200)), "", "").is_none());
    }

    fn at(marked: &str, file: &str) -> Option<String> {
        let caret = marked.find('|').unwrap();
        expand_at(&marked.replacen('|', "", 1), caret, Path::new(file), "    ").map(|s| s.snippet.text)
    }

    #[test]
    fn onde_expande() {
        for (marked, expected) in [
            ("p|", "<p></p>"),
            ("    ul>li|", "<ul>\n        <li></li>\n    </ul>"),
            ("<div>p|", "<p></p>"),
            ("<div>ul>li|", "<ul>\n    <li></li>\n</ul>"),
            ("</div> p|", "<p></p>"),
            ("<div>\n    .a|\n</div>", "<div class=\"a\"></div>"),
            ("<?php echo 1; ?>\np|", "<p></p>"),
            ("a[href=x y]|", "<a href=\"x\" y=\"\"></a>"),
            ("p{Olá mundo}|", "<p>Olá mundo</p>"),
            ("p{Olá|}", "<p>Olá</p>"),
            ("<style>a{}</style>\np|", "<p></p>"),
            ("  !|", "<!DOCTYPE"),
        ] {
            assert!(at(marked, "a.html").unwrap_or_else(|| panic!("{marked}")).starts_with(expected), "{marked}");
        }
        for marked in [
            "Olá mundo|", "<p>Olá p|</p>", "texto a|", "<?php\n$a = p|", "<?php\np|", "<?php if ($x) { ?><?php a|",
            "<style>\n  a { color: red; }\n  p|\n</style>", "<script>\n  p|\n</script>", "<!-- comentário\np|\n-->", "<div class=\"p|\">",
            "<div\n  p|", "<di|", "<p>a</p>|", "|", "    |", "x !|", "<div>!|",
        ] {
            assert_eq!(at(marked, "a.html"), None, "{marked}");
        }
        assert!(at("p|", "a.php").is_some() && at("p|", "a.css").is_none());
    }

    #[test]
    fn lista_mostra_as_chaves_que_comecam_pelo_nome() {
        let labels = |t: &str| -> Vec<String> {
            suggestions(t, t.len(), Path::new("a.html"), "    ", true).into_iter().map(|s| s.label).collect()
        };
        assert_eq!(labels("a:"), ["a:blank", "a:link", "a:mail", "a:tel"]);
        assert_eq!(labels("!"), ["!", "!!!"]);
        assert!(labels("ul>a:").is_empty());
        assert_eq!(labels("p.a"), ["p.a"]);
    }
}
