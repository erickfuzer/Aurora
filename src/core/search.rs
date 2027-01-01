//! Procurar e substituir, no arquivo aberto e no projeto, e os endereços clicáveis da saída dos programas.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

use fancy_regex::{Regex, RegexBuilder};

use super::edit::Edit;
use super::text_file::{self, Loaded};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub text: String,
    pub match_case: bool,
    pub whole_word: bool,
    pub regex: bool,
}

/// O VS Code também para de contar perto de 20 mil.
const LIMIT: usize = 19_999;
pub const MAX_HITS: usize = 1000;
const MAX_FILE: u64 = 5 * 1024 * 1024;

impl Query {
    /// Tudo vira expressão regular: o texto comum é escapado, e "palavra inteira" cerca com o que não é letra.
    /// O $ do PHP fica de fora da palavra, então "nome" acha o $nome. None: a expressão não é válida.
    pub fn compile(&self) -> Option<Regex> {
        let mut pattern = if self.regex { self.text.clone() } else { regex::escape(&self.text) };
        if self.whole_word {
            pattern = format!(r"(?<!\w)(?:{pattern})(?!\w)");
        }
        RegexBuilder::new(&pattern)
            .case_insensitive(!self.match_case)
            .multi_line(true)
            .backtrack_limit(500_000)
            .build()
            .ok()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub matches: Vec<Range<usize>>,
    pub invalid: bool,
    pub truncated: bool,
}

pub fn find_all(text: &str, query: &Query) -> Found {
    if query.text.is_empty() {
        return Found::default();
    }
    let Some(regex) = query.compile() else { return Found { invalid: true, ..Default::default() } };
    let mut found = Found::default();
    for result in regex.find_iter(text) {
        let Ok(m) = result else {
            found.truncated = true;
            break;
        };
        // Um resultado vazio, como o ^ sozinho, não tem o que marcar nem trocar.
        if m.range().is_empty() {
            continue;
        }
        if found.matches.len() == LIMIT {
            found.truncated = true;
            break;
        }
        found.matches.push(m.range());
    }
    found
}

/// As trocas. `only` limita a uma ocorrência. Com expressão regular, $1 traz o grupo e \n quebra a linha.
pub fn replacements(text: &str, query: &Query, with: &str, only: Option<&Range<usize>>) -> Vec<Edit> {
    if query.text.is_empty() {
        return Vec::new();
    }
    let Some(regex) = query.compile() else { return Vec::new() };
    if !query.regex {
        return regex
            .find_iter(text)
            .map_while(Result::ok)
            .map(|m| m.range())
            .filter(|r| !r.is_empty() && only.is_none_or(|o| o == r))
            .map(|r| Edit::new(r, with))
            .collect();
    }
    let template = unescape(with);
    regex
        .captures_iter(text)
        .map_while(Result::ok)
        .filter_map(|captures| {
            let range = captures.get(0)?.range();
            (!range.is_empty() && only.is_none_or(|o| *o == range)).then(|| Edit::new(range, expand(&template, &captures)))
        })
        .collect()
}

/// Como no VS Code: \n e \t no texto de troca, e \\ para a própria barra.
fn unescape(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            result.push(c);
            continue;
        }
        match chars.clone().next() {
            Some('n') => result.push('\n'),
            Some('t') => result.push('\t'),
            Some('\\') => result.push('\\'),
            _ => {
                result.push('\\');
                continue;
            }
        }
        chars.next();
    }
    result
}

/// $1, ${1}, ${nome}, $& e $$. Um grupo que a expressão não tem fica escrito como está.
fn expand(template: &str, captures: &fancy_regex::Captures<str>) -> String {
    static GROUP: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\$(?:(\$|&)|(\d{1,2})|\{(\w+)\})").unwrap());
    GROUP
        .replace_all(template, |m: &regex::Captures| {
            if let Some(special) = m.get(1) {
                return if special.as_str() == "$" { "$".to_owned() } else { captures[0].to_owned() };
            }
            let name = m.get(2).or(m.get(3)).unwrap().as_str();
            let group = match name.parse::<usize>() {
                Ok(index) if index < captures.len() => captures.get(index),
                Ok(_) => return m[0].to_owned(),
                Err(_) => captures.name(name),
            };
            group.map_or("", |g| g.as_str()).to_owned()
        })
        .into_owned()
}

/// O primeiro resultado que começa na posição ou depois; sem nenhum, volta ao primeiro do arquivo.
pub fn index_from(matches: &[Range<usize>], offset: usize) -> Option<usize> {
    let index = matches.partition_point(|m| m.start < offset);
    (!matches.is_empty()).then_some(if index < matches.len() { index } else { 0 })
}

/// O último resultado que começa antes da posição; sem nenhum, vai ao último do arquivo.
pub fn index_before(matches: &[Range<usize>], offset: usize) -> Option<usize> {
    let index = matches.partition_point(|m| m.start < offset);
    (!matches.is_empty()).then(|| index.checked_sub(1).unwrap_or(matches.len() - 1))
}

/// Uma linha com resultado, com o trecho em volta já cortado para caber na lista. `line` começa do zero.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub path: PathBuf,
    pub line: usize,
    /// Posição em bytes dentro da linha.
    pub column: Range<usize>,
    pub before: String,
    pub matched: String,
    pub after: String,
}

#[derive(Clone, Debug, Default)]
pub struct Results {
    pub hits: Vec<Hit>,
    pub files: usize,
    pub truncated: bool,
    pub invalid: bool,
}

pub fn make_hit(path: &Path, line: usize, content: &str, column: Range<usize>) -> Hit {
    let indent = (content.len() - content.trim_start().len()).min(column.start);
    let from = content[indent..column.start].char_indices().rev().nth(29).map_or(indent, |(i, _)| indent + i);
    let to = content[column.end..].char_indices().nth(120).map_or(content.len(), |(i, _)| column.end + i);
    Hit {
        path: path.into(),
        line,
        before: format!("{}{}", if from > indent { "…" } else { "" }, &content[from..column.start]),
        matched: content[column.clone()].into(),
        after: format!("{}{}", &content[column.end..to], if to < content.len() { "…" } else { "" }),
        column,
    }
}

fn load_small(path: &Path) -> Option<Loaded> {
    let small = std::fs::metadata(path).is_ok_and(|m| m.len() <= MAX_FILE);
    small.then(|| text_file::load(path).ok())?
}

/// `open` traz o texto das abas, para a busca enxergar o que ainda não foi salvo.
pub fn search_project(files: &[PathBuf], query: &Query, open: &HashMap<PathBuf, String>, cancel: &AtomicBool) -> Results {
    let mut results = Results::default();
    if query.text.is_empty() {
        return results;
    }
    let Some(regex) = query.compile() else { return Results { invalid: true, ..results } };
    for path in files {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let loaded;
        let text = match open.get(path) {
            Some(text) => text,
            None => match load_small(path) {
                Some(file) => {
                    loaded = file.text;
                    &loaded
                }
                None => continue,
            },
        };
        let before = results.hits.len();
        for (number, line) in text.lines().enumerate() {
            // Um arquivo que a expressão não consegue analisar a tempo fica de fora.
            match regex.find(line) {
                Ok(Some(m)) if !m.range().is_empty() => results.hits.push(make_hit(path, number, line, m.range())),
                Err(_) => {
                    results.hits.truncate(before);
                    break;
                }
                _ => {}
            }
            if results.hits.len() >= MAX_HITS {
                results.truncated = true;
                break;
            }
        }
        results.files += usize::from(results.hits.len() > before);
        if results.truncated {
            break;
        }
    }
    results
}

/// Um arquivo que vai mudar. `loaded` vazio indica uma aba aberta, que é alterada sem gravar.
pub struct Replacement {
    pub path: PathBuf,
    pub text: String,
    pub count: usize,
    pub loaded: Option<Loaded>,
}

/// Primeiro calcula tudo sem tocar em nada, para a pessoa confirmar sabendo o tamanho da mudança.
/// Trabalha linha a linha, como a busca, e mantém cada quebra de linha original.
pub fn plan_replace(files: &[PathBuf], query: &Query, with: &str, open: &HashMap<PathBuf, String>) -> Vec<Replacement> {
    let mut plan = Vec::new();
    for path in files {
        let loaded = if open.contains_key(path) { None } else { load_small(path) };
        let Some(text) = open.get(path).or(loaded.as_ref().map(|l| &l.text)) else { continue };
        let (mut result, mut count) = (String::with_capacity(text.len()), 0);
        for piece in text.split_inclusive('\n') {
            let line = piece.trim_end_matches(['\n', '\r']);
            let mut at = 0;
            for edit in replacements(line, query, with, None) {
                result += &line[at..edit.range.start];
                result += &edit.text;
                at = edit.range.end;
                count += 1;
            }
            result += &piece[at..];
        }
        if count > 0 {
            plan.push(Replacement { path: path.clone(), text: result, count, loaded });
        }
    }
    plan
}

/// Uma referência a arquivo na saída de um programa. `range` é a parte clicável da linha; linha e coluna começam em 1.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub range: Range<usize>,
    pub path: String,
    pub line: usize,
    pub column: usize,
}

pub fn error_links(text: &str) -> Vec<Link> {
    static PATTERNS: LazyLock<[regex::Regex; 4]> = LazyLock::new(|| {
        [
            // File "arquivo.py", line 12 do Python, e "in arquivo.php on line 12" do PHP.
            r#"File "(?<path>[^"]+)", line (?<line>\d+)(?<col>)?"#,
            r"(?<path>/[^\s:]+\.\w+)(?: on line |\()(?<line>\d+)\)?(?<col>)?",
            // arquivo.cs(12,5) do C# e do TypeScript.
            r#"(?<path>[^\s:"'()<>|*?]+\.[A-Za-z0-9]+)\((?<line>\d+)(?:,(?<col>\d+))?\)"#,
            // arquivo.rs:12:5 do Rust, Go e GCC.
            r#"(?<path>[^\s:"'()<>|*?]+\.[A-Za-z0-9]+):(?<line>\d+)(?::(?<col>\d+))?"#,
        ]
        .map(|p| regex::Regex::new(p).unwrap())
    });
    let mut links: Vec<Link> = Vec::new();
    for m in PATTERNS.iter().flat_map(|p| p.captures_iter(text)) {
        let range = m.get(0).unwrap().range();
        let line = m["line"].parse().unwrap_or(0);
        if line == 0 || links.iter().any(|l| range.start < l.range.end && l.range.start < range.end) {
            continue;
        }
        let column = m.name("col").and_then(|c| c.as_str().parse().ok()).unwrap_or(1).max(1);
        links.push(Link { range, path: m["path"].into(), line, column });
    }
    links.sort_by_key(|l| l.range.start);
    links
}

/// Só devolve o caminho se o arquivo existir de verdade.
pub fn resolve_link(path: &str, root: Option<&Path>) -> Option<PathBuf> {
    let full = root.map_or_else(|| PathBuf::from(path), |r| r.join(path));
    full.is_file().then(|| std::fs::canonicalize(&full).unwrap_or(full))
}

#[cfg(test)]
mod tests {
    use super::super::edit::apply;
    use super::*;

    fn q(text: &str) -> Query {
        Query { text: text.into(), ..Default::default() }
    }

    fn rx(text: &str) -> Query {
        Query { regex: true, ..q(text) }
    }

    #[test]
    fn opcoes_da_busca() {
        let text = "Nome $nome nomes";
        assert_eq!(find_all(text, &q("nome")).matches.len(), 3);
        assert_eq!(find_all(text, &Query { match_case: true, ..q("nome") }).matches, [6..10, 11..15]);
        assert_eq!(find_all(text, &Query { whole_word: true, ..q("nome") }).matches, [0..4, 6..10]);
        assert_eq!(find_all("a.b", &q(".")).matches, [1..2]);
        assert!(find_all("a", &rx("(")).invalid);
        assert!(find_all("a\nb", &rx("^")).matches.is_empty());
        assert_eq!(find_all("AÇÃO ação", &q("ação")).matches.len(), 2);
    }

    #[test]
    fn substituir_com_grupos() {
        let troca = |t: &str, query: &Query, with: &str| apply(t, &replacements(t, query, with, None));
        assert_eq!(troca("ab ab", &rx("(a)(b)"), r"$2$1\n"), "ba\n ba\n");
        assert_eq!(troca("ab", &q("ab"), "$1"), "$1");
        assert_eq!(troca("ab", &rx("ab"), "$9$$${0}"), "$9$ab");
        assert_eq!(apply("a a", &replacements("a a", &q("a"), "b", Some(&(2..3)))), "a b");
    }

    #[test]
    fn andar_pelos_resultados_da_a_volta() {
        let m = [0..1, 5..6];
        assert_eq!((index_from(&m, 1), index_from(&m, 6)), (Some(1), Some(0)));
        assert_eq!((index_before(&m, 5), index_before(&m, 0)), (Some(0), Some(1)));
        assert_eq!(index_from(&[], 0), None);
    }

    #[test]
    fn projeto_ve_as_abas_e_mantem_as_quebras() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::write(&a, "x\nalvo\r\nfim").unwrap();
        std::fs::write(&b, "nada").unwrap();
        let open = HashMap::from([(b.clone(), "  alvo alvo".to_owned())]);
        let files = [a.clone(), b.clone()];
        let found = search_project(&files, &q("alvo"), &open, &AtomicBool::new(false));
        assert_eq!((found.hits.len(), found.files), (2, 2));
        assert_eq!((found.hits[0].line, found.hits[1].column.clone()), (1, 2..6));
        let plan = plan_replace(&files, &q("alvo"), "novo", &open);
        assert_eq!((plan[0].text.as_str(), plan[0].count), ("x\nnovo\r\nfim", 1));
        assert_eq!((plan[1].text.as_str(), plan[1].count, plan[1].loaded.is_none()), ("  novo novo", 2, true));
    }

    #[test]
    fn trecho_longo_e_cortado_sem_quebrar_acentos() {
        let line = format!("{}alvo{}", "ç".repeat(50), "ã".repeat(200));
        let hit = make_hit(Path::new("a"), 0, &line, 100..104);
        assert_eq!((hit.before.chars().count(), hit.matched.as_str(), hit.after.chars().count()), (31, "alvo", 121));
    }

    #[test]
    fn links_de_erros() {
        let one = |t: &str| {
            let l = error_links(t);
            assert_eq!(l.len(), 1, "{t}: {l:?}");
            (l[0].path.clone(), l[0].line, l[0].column)
        };
        assert_eq!(one("  --> src/main.rs:12:5"), ("src/main.rs".into(), 12, 5));
        assert_eq!(one("a.cs(3,4): error"), ("a.cs".into(), 3, 4));
        assert_eq!(one("File \"/x/a b.py\", line 7"), ("/x/a b.py".into(), 7, 1));
        assert_eq!(one("Fatal error: x in /srv/a.php on line 9"), ("/srv/a.php".into(), 9, 1));
        assert_eq!(one("thrown in /srv/a.php:9"), ("/srv/a.php".into(), 9, 1));
        assert!(error_links("às 12:30 de hoje").is_empty());
    }
}
