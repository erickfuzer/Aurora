//! Edição de linhas inteiras e pares que se fecham, sem depender da janela. Cada função devolve as trocas
//! a fazer, e quem aplica faz delas um passo só de desfazer.

use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use super::{emmet, markup};

/// Uma troca no texto original. As de uma mesma lista vêm em ordem e não se cruzam.
#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
}

impl Edit {
    pub fn new(range: Range<usize>, text: impl Into<String>) -> Self {
        Self { range, text: text.into() }
    }
    pub fn insert(at: usize, text: impl Into<String>) -> Self {
        Self::new(at..at, text)
    }
}

/// Para onde vai uma posição depois das trocas. `after` diz se o texto inserido ali fica antes dela.
pub fn shift(offset: usize, edits: &[Edit], after: bool) -> usize {
    let mut delta = 0isize;
    for e in edits {
        let inside = offset < e.range.end || (offset == e.range.end && !after && e.range.start == offset);
        if offset < e.range.start || (inside && offset == e.range.start) {
            break;
        }
        if inside {
            return (e.range.start as isize + delta) as usize + e.text.len().min(offset - e.range.start);
        }
        delta += e.text.len() as isize - e.range.len() as isize;
    }
    (offset as isize + delta) as usize
}

#[cfg(test)]
pub fn apply(text: &str, edits: &[Edit]) -> String {
    let mut result = text.to_owned();
    for e in edits.iter().rev() {
        result.replace_range(e.range.clone(), &e.text);
    }
    result
}

/// O começo e o fim (sem a quebra) da linha que contém a posição.
pub fn line_at(text: &str, offset: usize) -> Range<usize> {
    let start = text[..offset].rfind('\n').map_or(0, |i| i + 1);
    let end = text[offset..].find('\n').map_or(text.len(), |i| offset + i);
    start..end
}

/// As linhas tocadas pela seleção. Uma seleção que termina no começo de uma linha não a inclui,
/// como ao selecionar linhas inteiras com o mouse.
pub fn lines_of(text: &str, selection: Range<usize>) -> Range<usize> {
    let first = line_at(text, selection.start);
    let mut end = selection.end;
    if end > first.end && text[..end].ends_with('\n') {
        end -= 1;
    }
    first.start..line_at(text, end).end
}

fn each_line(text: &str, block: Range<usize>) -> Vec<Range<usize>> {
    let mut at = block.start;
    text[block]
        .split('\n')
        .map(|line| {
            let range = at..at + line.len();
            at = range.end + 1;
            range
        })
        .collect()
}

pub fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Comment {
    Line(&'static str),
    Block(&'static str, &'static str),
}

const SLASHES: Comment = Comment::Line("//");
const HASH: Comment = Comment::Line("#");
const CSS: Comment = Comment::Block("/*", "*/");
const HTML: Comment = Comment::Block("<!--", "-->");

pub fn extension(path: &Path) -> String {
    path.extension().unwrap_or_default().to_string_lossy().to_lowercase()
}

/// Como se comenta neste ponto: em HTML e PHP, depende do trecho.
pub fn comment_at(path: &Path, text: &str, offset: usize) -> Option<Comment> {
    Some(match extension(path).as_str() {
        "html" | "htm" | "php" | "phtml" | "vue" | "svelte" => {
            if markup::in_php(text, offset) || text[offset..].starts_with("<?") || markup::in_script(text, offset) {
                SLASHES
            } else if markup::in_style(text, offset) {
                CSS
            } else {
                HTML
            }
        }
        "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "mts" | "cts" | "cs" | "java" | "kt" | "swift" | "c" | "h" | "cpp"
        | "hpp" | "cc" | "hh" | "cxx" | "go" | "rs" | "dart" | "scss" | "sass" | "less" | "jsonc" | "ron" | "wgsl" | "zig" => SLASHES,
        "py" | "rb" | "sh" | "bash" | "zsh" | "fish" | "ps1" | "psm1" | "yml" | "yaml" | "toml" | "r" | "pl" | "conf"
        | "env" | "desktop" | "service" => HASH,
        "sql" | "lua" | "hs" => Comment::Line("--"),
        "ini" => Comment::Line(";"),
        "css" => CSS,
        "xml" | "svg" | "xaml" | "axaml" | "csproj" | "md" => HTML,
        _ => match path.file_name()?.to_string_lossy().to_lowercase().as_str() {
            ".gitignore" | ".env" | "dockerfile" | "makefile" | "pkgbuild" | ".bashrc" | ".zshrc" | ".editorconfig" => HASH,
            _ => return None,
        },
    })
}

/// Comenta as linhas, ou descomenta se todas já estiverem comentadas.
pub fn toggle_comment(text: &str, block: Range<usize>, style: Comment) -> Vec<Edit> {
    let all = each_line(text, block);
    let mut filled: Vec<_> = all.iter().filter(|l| !text[(*l).clone()].trim().is_empty()).cloned().collect();
    let indent = |line: &Range<usize>| indent_of(&text[line.clone()]).len();
    match style {
        Comment::Line(token) => {
            if filled.is_empty() {
                filled = all;
            }
            let commented = filled.iter().all(|l| text[l.start + indent(l)..l.end].starts_with(token));
            // Todos na mesma coluna, a do menor recuo, para o bloco continuar alinhado.
            let column = filled.iter().map(&indent).min().unwrap_or(0);
            filled
                .iter()
                .map(|line| {
                    if !commented {
                        return Edit::insert(line.start + column, format!("{token} "));
                    }
                    let at = line.start + indent(line);
                    let mut end = at + token.len();
                    end += usize::from(text[end..line.end].starts_with(' '));
                    Edit::new(at..end, "")
                })
                .collect()
        }
        Comment::Block(open, close) => {
            let (Some(first), Some(last)) = (filled.first(), filled.last()) else { return Vec::new() };
            let from = first.start + indent(first);
            let to = last.start + text[last.clone()].trim_end().len();
            let content = &text[from..to];
            if let Some(inner) = content.strip_prefix(open).and_then(|c| c.strip_suffix(close)) {
                let trimmed = inner.strip_prefix(' ').unwrap_or(inner);
                let start = to - close.len() - trimmed.len();
                let end = start + trimmed.strip_suffix(' ').unwrap_or(trimmed).len();
                return vec![Edit::new(from..start, ""), Edit::new(end..to, "")];
            }
            vec![Edit::insert(from, format!("{open} ")), Edit::insert(to, format!(" {close}"))]
        }
    }
}

/// Copia as linhas logo abaixo delas.
pub fn duplicate(text: &str, block: Range<usize>) -> Edit {
    Edit::insert(block.end, format!("\n{}", &text[block]))
}

/// Troca o bloco com a linha de cima ou de baixo, e diz quanto ele andou. None quando já está na ponta.
pub fn move_lines(text: &str, block: Range<usize>, up: bool) -> Option<(Edit, isize)> {
    let moving = &text[block.clone()];
    if up {
        let above = line_at(text, block.start.checked_sub(1)?);
        let other = &text[above.clone()];
        Some((Edit::new(above.start..block.end, format!("{moving}\n{other}")), -(other.len() as isize + 1)))
    } else {
        let below = line_at(text, (block.end < text.len()).then_some(block.end + 1)?);
        let other = &text[below.clone()];
        Some((Edit::new(block.start..below.end, format!("{other}\n{moving}")), other.len() as isize + 1))
    }
}

pub fn indent_lines(text: &str, block: Range<usize>, unit: &str) -> Vec<Edit> {
    each_line(text, block).into_iter().filter(|l| !l.is_empty()).map(|l| Edit::insert(l.start, unit)).collect()
}

pub fn outdent_lines(text: &str, block: Range<usize>, size: usize) -> Vec<Edit> {
    each_line(text, block)
        .into_iter()
        .filter_map(|line| {
            let content = &text[line.clone()];
            let count = if content.starts_with('\t') { 1 } else { content.bytes().take(size).take_while(|b| *b == b' ').count() };
            (count > 0).then(|| Edit::new(line.start..line.start + count, ""))
        })
        .collect()
}

// Pares

/// Em texto corrido, aspas e parênteses são só pontuação.
pub fn pairs_supported(path: Option<&Path>) -> bool {
    path.is_some_and(|p| !matches!(extension(p).as_str(), "txt" | "log" | "csv"))
}

pub fn closer_for(opener: char) -> Option<char> {
    Some(match opener {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        '"' | '\'' | '`' => opener,
        _ => return None,
    })
}

/// Fecha só quando depois do cursor não há algo a que o par poderia estar se juntando.
pub fn should_close(text: &str, caret: usize, opener: char) -> bool {
    if text[caret..].chars().next().is_some_and(|c| !c.is_whitespace() && !";:.,=}])>`".contains(c)) {
        return false;
    }
    if !matches!(opener, '"' | '\'' | '`') {
        return true;
    }
    // Em d'água, a aspa é apóstrofo. Em \", está escapada.
    let before = text[..caret].chars().next_back();
    !before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '\\' || c == opener)
        && !in_string_or_comment(text, caret)
}

/// Olha só a linha atual: aspas e comentários de várias linhas não mudam quase nada aqui.
pub fn in_string_or_comment(text: &str, caret: usize) -> bool {
    let line = text[line_at(text, caret).start..caret].as_bytes();
    let mut quote = None;
    let mut i = 0;
    while i < line.len() {
        let c = line[i];
        match quote {
            Some(_) if c == b'\\' => i += 1,
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None if matches!(c, b'"' | b'\'' | b'`') => quote = Some(c),
            // O ":" é o de http://, que não começa comentário nenhum.
            None if c == b'/' && line.get(i + 1).is_some_and(|n| *n == b'*' || (*n == b'/' && (i == 0 || line[i - 1] != b':'))) => {
                return true;
            }
            None => {}
        }
        i += 1;
    }
    quote.is_some()
}

/// O Enter entre {} ou <div></div> abre uma linha no meio, em vez de deixar o fechamento grudado.
pub fn opens_on_enter(text: &str, caret: usize) -> bool {
    let (before, after) = (&text[..caret], &text[caret..]);
    if [("{", "}"), ("[", "]"), ("(", ")")].iter().any(|(a, b)| before.ends_with(a) && after.starts_with(b)) {
        return true;
    }
    before.ends_with('>')
        && !before.ends_with("/>")
        && after.starts_with("</")
        && before.rfind('<').is_some_and(|open| !before[open..].starts_with("</"))
}

/// O fechamento da tag que acabou de ser escrita, com o ">" logo antes do cursor.
pub fn tag_to_close(text: &str, caret: usize) -> Option<String> {
    static OPENING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^<([A-Za-z][\w:.-]*)(\s[^<>]*)?>$").unwrap());
    let before = &text[..caret];
    if !before.ends_with('>') || before.ends_with("/>") {
        return None;
    }
    let start = before.rfind('<').filter(|s| caret - s <= 2000)?;
    let tag = OPENING.captures(&before[start..])?;
    // Com aspa aberta, o ">" ainda está dentro do valor de um atributo.
    let mut quote = None;
    for c in tag.get(2).map_or("", |m| m.as_str()).chars() {
        match quote {
            Some(open) if c == open => quote = None,
            None if c == '"' || c == '\'' => quote = Some(c),
            _ => {}
        }
    }
    if quote.is_some() || !emmet::is_plain_markup(text, start) || emmet::is_void_tag(&tag[1]) {
        return None;
    }
    let closing = format!("</{}", &tag[1]);
    (!text[caret..].trim_start().starts_with(&closing)).then(|| closing + ">")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comenta(text: &str, style: Comment) -> String {
        apply(text, &toggle_comment(text, 0..text.len(), style))
    }

    #[test]
    fn comentar_e_descomentar_voltam_ao_mesmo_texto() {
        let text = "  a\n\n    b";
        let done = comenta(text, SLASHES);
        assert_eq!(done, "  // a\n\n  //   b");
        assert_eq!(comenta(&done, SLASHES), text);
        let block = comenta("  <p>\n  </p>", HTML);
        assert_eq!(block, "  <!-- <p>\n  </p> -->");
        assert_eq!(comenta(&block, HTML), "  <p>\n  </p>");
        assert_eq!(comenta("/**/", CSS), "");
        assert_eq!(comenta("/* */", CSS), "");
    }

    #[test]
    fn comentario_depende_do_trecho_do_php() {
        let text = "<style>a{}</style><p><?php $a; ?><script>x</script>";
        let at = |needle: &str| comment_at(Path::new("a.php"), text, text.find(needle).unwrap());
        assert_eq!(at("a{}"), Some(CSS));
        assert_eq!(at("<p>"), Some(HTML));
        assert_eq!(at("$a"), Some(SLASHES));
        assert_eq!(at("x</"), Some(SLASHES));
        assert_eq!(comment_at(Path::new("a.txt"), "", 0), None);
    }

    #[test]
    fn mover_e_duplicar_linhas() {
        let text = "a\nbb\nc";
        let (up, by) = move_lines(text, 2..4, true).unwrap();
        assert_eq!((apply(text, &[up]).as_str(), by), ("bb\na\nc", -2));
        let (down, by) = move_lines(text, 2..4, false).unwrap();
        assert_eq!((apply(text, &[down]).as_str(), by), ("a\nc\nbb", 2));
        assert!(move_lines(text, 0..1, true).is_none() && move_lines(text, 5..6, false).is_none());
        assert_eq!(apply(text, &[duplicate(text, 2..4)]), "a\nbb\nbb\nc");
        assert_eq!(lines_of(text, 0..2), 0..1);
        assert_eq!(lines_of(text, 0..3), 0..4);
    }

    #[test]
    fn recuo() {
        let text = "a\n\n\tb\n  c";
        assert_eq!(apply(text, &indent_lines(text, 0..text.len(), "  ")), "  a\n\n  \tb\n    c");
        assert_eq!(apply(text, &outdent_lines(text, 0..text.len(), 4)), "a\n\nb\nc");
    }

    #[test]
    fn posicoes_acompanham_as_trocas() {
        let edits = [Edit::insert(2, "xx"), Edit::new(4..6, "")];
        assert_eq!(shift(1, &edits, true), 1);
        assert_eq!(shift(2, &edits, true), 4);
        assert_eq!(shift(2, &edits, false), 2);
        assert_eq!(shift(5, &edits, true), 6);
        assert_eq!(shift(8, &edits, true), 8);
    }

    #[test]
    fn pares_so_quando_cabem() {
        assert!(should_close("", 0, '('));
        assert!(!should_close("abc", 0, '('));
        assert!(!should_close("d", 1, '\''));
        assert!(!should_close("\"a ", 3, '"'));
        assert!(!should_close("// ", 3, '"'));
        assert!(should_close("http:// ", 8, '"'));
        assert!(should_close("ação(", "ação(".len(), '"'));
    }

    #[test]
    fn tag_se_fecha() {
        let close = |t: &str| tag_to_close(t, t.len());
        assert_eq!(close("<div class=\"a\">").as_deref(), Some("</div>"));
        assert_eq!(close("<br>"), None);
        assert_eq!(close("<br/>"), None);
        assert_eq!(close("<a title=\"b>"), None);
        assert_eq!(close("<?php if (1 <b>"), None);
        assert_eq!(tag_to_close("<p></p>", 3), None);
        assert!(opens_on_enter("<p></p>", 3) && opens_on_enter("{}", 1) && !opens_on_enter("</p></a>", 4));
    }
}
