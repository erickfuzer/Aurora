//! Comparação linha a linha pelo algoritmo de Myers, e o que nasce dela: marcas da margem, trechos e renomeações.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;

/// Um trecho que mudou. `old` e `new` contam linhas a partir de zero. Os trechos iguais ficam de fora.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

/// Acima disso a comparação custaria caro demais: o trecho restante vira uma troca inteira.
const MAX_EDITS: usize = 2000;

pub fn lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if matches!(bytes[i], b'\n' | b'\r') {
            lines.push(&text[start..i]);
            if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                i += 1;
            }
            start = i + 1;
        }
        i += 1;
    }
    lines.push(&text[start..]);
    lines
}

pub fn compare(a: &[&str], b: &[&str]) -> Vec<Change> {
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..].iter().rev().zip(b[prefix..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[prefix..a.len() - suffix], &b[prefix..b.len() - suffix]);
    if a.is_empty() && b.is_empty() {
        return Vec::new();
    }
    let whole = || vec![Change { old: prefix..prefix + a.len(), new: prefix..prefix + b.len() }];
    if a.is_empty() || b.is_empty() {
        return whole();
    }

    // Comparar números é muito mais rápido do que comparar textos a cada passo.
    let mut ids: HashMap<&str, u32> = HashMap::new();
    let mut id = |line| {
        let next = ids.len() as u32;
        *ids.entry(line).or_insert(next)
    };
    let x: Vec<u32> = a.iter().map(|l| id(*l)).collect();
    let y: Vec<u32> = b.iter().map(|l| id(*l)).collect();
    let Some(pairs) = common(&x, &y) else { return whole() };

    let mut changes = Vec::new();
    let (mut i, mut j) = (0, 0);
    for (p, q) in pairs.into_iter().chain([(a.len(), b.len())]) {
        if p > i || q > j {
            changes.push(Change { old: prefix + i..prefix + p, new: prefix + j..prefix + q });
        }
        (i, j) = (p + 1, q + 1);
    }
    changes
}

/// As linhas que os dois têm em comum, em ordem.
fn common(a: &[u32], b: &[u32]) -> Option<Vec<(usize, usize)>> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let limit = (a.len() + b.len()).min(MAX_EDITS) as isize;
    let offset = limit + 1;
    let mut v = vec![0isize; (2 * limit + 3) as usize];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    for d in 0..=limit {
        // Só a faixa que este passo lê: guardar o vetor inteiro custaria centenas de MB.
        trace.push(v[(offset - d - 1) as usize..=(offset + d + 1) as usize].to_vec());
        for k in (-d..=d).step_by(2) {
            let at = |k: isize| v[(offset + k) as usize];
            let mut x = if k == -d || (k != d && at(k - 1) < at(k + 1)) { at(k + 1) } else { at(k - 1) + 1 };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[(offset + k) as usize] = x;
            if x >= n && y >= m {
                return Some(backtrack(&trace, n, m));
            }
        }
    }
    None
}

fn backtrack(trace: &[Vec<isize>], n: isize, m: isize) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    let (mut x, mut y) = (n, m);
    for (d, v) in trace.iter().enumerate().rev() {
        let d = d as isize;
        let at = |k: isize| v[(k + d + 1) as usize];
        let k = x - y;
        let previous = if k == -d || (k != d && at(k - 1) < at(k + 1)) { k + 1 } else { k - 1 };
        let px = at(previous);
        let py = px - previous;
        while x > px && y > py {
            x -= 1;
            y -= 1;
            pairs.push((x as usize, y as usize));
        }
        (x, y) = (px, py);
    }
    // O passo zero começa em (0, 0): as linhas iguais do início vêm antes de qualquer edição.
    pairs.retain(|(x, y)| (*x as isize) < n && (*y as isize) < m);
    pairs.reverse();
    pairs
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Added,
    Modified,
    DeletedAbove,
}

/// As marcas da margem: a chave é o índice da linha atual, a partir de zero.
pub fn marks(changes: &[Change], line_count: usize) -> HashMap<usize, Mark> {
    let mut marks = HashMap::new();
    for change in changes {
        if change.new.is_empty() {
            marks.entry(mark_line(change, line_count)).or_insert(Mark::DeletedAbove);
        } else {
            let mark = if change.old.is_empty() { Mark::Added } else { Mark::Modified };
            marks.extend(change.new.clone().map(|line| (line, mark)));
        }
    }
    marks
}

/// Onde a marca do trecho aparece.
pub fn mark_line(change: &Change, line_count: usize) -> usize {
    change.new.start.min(line_count.saturating_sub(1))
}

/// Se as linhas de `first` a `last`, inclusive, pegam este trecho.
pub fn touches(change: &Change, first: usize, last: usize, line_count: usize) -> bool {
    if change.new.is_empty() {
        (first..=last).contains(&mark_line(change, line_count))
    } else {
        change.new.start <= last && change.new.end > first
    }
}

/// O trecho da marca nesta linha. Um trecho com linhas vence um apagado que aponta para a mesma.
pub fn change_at(changes: &[Change], line: usize, line_count: usize) -> Option<usize> {
    let find = |deleted: bool| {
        changes.iter().position(|c| c.new.is_empty() == deleted && touches(c, line, line, line_count))
    };
    find(false).or_else(|| find(true))
}

/// O texto com os trechos escolhidos de volta como estavam. Só eles mudam.
pub fn revert(base: &str, current: &str, changes: &[Change]) -> String {
    let old = lines(base);
    let newline = newline_of(current);
    let now = lines(current);
    let start_of = |line: usize| now[line].as_ptr() as usize - current.as_ptr() as usize;
    let end_of = |line: usize| start_of(line) + now[line].len();

    let mut text = current.to_owned();
    let mut order: Vec<&Change> = changes.iter().collect();
    // De baixo para cima, para as posições de cima continuarem valendo.
    order.sort_by_key(|c| std::cmp::Reverse((c.new.start, c.new.end)));
    for change in order {
        let before = old[change.old.clone()].join(newline);
        let (first, end) = (change.new.start, change.new.end);
        if change.new.is_empty() {
            if first < now.len() {
                text.insert_str(start_of(first), &(before + newline));
            } else {
                text.push_str(newline);
                text.push_str(&before);
            }
        } else if change.old.is_empty() {
            let range = if end < now.len() {
                start_of(first)..start_of(end)
            } else if first > 0 {
                end_of(first - 1)..end_of(end - 1)
            } else {
                0..end_of(end - 1)
            };
            text.replace_range(range, "");
        } else {
            text.replace_range(start_of(first)..end_of(end - 1), &before);
        }
    }
    text
}

pub fn newline_of(text: &str) -> &'static str {
    match text.find(['\r', '\n']) {
        Some(at) if text[at..].starts_with("\r\n") => "\r\n",
        Some(at) if text[at..].starts_with('\r') => "\r",
        _ => "\n",
    }
}

/// Uma linha de cada lado, lado a lado. None é o vazio que mantém os lados alinhados.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    pub left: Option<usize>,
    pub right: Option<usize>,
    pub changed: bool,
}

pub fn align(left: usize, right: usize, changes: &[Change]) -> Vec<Row> {
    let mut rows = Vec::new();
    let (mut i, mut j) = (0, 0);
    let end = Change { old: left..left, new: right..right };
    for change in changes.iter().chain([&end]) {
        while i < change.old.start && j < change.new.start {
            rows.push(Row { left: Some(i), right: Some(j), changed: false });
            (i, j) = (i + 1, j + 1);
        }
        for at in 0..change.old.len().max(change.new.len()) {
            rows.push(Row {
                left: (at < change.old.len()).then_some(change.old.start + at),
                right: (at < change.new.len()).then_some(change.new.start + at),
                changed: true,
            });
        }
        (i, j) = (change.old.end, change.new.end);
    }
    rows
}

// Renomeações feitas fora do Git: para ele, um arquivo apagado e outro novo.

pub const MAX_DELETED: usize = 30;
pub const MAX_ADDED: usize = 300;
pub const MAX_RENAME_BYTES: u64 = 1_000_000;
const MIN_SIMILARITY: f64 = 0.5;
const MAX_COMPARISONS: usize = 400;

/// Quantas linhas os dois têm em comum, de 0 a 1.
pub fn similarity(a: &str, b: &str) -> f64 {
    let (left, right) = (lines(a), lines(b));
    let gone: usize = compare(&left, &right).iter().map(|c| c.old.len()).sum();
    2.0 * (left.len() - gone) as f64 / (left.len() + right.len()) as f64
}

/// Junta os pares (apagado, novo) de conteúdo igual ou quase, como o Git faz ao preparar.
pub fn pair_renames(deleted: &[(String, Vec<u8>)], added: &[(String, Vec<u8>)]) -> Vec<(String, String)> {
    let text = |files: &[(String, Vec<u8>)]| -> Vec<(String, String)> {
        files
            .iter()
            .filter(|(_, content)| !content.is_empty())
            .map(|(p, c)| (p.clone(), c.iter().map(|b| *b as char).collect::<String>().replace("\r\n", "\n")))
            .collect()
    };
    let same_name = |a: &str, b: &str| Path::new(a).file_name() == Path::new(b).file_name();
    let extension = |p: &str| Path::new(p).extension().map(|e| e.to_ascii_lowercase());
    let (deleted, added) = (text(deleted), text(added));
    let (mut pairs, mut used_old, mut used_new) = (Vec::new(), HashSet::new(), HashSet::new());

    // Primeiro o conteúdo idêntico, com preferência pelo mesmo nome, que é mover sem renomear.
    for (path, content) in &deleted {
        let same = added
            .iter()
            .filter(|(p, c)| !used_new.contains(p) && c == content)
            .min_by_key(|(p, _)| !same_name(path, p));
        if let Some((to, _)) = same {
            pairs.push((path.clone(), to.clone()));
            used_old.insert(path.clone());
            used_new.insert(to.clone());
        }
    }

    // Depois o quase igual: renomeado e editado. O par mais parecido primeiro.
    let mut candidates = Vec::new();
    let mut comparisons = 0;
    for (from, a) in deleted.iter().filter(|(p, c)| !used_old.contains(p) && !c.contains('\0')) {
        for (to, b) in added.iter().filter(|(p, c)| {
            !used_new.contains(p) && !c.contains('\0') && extension(p) == extension(from)
        }) {
            comparisons += 1;
            if comparisons > MAX_COMPARISONS {
                break;
            }
            let score = similarity(a, b);
            if score >= MIN_SIMILARITY {
                candidates.push((score + if same_name(from, to) { 0.001 } else { 0.0 }, from, to));
            }
        }
    }
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (_, from, to) in candidates {
        if !used_old.contains(from) && !used_new.contains(to) {
            pairs.push((from.clone(), to.clone()));
            used_old.insert(from.clone());
            used_new.insert(to.clone());
        }
    }
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff(a: &str, b: &str) -> Vec<Change> {
        compare(&lines(a), &lines(b))
    }

    /// Aplica as mudanças no texto antigo: tem de dar exatamente o novo.
    fn confere(a: &str, b: &str) {
        let (x, y) = (lines(a), lines(b));
        let mut result: Vec<&str> = Vec::new();
        let mut at = 0;
        for c in compare(&x, &y) {
            result.extend(&x[at..c.old.start]);
            result.extend(&y[c.new.clone()]);
            at = c.old.end;
        }
        result.extend(&x[at..]);
        assert_eq!(result, y, "{a:?} -> {b:?}");
    }

    #[test]
    fn acha_o_que_mudou() {
        assert_eq!(diff("a\nb\nc", "a\nx\nc"), [Change { old: 1..2, new: 1..2 }]);
        assert_eq!(diff("a\nc", "a\nb\nc"), [Change { old: 1..1, new: 1..2 }]);
        assert_eq!(diff("a\nb\nc", "a\nc"), [Change { old: 1..2, new: 1..1 }]);
        assert!(diff("a\nb", "a\nb").is_empty());
    }

    #[test]
    fn a_comparacao_sempre_reconstroi_o_texto_novo() {
        // Gerador simples e fixo: os mesmos casos em toda execução.
        let mut seed = 7u64;
        let mut next = |n: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        for _ in 0..3000 {
            let mut make = || {
                let n = next(12);
                (0..n).map(|_| ["a", "b", "c", "d"][next(4) as usize]).collect::<Vec<_>>().join("\n")
            };
            let (a, b) = (make(), make());
            confere(&a, &b);
            let changes = diff(&a, &b);
            assert_eq!(revert(&a, &b, &changes), a, "desfazer {a:?} <- {b:?}");
        }
    }

    #[test]
    fn arquivos_muito_diferentes_viram_uma_troca_so() {
        let a = (0..3000).map(|i| format!("a{i}")).collect::<Vec<_>>().join("\n");
        let b = (0..3000).map(|i| format!("b{i}")).collect::<Vec<_>>().join("\n");
        assert_eq!(diff(&a, &b).len(), 1);
    }

    #[test]
    fn desfaz_so_o_trecho_escolhido() {
        let (base, now) = ("a\nb\nc\nd\ne", "a\nB\nc\nd\nE\nf");
        let changes = diff(base, now);
        assert_eq!(revert(base, now, &changes[..1]), "a\nb\nc\nd\nE\nf");
        assert_eq!(revert(base, now, &changes[1..]), "a\nB\nc\nd\ne");
        assert_eq!(revert("a\r\nb\r\nc", "a\r\nc", &diff("a\nb\nc", "a\nc")), "a\r\nb\r\nc");
    }

    #[test]
    fn marcas_da_margem() {
        let found = marks(&diff("a\nb\nc\nd", "a\nB\nc"), 3);
        assert_eq!(found.get(&1), Some(&Mark::Modified));
        assert_eq!(found.get(&2), Some(&Mark::DeletedAbove));
        assert_eq!(marks(&diff("a", "a\nb"), 2).get(&1), Some(&Mark::Added));
    }

    #[test]
    fn lados_alinhados() {
        let rows = align(3, 2, &diff("a\nb\nc", "a\nc"));
        assert_eq!(rows[1], Row { left: Some(1), right: None, changed: true });
        assert_eq!(rows[2], Row { left: Some(2), right: Some(1), changed: false });
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn renomeacao_por_conteudo() {
        let f = |p: &str, c: &str| (p.to_owned(), c.as_bytes().to_vec());
        let text = "um\ndois\ntrês\nquatro";
        assert_eq!(
            pair_renames(&[f("a.php", text)], &[f("x.php", "nada"), f("b.php", "um\r\ndois\r\ntrês\r\ncinco")]),
            [("a.php".into(), "b.php".into())]
        );
        assert_eq!(
            pair_renames(&[f("src/a.php", text)], &[f("b.php", text), f("lib/a.php", text)]),
            [("src/a.php".into(), "lib/a.php".into())]
        );
        assert!(pair_renames(&[f("a.php", text)], &[f("a.css", "um\ndois\ntrês\nx")]).is_empty());
    }
}
