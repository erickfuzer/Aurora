//! Lê as respostas do servidor de linguagem, que aceitam vários formatos pela especificação.

use crate::core::edit::Edit;
use crate::core::run::{escape, unescape};
use crate::core::snippet::{self, Snippet};
use regex::Regex;
use serde_json::Value;
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const MAX_DOCUMENTATION: usize = 1500;

/// Linha e caractere a partir de zero, em unidades UTF-16, como o servidor manda.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Position {
    pub line: usize,
    pub character: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: Position,
    pub end: Position,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error = 1,
    Warning,
    Information,
    Hint,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Diagnostic {
    pub span: Span,
    pub severity: Severity,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Completion {
    pub label: String,
    pub detail: Option<String>,
    pub documentation: Option<String>,
    pub insert: Snippet,
    pub sort: String,
    pub filter: String,
    /// O trecho que o servidor mandou substituir. Sem isto, "background-co" viraria
    /// "background-background-color", porque o hífen separa palavras.
    pub replace: Option<Span>,
    pub kind: u64,
    /// Abrir a lista de novo ao escolher, como os valores depois de "color: ".
    pub again: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Location {
    pub path: PathBuf,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Symbol {
    pub name: String,
    pub detail: Option<String>,
    pub kind: u64,
    pub at: Position,
    pub depth: usize,
    pub container: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextEdit {
    pub span: Span,
    pub text: String,
}

pub fn to_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    format!("file://{}", bytes.split(|b| *b == b'/').map(|part| escape(&String::from_utf8_lossy(part))).collect::<Vec<_>>().join("/"))
}

pub fn to_path(uri: &str) -> Option<PathBuf> {
    let path = uri.strip_prefix("file://")?;
    Some(unescape(&path[path.find('/')?..]).into())
}

pub fn to_offset(text: &str, at: Position) -> usize {
    let mut start = 0;
    for _ in 0..at.line {
        match text[start..].find('\n') {
            Some(end) => start += end + 1,
            None => return text.len(),
        }
    }
    let mut units = 0;
    for (i, c) in text[start..].char_indices() {
        if units >= at.character || c == '\n' {
            return start + i;
        }
        units += c.len_utf16();
    }
    text.len()
}

pub fn from_offset(text: &str, offset: usize) -> Position {
    let before = &text[..offset];
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    Position { line: before.bytes().filter(|b| *b == b'\n').count(), character: before[start..].encode_utf16().count() }
}

pub fn to_range(text: &str, span: Span) -> Range<usize> {
    let start = to_offset(text, span.start);
    start..to_offset(text, span.end).max(start)
}

/// As trocas do servidor como edições do texto, em ordem e sem sobreposição.
pub fn to_edits(text: &str, edits: &[TextEdit]) -> Vec<Edit> {
    let mut out: Vec<Edit> = edits.iter().map(|e| Edit::new(to_range(text, e.span), e.text.clone())).collect();
    out.sort_by_key(|e| (e.range.start, e.range.end));
    let mut end = 0;
    out.retain(|e| {
        let keep = e.range.start >= end;
        if keep {
            end = e.range.end;
        }
        keep
    });
    out
}

fn string(value: &Value, name: &str) -> Option<String> {
    value.get(name)?.as_str().map(String::from)
}

fn position(value: &Value) -> Option<Position> {
    Some(Position { line: value.get("line")?.as_u64()? as usize, character: value.get("character")?.as_u64()? as usize })
}

fn span(value: &Value, name: &str) -> Option<Span> {
    let range = value.get(name)?;
    Some(Span { start: position(range.get("start")?)?, end: position(range.get("end")?)? })
}

pub fn diagnostics(params: &Value) -> Vec<Diagnostic> {
    let items = params.get("diagnostics").and_then(Value::as_array);
    items
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let severity = match item.get("severity").and_then(Value::as_u64) {
                Some(2) => Severity::Warning,
                Some(3) => Severity::Information,
                Some(4) => Severity::Hint,
                _ => Severity::Error,
            };
            Some(Diagnostic { span: span(item, "range")?, severity, message: string(item, "message").unwrap_or_default() })
        })
        .collect()
}

pub fn completion(result: &Value) -> Vec<Completion> {
    let items = result.get("items").unwrap_or(result).as_array();
    items
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let label = string(item, "label").filter(|l| !l.is_empty())?;
            let mut insert = string(item, "insertText").unwrap_or_else(|| label.clone());
            let mut replace = None;
            if let Some(edit) = item.get("textEdit") {
                insert = string(edit, "newText").unwrap_or(insert);
                replace = span(edit, "range").or_else(|| span(edit, "insert"));
            }
            // Um trecho com campos, como class="$1": lido pelo mesmo leitor dos atalhos e do Emmet.
            let insert = if item.get("insertTextFormat").and_then(Value::as_u64) == Some(2) {
                snippet::parse(&insert, &|_| None, None)
            } else {
                Snippet { text: insert, stops: Vec::new() }
            };
            Some(Completion {
                detail: string(item, "detail"),
                documentation: item.get("documentation").and_then(text_of).and_then(|t| clean(&t)),
                insert,
                sort: string(item, "sortText").unwrap_or_else(|| label.clone()),
                filter: string(item, "filterText").unwrap_or_else(|| label.clone()),
                replace,
                kind: item.get("kind").and_then(Value::as_u64).unwrap_or(0),
                again: item.pointer("/command/command").and_then(Value::as_str) == Some("editor.action.triggerSuggest"),
                label,
            })
        })
        .collect()
}

fn location(item: &Value) -> Option<Location> {
    if let Some(target) = string(item, "targetUri") {
        return Some(Location { path: to_path(&target)?, span: span(item, "targetSelectionRange")? });
    }
    Some(Location { path: to_path(&string(item, "uri")?)?, span: span(item, "range")? })
}

pub fn definition(result: &Value) -> Option<Location> {
    location(if result.is_array() { result.get(0)? } else { result })
}

pub fn references(result: &Value) -> Vec<Location> {
    result.as_array().into_iter().flatten().filter_map(location).collect()
}

/// Vem em árvore ou em lista, conforme o servidor. Sai sempre uma lista na ordem do arquivo.
pub fn symbols(result: &Value) -> Vec<Symbol> {
    fn walk(items: &Value, depth: usize, container: Option<&str>, out: &mut Vec<Symbol>) {
        for item in items.as_array().into_iter().flatten() {
            let Some(name) = string(item, "name").filter(|n| !n.is_empty()) else { continue };
            let kind = item.get("kind").and_then(Value::as_u64).unwrap_or(0);
            let detail = string(item, "detail").filter(|d| !d.is_empty());
            if let Some(place) = item.get("location") {
                let parent = string(item, "containerName").filter(|c| !c.is_empty());
                if let Some(at) = span(place, "range") {
                    out.push(Symbol { name, detail, kind, at: at.start, depth: parent.is_some() as usize, container: parent });
                }
                continue;
            }
            // O selectionRange é o próprio nome; o range pega o corpo inteiro.
            let Some(at) = span(item, "selectionRange").or_else(|| span(item, "range")) else { continue };
            out.push(Symbol { name: name.clone(), detail, kind, at: at.start, depth, container: container.map(String::from) });
            if let Some(children) = item.get("children") {
                walk(children, depth + 1, Some(&name), out);
            }
        }
    }
    let mut out = Vec::new();
    walk(result, 0, None, &mut out);
    out.sort_by_key(|s| s.at);
    out
}

pub fn hover(result: &Value) -> Option<String> {
    clean(&text_of(result.get("contents")?)?)
}

pub fn text_edits(result: &Value) -> Vec<TextEdit> {
    let edit = |item: &Value| Some(TextEdit { span: span(item, "range")?, text: string(item, "newText").unwrap_or_default() });
    result.as_array().into_iter().flatten().filter_map(edit).collect()
}

pub fn workspace_edit(result: &Value) -> BTreeMap<PathBuf, Vec<TextEdit>> {
    let mut edits: BTreeMap<PathBuf, Vec<TextEdit>> = BTreeMap::new();
    for (uri, list) in result.get("changes").and_then(Value::as_object).into_iter().flatten() {
        if let Some(path) = to_path(uri) {
            edits.insert(path, text_edits(list));
        }
    }
    for document in result.get("documentChanges").and_then(Value::as_array).into_iter().flatten() {
        let uri = document.pointer("/textDocument/uri").and_then(Value::as_str);
        if let (Some(path), Some(list)) = (uri.and_then(to_path), document.get("edits")) {
            edits.entry(path).or_default().extend(text_edits(list));
        }
    }
    edits
}

fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Object(_) => string(value, "value"),
        Value::Array(items) => Some(items.iter().filter_map(text_of).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n")),
        _ => None,
    }
}

/// A Aurora mostra texto puro. O servidor de CSS manda até o ícone em base64 no meio da descrição.
pub fn clean(text: &str) -> Option<String> {
    static IMAGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"!\[[^\]]*\]\([^)]*\)").unwrap());
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\]]*)\]\([^)]*\)").unwrap());
    static BLANK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\r?\n[ \t]*){3,}").unwrap());
    static FENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^```\w*[ \t]*\n?").unwrap());
    let text = IMAGE.replace_all(text, "");
    let text = LINK.replace_all(&text, "$1");
    let text = FENCE.replace_all(&text, "");
    let text = text.replace("\\\n", "\n").replace("\\\r\n", "\n");
    let text = [("&nbsp;", " "), ("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"), ("&amp;", "&")]
        .iter()
        .fold(text, |t, (from, to)| t.replace(from, to));
    let text = BLANK.replace_all(&text, "\n\n");
    let text = text.trim();
    match text.char_indices().nth(MAX_DOCUMENTATION) {
        _ if text.is_empty() => None,
        Some((end, _)) => Some(format!("{}…", text[..end].trim_end())),
        None => Some(text.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn range(a: usize, b: usize, c: usize, d: usize) -> Value {
        json!({"start":{"line":a,"character":b},"end":{"line":c,"character":d}})
    }

    #[test]
    fn caminhos_e_posicoes() {
        let path = Path::new("/home/a b/ção#1.php");
        assert_eq!(to_uri(path), "file:///home/a%20b/%C3%A7%C3%A3o%231.php");
        assert_eq!(to_path(&to_uri(path)).unwrap(), path);
        assert_eq!(to_path("untitled:1"), None);
        let text = "a😀ção\nlinha\n";
        assert_eq!(to_offset(text, Position { line: 0, character: 3 }), 5);
        assert_eq!(from_offset(text, 5), Position { line: 0, character: 3 });
        assert_eq!(to_offset(text, Position { line: 0, character: 99 }), text.find('\n').unwrap());
        assert_eq!(to_offset(text, Position { line: 1, character: 2 }), text.find("nha").unwrap());
        assert_eq!(to_offset(text, Position { line: 9, character: 0 }), text.len());
    }

    #[test]
    fn sugestoes() {
        let items = completion(&json!({"items":[
            {"label":"class","insertTextFormat":2,"textEdit":{"newText":"class=\"$1\"","range":range(0,1,0,3)},
             "command":{"command":"editor.action.triggerSuggest"},"documentation":{"kind":"markdown","value":"![i](data:x) A [b](c) &lt;"}},
            {"label":""},{"label":"foo","insertText":"foo()"}]}));
        assert_eq!(items.len(), 2);
        assert_eq!((items[0].insert.text.as_str(), items[0].insert.stops[0].offset, items[0].again), ("class=\"\"", 7, true));
        assert_eq!(items[0].documentation.as_deref(), Some("A b <"));
        assert_eq!(items[0].replace.unwrap().start.character, 1);
        assert_eq!(items[1].insert.text, "foo()");
        assert!(completion(&Value::Null).is_empty());
    }

    #[test]
    fn simbolos_nas_duas_formas() {
        let tree = symbols(&json!([{"name":"B","kind":5,"range":range(5,0,9,0),"selectionRange":range(5,6,5,7),
            "children":[{"name":"m","kind":6,"range":range(6,0,7,0)}]},{"name":"a","kind":12,"range":range(1,0,2,0)}]));
        assert_eq!(tree.iter().map(|s| (s.name.as_str(), s.depth)).collect::<Vec<_>>(), [("a", 0), ("B", 0), ("m", 1)]);
        assert_eq!(tree[2].container.as_deref(), Some("B"));
        let list = symbols(&json!([{"name":"x","kind":12,"containerName":"C","location":{"uri":"file:///a","range":range(3,0,3,1)}}]));
        assert_eq!((list[0].at.line, list[0].depth), (3, 1));
    }

    #[test]
    fn edicoes_e_lugares() {
        let edits = workspace_edit(&json!({"changes":{"file:///a.php":[{"range":range(0,0,0,1),"newText":"b"}]},
            "documentChanges":[{"textDocument":{"uri":"file:///b.php"},"edits":[{"range":range(0,1,0,2),"newText":""}]}]}));
        assert_eq!(edits.len(), 2);
        let text = "abc";
        let list = [
            TextEdit { span: Span { start: Position { line: 0, character: 2 }, end: Position { line: 0, character: 3 } }, text: "Z".into() },
            TextEdit { span: Span { start: Position { line: 0, character: 0 }, end: Position { line: 0, character: 1 } }, text: "XY".into() },
        ];
        assert_eq!(crate::core::edit::apply(text, &to_edits(text, &list)), "XYbZ");
        assert_eq!(definition(&json!([{"targetUri":"file:///x","targetSelectionRange":range(2,1,2,4)}])).unwrap().span.start.line, 2);
        assert_eq!(definition(&json!([])), None);
        assert_eq!(hover(&json!({"contents":["a",{"value":"b"}]})).as_deref(), Some("a\n\nb"));
    }
}
