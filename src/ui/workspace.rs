//! Pastas, arquivos abertos, salvar e o que outros programas mudam no disco.

use super::app::{App, Dialog, Side, Tab};
use super::picture::{self, Picture};
use crate::core::settings::{Session, SessionFile};
use crate::core::watch::{Batch, Watcher};
use crate::core::{edit, files, run, text_file};
use crate::editor::buffer::Kind;
use crate::editor::document::Document;
use crate::editor::view::Reveal;
use crate::link::{instance, live};
use eframe::egui::vec2;
use std::path::{Path, PathBuf};
use std::time::Duration;

const AUTO_SAVE: Duration = Duration::from_secs(1);

impl App {
    // Pasta

    pub fn open_folder(&mut self, folder: &Path) {
        let folder = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_owned());
        if !folder.is_dir() {
            return self.status("Esta pasta não existe mais.");
        }
        if self.root.as_ref() == Some(&folder) {
            return;
        }
        if self.tabs.iter().any(Tab::dirty) {
            let target = folder.clone();
            self.dialog = Some(
                Dialog::new("Salvar antes de trocar de pasta?", "Há arquivos com mudanças que ainda não foram salvas.")
                    .button("Salvar", move |app, _| {
                        if app.save_all() {
                            app.open_folder(&target);
                        }
                    })
                    .button("Não salvar", move |app, _| {
                        app.tabs.retain(|t| !t.dirty());
                        app.open_folder(&folder);
                    }),
            );
            return;
        }
        self.leave_folder();
        self.root = Some(folder.clone());
        self.settings.remember_folder(&folder);
        self.settings.last_folder = Some(folder.clone());
        self.language.servers.set_root(Some(folder.clone()));
        self.tree.open_root(&folder);
        let mail = self.mail.clone();
        let root = folder.clone();
        self.watcher = Some(Watcher::start(&folder, move |batch| {
            let root = root.clone();
            mail.send(move |app| {
                if app.root.as_ref() == Some(&root) {
                    app.disk_changed(batch);
                }
            });
        }));
        self.restore_session();
        self.refresh_git();
        self.start_claude_host();
        self.resume_server_debug();
        self.save_settings();
    }

    fn leave_folder(&mut self) {
        self.save_session();
        self.end_debug();
        self.capsule.stop_all();
        self.live = None;
        self.watcher = None;
        self.tabs.clear();
        self.panes = Default::default();
        (self.split, self.side, self.picture) = (false, 0, None);
        self.closed_breakpoints.clear();
        self.debug.watches.clear();
        self.git = Default::default();
        self.search = Default::default();
        self.language.clear();
        self.panel = Side::Tree;
        self.before = None;
    }

    pub fn close_folder(&mut self) {
        if self.tabs.iter().any(Tab::dirty) {
            return self.status("Salve ou feche os arquivos antes de fechar a pasta.");
        }
        self.leave_folder();
        self.root = None;
        self.settings.last_folder = None;
        self.language.servers.set_root(None);
        self.claude.host = None;
        self.save_settings();
    }

    pub fn new_window(&mut self) {
        if let Ok(program) = std::env::current_exe() {
            let _ = std::process::Command::new(program).arg("--nova").spawn();
        }
    }

    pub fn pick_folder(&mut self) {
        let start = self.root.clone();
        self.mail.work(
            move || {
                let dialog = rfd::FileDialog::new().set_title("Abrir pasta");
                if let Some(start) = start { dialog.set_directory(start) } else { dialog }.pick_folder()
            },
            |app, picked| {
                if let Some(folder) = picked {
                    app.open_folder(&folder);
                }
            },
        );
    }

    /// O que veio de fora: arrastado, pela linha de comando ou por outra janela.
    pub fn open_paths(&mut self, paths: &[PathBuf]) {
        // A pasta primeiro: trocar de pasta fecha as abas da anterior.
        let (folders, files): (Vec<_>, Vec<_>) = paths.iter().partition(|p| p.is_dir());
        if let Some(folder) = folders.first() {
            self.open_folder(folder);
        }
        for file in files {
            self.open_file(file);
        }
        for folder in folders.iter().skip(1) {
            if let Ok(program) = std::env::current_exe() {
                let _ = std::process::Command::new(program).arg(folder).spawn();
            }
        }
    }

    pub fn show_in_folder(&mut self, path: &Path) {
        let folder = if path.is_dir() { path } else { path.parent().unwrap_or(path) };
        if open::that_detached(folder).is_err() {
            self.status("Não foi possível abrir o gerenciador de arquivos.");
        }
    }

    // Abrir

    pub fn open_file(&mut self, path: &Path) -> bool {
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        if let Some(id) = self.tab_of(&path).map(Tab::id) {
            self.activate(id);
            return true;
        }
        let id = self.new_id();
        let tab = if picture::supports(&path) {
            match Picture::open(&self.ctx, id, &path) {
                Ok(picture) => Tab::Picture(Box::new(picture)),
                Err(error) => {
                    self.status(error);
                    return false;
                }
            }
        } else {
            match text_file::load(&path) {
                Ok(loaded) => Tab::Text(Box::new(Document::new(id, Some(path.clone()), loaded))),
                Err(error) => {
                    self.status(error);
                    return false;
                }
            }
        };
        self.add_tab(tab);
        if let Some(points) = self.closed_breakpoints.remove(&path)
            && let Some(doc) = self.doc_mut(id)
        {
            doc.breakpoints = points;
        }
        self.load_git_base(id);
        self.language_opened(id);
        self.activate(id);
        true
    }

    fn add_tab(&mut self, tab: Tab) {
        let at = self.tabs.iter().position(|t| Some(t.id()) == self.active_id()).map_or(self.tabs.len(), |i| i + 1);
        self.tabs.insert(at, tab);
    }

    pub fn new_untitled(&mut self) {
        let used: Vec<usize> = self.docs().filter(|d| d.path.is_none()).map(|d| d.number).collect();
        let number = (1..).find(|n| !used.contains(n)).unwrap();
        let id = self.new_id();
        let empty = text_file::Loaded { text: String::new(), encoding: text_file::Encoding::Utf8, crlf: false, modified: None };
        let mut doc = Document::new(id, None, empty);
        doc.number = number;
        self.add_tab(Tab::Text(Box::new(doc)));
        self.activate(id);
    }

    /// Abre e põe o cursor na linha, a partir de 1. Um arquivo que já está à vista no outro lado é mostrado lá.
    pub fn go_to(&mut self, path: &Path, line: usize, column: usize) -> bool {
        let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        if self.split
            && let Some(id) = self.tab_of(&real).map(Tab::id)
            && let Some(side) = self.panes.iter().position(|p| p.doc == Some(id))
        {
            self.side = side;
        }
        if !self.open_file(path) {
            return false;
        }
        let side = self.side;
        let Some(doc) = self.active_mut() else { return true };
        let range = doc.buffer.line_range(line.max(1) - 1);
        let text = &doc.buffer.text()[range.clone()];
        let offset = range.start + text.char_indices().nth(column.max(1) - 1).map_or(text.len(), |(i, _)| i);
        doc.buffer.move_to(offset, false);
        self.panes[side].reveal = Reveal::Center;
        true
    }

    // Fechar

    pub fn close_active(&mut self) {
        if self.git.diff.take().is_some() {
            return;
        }
        if let Some(id) = self.active_id() {
            self.close_tab(id);
        }
    }

    pub fn close_tab(&mut self, id: u64) {
        let Some(tab) = self.tab(id) else { return };
        if !tab.dirty() {
            return self.drop_tab(id);
        }
        let name = tab.name();
        self.dialog = Some(
            Dialog::new(format!("Salvar {name}?"), "As mudanças se perdem se você não salvar.")
                .button("Salvar", move |app, _| {
                    app.save_then(id, move |app| app.drop_tab(id));
                })
                .button("Não salvar", move |app, _| app.drop_tab(id)),
        );
    }

    pub fn drop_tab(&mut self, id: u64) {
        let Some(at) = self.tabs.iter().position(|t| t.id() == id) else { return };
        if let Tab::Text(doc) = &self.tabs[at]
            && let Some(path) = doc.path.clone()
        {
            // Fechar a aba não apaga o que estava marcado.
            let points = doc.breakpoints.clone();
            if !points.is_empty() {
                self.closed_breakpoints.insert(path.clone(), points);
            }
            self.language.servers.closed(&path);
            self.language.problems.remove(&path);
        }
        let was_active = self.active_id() == Some(id);
        self.tabs.remove(at);
        self.language.close_popups();
        // Fica a aba da esquerda, ou a seguinte quando era a primeira. De preferência, uma que o outro lado não mostra.
        let order: Vec<&Tab> = self.tabs[..at].iter().rev().chain(&self.tabs[at..]).collect();
        let was_picture = self.picture == Some(id);
        for side in 0..2 {
            if self.panes[side].doc == Some(id) {
                let other = self.panes[1 - side].doc;
                let texts = || order.iter().filter(|t| matches!(t, Tab::Text(_))).map(|t| t.id());
                self.panes[side].doc = texts().find(|t| Some(*t) != other).or_else(|| texts().next());
            }
        }
        let next = order.first().map(|t| t.id());
        if was_picture {
            self.picture = None;
        }
        if was_active && let Some(next) = next
            && !(self.split && self.panes[1 - self.side].doc == Some(next))
        {
            self.activate(next);
        }
        if self.docs().next().is_none() {
            (self.split, self.side) = (false, 0);
            self.panes = Default::default();
        }
        self.save_session();
    }

    // Salvar

    pub fn save_active(&mut self) {
        if let Some(id) = self.active().map(|d| d.id) {
            self.save_then(id, |_| {});
        }
    }

    pub fn save_then(&mut self, id: u64, then: impl FnOnce(&mut App) + 'static) {
        let Some(doc) = self.doc(id) else { return };
        if doc.path.is_none() {
            return self.save_as(id, then);
        }
        if doc.changed_outside {
            let name = doc.name();
            self.dialog = Some(
                Dialog::new("Qual versão manter?", format!("{name} mudou no disco por outro programa, e aqui há mudanças não salvas."))
                    .button("Manter a minha", move |app, _| {
                        if let Some(doc) = app.doc_mut(id) {
                            doc.changed_outside = false;
                        }
                        app.save_then(id, then);
                    })
                    .button("Usar a do disco", move |app, _| app.reload_doc(id)),
            );
            return;
        }
        if self.write_doc(id) {
            then(self);
        }
    }

    /// Grava no lugar de sempre. Não pergunta nada.
    pub fn write_doc(&mut self, id: u64) -> bool {
        let Some(doc) = self.doc_mut(id) else { return false };
        let Some(path) = doc.path.clone() else { return false };
        match text_file::save(&path, doc.buffer.text(), doc.encoding, doc.crlf) {
            Ok(saved) => {
                let changed = saved.encoding != doc.encoding;
                (doc.modified, doc.encoding, doc.changed_outside) = (saved.modified, saved.encoding, false);
                doc.buffer.mark_saved();
                self.language.servers.saved(&path);
                if changed {
                    self.status("Salvo em UTF-8: a codificação antiga não tem todas as letras usadas.");
                }
                self.git.due = true;
                true
            }
            Err(error) => {
                self.status(error);
                false
            }
        }
    }

    pub fn save_active_as(&mut self) {
        if let Some(id) = self.active().map(|d| d.id) {
            self.save_as(id, |_| {});
        }
    }

    fn save_as(&mut self, id: u64, then: impl FnOnce(&mut App) + 'static) {
        let Some(doc) = self.doc(id) else { return };
        let name = if doc.path.is_some() { doc.name() } else { format!("{}.txt", doc.name()) };
        let folder = doc.directory().map(Path::to_owned).or_else(|| self.root.clone());
        // O que fazer depois não pode ir para outra thread: espera aqui pelo caminho.
        self.saving.push((id, Box::new(then)));
        self.mail.work(
            move || {
                let dialog = rfd::FileDialog::new().set_title("Salvar como").set_file_name(name);
                if let Some(folder) = folder { dialog.set_directory(folder) } else { dialog }.save_file()
            },
            move |app, picked| {
                let Some(at) = app.saving.iter().position(|(i, _)| *i == id) else { return };
                let (_, then) = app.saving.remove(at);
                if let Some(path) = picked
                    && app.save_to(id, &path)
                {
                    then(app);
                }
            },
        );
    }

    pub fn save_to(&mut self, id: u64, path: &Path) -> bool {
        if let Some(other) = self.tab_of(path).map(Tab::id).filter(|o| *o != id) {
            self.drop_tab(other);
        }
        let Some(doc) = self.doc_mut(id) else { return false };
        if let Err(error) = text_file::save(path, doc.buffer.text(), doc.encoding, doc.crlf) {
            self.status(error);
            return false;
        }
        let old = doc.path.clone();
        doc.set_path(std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned()));
        if let Some(old) = old {
            self.language.servers.closed(&old);
        }
        self.language_opened(id);
        self.load_git_base(id);
        self.write_doc(id)
    }

    /// Salva tudo o que tem lugar no disco. false quando algo ainda precisa de uma resposta.
    pub fn save_all(&mut self) -> bool {
        let dirty: Vec<u64> = self.docs().filter(|d| d.buffer.is_dirty()).map(|d| d.id).collect();
        for id in dirty {
            self.save_then(id, |_| {});
            if self.doc(id).is_some_and(|d| d.buffer.is_dirty()) {
                return false;
            }
        }
        true
    }

    // Criar, renomear e excluir

    pub fn create(&mut self, folder: PathBuf, is_folder: bool) {
        let (title, label) = if is_folder { ("Nova pasta", "Criar") } else { ("Novo arquivo", "Criar") };
        let body = format!("Em {}", if Some(&folder) == self.root.as_ref() { "na raiz do projeto".to_owned() } else { self.relative(&folder) });
        self.dialog = Some(
            Dialog::new(title, body.replace("Em na", "Na")).input("", |name| files::validate_name(name).map(Into::into)).button(label, move |app, name| {
                let made = if is_folder { files::create_folder(&folder, &name) } else { files::create_file(&folder, &name) };
                match made {
                    Ok(path) => {
                        app.tree.reveal(app.root.as_deref(), &path);
                        if !is_folder {
                            app.open_file(&path);
                        }
                        app.git.due = true;
                    }
                    Err(error) => app.status(error),
                }
            }),
        );
    }

    pub fn rename_path(&mut self, path: PathBuf) {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.dialog = Some(Dialog::new(format!("Renomear {name}"), "").input(name, |name| files::validate_name(name).map(Into::into)).button(
            "Renomear",
            move |app, name| match files::rename(&path, &name) {
                Ok(new) => {
                    app.paths_moved(&[(path.clone(), new.clone())]);
                    app.tree.reveal(app.root.as_deref(), &new);
                    app.git.due = true;
                }
                Err(error) => app.status(error),
            },
        ));
    }

    /// As abas seguem os arquivos que mudaram de lugar.
    fn paths_moved(&mut self, renames: &[(PathBuf, PathBuf)]) {
        let moved: Vec<(u64, PathBuf, PathBuf)> = self
            .tabs
            .iter()
            .filter_map(|t| {
                let old = t.path()?;
                let new = files::apply_renames(old, renames);
                (new != old).then(|| (t.id(), old.to_owned(), new))
            })
            .collect();
        for (id, old, new) in moved {
            self.move_tab(id, &old, new);
        }
        let closed = std::mem::take(&mut self.closed_breakpoints);
        self.closed_breakpoints = closed.into_iter().map(|(path, points)| (files::apply_renames(&path, renames), points)).collect();
    }

    fn move_tab(&mut self, id: u64, old: &Path, new: PathBuf) {
        for tab in &mut self.tabs {
            match tab {
                Tab::Text(doc) if doc.id == id => doc.set_path(new.clone()),
                Tab::Picture(picture) if picture.id == id => picture.path = new.clone(),
                _ => {}
            }
        }
        self.language.servers.closed(old);
        self.language.problems.remove(old);
        self.language_opened(id);
        self.load_git_base(id);
    }

    pub fn delete_path(&mut self, path: PathBuf) {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let what = if path.is_dir() { "A pasta e tudo o que está nela vão para a Lixeira." } else { "O arquivo vai para a Lixeira." };
        self.dialog = Some(Dialog::new(format!("Excluir {name}?"), what).button("Excluir", move |app, _| match files::move_to_trash(&path) {
            Ok(()) => {
                let gone: Vec<u64> = app.tabs.iter().filter(|t| t.path().is_some_and(|p| p.starts_with(&path)) && !t.dirty()).map(Tab::id).collect();
                gone.into_iter().for_each(|id| app.drop_tab(id));
                app.tree.refresh();
                app.git.due = true;
            }
            Err(error) => app.status(error),
        }));
    }

    // Mudanças de fora

    pub fn reload_doc(&mut self, id: u64) {
        let Some(path) = self.doc(id).and_then(|d| d.path.clone()) else { return };
        match text_file::load(&path) {
            Ok(loaded) => {
                if let Some(doc) = self.doc_mut(id) {
                    doc.reload(loaded);
                }
            }
            Err(error) => self.status(error),
        }
    }

    pub fn disk_changed(&mut self, batch: Batch) {
        let followed: Vec<(u64, PathBuf, PathBuf)> = self
            .tabs
            .iter()
            .filter_map(|t| {
                let path = t.path()?;
                let modified = if let Tab::Text(doc) = t { doc.modified } else { None };
                Some((t.id(), path.to_owned(), files::follow(path, modified, &batch.renames, &batch.created)?))
            })
            .collect();
        for (id, old, new) in followed {
            self.move_tab(id, &old, new);
        }
        let touched: Vec<u64> = self.tabs.iter().filter(|t| t.path().is_some_and(|p| batch.changed.contains(p))).map(Tab::id).collect();
        for id in touched {
            self.check_disk(id);
        }
        if let (Some(live), Some(root)) = (&self.live, &self.root) {
            let pages: Vec<&PathBuf> = batch.changed.iter().filter(|p| live::should_reload(root, p)).collect();
            if !pages.is_empty() {
                live.notify(pages.iter().all(|p| edit::extension(p) == "css"));
            }
        }
        if !batch.changed.is_empty() {
            self.tree.refresh();
            self.search.files = None;
        }
        self.git.due = true;
    }

    fn check_disk(&mut self, id: u64) {
        let ctx = self.ctx.clone();
        for tab in &mut self.tabs {
            if tab.id() != id {
                continue;
            }
            match tab {
                Tab::Picture(picture) => picture.reload(&ctx),
                Tab::Text(doc) => {
                    let Some(path) = doc.path.clone() else { return };
                    let Ok(modified) = std::fs::metadata(&path).and_then(|m| m.modified()) else {
                        // Apagado por fora: o texto continua aqui, e salvar cria o arquivo de novo.
                        doc.buffer.mark_unsaved();
                        return;
                    };
                    if doc.modified == Some(modified) {
                        return;
                    }
                    let Ok(loaded) = text_file::load(&path) else { return };
                    if loaded.text == doc.buffer.text() {
                        doc.modified = loaded.modified;
                        doc.buffer.mark_saved();
                        doc.changed_outside = false;
                    } else if doc.buffer.is_dirty() {
                        doc.changed_outside = true;
                        let name = doc.name();
                        return self.status(format!("{name} mudou no disco. Ao salvar, a Aurora pergunta qual versão manter."));
                    } else {
                        doc.reload(loaded);
                    }
                }
            }
            return;
        }
    }

    /// O que precisa acontecer com o tempo, e não por um clique.
    pub fn tick(&mut self) {
        // Um desligamento no meio do trabalho não leva as abas junto.
        if self.session_due {
            self.save_session();
        }
        if self.settings.auto_save && !self.is_blocked() {
            let ready: Vec<u64> = self
                .docs()
                .filter(|d| d.buffer.is_dirty() && d.path.as_deref().is_some_and(Path::exists) && !d.changed_outside)
                .filter(|d| d.edited_at.elapsed() >= AUTO_SAVE)
                .map(|d| d.id)
                .collect();
            for id in ready {
                // Uma falha não pode virar uma tentativa por quadro.
                if !self.write_doc(id)
                    && let Some(doc) = self.doc_mut(id)
                {
                    doc.edited_at = std::time::Instant::now() + Duration::from_secs(30);
                }
            }
            if self.docs().any(|d| d.buffer.is_dirty()) {
                self.ctx.request_repaint_after(Duration::from_millis(300));
            }
        }
        let moved: Vec<u64> = self.docs_mut().filter_map(|d| std::mem::take(&mut d.breakpoints_moved).then_some(d.id)).collect();
        if !moved.is_empty() {
            self.breakpoints_changed();
        }
        if std::mem::take(&mut self.git.due) {
            self.refresh_git();
        }
        self.sync_language();
        self.tick_search();
        self.tick_updates();
    }

    // Sessão

    pub fn save_session(&mut self) {
        self.session_due = false;
        let Some(root) = self.root.clone() else { return };
        let files = self
            .tabs
            .iter()
            .filter_map(|t| {
                let (caret, scroll) = if let Tab::Text(doc) = t { (doc.buffer.caret, doc.scroll.y) } else { (0, 0.0) };
                Some(SessionFile { path: t.path()?.to_owned(), caret, scroll })
            })
            .collect();
        let session = Session { files, active: self.active_path(), breakpoints: self.all_breakpoints(), watches: self.debug.watches.clone() };
        self.settings.sessions.insert(root, session);
        self.save_settings();
    }

    fn restore_session(&mut self) {
        let Some(session) = self.root.as_ref().and_then(|root| self.settings.sessions.get(root)).cloned() else { return };
        self.closed_breakpoints = session.breakpoints;
        self.debug.watches = session.watches;
        for file in session.files {
            if file.path.is_file()
                && self.open_file(&file.path)
                && let Some(doc) = self.active_mut()
            {
                doc.buffer.move_to(file.caret, false);
                doc.scroll = vec2(0.0, file.scroll);
            }
        }
        if let Some(path) = session.active.filter(|p| self.tab_of(p).is_some()) {
            self.open_file(&path);
        }
        self.status = None;
    }

    // Navegador

    pub fn is_web_page(&self) -> bool {
        self.active().and_then(|d| d.path.as_deref()).is_some_and(|p| matches!(edit::extension(p).as_str(), "html" | "htm" | "php"))
    }

    pub fn open_in_browser(&mut self) {
        let Some(file) = self.active().and_then(|d| d.path.clone()).filter(|_| self.is_web_page()) else {
            return self.status("Abra um arquivo .html ou .php para ver no navegador.");
        };
        let root = self.root.clone().filter(|r| file.starts_with(r)).unwrap_or_else(|| file.parent().unwrap_or(&file).to_owned());
        let Some((source, path)) = self.browser_target(&file, &root) else {
            return self.status("Para ver uma página PHP, clique em Executar primeiro.");
        };
        let live = self.open_page(source, &path);
        let dirty = self.active().is_some_and(|d| d.buffer.is_dirty());
        if dirty {
            self.status("O navegador mostra o que está salvo. Salve com Ctrl S para ver as mudanças.");
        } else if live {
            self.status("Aberto no navegador. A página recarrega quando você salvar.");
        }
    }

    fn browser_target(&self, file: &Path, root: &Path) -> Option<(live::Source, String)> {
        // Numa pasta com index.php, a página é sempre ela: um .php avulso costuma ser só uma parte.
        let page = if run::is_php(file) && root.join("index.php").is_file() { root } else { file };
        if let Some((command, site)) = self.running_site() {
            let path = if run::is_php(file) {
                run::site_page_path(&command, &self.working_folder(), Some(file))
            } else {
                run::url_path(&run::served_root(&command, &self.working_folder()), file).unwrap_or_else(|| "/".into())
            };
            return Some((live::Source::Server(site), path));
        }
        if let Some(apache) = live::Apache::running()
            && let Some(path) = run::url_path(&apache.root, page)
        {
            return Some((live::Source::Server(apache.origin), path));
        }
        if run::is_php(file) {
            return None;
        }
        Some((live::Source::Folder(root.to_owned()), run::url_path(root, file).unwrap_or_else(|| "/".into())))
    }

    /// Abre a página pelo servidor da Aurora, que recarrega. Devolve se a recarga está valendo.
    pub fn open_page(&mut self, source: live::Source, path: &str) -> bool {
        let direct = match &source {
            live::Source::Server(origin) => format!("{origin}{path}"),
            live::Source::Folder(folder) => format!("file://{}{path}", folder.display()),
        };
        if !self.settings.live_reload {
            self.open_url(&direct);
            return false;
        }
        match &self.live {
            Some(live) => live.set_source(source),
            None => self.live = live::LiveServer::start(live::FIRST_PORT, source),
        }
        match self.live.as_ref().map(live::LiveServer::origin) {
            Some(origin) => {
                self.open_url(&format!("{origin}{path}"));
                true
            }
            None => {
                self.open_url(&direct);
                self.status("A Aurora não conseguiu ligar a recarga: a página abriu sem recarregar sozinha.");
                false
            }
        }
    }

    /// Ouve os arquivos que outras aberturas da Aurora mandam para esta janela.
    pub fn listen(&mut self, listener: instance::Listener) {
        let mail = self.mail.clone();
        std::thread::spawn(move || {
            for stream in listener.listener.incoming().flatten() {
                let paths = instance::receive(stream);
                mail.send(move |app| {
                    app.open_paths(&paths);
                    app.ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Minimized(false));
                    app.ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Focus);
                });
            }
        });
    }

    /// Troca o texto todo de um arquivo, aberto ou não. Usado pelo substituir e pelo renomear.
    pub fn apply_text(&mut self, path: &Path, edits: &[edit::Edit]) -> Result<(), String> {
        if let Some(doc) = self.doc_of_mut(path) {
            doc.apply(edits, None, Kind::Other);
            return Ok(());
        }
        let loaded = text_file::load(path)?;
        let mut text = loaded.text;
        for edit in edits.iter().rev() {
            text.replace_range(edit.range.clone(), &edit.text);
        }
        text_file::save(path, &text, loaded.encoding, loaded.crlf).map(drop)
    }
}
