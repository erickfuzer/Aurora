//! Os ícones da interface e os de arquivo, do Material Icon Theme. Desenhados uma vez por tamanho e guardados.

use super::theme;
use eframe::egui::{self, Color32, ColorImage, Painter, Pos2, Rect, TextureHandle, TextureOptions, Vec2};
use resvg::{tiny_skia, usvg};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::LazyLock;

pub const LOGO: &[u8] = include_bytes!("../../assets/icons/aurora-256.png");

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Icon {
    ChevronDown, ChevronRight, ChevronUp, Search, Sliders, Minimize, Maximize, Restore, Close, Git, NewFile, NewFolder, Check,
    Discard, Split, Plus, Play, Stop, StepOver, StepInto, StepOut, Terminal, Focus, Contrast, Download, Globe, Pause,
}

impl Icon {
    /// O tamanho do quadro, a grossura do traço (0 para preenchido) e o desenho.
    fn drawing(self) -> (f32, f32, &'static str) {
        match self {
            Self::ChevronDown => (12.0, 1.3, "M2.5 4.2L6 7.7L9.5 4.2"),
            Self::ChevronUp => (12.0, 1.3, "M2.5 7.8L6 4.3L9.5 7.8"),
            Self::ChevronRight => (12.0, 1.3, "M4.2 2.5L7.7 6L4.2 9.5"),
            Self::Search => (16.0, 1.5, "M12 7A5 5 0 1 1 2 7A5 5 0 1 1 12 7M11 11L14.5 14.5"),
            Self::Sliders => (15.0, 1.2, "M1 4H14M1 11H14M5 1.5V6.5M10 8.5V13.5"),
            Self::Minimize => (12.0, 1.1, "M1 6H11"),
            Self::Maximize => (12.0, 1.1, "M3 1.5H9A1.5 1.5 0 0 1 10.5 3V9A1.5 1.5 0 0 1 9 10.5H3A1.5 1.5 0 0 1 1.5 9V3A1.5 1.5 0 0 1 3 1.5Z"),
            Self::Restore => (12.0, 1.1, "M2.5 3.5H7.5A1 1 0 0 1 8.5 4.5V9.5A1 1 0 0 1 7.500 10.5H2.5A1 1 0 0 1 1.5 9.5V4.5A1 1 0 0 1 2.5 3.5ZM4 1.5H9A1.5 1.5 0 0 1 10.5 3V8"),
            Self::Close => (12.0, 1.1, "M2 2L10 10M10 2L2 10"),
            Self::Git => (16.0, 1.4, "M5.8 3.5A1.8 1.8 0 1 1 2.2 3.5A1.8 1.8 0 1 1 5.8 3.5M5.8 12.5A1.8 1.8 0 1 1 2.2 12.5A1.8 1.8 0 1 1 5.8 12.5M13.8 5A1.8 1.8 0 1 1 10.2 5A1.8 1.8 0 1 1 13.8 5M4 5.3V10.7M12 6.8C12 9.8 4 8.3 4 10.8"),
            Self::NewFile => (14.0, 1.2, "M2.75 1.5H8.25L11.25 4.5V12.5H2.75ZM8.25 1.5V4.5H11.25M5.25 8.5H8.75M7 6.75V10.25"),
            Self::NewFolder => (14.0, 1.2, "M1.5 2.75H5.5L7 4.25H12.5V11.25H1.5ZM5.25 7.75H8.75M7 6V9.5"),
            Self::Check => (12.0, 1.6, "M2 6.5L5 9.5L10.5 3"),
            Self::Discard => (12.0, 1.2, "M1.5 4H7.5A3 3 0 0 1 7.5 10H3.5M4 1.5L1.5 4L4 6.5"),
            Self::Split => (16.0, 1.2, "M1.5 2.5H14.5V13.5H1.5ZM8 2.5V13.5"),
            Self::Plus => (12.0, 1.3, "M6 2V10M2 6H10"),
            Self::Play => (12.0, 0.0, "M2.5 1L10.5 6L2.5 11Z"),
            Self::Stop => (12.0, 0.0, "M1.500 1.5H10.5V10.5H1.5Z"),
            Self::StepOver => (12.0, 1.4, "M6 1.5V10.5M2.5 7L6 10.5L9.5 7"),
            Self::StepInto => (12.0, 1.4, "M6 1V7.500M3 4.5L6 7.5L9 4.5M1.5 10.7H10.5"),
            Self::StepOut => (12.0, 1.4, "M6 11V4.5M3 7.5L6 4.5L9 7.5M1.5 1.3H10.5"),
            Self::Terminal => (16.0, 1.5, "M2.5 4L6.5 8L2.5 12M8.5 12.5H13.5"),
            Self::Focus => (16.0, 1.5, "M2 5.5V2H5.5M10.5 2H14V5.5M14 10.5V14H10.5M5.5 14H2V10.5"),
            Self::Contrast => (16.0, 1.5, "M8 2A6 6 0 0 1 8 14A6 6 0 0 1 8 2Z"),
            Self::Download => (16.0, 1.4, "M8 1.5V10M4.5 6.5L8 10L11.5 6.5M1.5 11V14H14.5V11"),
            Self::Globe => (16.0, 1.3, "M8 2A6 6 0 0 1 8 14A6 6 0 0 1 8 2ZM2 8H14M8 2C4.800 5 4.800 11 8 14C11.2 11 11.2 5 8 2"),
            Self::Pause => (12.0, 0.0, "M2.5 1.5H5V10.5H2.5ZM7 1.5H9.5V10.5H7Z"),
        }
    }

    fn svg(self) -> String {
        let (size, stroke, path) = self.drawing();
        let style = if stroke > 0.0 {
            format!("fill='none' stroke='#fff' stroke-width='{stroke}' stroke-linecap='round' stroke-linejoin='round'")
        } else {
            "fill='#fff'".into()
        };
        let half = if self == Self::Contrast { "<path fill='#fff' d='M8 2A6 6 0 0 1 8 14Z'/>" } else { "" };
        format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 {size} {size}'><path {style} d='{path}'/>{half}</svg>")
    }
}

thread_local! {
    static CACHE: RefCell<HashMap<(String, u32), TextureHandle>> = RefCell::default();
}

/// Um desenho SVG pronto para a tela. Nunca busca nada fora do texto dele.
pub fn render_svg(svg: &str, width: u32, height: u32) -> Option<ColorImage> {
    let tree = parse_svg(svg)?;
    let mut pixels = tiny_skia::Pixmap::new(width, height)?;
    let size = tree.size();
    let scale = (width as f32 / size.width()).min(height as f32 / size.height());
    let (x, y) = ((width as f32 - size.width() * scale) / 2.0, (height as f32 - size.height() * scale) / 2.0);
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale).post_translate(x, y), &mut pixels.as_mut());
    Some(ColorImage::from_rgba_premultiplied([width as usize, height as usize], pixels.data()))
}

pub fn svg_size(svg: &str) -> Option<Vec2> {
    let size = parse_svg(svg)?.size();
    Some(Vec2::new(size.width(), size.height()))
}

fn parse_svg(svg: &str) -> Option<usvg::Tree> {
    static FONTS: LazyLock<usvg::FontdbResolver> = LazyLock::new(usvg::FontdbResolver::system);
    let resolvers = usvg::Resolvers {
        // Uma imagem de outro arquivo ou endereço nunca é buscada: só a que vem dentro do próprio SVG.
        image_href: usvg::ImageHrefResolver { resolve_string: Box::new(|_, _, _| None), ..Default::default() },
        font: &*FONTS,
    };
    usvg::Tree::from_str(svg, &usvg::Options::default(), &resolvers).ok()
}

fn paint(painter: &Painter, key: &str, svg: impl FnOnce() -> String, center: Pos2, size: f32, tint: Color32) {
    let pixels = (size * painter.pixels_per_point()).round().max(1.0) as u32;
    let texture = CACHE.with_borrow_mut(|cache| {
        let entry = cache.entry((key.to_owned(), pixels));
        entry
            .or_insert_with(|| {
                let image = render_svg(&svg(), pixels, pixels).unwrap_or_else(|| ColorImage::filled([1, 1], Color32::TRANSPARENT));
                painter.ctx().load_texture(key, image, TextureOptions::LINEAR)
            })
            .id()
    });
    let side = pixels as f32 / painter.pixels_per_point();
    // No ponto exato da tela, para o traço fino não borrar.
    let round = |v: f32| (v * painter.pixels_per_point()).round() / painter.pixels_per_point();
    let corner = center - Vec2::splat(side / 2.0);
    let rect = Rect::from_min_size(Pos2::new(round(corner.x), round(corner.y)), Vec2::splat(side));
    painter.image(texture, rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), tint);
}

pub fn icon(painter: &Painter, icon: Icon, center: Pos2, size: f32, color: Color32) {
    paint(painter, &format!("{icon:?}"), || icon.svg(), center, size, color);
}

pub fn logo(painter: &Painter, center: Pos2, size: f32) {
    let texture = CACHE.with_borrow_mut(|cache| {
        let load = || {
            let image = image::load_from_memory(LOGO).expect("o ícone faz parte do programa").into_rgba8();
            let size = [image.width() as usize, image.height() as usize];
            let options = TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..TextureOptions::LINEAR };
            painter.ctx().load_texture("logo", ColorImage::from_rgba_unmultiplied(size, &image), options)
        };
        cache.entry(("logo".into(), 0)).or_insert_with(load).id()
    });
    painter.image(texture, Rect::from_center_size(center, Vec2::splat(size)), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
}

static DATA: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../assets/file-icons/icons.json")).expect("a tabela de ícones faz parte do programa"));

#[rustfmt::skip]
const BY_NAME: [(&str, &str); 30] = [
    ("readme.md", "readme"), ("readme.txt", "readme"), ("readme", "readme"), ("license", "license"), ("license.md", "license"),
    ("license.txt", "license"), ("licence", "license"), ("copying", "license"), ("copying.txt", "license"), ("package.json", "nodejs"),
    ("package-lock.json", "nodejs"), (".nvmrc", "nodejs"), (".gitignore", "git"), (".gitattributes", "git"), (".gitmodules", "git"),
    (".gitkeep", "git"), (".gitconfig", "git"), (".htaccess", "xml"), (".editorconfig", "settings"), ("dockerfile", "docker"),
    ("docker-compose.yml", "docker"), ("docker-compose.yaml", "docker"), ("compose.yml", "docker"), ("compose.yaml", "docker"),
    ("artisan", "laravel"), ("phpunit.xml", "phpunit"), ("phpunit.xml.dist", "phpunit"), ("todo.md", "todo"), ("makefile", "settings"),
    ("pkgbuild", "console"),
];

#[rustfmt::skip]
const BY_EXTENSION: [(&str, &str); 51] = [
    ("html", "html htm xhtml"), ("php", "php phtml php4 php5 ctp"), ("laravel", "blade.php"), ("css", "css"), ("sass", "scss sass"),
    ("less", "less"), ("javascript", "js mjs cjs"), ("typescript", "ts mts cts"), ("react", "jsx"), ("react_ts", "tsx"), ("vue", "vue"),
    ("svelte", "svelte"), ("json", "json jsonc json5 webmanifest map"), ("markdown", "md markdown"), ("document", "txt"),
    ("image", "png jpg jpeg jfif gif webp bmp ico avif tif tiff"), ("svg", "svg"), ("xml", "xml xsd xsl xslt plist axaml resx"),
    ("xaml", "xaml"), ("yaml", "yml yaml"), ("toml", "toml"), ("settings", "ini conf config cfg properties desktop service"), ("tune", "env"),
    ("git", "patch diff"), ("console", "sh bash zsh fish bat cmd"), ("powershell", "ps1 psm1 psd1"), ("database", "sql sqlite sqlite3 db"),
    ("csharp", "cs csx"), ("visualstudio", "csproj sln slnx vbproj vcxproj"), ("c", "c"), ("h", "h"), ("cpp", "cpp cc cxx c++"),
    ("hpp", "hpp hh hxx"), ("python", "py pyw"), ("java", "java jsp"), ("go", "go"), ("rust", "rs"), ("ruby", "rb erb"), ("log", "log"),
    ("lock", "lock"), ("zip", "zip rar 7z tar gz tgz bz2 xz zst"), ("pdf", "pdf"), ("table", "csv tsv xlsx xls ods"), ("word", "doc docx rtf odt"),
    ("font", "ttf otf woff woff2 eot"), ("audio", "mp3 wav flac m4a aac opus mid"), ("video", "mp4 webm mkv mov avi ogg ogv wmv"),
    ("exe", "exe msi appimage"), ("certificate", "crt cer cert"), ("key", "pem key pub"), ("twig", "twig"),
];

/// A extensão mais longa vence: index.blade.php é Laravel, e .env, sem nome antes do ponto, ainda é "env".
fn file_key(name: &str) -> Option<&'static str> {
    let name = name.to_lowercase();
    if let Some((_, icon)) = BY_NAME.iter().find(|(n, _)| *n == name) {
        return Some(icon);
    }
    if name.starts_with(".env.") {
        return Some("tune");
    }
    name.match_indices('.').find_map(|(dot, _)| {
        let extension = &name[dot + 1..];
        BY_EXTENSION.iter().find(|(_, list)| list.split(' ').any(|e| e == extension)).map(|(icon, _)| *icon)
    })
}

fn layers(list: &Value) -> String {
    let layer = |layer: &Value| {
        let numbers = layer.get(2).and_then(Value::as_array).map(|m| m.iter().map(Value::to_string).collect::<Vec<_>>().join(" "));
        let transform = numbers.map_or(String::new(), |m| format!(" transform='matrix({m})'"));
        format!("<path fill='{}' d='{}'{transform}/>", layer[0].as_str().unwrap_or("#888"), layer[1].as_str().unwrap_or(""))
    };
    list.as_array().into_iter().flatten().map(layer).collect()
}

pub fn file(painter: &Painter, name: &str, center: Pos2, size: f32) {
    let p = theme::current();
    let Some(mut key) = file_key(name) else {
        // A folha com a ponta dobrada, na cor do tema.
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'><path fill='none' stroke='#fff' stroke-width='1.1' stroke-linejoin='round' d='M4.5 2.5H9.5L12.5 5.5V13.5H4.5ZM9.5 2.5V5.5H12.5'/></svg>";
        return paint(painter, "file", || svg.into(), center, size, p.muted);
    };
    // O TOML claro sumiria no tema claro: o Material tem uma versão escura dele para isso.
    if key == "toml" && !p.dark {
        key = "toml_light";
    }
    let svg = || {
        let data = &DATA["icons"][key];
        let edge: Vec<String> = data["box"].as_array().into_iter().flatten().map(Value::to_string).collect();
        format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='{}'>{}</svg>", edge.join(" "), layers(&data["layers"]))
    };
    paint(painter, &format!("file-{key}"), svg, center, size, Color32::WHITE);
}

fn folder_key(name: &str) -> Option<&'static str> {
    let names = &DATA["folderNames"];
    let name = name.to_lowercase();
    let find = |name: &str| names.get(name).and_then(Value::as_str);
    find(&name)
        .or_else(|| find(name.strip_prefix("__")?.strip_suffix("__")?))
        .or_else(|| find(name.strip_prefix(['.', '_', '-'])?))
}

pub fn folder(painter: &Painter, name: &str, open: bool, center: Pos2, size: f32) {
    let key = folder_key(name).unwrap_or("folder");
    let svg = || {
        let base = &DATA["folder"];
        let folder = DATA["folders"].get(key).unwrap_or(base);
        let shape = base[if open { "open" } else { "closed" }].as_str().unwrap_or("");
        let color = folder["color"].as_str().unwrap_or("#90a4ae");
        format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'><path fill='{color}' d='{shape}'/>{}</svg>", layers(&folder["motive"]))
    };
    paint(painter, &format!("{key}-{open}"), svg, center, size, Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todo_desenho_existe_e_aparece() {
        let visible = |svg: &str| render_svg(svg, 32, 32).unwrap().pixels().iter().any(|p| p.a() > 0);
        for (_, key) in BY_NAME {
            assert!(DATA["icons"].get(key).is_some(), "{key}");
        }
        for (key, _) in BY_EXTENSION {
            assert!(DATA["icons"].get(key).is_some(), "{key}");
        }
        for icon in [Icon::Search, Icon::Play, Icon::Contrast, Icon::Git, Icon::Globe, Icon::Restore] {
            assert!(visible(&icon.svg()), "{icon:?}");
        }
        assert_eq!((file_key("index.blade.php"), file_key(".ENV"), file_key("README.md"), file_key("x.qqq")), (Some("laravel"), Some("tune"), Some("readme"), None));
        assert!(folder_key(".vscode").is_some() && folder_key("__tests__").is_some() && folder_key("qualquer").is_none());
        let outside = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 9 9'><image href='/etc/hostname' width='9' height='9'/></svg>";
        assert!(!visible(outside));
    }
}
