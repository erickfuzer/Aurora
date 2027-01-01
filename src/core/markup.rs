//! Em que trecho de um HTML ou PHP o cursor está. Um só lugar para o Emmet, os comentários e os atalhos.

/// Procura sem diferenciar maiúsculas ASCII, de trás para a frente. `needle` já vem em minúsculas.
fn rfind(text: &str, needle: &str) -> Option<usize> {
    let (text, needle) = (text.as_bytes(), needle.as_bytes());
    (0..(text.len() + 1).saturating_sub(needle.len())).rev().find(|i| text[*i..*i + needle.len()].eq_ignore_ascii_case(needle))
}

/// O último "open" antes do cursor ainda não foi fechado por um "close".
fn is_open(text: &str, offset: usize, open: &str, close: &str) -> bool {
    let before = &text[..offset];
    rfind(before, open).is_some_and(|at| rfind(&before[at..], close).is_none())
}

pub fn in_php(text: &str, offset: usize) -> bool {
    is_open(text, offset, "<?", "?>")
}
pub fn in_style(text: &str, offset: usize) -> bool {
    is_open(text, offset, "<style", "</style")
}
pub fn in_script(text: &str, offset: usize) -> bool {
    is_open(text, offset, "<script", "</script")
}
pub fn in_comment(text: &str, offset: usize) -> bool {
    is_open(text, offset, "<!--", "-->")
}

/// Onde começa o conteúdo do <style> aberto, logo depois do ">".
pub fn style_content_start(text: &str, offset: usize) -> usize {
    match rfind(&text[..offset], "<style") {
        Some(tag) => text[tag..offset].find('>').map_or(offset, |i| tag + i + 1),
        None => 0,
    }
}

/// Onde começa o valor do style="..." em que o cursor está, logo depois da aspa. Percorre os atributos da tag
/// aberta, pulando o PHP, para não confundir com o valor de outro atributo.
pub fn style_attribute_start(text: &str, offset: usize) -> Option<usize> {
    let before = &text[..offset];
    let tag = before.rmatch_indices('<').map(|(i, _)| i).find(|i| !text[i + 1..].starts_with('?'))?;
    let bytes = before.as_bytes();
    let skip = |mut i: usize, stop: &dyn Fn(u8) -> bool| {
        while i < offset && !stop(bytes[i]) {
            i += 1;
        }
        i
    };
    let space = |c: u8| c.is_ascii_whitespace();
    let mut i = skip(tag + 1, &|c| space(c) || c == b'>');
    while i < offset {
        if bytes[i] == b'>' {
            return None;
        }
        if before[i..].starts_with("<?") {
            i += before[i..].find("?>")? + 2;
            continue;
        }
        let start = i;
        i = skip(i, &|c| space(c) || b"=>/\"'".contains(&c));
        if i == start {
            i += 1;
            continue;
        }
        let name = &bytes[start..i];
        let equals = skip(i, &|c| !space(c));
        if bytes.get(equals) != Some(&b'=') {
            i = equals;
            continue;
        }
        let value = skip(equals + 1, &|c| !space(c));
        match bytes.get(value)? {
            quote @ (b'"' | b'\'') => match closing_quote(before, value + 1, *quote) {
                Some(close) => i = close + 1,
                None => return name.eq_ignore_ascii_case(b"style").then_some(value + 1),
            },
            _ => i = skip(value, &|c| space(c) || c == b'>'),
        }
    }
    None
}

/// A aspa que fecha o valor, sem contar as de dentro de um <?= ... ?>.
fn closing_quote(text: &str, from: usize, quote: u8) -> Option<usize> {
    let mut i = from;
    while i < text.len() {
        if text.as_bytes()[i] == quote {
            return Some(i);
        }
        i += if text.as_bytes()[i..].starts_with(b"<?") { text[i..].find("?>")? + 2 } else { 1 };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trechos() {
        let t = "<STYLE>a</style><?php x ?><!-- c --><script>s";
        let at = |n: &str| t.find(n).unwrap();
        assert!(in_style(t, at("a<")) && !in_style(t, at("<?php")));
        assert!(in_php(t, at("x")) && !in_php(t, at("<!--")));
        assert!(in_comment(t, at("c -")) && in_script(t, t.len()));
        assert_eq!(style_content_start(t, at("a<")), 7);
    }

    #[test]
    fn valor_do_style() {
        let s = |t: &str| style_attribute_start(t, t.len());
        assert_eq!(s("<p style=\"m"), Some(10));
        assert_eq!(s("<p class=\"a\" style='m"), Some(20));
        assert_eq!(s("<p title=\"style="), None);
        assert_eq!(s("<p style=\"a\" "), None);
        assert_eq!(s("<p style=\"a\">m"), None);
        assert_eq!(s("<p class=\"<?= $a[\"x\"] ?>\" style=\"m"), Some("<p class=\"<?= $a[\"x\"] ?>\" style=\"".len()));
        assert_eq!(s("ação"), None);
    }
}
