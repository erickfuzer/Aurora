//! O editor dentro da janela: liga a tela do texto ao resto, e mostra a prévia do SVG.

use super::app::{App, Menu, editor_id};
use super::{icons, theme};
use crate::core::edit;
use crate::editor::document::Typing;
use crate::editor::view::{self, Action, Style};
use eframe::egui::{self, Align2, Pos2, Rect, TextureHandle, Ui, pos2, vec2};

/// O desenho de um SVG, refeito só quando o texto ou o tamanho mudam.
#[derive(Default)]
pub struct Preview {
    key: (u64, u64, u32, u32),
    texture: Option<TextureHandle>,
    failed: bool,
}

impl App {
    /// O estilo do editor, sem os resultados da busca: serve para saber onde fica cada letra.
    pub fn editor_style<'a>(&self, typing: &'a Typing, paused: Option<(usize, bool)>) -> Style<'a> {
        let bottom = if self.capsule.open { 12.0 } else { 64.0 };
        Style { font_size: self.settings.font_size, wrap: self.settings.word_wrap, typing, paused, found: &[], found_current: None, read_only: false, bottom }
    }

    pub fn editor_view(&mut self, ui: &mut Ui, side: usize) {
        let Some(id) = self.panes[side].doc else {
            let center = ui.max_rect().center();
            ui.painter().text(center, Align2::CENTER_CENTER, "Abra um arquivo deste lado", theme::ui(13.0), theme::current().muted);
            if ui.interact(ui.max_rect(), ui.scope_id().with("vazio"), egui::Sense::click()).clicked() {
                self.side = side;
            }
            return;
        };
        if ui.memory(|m| m.has_focus(editor_id(side))) && self.side != side {
            self.side = side;
            self.language.close_popups();
        }
        let typing = self.typing();
        let paused = self.doc(id).and_then(|doc| self.debug.line_in(doc));
        // Emprestados por um instante: a tela muda o documento, que mora em outro canto da mesma janela.
        let mut pane = std::mem::take(&mut self.panes[side]);
        let found = if side == self.side && self.find.open { std::mem::take(&mut self.find.matches) } else { Vec::new() };
        let style = Style { found: &found, found_current: self.find.current, ..self.editor_style(&typing, paused) };
        let actions = match self.doc_mut(id) {
            Some(doc) => view::show(ui, editor_id(side), &mut pane, doc, &style),
            None => Vec::new(),
        };
        if side == self.side && self.find.open {
            self.find.matches = found;
        }
        // Uma ação do quadro pode já ter trocado o arquivo deste lado.
        self.panes[side] = pane;
        for action in actions {
            self.editor_action(side, id, action);
        }
    }

    fn editor_action(&mut self, side: usize, id: u64, action: Action) {
        if !matches!(action, Action::Hover(..) | Action::HoverEnd) {
            self.side = side;
        }
        match action {
            Action::Typed(c) => self.typed(c),
            Action::Erased => self.erased(),
            Action::Moved | Action::Escape => self.language.close_popups(),
            Action::Breakpoint(line) => self.toggle_breakpoint(line),
            Action::Condition(line) => self.edit_condition(line),
            Action::GitMark(line) => self.show_before(line),
            Action::Color(found, at) => self.open_color(id, found, at),
            Action::Definition(offset) => self.definition_at(offset),
            Action::Hover(offset, at) => self.hovered(id, offset, at),
            Action::HoverEnd => self.hover_end(),
            Action::Context(at) => self.editor_menu(at),
        }
    }

    fn editor_menu(&mut self, at: Pos2) {
        self.language.close_popups();
        let Some(doc) = self.active() else { return };
        let line = doc.buffer.line_of(doc.buffer.caret);
        let (selected, php, changed) = (doc.buffer.has_selection(), doc.is_php() && doc.path.is_some(), !doc.changes.is_empty());
        let can = |name: &str| doc.path.as_deref().is_some_and(|p| self.language.servers.supports(p, name));
        let expression = doc.buffer.selected().trim().to_owned();
        let watchable = php && self.debug.server.is_some() && !expression.is_empty() && !expression.contains('\n');
        self.menu = Some(
            Menu::new(at)
                .add_if(selected, "Recortar", "Ctrl X", |app| {
                    app.copy_selection();
                    app.edit(|doc| doc.replace_selection("", crate::editor::buffer::Kind::Other));
                })
                .add_if(selected, "Copiar", "Ctrl C", |app| app.copy_selection())
                .add("Colar", "Ctrl V", |app| {
                    app.focus_editor();
                    app.ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                })
                .line()
                .add_if(can("definitionProvider"), "Ir para a definição", "F12", App::go_to_definition)
                .add_if(can("referencesProvider"), "Encontrar todos os usos", "Shift F12", App::find_uses)
                .add_if(can("renameProvider"), "Renomear símbolo", "F2", App::rename_symbol)
                .add_if(can("documentFormattingProvider"), "Formatar arquivo", "Shift Alt F", App::format_document)
                .line()
                .add("Comentar ou descomentar", "Ctrl ;", App::toggle_comment)
                .add("Ir para função ou seletor", "Ctrl Shift O", App::open_symbols)
                .add("Comandos", "Ctrl K", App::open_palette)
                .line()
                .add_if(php, "Marcar ou tirar ponto de parada", "", move |app| app.toggle_breakpoint(line))
                .add_if(php, "Parar nesta linha só quando…", "", move |app| app.edit_condition(line))
                .add_if(watchable, "Vigiar a seleção", "", move |app| app.watch(&expression))
                .line()
                .add_if(changed, "Ver como era este trecho", "", move |app| app.show_before(line))
                .add_if(changed, "Desfazer as mudanças da seleção", "", App::revert_selection),
        );
    }

    fn copy_selection(&mut self) {
        if let Some(text) = self.active().map(|d| d.buffer.selected().to_owned()) {
            self.ctx.copy_text(text);
        }
    }

    // SVG

    pub fn active_is_svg(&self) -> bool {
        self.active().and_then(|d| d.path.as_deref()).is_some_and(|p| edit::extension(p) == "svg")
    }

    pub fn toggle_svg_preview(&mut self) {
        self.settings.svg_preview = !self.settings.svg_preview;
        self.save_settings();
    }

    pub fn svg_preview_area(&self, body: Rect) -> Option<Rect> {
        let shown = self.settings.svg_preview && self.active_is_svg() && !self.split && body.width() > 420.0;
        shown.then(|| Rect::from_min_max(pos2(body.left() + body.width() * 0.58, body.top()), body.max))
    }

    pub fn svg_view(&mut self, ui: &mut Ui) {
        let p = theme::current();
        let rect = ui.max_rect();
        ui.painter().vline(rect.left(), rect.y_range(), egui::Stroke::new(1.0, p.tint));
        let Some(doc) = self.active() else { return };
        let room = rect.shrink(24.0);
        let room = Rect::from_min_max(room.min, room.max - vec2(0.0, if self.capsule.open { 0.0 } else { 44.0 }));
        let text = doc.buffer.text();
        let Some(size) = icons::svg_size(text).filter(|s| s.x > 0.0 && s.y > 0.0) else {
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, "O SVG tem um erro e não pode ser desenhado.", theme::ui(12.5), p.muted);
            return;
        };
        let scale = (room.width() / size.x).min(room.height() / size.y).clamp(0.01, 64.0);
        let shown = size * scale;
        let pixels = shown * ui.ctx().pixels_per_point();
        let key = (doc.id, doc.buffer.revision, pixels.x.clamp(1.0, 4096.0) as u32, pixels.y.clamp(1.0, 4096.0) as u32);
        if self.preview.key != key {
            let image = icons::render_svg(text, key.2, key.3);
            self.preview.failed = image.is_none();
            if let Some(image) = image {
                self.preview.texture = Some(ui.ctx().load_texture("previa-svg", image, egui::TextureOptions::LINEAR));
            }
            self.preview.key = key;
        }
        let area = Rect::from_center_size(room.center(), shown);
        super::picture::checker(ui, area);
        if let Some(texture) = &self.preview.texture {
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().image(texture.id(), area, uv, egui::Color32::WHITE);
        }
        let note = if self.preview.failed { "O SVG tem um erro: este é o último desenho certo.".to_owned() } else { format!("{} x {}", size.x.round(), size.y.round()) };
        ui.painter().text(pos2(rect.center().x, area.bottom() + 14.0), Align2::CENTER_CENTER, note, theme::ui(11.5), p.muted);
    }
}
