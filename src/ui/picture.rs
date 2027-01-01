//! Imagens abertas numa aba: zoom, arrastar e animações.

use super::icons::Icon;
use super::{theme, widgets};
use crate::core::edit;
use eframe::egui::{self, Align2, Color32, ColorImage, Context, Pos2, Rect, Sense, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2};
use image::{AnimationDecoder, ImageDecoder, ImageReader, Limits};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::Duration;

const MAX_BYTES: u64 = 100 * 1024 * 1024;
const MAX_MEMORY: u64 = 1024 * 1024 * 1024;
/// O quanto uma animação pode ocupar. O que passa disto fica só com os primeiros quadros.
const MAX_ANIMATION: usize = 400 * 1024 * 1024;

pub struct Picture {
    pub id: u64,
    pub path: PathBuf,
    frames: Vec<(TextureHandle, Duration)>,
    size: Vec2,
    bytes: u64,
    /// None ajusta à área.
    scale: Option<f32>,
    shown_scale: f32,
    offset: Vec2,
    frame: usize,
    since: f64,
    paused: bool,
}

pub fn supports(path: &Path) -> bool {
    matches!(edit::extension(path).as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico")
}

/// O xadrez que mostra onde a imagem é transparente.
pub fn checker(ui: &Ui, rect: Rect) {
    let p = theme::current();
    const SIZE: f32 = 8.0;
    ui.painter().rect_filled(rect, 0.0, p.checker[0]);
    let shown = rect.intersect(ui.clip_rect());
    if !shown.is_positive() {
        return;
    }
    let (first, last) = ((shown.min - rect.min) / SIZE, (shown.max - rect.min) / SIZE);
    for y in first.y as i32..=last.y as i32 {
        for x in first.x as i32..=last.x as i32 {
            if (x + y) % 2 == 1 {
                let cell = Rect::from_min_size(rect.min + vec2(x as f32, y as f32) * SIZE, Vec2::splat(SIZE));
                ui.painter().rect_filled(cell.intersect(rect), 0.0, p.checker[1]);
            }
        }
    }
}

fn pixels(image: image::RgbaImage, limit: u32) -> ColorImage {
    let (w, h) = image.dimensions();
    let big = w.max(h) > limit;
    // A placa de vídeo tem um tamanho máximo de imagem: uma maior é reduzida só para mostrar.
    let image = if big { image::DynamicImage::from(image).resize(limit, limit, image::imageops::FilterType::Triangle).into_rgba8() } else { image };
    let size = [image.width() as usize, image.height() as usize];
    ColorImage::from_rgba_unmultiplied(size, image.as_raw())
}

type Frames = (Vec<(ColorImage, Duration)>, Vec2);

fn decode(path: &Path, limit: u32) -> Result<Frames, String> {
    const BAD: &str = "Não foi possível ler esta imagem.";
    let open = || std::fs::File::open(path).map(BufReader::new).map_err(|e| crate::core::text_file::describe(&e));
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_MEMORY);
    let extension = edit::extension(path);
    let animated = match extension.as_str() {
        "gif" => {
            let mut decoder = image::codecs::gif::GifDecoder::new(open()?).map_err(|_| BAD)?;
            decoder.set_limits(limits.clone()).map_err(|_| BAD)?;
            Some(decoder.into_frames())
        }
        "webp" => {
            let decoder = image::codecs::webp::WebPDecoder::new(open()?).map_err(|_| BAD)?;
            decoder.has_animation().then(|| decoder.into_frames())
        }
        _ => None,
    };
    if let Some(animated) = animated {
        let (mut frames, mut used, mut size) = (Vec::new(), 0, Vec2::ZERO);
        for frame in animated {
            let Ok(frame) = frame else { break };
            let (top, bottom) = frame.delay().numer_denom_ms();
            let delay = Duration::from_millis(u64::from(top / bottom.max(1)));
            // Como nos navegadores: um tempo curto demais vale um décimo de segundo.
            let delay = if delay < Duration::from_millis(20) { Duration::from_millis(100) } else { delay };
            let buffer = frame.into_buffer();
            size = vec2(buffer.width() as f32, buffer.height() as f32);
            used += buffer.as_raw().len();
            frames.push((pixels(buffer, limit), delay));
            if used > MAX_ANIMATION {
                break;
            }
        }
        if !frames.is_empty() {
            return Ok((frames, size));
        }
    }
    let mut reader = ImageReader::new(open()?).with_guessed_format().map_err(|_| BAD)?;
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|_| BAD)?;
    // A foto de um celular guarda o lado certo à parte.
    let turned = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = image::DynamicImage::from_decoder(decoder).map_err(|_| BAD)?;
    image.apply_orientation(turned);
    let size = vec2(image.width() as f32, image.height() as f32);
    Ok((vec![(pixels(image.into_rgba8(), limit), Duration::MAX)], size))
}

impl Picture {
    pub fn open(ctx: &Context, id: u64, path: &Path) -> Result<Self, String> {
        let info = std::fs::metadata(path).map_err(|e| crate::core::text_file::describe(&e))?;
        if !info.is_file() || info.len() > MAX_BYTES {
            return Err("Esta imagem é grande demais para abrir aqui.".into());
        }
        let limit = ctx.input(|i| i.max_texture_side).min(8192) as u32;
        let (frames, size) = decode(path, limit)?;
        let options = TextureOptions { magnification: egui::TextureFilter::Nearest, ..TextureOptions::LINEAR };
        let frames = frames.into_iter().map(|(image, delay)| (ctx.load_texture("imagem", image, options), delay)).collect();
        Ok(Self { id, path: path.into(), frames, size, bytes: info.len(), scale: None, shown_scale: 1.0, offset: Vec2::ZERO, frame: 0, since: 0.0, paused: false })
    }

    /// O arquivo mudou no disco. Com ele pela metade, fica a imagem de antes.
    pub fn reload(&mut self, ctx: &Context) {
        if let Ok(fresh) = Self::open(ctx, self.id, &self.path) {
            *self = Self { scale: self.scale, offset: self.offset, paused: self.paused, ..fresh };
        }
    }

    /// 1 aproxima, -1 afasta e 0 ajusta à área.
    pub fn step(&mut self, step: i32) {
        match step {
            0 => (self.scale, self.offset) = (None, Vec2::ZERO),
            _ => self.zoom(if step > 0 { 1.25 } else { 0.8 }, Vec2::ZERO),
        }
    }

    /// `around` é a distância do centro da área ao ponto que fica parado.
    fn zoom(&mut self, factor: f32, around: Vec2) {
        let new = (self.shown_scale * factor).clamp(0.02, 64.0);
        self.offset = around - (around - self.offset) * (new / self.shown_scale);
        self.scale = Some(new);
        self.shown_scale = new;
    }

    pub fn controls(&mut self, ui: &mut Ui) {
        let p = theme::current();
        let text = format!("{} x {} · {}%", self.size.x, self.size.y, (self.shown_scale * 100.0).round());
        let size = if self.bytes < 1024 * 1024 { format!("{} KB", self.bytes.div_ceil(1024)) } else { format!("{:.1} MB", self.bytes as f64 / 1_048_576.0).replace('.', ",") };
        if widgets::link(ui, &text, p.muted).on_hover_text(format!("{size}. Clique para ajustar à área (Ctrl 0)")).clicked() {
            self.step(0);
        }
        if widgets::icon_button(ui, Icon::Plus, 12.0, "Aproximar (Ctrl +)").clicked() {
            self.step(1);
        }
        if self.frames.len() > 1 {
            let (icon, tip) = if self.paused { (Icon::Play, "Continuar a animação") } else { (Icon::Pause, "Pausar a animação") };
            if widgets::icon_button(ui, icon, 12.0, tip).clicked() {
                self.paused = !self.paused;
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        let area = ui.max_rect();
        let room = (area.size() - vec2(40.0, 100.0)).max(Vec2::splat(20.0));
        let fit = (room.x / self.size.x).min(room.y / self.size.y).min(1.0);
        self.shown_scale = self.scale.unwrap_or(fit);
        let response = ui.interact(area, ui.scope_id().with(self.id), Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, self.path.file_name().unwrap_or_default().to_string_lossy()));
        let center = area.center() - vec2(0.0, 20.0);
        if response.hovered() {
            let (factor, scroll, pos) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta(), i.pointer.hover_pos()));
            if factor != 1.0 {
                self.zoom(factor, pos.map_or(Vec2::ZERO, |p: Pos2| p - center));
            } else if self.scale.is_some() {
                self.offset += scroll;
            }
        }
        if response.dragged() {
            self.scale = Some(self.shown_scale);
            self.offset += response.drag_delta();
            ui.set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        if response.double_clicked() {
            (self.scale, self.offset) = (if self.scale.is_none() { Some(1.0) } else { None }, Vec2::ZERO);
        }
        // Pelo menos uma beirada continua à vista.
        let limit = (self.size * self.shown_scale + area.size()) / 2.0 - Vec2::splat(40.0);
        self.offset = self.offset.clamp(-limit.max(Vec2::ZERO), limit.max(Vec2::ZERO));

        let now = ui.input(|i| i.time);
        let delay = self.frames[self.frame].1;
        if self.frames.len() > 1 && !self.paused {
            if now - self.since >= delay.as_secs_f64() {
                self.frame = (self.frame + 1) % self.frames.len();
                self.since = now;
            }
            ui.request_repaint_after(self.frames[self.frame].1);
        }
        let rect = Rect::from_center_size(center + self.offset, self.size * self.shown_scale);
        checker(ui, rect);
        ui.painter().image(self.frames[self.frame].0.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        if self.size.x < 1.0 {
            ui.painter().text(center, Align2::CENTER_CENTER, "Imagem vazia", theme::ui(12.5), theme::current().muted);
        }
    }
}
