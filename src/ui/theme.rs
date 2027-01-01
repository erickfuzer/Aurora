//! Os temas claro e grafite, as cores do terminal e as fontes.

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Shadow, Stroke, Visuals, style::ScrollStyle};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub struct Palette {
    pub dark: bool,
    pub ground: Color32,
    pub sheet: Color32,
    pub pop: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub faint: Color32,
    pub tint: Color32,
    pub keyword: Color32,
    pub kind: Color32,
    pub function: Color32,
    pub string: Color32,
    pub number: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub selection: Color32,
    pub veil: Color32,
    pub capsule: Color32,
    /// O tom que a cápsula translúcida tem de verdade sobre a folha.
    pub capsule_solid: Color32,
    pub capsule_ink: Color32,
    pub capsule_muted: Color32,
    pub capsule_mark: Color32,
    pub run: Color32,
    pub run_ink: Color32,
    pub error: Color32,
    pub added: Color32,
    pub removed: Color32,
    pub terminal_error: Color32,
    pub terminal_warning: Color32,
    pub terminal_selection: Color32,
    pub checker: [Color32; 2],
    pub find: Color32,
    pub find_border: Color32,
    pub shadow: Shadow,
    pub ansi: [Color32; 16],
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// ARGB, como na Sirius. Guardado já multiplicado pela transparência, como o egui espera.
const fn argb(hex: u32) -> Color32 {
    let a = hex >> 24;
    const fn part(value: u32, a: u32) -> u8 {
        (((value & 0xFF) * a + 127) / 255) as u8
    }
    Color32::from_rgba_premultiplied(part(hex >> 16, a), part(hex >> 8, a), part(hex, a), a as u8)
}

const fn colors(list: [u32; 16]) -> [Color32; 16] {
    let mut out = [Color32::BLACK; 16];
    let mut i = 0;
    while i < 16 {
        out[i] = rgb(list[i]);
        i += 1;
    }
    out
}

static CLARO: Palette = Palette {
    dark: false,
    ground: rgb(0xE8E9EC),
    sheet: rgb(0xFFFFFF),
    pop: rgb(0xFFFFFF),
    ink: rgb(0x16171A),
    muted: rgb(0x5C5F67),
    faint: rgb(0x6F727A),
    tint: argb(0x1216171A),
    keyword: rgb(0x8B2FC9),
    kind: rgb(0x0B7A75),
    function: rgb(0x1F5FAF),
    string: rgb(0x2F7A3B),
    number: rgb(0xB45309),
    accent: rgb(0x3F5F8F),
    on_accent: rgb(0xFFFFFF),
    selection: argb(0x333F5F8F),
    veil: argb(0x4716171A),
    capsule: rgb(0x16171A),
    capsule_solid: rgb(0x16171A),
    capsule_ink: rgb(0xF5F5F3),
    capsule_muted: rgb(0xB4B7BD),
    capsule_mark: argb(0x24FFFFFF),
    run: rgb(0xC9D6EA),
    run_ink: rgb(0x16171A),
    error: rgb(0xC62828),
    added: argb(0x262F7A3B),
    removed: argb(0x26C62828),
    terminal_error: rgb(0xFF6B6B),
    terminal_warning: rgb(0xF5C65B),
    terminal_selection: argb(0x599DB8E0),
    checker: [rgb(0xFFFFFF), rgb(0xDFE1E5)],
    find: argb(0x1A3F5F8F),
    find_border: argb(0x993F5F8F),
    shadow: Shadow { offset: [0, 14], blur: 40, spread: 0, color: argb(0x38141620) },
    ansi: colors([
        0x5C5F67, 0xFF6B6B, 0x7EDC8A, 0xF5C65B, 0x7FB2FF, 0xD79BFF, 0x62D6D0, 0xD8DADF, 0x8E9198, 0xFF8A8A, 0x9BE8A5, 0xFAD77F, 0xA3C8FF,
        0xE4B8FF, 0x8BE5E0, 0xFFFFFF,
    ]),
};

static GRAFITE: Palette = Palette {
    dark: true,
    ground: rgb(0x0D0F13),
    sheet: rgb(0x16181D),
    pop: rgb(0x21242B),
    ink: rgb(0xECEEF2),
    muted: rgb(0xA3A8B3),
    faint: rgb(0x8A8F9A),
    tint: argb(0x14FFFFFF),
    keyword: rgb(0xC792EA),
    kind: rgb(0x5FD1C4),
    function: rgb(0x82AAFF),
    string: rgb(0x9FD5A0),
    number: rgb(0xF5A97F),
    accent: rgb(0x9DB8E0),
    on_accent: rgb(0x0D0F13),
    selection: argb(0x409DB8E0),
    veil: argb(0x80000000),
    capsule: argb(0xE0C8CCD4),
    capsule_solid: rgb(0xB2B6BE),
    capsule_ink: rgb(0x16181D),
    capsule_muted: rgb(0x3F4249),
    capsule_mark: argb(0x1A16181D),
    run: rgb(0x3D5A85),
    run_ink: rgb(0xFFFFFF),
    error: rgb(0xFF6B6B),
    added: argb(0x3A9FD5A0),
    removed: argb(0x3AFF6B6B),
    terminal_error: rgb(0x8F1414),
    terminal_warning: rgb(0x5F4300),
    terminal_selection: argb(0x403D5A85),
    checker: [rgb(0x3A3D44), rgb(0x2C2F35)],
    find: argb(0x1F9DB8E0),
    find_border: argb(0x999DB8E0),
    shadow: Shadow { offset: [0, 14], blur: 44, spread: 0, color: argb(0x8C000000) },
    // Escuras o bastante para o tom da cápsula.
    ansi: colors([
        0x16171A, 0x8F1414, 0x0B4F22, 0x5F4300, 0x134586, 0x68189E, 0x064A47, 0x3A3D44, 0x2B2E34, 0x8A1212, 0x0B4F22, 0x513900, 0x103B73,
        0x5A1589, 0x064643, 0x45484F,
    ]),
};

static DARK: AtomicBool = AtomicBool::new(true);

pub fn current() -> &'static Palette {
    if DARK.load(Ordering::Relaxed) { &GRAFITE } else { &CLARO }
}

pub const SEMIBOLD: &str = "semibold";
pub const MEDIUM: &str = "medium";
pub const MONO_MEDIUM: &str = "mono-medium";
pub const MONO_SEMIBOLD: &str = "mono-semibold";
pub const COMMENT: &str = "comment";

pub fn font(family: &'static str, size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(family.into()))
}
pub fn ui(size: f32) -> FontId {
    FontId::proportional(size)
}
pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    macro_rules! add {
        ($family:expr, $file:literal) => {
            let data = FontData::from_static(include_bytes!(concat!("../../assets/fonts/", $file)));
            fonts.font_data.insert($file.into(), Arc::new(data));
            let list = std::iter::once($file.to_owned()).chain(fallback.iter().cloned()).collect();
            fonts.families.insert($family, list);
        };
    }
    add!(FontFamily::Proportional, "Geist-Regular.ttf");
    add!(FontFamily::Name(MEDIUM.into()), "Geist-Medium.ttf");
    add!(FontFamily::Name(SEMIBOLD.into()), "Geist-SemiBold.ttf");
    add!(FontFamily::Monospace, "GeistMono-Regular.ttf");
    add!(FontFamily::Name(MONO_MEDIUM.into()), "GeistMono-Medium.ttf");
    add!(FontFamily::Name(MONO_SEMIBOLD.into()), "GeistMono-SemiBold.ttf");
    add!(FontFamily::Name(COMMENT.into()), "IBMPlexMono-Italic.ttf");
    // O que as fontes da Aurora não têm, como setas de prompt e ideogramas, vem do sistema.
    for (name, path) in system_fallbacks() {
        if let Ok(bytes) = std::fs::read(&path) {
            fonts.font_data.insert(name.into(), Arc::new(FontData::from_owned(bytes)));
            fonts.families.values_mut().for_each(|list| list.push(name.into()));
        }
    }
    ctx.set_fonts(fonts);
}

/// As fontes do sistema que cobrem símbolos de terminal, geometria e chinês, japonês e coreano.
fn system_fallbacks() -> Vec<(&'static str, String)> {
    let find = |query: &str| {
        let mut command = crate::core::process::command("fc-match");
        command.args(["-f", "%{file}", query]);
        let output = crate::core::process::run(command, None, std::time::Duration::from_secs(2)).ok()?;
        String::from_utf8(output.stdout).ok().filter(|p| p.ends_with(".ttf") || p.ends_with(".otf") || p.ends_with(".ttc"))
    };
    let queries = [("simbolos", ":charset=e0b0"), ("geometria", "monospace:charset=23fa 2733 25cf"), ("ideogramas", "monospace:charset=6f22")];
    let mut seen = Vec::new();
    for (name, query) in queries {
        if let Some(path) = find(query).filter(|p| !seen.iter().any(|(_, s)| s == p)) {
            seen.push((name, path));
        }
    }
    seen
}

pub fn apply(ctx: &egui::Context, name: &str) {
    DARK.store(name != "claro", Ordering::Relaxed);
    let p = current();
    let mut visuals = if p.dark { Visuals::dark() } else { Visuals::light() };
    visuals.override_text_color = Some(p.ink);
    visuals.panel_fill = p.ground;
    visuals.window_fill = p.pop;
    visuals.window_stroke = Stroke::new(1.0, p.tint);
    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.menu_corner_radius = CornerRadius::same(10);
    visuals.window_shadow = p.shadow;
    visuals.popup_shadow = p.shadow;
    visuals.extreme_bg_color = Color32::TRANSPARENT;
    visuals.text_edit_bg_color = Some(Color32::TRANSPARENT);
    visuals.selection.bg_fill = p.selection;
    visuals.selection.stroke = Stroke::new(1.0, p.ink);
    visuals.hyperlink_color = p.accent;
    visuals.error_fg_color = p.error;
    visuals.text_cursor.stroke = Stroke::new(1.5, p.ink);
    for (widget, fill) in [
        (&mut visuals.widgets.noninteractive, Color32::TRANSPARENT),
        (&mut visuals.widgets.inactive, Color32::TRANSPARENT),
        (&mut visuals.widgets.hovered, p.tint),
        (&mut visuals.widgets.active, p.tint),
        (&mut visuals.widgets.open, p.tint),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::NONE;
        widget.fg_stroke = Stroke::new(1.0, p.ink);
        widget.corner_radius = CornerRadius::same(7);
        widget.expansion = 0.0;
    }
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.tint);
    visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
    ctx.all_styles_mut(|style| {
        style.visuals = visuals.clone();
        style.spacing.item_spacing = egui::vec2(6.0, 4.0);
        style.spacing.button_padding = egui::vec2(8.0, 4.0);
        style.spacing.menu_margin = egui::Margin::same(6);
        style.spacing.interact_size.y = 26.0;
        style.spacing.scroll = ScrollStyle {
            bar_width: 8.0,
            floating_width: 3.0,
            dormant_handle_opacity: 0.35,
            ..ScrollStyle::floating()
        };
        style.interaction.selectable_labels = false;
        style.interaction.tooltip_delay = 0.45;
        for (_, font) in &mut style.text_styles {
            font.size = 13.0;
        }
    });
}

/// As 256 cores do terminal depois das 16 primeiras.
pub fn indexed(index: u8) -> Color32 {
    match index {
        0..16 => current().ansi[index as usize],
        16..232 => {
            let level = |step: u8| if step == 0 { 0 } else { 55 + step * 40 };
            let i = index - 16;
            Color32::from_rgb(level(i / 36), level(i / 6 % 6), level(i % 6))
        }
        _ => Color32::from_gray(8 + (index - 232) * 10),
    }
}

fn luminance(color: Color32) -> f32 {
    let part = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * part(color.r()) + 0.7152 * part(color.g()) + 0.0722 * part(color.b())
}

pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Um programa escolhe as cores para um fundo escuro, e a cápsula pode ser clara: a cor anda até dar para ler.
pub fn readable(color: Color32, background: Color32) -> Color32 {
    let target = if luminance(background) > 0.18 { Color32::BLACK } else { Color32::WHITE };
    (0..=10).map(|i| color.lerp_to_gamma(target, i as f32 / 10.0)).find(|c| contrast(*c, background) >= 4.0).unwrap_or(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tudo_da_para_ler() {
        for p in [&CLARO, &GRAFITE] {
            for (name, color) in [("ink", p.ink), ("muted", p.muted), ("faint", p.faint), ("keyword", p.keyword), ("type", p.kind),
                ("function", p.function), ("string", p.string), ("number", p.number), ("accent", p.accent), ("error", p.error)] {
                assert!(contrast(color, p.sheet) >= 4.5, "{name} na folha: {}", contrast(color, p.sheet));
            }
            for (i, color) in p.ansi.iter().enumerate() {
                if p.dark || i != 0 {
                    assert!(contrast(*color, p.capsule_solid) >= 4.4, "ansi {i}: {}", contrast(*color, p.capsule_solid));
                }
            }
            assert!(contrast(p.run_ink, p.run) >= 4.5 && contrast(p.capsule_muted, p.capsule_solid) >= 4.5 && contrast(p.on_accent, p.accent) >= 4.5);
            for color in [rgb(0xFFFF00), rgb(0x101010), rgb(0xFF8800), rgb(0xFFFFFF)] {
                assert!(contrast(readable(color, p.capsule_solid), p.capsule_solid) >= 4.0);
            }
        }
    }
}
