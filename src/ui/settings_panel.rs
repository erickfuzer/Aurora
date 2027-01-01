//! Configurações em seções. O que se liga uma vez e se esquece mora aqui.

use super::app::{App, Dialog, region, veil};
use super::claude::State;
use super::icons::Icon;
use super::{theme, widgets};
use crate::core::git::Git;
use crate::core::update;
use eframe::egui::{self, Id, Rect, Ui, pos2, vec2};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Section {
    Look,
    Editor,
    Php,
    Git,
    Claude,
    Updates,
}

const SECTIONS: [(Section, &str); 6] = [
    (Section::Look, "Aparência"),
    (Section::Editor, "Editor"),
    (Section::Php, "PHP e depuração"),
    (Section::Git, "Git"),
    (Section::Claude, "Claude Code"),
    (Section::Updates, "Atualizações"),
];

/// Um ajuste: o nome e a explicação à esquerda, e o controle à direita.
fn setting(ui: &mut Ui, title: &str, about: &str, control: impl FnOnce(&mut Ui)) {
    let p = theme::current();
    ui.horizontal(|ui| {
        let width = ui.available_width();
        ui.vertical(|ui| {
            ui.set_width(width - 190.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(egui::RichText::new(title).font(theme::font(theme::MEDIUM, 13.0)));
            if !about.is_empty() {
                ui.add(egui::Label::new(egui::RichText::new(about).color(p.muted).size(12.0)).wrap());
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            control(ui);
        });
    });
    ui.add_space(14.0);
}

fn choice(ui: &mut Ui, label: &str, on: bool) -> bool {
    let p = theme::current();
    widgets::tab(ui, label, on, p.ink, p.muted, p.tint).clicked()
}

impl App {
    pub fn toggle_settings(&mut self, section: Option<Section>) {
        if self.settings_open.is_some() && section.is_none() {
            self.settings_open = None;
            return self.focus_editor();
        }
        self.palette = None;
        self.language.close_popups();
        self.settings_open = Some(section.unwrap_or(Section::Look));
        if section == Some(Section::Claude) {
            self.check_claude();
        }
    }

    pub fn settings_view(&mut self, ui: &mut Ui) {
        let Some(section) = self.settings_open else { return };
        let p = theme::current();
        let mut close = veil(ui, "veu-configuracoes");
        let screen = ui.ctx().content_rect();
        let size = vec2(720f32.min(screen.width() - 40.0), 470f32.min(screen.height() - 60.0));
        let at = screen.center() - size / 2.0;
        egui::Area::new(Id::unique("configuracoes")).order(egui::Order::Foreground).fixed_pos(at).show(ui.ctx(), |ui| {
            widgets::pop_frame().inner_margin(egui::Margin::same(0)).show(ui, |ui| {
                let (card, _) = ui.allocate_exact_size(size, egui::Sense::click());
                let side = Rect::from_min_max(card.min, pos2(card.left() + 180.0, card.bottom()));
                region(ui, side.shrink(14.0), "secoes", |ui| {
                    ui.label(egui::RichText::new("Configurações").font(theme::font(theme::SEMIBOLD, 14.0)));
                    ui.add_space(8.0);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (kind, name) in SECTIONS {
                        let (row, response) = widgets::row(ui, 28.0, kind == section, name);
                        let font = if kind == section { theme::font(theme::MEDIUM, 13.0) } else { theme::ui(13.0) };
                        widgets::text(ui.painter(), row.left_center() + vec2(9.0, 0.0), egui::Align2::LEFT_CENTER, name, font, p.ink, row.width());
                        if response.clicked() {
                            self.settings_open = Some(kind);
                            if kind == Section::Claude {
                                self.check_claude();
                            }
                        }
                    }
                });
                ui.painter().vline(side.right(), card.y_range().shrink(14.0), egui::Stroke::new(1.0, p.tint));
                let body = Rect::from_min_max(pos2(side.right() + 22.0, card.top() + 14.0), card.max - vec2(18.0, 14.0));
                region(ui, body, "ajustes", |ui| {
                    ui.horizontal(|ui| {
                        let name = SECTIONS.iter().find(|(kind, _)| *kind == section).map_or("", |(_, name)| name);
                        ui.label(egui::RichText::new(name).font(theme::font(theme::SEMIBOLD, 15.0)));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            close |= widgets::icon_button(ui, Icon::Close, 12.0, "Fechar configurações").clicked();
                        });
                    });
                    ui.add_space(12.0);
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                        ui.set_max_width(body.width() - 10.0);
                        match section {
                            Section::Look => self.look_settings(ui),
                            Section::Editor => self.editor_settings(ui),
                            Section::Php => self.php_settings(ui),
                            Section::Git => self.git_settings(ui),
                            Section::Claude => self.claude_settings(ui),
                            Section::Updates => self.update_settings(ui),
                        }
                    });
                });
            });
        });
        if close && self.dialog.is_none() {
            self.settings_open = None;
            self.focus_editor();
        }
    }

    fn look_settings(&mut self, ui: &mut Ui) {
        setting(ui, "Tema", "As cores da janela e do código.", |ui| {
            for (name, label) in [("grafite", "Grafite"), ("claro", "Claro")] {
                if choice(ui, label, theme::current().dark == (name == "grafite")) {
                    self.set_theme(name);
                }
            }
        });
        setting(ui, "Tamanho da letra", "No editor. Também muda com Ctrl e a roda do mouse.", |ui| {
            if choice(ui, "Padrão", false) {
                self.zoom_text(0);
            }
            if choice(ui, "+", false) {
                self.zoom_text(1);
            }
            ui.label(format!("{}", self.settings.font_size).replace('.', ","));
            if choice(ui, "−", false) {
                self.zoom_text(-1);
            }
        });
    }

    fn zoom_text(&mut self, step: i32) {
        self.set_font(if step == 0 { crate::core::settings::DEFAULT_FONT } else { self.settings.font_size + step as f32 });
    }

    fn editor_settings(&mut self, ui: &mut Ui) {
        let s = &mut self.settings;
        let mut changed = false;
        setting(ui, "Recuo", "Quanto o Tab e o Enter afastam a linha, também ao formatar.", |ui| {
            for (label, tabs, size) in [("Tab", true, 4), ("4 espaços", false, 4), ("2 espaços", false, 2)] {
                let on = s.indent_with_tabs == tabs && (tabs || s.indent_size == size);
                if choice(ui, label, on) {
                    (s.indent_with_tabs, s.indent_size, changed) = (tabs, size, true);
                }
            }
        });
        for (title, about, value) in [
            ("Fechar aspas e tags", "Aspas, parênteses, chaves e tags ganham o fechamento ao digitar.", &mut s.auto_close_pairs),
            ("Quebra de linha", "Linhas longas continuam embaixo, em vez de seguir para a direita.", &mut s.word_wrap),
            ("Salvar sozinho", "Um segundo depois de parar de digitar. Assim o Claude Code, o Executar e o Git veem o mesmo que a tela.", &mut s.auto_save),
            ("Recarregar o navegador ao salvar", "A página aberta pelo botão Navegador se atualiza quando um arquivo do projeto muda.", &mut s.live_reload),
            ("Prévia do SVG", "O desenho ao lado do código, num arquivo .svg. Também pelo botão Prévia, ao lado das abas.", &mut s.svg_preview),
        ] {
            setting(ui, title, about, |ui| changed |= widgets::switch(ui, value, title).changed());
        }
        if changed {
            self.save_settings();
        }
    }

    fn php_settings(&mut self, ui: &mut Ui) {
        let command = self.run_command();
        let about = match (&self.root, &command) {
            (None, _) => "Abra uma pasta para definir o comando dela.",
            (_, Some(command)) => command,
            _ => "Nenhum ainda: a Aurora pergunta ao executar.",
        };
        let open = self.root.is_some();
        let mut ask = false;
        setting(ui, "Comando do Executar", about, |ui| ask = open && widgets::secondary(ui, "Alterar").clicked());
        if ask {
            self.ask_run_command(false);
        }
        let mut on = self.debug.listening;
        let about = "Para páginas abertas por outro servidor, como o Apache. A cápsula mostra Ouvindo o servidor.";
        let mut changed = false;
        setting(ui, "Depurar páginas do servidor", about, |ui| changed = widgets::switch(ui, &mut on, "Depurar páginas do servidor").changed());
        if changed {
            self.toggle_server_debug();
        }
    }

    fn git_settings(&mut self, ui: &mut Ui) {
        for (key, title) in [("user.name", "Nome nos commits"), ("user.email", "E-mail nos commits")] {
            // Perguntar ao Git a cada quadro abriria um programa por quadro.
            let id = Id::unique(("git", key));
            let value = ui.ctx().data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| {
                let value = Git::new(&std::env::home_dir().unwrap_or_else(|| Path::new("/").into())).config(key).unwrap_or_default();
                ui.ctx().data_mut(|d| d.insert_temp(id, value.clone()));
                value
            });
            let mut ask = false;
            setting(ui, title, if value.is_empty() { "Ainda não definido." } else { &value }, |ui| ask = widgets::secondary(ui, "Alterar").clicked());
            if ask {
                let check = move |v: &str| {
                    let bad = v.trim().is_empty() || (key == "user.email" && !v.contains('@'));
                    bad.then(|| if key == "user.email" { "Digite um e-mail." } else { "Digite um nome." }.to_owned())
                };
                self.dialog = Some(Dialog::new(title, "").input(value, check).button("Salvar", move |app, value| {
                    let folder = std::env::home_dir().unwrap_or_else(|| Path::new("/").into());
                    match Git::new(&folder).set_global(key, value.trim()) {
                        Ok(_) => drop(app.ctx.data_mut(|d| d.insert_temp(id, value.trim().to_owned()))),
                        Err(error) => app.status(error),
                    }
                }));
            }
        }
        let note = "Valem para todos os projetos deste computador e ficam públicos se você publicar um projeto. No GitHub dá para usar um endereço noreply, em Settings, Emails.";
        ui.add(egui::Label::new(egui::RichText::new(note).color(theme::current().muted).size(12.0)).wrap());
    }

    fn claude_settings(&mut self, ui: &mut Ui) {
        let p = theme::current();
        let about = "O Claude Code aberto numa pasta da Aurora passa a ver o arquivo e o trecho selecionado, os erros, a depuração e a saída do Executar. Ele só lê, e pede licença antes.";
        let mut on = self.claude.state == State::Connected;
        let ready = matches!(self.claude.state, State::Connected | State::Disconnected);
        let mut changed = false;
        setting(ui, "Deixar o Claude Code ver a Aurora", about, |ui| {
            ui.add_enabled_ui(ready, |ui| changed = widgets::switch(ui, &mut on, "Deixar o Claude Code ver a Aurora").changed());
        });
        if changed && ready {
            self.connect_claude(on);
        }
        ui.add(egui::Label::new(egui::RichText::new(&self.claude.status).color(p.ink).size(12.5)).wrap());
        ui.add_space(10.0);
        let note = "Depois de conectar, abra o Claude Code no terminal da Aurora e pergunte, por exemplo: o que faz a linha que selecionei? Ou, com a depuração parada: por que esse valor saiu errado?";
        ui.add(egui::Label::new(egui::RichText::new(note).color(p.muted).size(12.0)).wrap());
    }

    fn update_settings(&mut self, ui: &mut Ui) {
        let mut changed = false;
        setting(ui, "Aviso de versão nova", "Avisa na cápsula, sem baixar nada sozinho.", |ui| {
            changed = widgets::switch(ui, &mut self.settings.check_for_updates, "Aviso de versão nova").changed();
        });
        if changed {
            self.save_settings();
        }
        let pending = self.updates.pending(&self.settings);
        let about = pending.as_ref().map_or_else(|| format!("Você usa a {}.", update::CURRENT), |v| format!("Você usa a {}. A {v} está disponível.", update::CURRENT));
        setting(ui, "Versão", &about, |ui| {
            if pending.is_some() {
                if widgets::secondary(ui, "Atualizar").clicked() {
                    self.install_update();
                }
            } else if widgets::secondary(ui, "Procurar").clicked() {
                self.check_updates(true);
            }
        });
        if widgets::link(ui, "Ver as novidades de cada versão", theme::current().accent).clicked() {
            self.open_url(update::RELEASES);
        }
    }
}
