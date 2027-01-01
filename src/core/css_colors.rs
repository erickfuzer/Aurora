//! Acha as cores de um arquivo só onde elas são cores. Fora de um valor, #add é um seletor, e em HTML é um
//! link: por isso o texto é percorrido, em vez de procurar qualquer #abc.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use super::edit::extension;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Hex,
    Rgb,
    Hsl,
    Named,
}

impl Format {
    pub fn next(self) -> Self {
        match self {
            Format::Hex => Format::Rgb,
            Format::Rgb => Format::Hsl,
            _ => Format::Hex,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: f64,
}

fn byte(unit: f64) -> u8 {
    (unit.clamp(0.0, 1.0) * 255.0).round() as u8
}

impl Color {
    /// Tom de 0 a 360; saturação e brilho de 0 a 1.
    pub fn from_hsv(hue: f64, saturation: f64, value: f64, a: f64) -> Self {
        let chroma = value * saturation;
        let section = hue.rem_euclid(360.0) / 60.0;
        let x = chroma * (1.0 - (section % 2.0 - 1.0).abs());
        let (r, g, b) = match section as u8 {
            0 => (chroma, x, 0.0),
            1 => (x, chroma, 0.0),
            2 => (0.0, chroma, x),
            3 => (0.0, x, chroma),
            4 => (x, 0.0, chroma),
            _ => (chroma, 0.0, x),
        };
        let m = value - chroma;
        Self { r: byte(r + m), g: byte(g + m), b: byte(b + m), a: a.clamp(0.0, 1.0) }
    }

    fn from_hsl(hue: f64, saturation: f64, lightness: f64, a: f64) -> Self {
        let value = lightness + saturation * lightness.min(1.0 - lightness);
        Self::from_hsv(hue, if value == 0.0 { 0.0 } else { 2.0 * (1.0 - lightness / value) }, value, a)
    }

    /// Tom, maior canal e a diferença entre o maior e o menor.
    fn parts(self) -> (f64, f64, f64) {
        let (r, g, b) = (self.r as f64 / 255.0, self.g as f64 / 255.0, self.b as f64 / 255.0);
        let max = r.max(g).max(b);
        let delta = max - r.min(g).min(b);
        let hue = if delta == 0.0 {
            0.0
        } else if max == r {
            (g - b) / delta
        } else if max == g {
            (b - r) / delta + 2.0
        } else {
            (r - g) / delta + 4.0
        };
        ((hue * 60.0).rem_euclid(360.0), max, delta)
    }

    pub fn to_hsv(self) -> (f64, f64, f64) {
        let (hue, max, delta) = self.parts();
        (hue, if max == 0.0 { 0.0 } else { delta / max }, max)
    }

    /// Sempre com ponto: o CSS não entende a vírgula decimal do português.
    pub fn format(self, format: Format) -> String {
        let Self { r, g, b, a } = self;
        let alpha = (a * 100.0).round() / 100.0;
        let solid = a >= 1.0;
        match format {
            Format::Rgb if solid => format!("rgb({r}, {g}, {b})"),
            Format::Rgb => format!("rgba({r}, {g}, {b}, {alpha})"),
            Format::Hsl => {
                let (hue, max, delta) = self.parts();
                let lightness = max - delta / 2.0;
                let saturation = if delta == 0.0 { 0.0 } else { delta / (1.0 - (2.0 * lightness - 1.0).abs()) };
                let (h, s, l) = (hue.round() % 360.0, (saturation * 100.0).round(), (lightness * 100.0).round());
                if solid { format!("hsl({h}, {s}%, {l}%)") } else { format!("hsla({h}, {s}%, {l}%, {alpha})") }
            }
            _ if solid => format!("#{r:02x}{g:02x}{b:02x}"),
            _ => format!("#{r:02x}{g:02x}{b:02x}{:02x}", byte(a)),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub range: Range<usize>,
    pub color: Color,
    pub format: Format,
}

const MAX_TEXT: usize = 2_000_000;

pub fn find(text: &str, path: &Path) -> Vec<Match> {
    static STYLE_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<style\b[^>]*>(.*?)(?:</style|\z)").unwrap());
    static STYLE_ATTRIBUTE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)<[^<>]*?\sstyle\s*=\s*(?:"([^"]*)"|'([^']*)')"#).unwrap());
    let mut found = Vec::new();
    if text.len() > MAX_TEXT {
        return found;
    }
    match extension(path).as_str() {
        "css" => scan(text, 0..text.len(), false, false, &mut found),
        "scss" | "less" => scan(text, 0..text.len(), true, false, &mut found),
        "sass" => scan(text, 0..text.len(), true, true, &mut found),
        "html" | "htm" | "php" | "phtml" | "vue" | "svelte" => {
            for tag in STYLE_TAG.captures_iter(text) {
                scan(text, tag.get(1).unwrap().range(), false, false, &mut found);
            }
            for tag in STYLE_ATTRIBUTE.captures_iter(text) {
                scan(text, tag.get(1).or(tag.get(2)).unwrap().range(), false, false, &mut found);
            }
            found.sort_by_key(|m| m.range.start);
        }
        _ => {}
    }
    found
}

fn scan(text: &str, region: Range<usize>, line_comments: bool, newline_ends: bool, found: &mut Vec<Match>) {
    let bytes = &text.as_bytes()[..region.end];
    let after = |from: usize, needle: &str| -> usize {
        let from = from.min(region.end);
        text.get(from..region.end).and_then(|t| t.find(needle)).map_or(region.end, |i| from + i + needle.len())
    };
    let mut pending: Vec<Match> = Vec::new();
    let mut in_value = false;
    let mut property = "";
    let mut statement = region.start;
    let mut i = region.start;
    while i < region.end {
        let rest = &bytes[i..];
        let c = bytes[i];
        if rest.starts_with(b"/*") {
            i = after(i + 2, "*/");
        } else if line_comments && rest.starts_with(b"//") {
            i = after(i, "\n").saturating_sub(1).max(i + 1);
        } else if c == b'"' || c == b'\'' {
            i += 1;
            while i < region.end && bytes[i] != c {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            i += 1;
        } else if rest.starts_with(b"<?") {
            // Um trecho de PHP dentro do estilo não é CSS.
            i = after(i + 2, "?>");
        } else if rest.starts_with(b"#{") {
            // Interpolação do SCSS.
            i = after(i, "}");
        } else if c == b'{' {
            // O que veio antes era um seletor, mesmo com ":", como em a:hover #fff.
            pending.clear();
            in_value = false;
            i += 1;
            statement = i;
        } else if c == b'}' || c == b';' || (c == b'\n' && newline_ends) {
            found.append(&mut pending);
            in_value = false;
            i += 1;
            statement = i;
        } else if c == b':' && !in_value {
            in_value = true;
            property = text[statement..i].trim();
            i += 1;
        } else if in_value && c == b'#' {
            let digits = bytes[i + 1..].iter().take_while(|b| b.is_ascii_hexdigit()).count();
            let end = i + 1 + digits;
            let tail = bytes.get(end).is_some_and(|b| is_word(*b));
            if !tail && let Some(color) = parse_hex(&text[i + 1..end]) {
                pending.push(Match { range: i..end, color, format: Format::Hex });
            }
            i = end;
        } else if in_value && c.is_ascii_alphabetic() && (i == region.start || !is_name_part(bytes[i - 1])) {
            i = read_name(text, i, region.end, property, &mut pending);
        } else {
            i += 1;
        }
    }
    found.append(&mut pending);
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}
fn is_name_part(b: u8) -> bool {
    is_word(b) || b"$@.#%".contains(&b) || b >= 0x80
}

fn parse_hex(hex: &str) -> Option<Color> {
    let full: String = match hex.len() {
        3 | 4 => hex.chars().flat_map(|c| [c, c]).collect(),
        6 | 8 => hex.to_owned(),
        _ => return None,
    };
    let part = |i: usize| u8::from_str_radix(&full[i..i + 2], 16).ok();
    let a = if full.len() == 8 { (part(6)? as f64 / 255.0 * 100.0).round() / 100.0 } else { 1.0 };
    Some(Color { r: part(0)?, g: part(2)?, b: part(4)?, a })
}

fn read_name(text: &str, start: usize, end: usize, property: &str, pending: &mut Vec<Match>) -> usize {
    let stop = start + text.as_bytes()[start..end].iter().take_while(|b| is_word(**b)).count();
    let name = text[start..stop].to_lowercase();
    if text[stop..end].starts_with('(') {
        let close = text[stop..end].find(')').map(|i| stop + i);
        return match (name.as_str(), close) {
            ("url", close) => close.unwrap_or(end),
            ("rgb" | "rgba" | "hsl" | "hsla", Some(close)) => match read_function(&name, &text[stop + 1..close]) {
                Some((color, format)) => {
                    pending.push(Match { range: start..close + 1, color, format });
                    close + 1
                }
                None => stop,
            },
            _ => stop,
        };
    }
    // Nessas propriedades, uma palavra como "red" é um nome qualquer, e não uma cor.
    let property = property.to_lowercase();
    let is_text = ["font", "animation", "grid", "transition", "counter"].iter().any(|p| property.starts_with(p))
        || matches!(property.as_str(), "content" | "will-change");
    if !is_text && let Some(color) = NAMED.get(name.as_str()) {
        pending.push(Match { range: start..stop, color: *color, format: Format::Named });
    }
    stop
}

fn read_function(name: &str, arguments: &str) -> Option<(Color, Format)> {
    let parts: Vec<&str> = arguments.split(|c: char| c.is_whitespace() || c == ',' || c == '/').filter(|p| !p.is_empty()).collect();
    // Um número comum, ou uma porcentagem, sobre o máximo que vale 1.
    let unit = |text: &str, max: f64| -> Option<f64> {
        let (number, max) = text.strip_suffix('%').map_or((text, max), |n| (n, 100.0));
        let value: f64 = number.parse().ok().filter(|v: &f64| v.is_finite())?;
        Some((value / max).clamp(0.0, 1.0))
    };
    let [x, y, z, ref rest @ ..] = parts[..] else { return None };
    let alpha = match rest {
        [] => 1.0,
        [a] => unit(a, 1.0)?,
        _ => return None,
    };
    if name.starts_with("rgb") {
        let color = Color { r: byte(unit(x, 255.0)?), g: byte(unit(y, 255.0)?), b: byte(unit(z, 255.0)?), a: alpha };
        return Some((color, Format::Rgb));
    }
    let hue: f64 = x.trim_end_matches("deg").parse().ok().filter(|h: &f64| h.is_finite())?;
    Some((Color::from_hsl(hue, unit(y, 100.0)?, unit(z, 100.0)?, alpha), Format::Hsl))
}

static NAMED: LazyLock<HashMap<&str, Color>> = LazyLock::new(|| {
    let words: Vec<&str> = include_str!("named_colors.txt").split_whitespace().collect();
    let mut names: HashMap<&str, Color> = words.chunks_exact(2).filter_map(|p| Some((p[0], parse_hex(p[1])?))).collect();
    names.insert("transparent", Color { r: 0, g: 0, b: 0, a: 0.0 });
    names
});

#[cfg(test)]
mod tests {
    use super::*;

    fn css(text: &str) -> Vec<Match> {
        find(text, Path::new("a.css"))
    }

    #[test]
    fn so_acha_cor_onde_e_cor() {
        for text in [
            "#add { margin: 0; }", "a:hover #fff { margin: 0; }", "@media (min-width: 100px) { }", ".red { margin: 0; }",
            "/* color: #fff; */", "a { background: url(#fff); }", "a { background: url(red.png); }", "a { content: 'color: #fff; red'; }",
            "a { color: var(--red); }", "a { color: $red; }", "a { color: red-500; }", "a { color: #ab; }", "a { color: #abcde; }",
            "a { color: #abcxyz; }", "a { color: rgb(var(--r), 0); }", "a { color: rgb(var(--r), var(--g), var(--b)); }",
            "a { font-family: Red, Tan; }", "a { animation-name: tomato; }", "a { color: #{$cor}; }", "a { content: 'sem fim",
        ] {
            assert!(css(text).is_empty(), "{text}: {:?}", css(text));
        }
        assert_eq!(css("a { border: 1px solid red; color: #fff }").len(), 2);
        assert_eq!(css("a { --ção: #fff; }")[0].range, 13..17);
    }

    #[test]
    fn le_cada_formato() {
        for (text, r, g, b, a) in [
            ("#f00", 255, 0, 0, 1.0), ("#F00", 255, 0, 0, 1.0), ("#0f08", 0, 255, 0, 0.53), ("#336699", 51, 102, 153, 1.0),
            ("#33669980", 51, 102, 153, 0.5), ("rgb(1, 2, 3)", 1, 2, 3, 1.0), ("rgb(1 2 3 / 50%)", 1, 2, 3, 0.5),
            ("rgba(1, 2, 3, .25)", 1, 2, 3, 0.25), ("rgb(100%, 0%, 0%)", 255, 0, 0, 1.0), ("rgb(300, -5, 0)", 255, 0, 0, 1.0),
            ("hsl(120, 100%, 50%)", 0, 255, 0, 1.0), ("hsla(240deg 100% 50% / 0.5)", 0, 0, 255, 0.5),
            ("rebeccapurple", 102, 51, 153, 1.0), ("RED", 255, 0, 0, 1.0), ("transparent", 0, 0, 0, 0.0),
        ] {
            let found = css(&format!("a {{ color: {text}; }}"));
            assert_eq!((found.len(), found[0].range.len()), (1, text.len()), "{text}");
            assert_eq!(found[0].color, Color { r, g, b, a }, "{text}");
        }
    }

    #[test]
    fn escreve_cada_formato() {
        let c = |a| Color { r: 51, g: 102, b: 153, a };
        assert_eq!(c(1.0).format(Format::Hex), "#336699");
        assert_eq!(c(0.5).format(Format::Hex), "#33669980");
        assert_eq!(c(1.0).format(Format::Rgb), "rgb(51, 102, 153)");
        assert_eq!(c(0.5).format(Format::Rgb), "rgba(51, 102, 153, 0.5)");
        assert_eq!(c(1.0).format(Format::Hsl), "hsl(210, 50%, 40%)");
        assert_eq!(c(0.25).format(Format::Hsl), "hsla(210, 50%, 40%, 0.25)");
        let (h, s, v) = c(1.0).to_hsv();
        assert_eq!(Color::from_hsv(h, s, v, 1.0), c(1.0));
    }

    #[test]
    fn html_so_dentro_do_estilo() {
        let text = "<a href=\"#fff\" style=\"color: red\">#abc</a><style>p{color:#123}</style>";
        let found = find(text, Path::new("a.php"));
        assert_eq!(found.iter().map(|m| &text[m.range.clone()]).collect::<Vec<_>>(), ["red", "#123"]);
        assert_eq!(find("a\n  color: red\n  // blue\n", Path::new("a.sass")).len(), 1);
    }
}
