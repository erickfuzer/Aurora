//! A lista de arquivos do projeto.

use super::app::{App, Menu};
use super::icons::{self, Icon};
use super::theme;
use super::widgets::{self, icon_button};
use crate::core::files::{self, Entry};
use eframe::egui::{self, Align2, Color32, Pos2, Sense, Ui, vec2};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

const ROW: f32 = 26.0;
const INDENT: f32 = 12.0;

#[derive(Default)]
pub struct Tree {
    root: PathBuf,
    open: BTreeSet<PathBuf>,
    listed: HashMap<PathBuf, Vec<Entry>>,
    rows: Vec<(Entry, usize)>,
    stale: bool,
    selected: Option<PathBuf>,
    scroll_to: Option<PathBuf>,
    shown_active: Option<PathBuf>,
}

impl Tree {
    pub fn open_root(&mut self, root: &Path) {
        *self = Self { root: root.to_owned(), stale: true, ..Self::default() };
    }

    /// O disco mudou: as pastas abertas são lidas de novo no próximo quadro.
    pub fn refresh(&mut self) {
        self.listed.clear();
        self.stale = true;
    }

    /// Abre as pastas até o item e rola até ele.
    pub fn reveal(&mut self, root: Option<&Path>, path: &Path) {
        let Some(root) = root.filter(|r| path.starts_with(r)) else { return };
        for folder in path.ancestors().skip(1).take_while(|f| f.starts_with(root) && *f != root) {
            self.open.insert(folder.to_owned());
        }
        self.selected = Some(path.to_owned());
        self.scroll_to = Some(path.to_owned());
        self.refresh();
    }

    fn update(&mut self) {
        if !std::mem::take(&mut self.stale) {
            return;
        }
        self.rows.clear();
        let root = self.root.clone();
        self.add(&root, 0);
    }

    fn add(&mut self, folder: &Path, depth: usize) {
        let entries = self.listed.entry(folder.to_owned()).or_insert_with(|| files::list(folder)).clone();
        for entry in entries {
            let inner = (entry.folder && self.open.contains(&entry.path)).then(|| entry.path.clone());
            self.rows.push((entry, depth));
            if let Some(folder) = inner {
                self.add(&folder, depth + 1);
            }
        }
    }

    fn toggle(&mut self, folder: &Path) {
        if !self.open.remove(folder) {
            self.open.insert(folder.to_owned());
        }
        self.stale = true;
    }
}

impl App {
    /// Onde um arquivo novo entra: na pasta escolhida, ou ao lado do arquivo escolhido.
    pub fn target_folder(&self) -> PathBuf {
        let root = self.root.clone().unwrap_or_default();
        match &self.tree.selected {
            Some(path) if path.is_dir() => path.clone(),
            Some(path) => path.parent().map_or(root, Path::to_owned),
            None => root,
        }
    }

    pub fn tree_rename_selected(&mut self) {
        if let Some(path) = self.tree.selected.clone().or_else(|| self.active_path()) {
            self.rename_path(path);
        }
    }

    pub fn tree_panel(&mut self, ui: &mut Ui) {
        let p = theme::current();
        // O arquivo em uso fica sempre à vista na lista.
        let active = self.active_path();
        if active != self.tree.shown_active {
            self.tree.shown_active.clone_from(&active);
            if let Some(path) = &active {
                let root = self.root.clone();
                let listed = std::mem::take(&mut self.tree.listed);
                self.tree.reveal(root.as_deref(), path);
                self.tree.listed = listed;
            }
        }
        ui.horizontal(|ui| {
            ui.set_height(28.0);
            ui.add_space(6.0);
            ui.label(egui::RichText::new("Arquivos").font(theme::font(theme::MEDIUM, 12.5)).color(p.muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let count = self.git.snapshot.as_ref().map_or(0, |s| s.status.changes.len());
                if count > 0 && widgets::link(ui, &count.to_string(), p.accent).on_hover_text("Arquivos mudados").clicked() {
                    self.toggle_git();
                }
                if icon_button(ui, Icon::Git, 14.0, "Git (Ctrl Shift G)").clicked() {
                    self.toggle_git();
                }
                if icon_button(ui, Icon::NewFolder, 13.0, "Nova pasta").clicked() {
                    self.create(self.target_folder(), true);
                }
                if icon_button(ui, Icon::NewFile, 13.0, "Novo arquivo").clicked() {
                    self.create(self.target_folder(), false);
                }
            });
        });
        self.tree.update();
        let mut open = None;
        let mut toggle = None;
        let mut menu: Option<(PathBuf, bool, Pos2)> = None;
        let count = self.tree.rows.len();
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut scroll = egui::ScrollArea::vertical().auto_shrink(false);
        if let Some(path) = self.tree.scroll_to.take()
            && let Some(at) = self.tree.rows.iter().position(|(e, _)| e.path == path)
        {
            let (top, height) = (at as f32 * ROW, ui.available_height());
            let now = ui.ctx().data(|d| d.get_temp::<f32>(egui::Id::unique("rolagem-lista"))).unwrap_or(0.0);
            if top < now || top + ROW * 2.0 > now + height {
                scroll = scroll.vertical_scroll_offset((top - height / 2.0).max(0.0));
            }
        }
        let output = scroll.show_rows(ui, ROW, count, |ui, range| {
            for (entry, depth) in &self.tree.rows[range] {
                let current = active.as_ref() == Some(&entry.path);
                let (row, response) = widgets::row(ui, ROW, current, &entry.name);
                if self.tree.selected.as_ref() == Some(&entry.path) && !current {
                    ui.painter().rect_stroke(row, 7.0, egui::Stroke::new(1.0, p.tint), egui::StrokeKind::Inside);
                }
                let x = row.left() + 12.0 + *depth as f32 * INDENT;
                let middle = row.center().y;
                let is_open = entry.folder && self.tree.open.contains(&entry.path);
                if entry.folder {
                    let arrow = if is_open { Icon::ChevronDown } else { Icon::ChevronRight };
                    icons::icon(ui.painter(), arrow, egui::pos2(x, middle), 10.0, p.muted);
                    icons::folder(ui.painter(), &entry.name, is_open, egui::pos2(x + 18.0, middle), 16.0);
                } else {
                    icons::file(ui.painter(), &entry.name, egui::pos2(x + 18.0, middle), 16.0);
                }
                let (letter, color) = self.git.mark_of(&entry.path, entry.folder);
                let ink = match color {
                    Some(color) if !entry.folder => color,
                    _ if entry.folder => p.muted,
                    _ => p.ink,
                };
                let font = if current { theme::font(theme::MEDIUM, 13.0) } else { theme::ui(13.0) };
                let left = x + 31.0;
                widgets::text(ui.painter(), egui::pos2(left, middle), Align2::LEFT_CENTER, &entry.name, font, ink, row.right() - left - 24.0);
                if !letter.is_empty() {
                    let color = color.unwrap_or(Color32::TRANSPARENT);
                    widgets::text(ui.painter(), egui::pos2(row.right() - 13.0, middle), Align2::CENTER_CENTER, letter, theme::font(theme::SEMIBOLD, 11.0), color, 20.0);
                }
                if response.clicked() {
                    self.tree.selected = Some(entry.path.clone());
                    if entry.folder { toggle = Some(entry.path.clone()) } else { open = Some(entry.path.clone()) }
                }
                if response.secondary_clicked() {
                    self.tree.selected = Some(entry.path.clone());
                    menu = Some((entry.path.clone(), entry.folder, response.interact_pointer_pos().unwrap_or(row.center())));
                }
            }
        });
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("rolagem-lista"), output.state.clamped_offset().y));
        // O espaço vazio embaixo também tem menu, para criar na raiz.
        let used = ROW * count as f32 - output.state.clamped_offset().y;
        let free = egui::Rect::from_min_max(output.inner_rect.min + vec2(0.0, used.max(0.0)), output.inner_rect.max);
        if free.is_positive() {
            let response = ui.interact(free, ui.scope_id().with("vazio"), Sense::click());
            if response.clicked() {
                self.tree.selected = None;
            }
            if response.secondary_clicked()
                && let Some(root) = self.root.clone()
            {
                self.tree.selected = None;
                menu = Some((root, true, response.interact_pointer_pos().unwrap_or(free.center())));
            }
        }
        if let Some(folder) = toggle {
            self.tree.toggle(&folder);
        }
        if let Some(path) = open {
            self.open_file(&path);
        }
        if let Some((path, folder, at)) = menu {
            self.tree_menu(path, folder, at);
        }
    }

    fn tree_menu(&mut self, path: PathBuf, folder: bool, at: Pos2) {
        let is_root = Some(&path) == self.root.as_ref();
        let target = if folder { path.clone() } else { path.parent().unwrap_or(&path).to_owned() };
        let copies: [PathBuf; 7] = std::array::from_fn(|_| path.clone());
        let [beside, copy, relative, show, rename, delete, search] = copies;
        let other = target.clone();
        self.menu = Some(
            Menu::new(at)
                .add_if(!folder, "Abrir ao lado", "", move |app| app.open_beside(&beside))
                .line()
                .add("Novo arquivo", "", move |app| app.create(target, false))
                .add("Nova pasta", "", move |app| app.create(other, true))
                .line()
                .add("Copiar o caminho", "", move |app| app.ctx.copy_text(copy.to_string_lossy().into_owned()))
                .add_if(!is_root, "Copiar o caminho no projeto", "", move |app| app.ctx.copy_text(app.relative(&relative)))
                .add("Mostrar na pasta", "", move |app| app.show_in_folder(&show))
                .add_if(folder, "Abrir o terminal aqui", "", move |app| app.open_shell_at(&search))
                .line()
                .add_if(!is_root, "Renomear", "F2", move |app| app.rename_path(rename))
                .add_if(!is_root, "Excluir", "", move |app| app.delete_path(delete)),
        );
    }
}
