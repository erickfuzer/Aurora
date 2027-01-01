//! O painel do Git: mudanças, commit, histórico, comparação lado a lado e conflitos.

use super::app::{App, Dialog, Side as Panel, region};
use super::icons::{self, Icon};
use super::palette::{Entry, Palette};
use super::{theme, widgets};
use crate::core::diff::{self, Row};
use crate::core::edit::Edit;
use crate::core::git::{self, Commit, FileChange, Git, Kind, Side, Snapshot};
use crate::core::{files, process, text_file};
use crate::editor::buffer::Buffer;
use crate::editor::syntax::{self, Highlighter};
use crate::editor::view::{self, Reveal};
use eframe::egui::{self, Align2, Color32, Id, Rect, Sense, Stroke, Ui, pos2, vec2};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const PAGE: usize = 50;
const MAX_DIFF: usize = 2_000_000;

#[derive(Default)]
pub struct GitPanel {
    pub snapshot: Option<Snapshot>,
    /// Já se sabe se a pasta usa Git?
    known: bool,
    pub due: bool,
    loading: bool,
    history: bool,
    message: String,
    unchecked: HashSet<String>,
    pub notice: String,
    commits: Vec<Commit>,
    more: bool,
    log_loading: bool,
    log_head: Option<String>,
    opened: Option<(String, Vec<FileChange>)>,
    pub diff: Option<Diff>,
    marks: HashMap<PathBuf, Kind>,
    folders: HashSet<PathBuf>,
    focus_message: bool,
}

impl GitPanel {
    pub fn opened(&mut self) {
        self.due = true;
        self.focus_message = true;
    }

    /// A letra e a cor de um item da lista de arquivos.
    pub fn mark_of(&self, path: &Path, folder: bool) -> (&'static str, Option<Color32>) {
        if folder {
            return if self.folders.contains(path) { ("•", Some(theme::current().function)) } else { ("", None) };
        }
        self.marks.get(path).map_or(("", None), |kind| (kind.letter(), Some(kind_color(*kind))))
    }
}

fn kind_color(kind: Kind) -> Color32 {
    let p = theme::current();
    match kind {
        Kind::Added | Kind::Untracked => p.string,
        Kind::Deleted | Kind::Conflict => p.error,
        _ => p.function,
    }
}

struct Text {
    buffer: Buffer,
    highlighter: Option<Highlighter>,
}

impl Text {
    fn new(path: &Path, text: String) -> Self {
        let buffer = Buffer::new(text);
        let highlighter = syntax::highlight_all(path, &buffer, Duration::from_millis(400));
        Self { buffer, highlighter }
    }
}

/// Dois textos lado a lado.
pub struct Diff {
    title: String,
    path: PathBuf,
    labels: [&'static str; 2],
    sides: [Text; 2],
    rows: Vec<Row>,
    /// Onde começa cada trecho diferente, para andar entre eles.
    blocks: Vec<usize>,
    block: usize,
    x: f32,
    jump: Option<usize>,
    openable: bool,
    /// O arquivo com as marcas de conflito, como estava ao comparar.
    conflict: Option<(String, Vec<usize>)>,
}

impl Diff {
    fn new(title: String, path: PathBuf, labels: [&'static str; 2], old: String, new: String) -> Self {
        let (a, b) = (diff::lines(&old), diff::lines(&new));
        let rows = diff::align(a.len(), b.len(), &diff::compare(&a, &b));
        let blocks: Vec<usize> = (0..rows.len()).filter(|i| rows[*i].changed && (*i == 0 || !rows[i - 1].changed)).collect();
        let sides = [Text::new(&path, old), Text::new(&path, new)];
        Self { title, jump: blocks.first().copied(), openable: path.is_file(), path, labels, sides, rows, blocks, block: 0, x: 0.0, conflict: None }
    }
}

/// A janelinha que mostra como um trecho era antes.
pub struct Before {
    id: u64,
    line: usize,
    text: String,
    added: usize,
    opened: bool,
}

impl App {
    pub fn git_client(&self) -> Option<Git> {
        self.git.snapshot.as_ref().map(|s| Git::new(&s.top))
    }

    pub fn refresh_git(&mut self) {
        let Some(root) = self.root.clone() else { return };
        if self.git.loading {
            // Uma consulta por vez: a próxima sai quando esta voltar.
            self.git.due = true;
            return;
        }
        self.git.loading = true;
        let asked = root.clone();
        self.mail.work(move || Git::new(&root).snapshot(), move |app, snapshot| {
            app.git.loading = false;
            if app.root.as_ref() == Some(&asked) {
                app.git_arrived(snapshot);
            }
        });
    }

    fn git_arrived(&mut self, snapshot: Option<Snapshot>) {
        let head = |s: &Option<Snapshot>| s.as_ref().and_then(|s| s.status.head.clone());
        let moved = head(&self.git.snapshot) != head(&snapshot) || !self.git.known;
        self.git.known = true;
        self.git.marks.clear();
        self.git.folders.clear();
        if let Some(snapshot) = &snapshot {
            for change in &snapshot.status.changes {
                let path = snapshot.top.join(&change.path);
                for folder in path.ancestors().skip(1).take_while(|f| f.starts_with(&snapshot.top) && *f != snapshot.top) {
                    self.git.folders.insert(folder.to_owned());
                }
                self.git.marks.insert(path, change.kind);
            }
            let names: HashSet<&str> = snapshot.status.changes.iter().map(|c| c.path.as_str()).collect();
            self.git.unchecked.retain(|p| names.contains(p.as_str()));
        }
        self.git.snapshot = snapshot;
        if moved {
            let ids: Vec<u64> = self.docs().map(|d| d.id).collect();
            ids.into_iter().for_each(|id| self.load_git_base(id));
        }
        if self.git.history && self.panel == Panel::Git {
            self.load_log(false);
        }
    }

    /// Busca o texto do último commit, para as marcas na margem.
    pub fn load_git_base(&mut self, id: u64) {
        let Some(snapshot) = &self.git.snapshot else { return };
        let Some(path) = self.doc(id).and_then(|d| d.path.clone()) else { return };
        let Ok(relative) = path.strip_prefix(&snapshot.top) else { return };
        let relative = relative.to_string_lossy().into_owned();
        // Renomeado depois do último commit: compara com o nome antigo.
        let source = snapshot.status.changes.iter().find(|c| c.path == relative).and_then(|c| c.original.clone()).unwrap_or(relative);
        let git = Git::new(&snapshot.top);
        self.mail.work(
            move || git.show("HEAD", &source).and_then(|bytes| text_file::text_of(&bytes)).map(Arc::from),
            move |app, base: Option<Arc<str>>| {
                if let Some(doc) = app.doc_mut(id) {
                    doc.set_base(base);
                }
            },
        );
    }

    // Commit

    fn commit(&mut self) {
        let Some(snapshot) = &self.git.snapshot else { return };
        let message = self.git.message.trim().to_owned();
        if message.is_empty() {
            self.git.focus_message = true;
            return self.git.notice = "Escreva uma mensagem para o commit.".into();
        }
        let chosen: Vec<FileChange> = snapshot.status.changes.iter().filter(|c| !self.git.unchecked.contains(&c.path)).cloned().collect();
        if chosen.is_empty() && !snapshot.merging {
            return self.git.notice = "Marque ao menos um arquivo.".into();
        }
        if snapshot.merging && chosen.len() < snapshot.status.changes.len() {
            return self.git.notice = "Durante um merge, o commit precisa levar todos os arquivos.".into();
        }
        for change in chosen.iter().filter(|c| c.kind == Kind::Conflict) {
            let text = std::fs::read(snapshot.top.join(&change.path)).unwrap_or_default();
            if text.split(|b| *b == b'\n').any(|line| line.starts_with(b"<<<<<<< ") || line.starts_with(b">>>>>>> ")) {
                return self.git.notice = format!("{} ainda tem marcas de conflito (<<<<<<<). Resolva antes do commit.", change.path);
            }
        }
        let (top, merging) = (snapshot.top.clone(), snapshot.merging);
        let dirty = self.docs().any(|d| d.buffer.is_dirty() && chosen.iter().any(|c| d.path.as_ref() == Some(&top.join(&c.path))));
        if dirty && !self.save_all() {
            return;
        }
        self.with_identity(move |app| {
            app.git.notice = "Fazendo commit…".into();
            let git = Git::new(&top);
            app.mail.work(move || git.commit(&message, &chosen, merging), |app, done| {
                match done {
                    Ok(_) => {
                        app.git.message.clear();
                        app.git.notice = "Commit feito.".into();
                    }
                    Err(error) => app.git.notice = error,
                }
                app.refresh_git();
            });
        });
    }

    /// O Git exige um nome e um e-mail. Sem eles, pergunta uma vez e guarda.
    fn with_identity(&mut self, then: impl FnOnce(&mut App) + 'static) {
        let Some(git) = self.git_client() else { return };
        if git.config("user.name").is_none() {
            let body = "Este nome aparece no histórico e, se você publicar o projeto, fica público.";
            let check = |v: &str| v.trim().is_empty().then(|| "Digite um nome.".to_owned());
            self.dialog = Some(Dialog::new("Como assinar seus commits?", body).input("", check).button("Continuar", move |app, name| {
                match git.set_global("user.name", name.trim()) {
                    Ok(_) => app.with_identity(then),
                    Err(error) => app.git.notice = error,
                }
            }));
        } else if git.config("user.email").is_none() {
            let body = "Ele também fica público se você publicar. No GitHub dá para usar um endereço noreply, em Settings, Emails.";
            let check = |v: &str| (!v.contains('@')).then(|| "Digite um e-mail.".to_owned());
            self.dialog = Some(Dialog::new("Qual e-mail usar nos commits?", body).input("", check).button("Salvar", move |app, email| {
                match git.set_global("user.email", email.trim()) {
                    Ok(_) => then(app),
                    Err(error) => app.git.notice = error,
                }
            }));
        } else {
            then(self);
        }
    }

    fn discard(&mut self, change: FileChange) {
        let Some(top) = self.git.snapshot.as_ref().map(|s| s.top.clone()) else { return };
        let fresh = matches!(change.kind, Kind::Untracked | Kind::Added);
        let body = match change.kind {
            Kind::Deleted => "O arquivo volta como estava no último commit.",
            _ if fresh => "O arquivo é novo, sem versão no último commit. Ele vai para a Lixeira.",
            _ => "O arquivo volta como estava no último commit. A versão de agora vai para a Lixeira.",
        };
        self.dialog = Some(Dialog::new(format!("Descartar as mudanças em {}?", change.path), body).button("Descartar", move |app, _| {
            let path = top.join(&change.path);
            if path.exists() && files::move_to_trash(&path).is_err() {
                app.git.notice = "Não foi possível mover o arquivo para a Lixeira.".into();
                return;
            }
            if let Err(error) = Git::new(&top).discard(&change) {
                app.git.notice = error;
            }
            app.git.diff = None;
            let id = app.tab_of(&path).map(super::app::Tab::id);
            if let Some(id) = id {
                if path.exists() { app.reload_doc(id) } else { app.drop_tab(id) }
            }
            app.tree.refresh();
            app.refresh_git();
        }));
    }

    // Enviar e receber

    fn can_start_git(&mut self) -> bool {
        let free = !self.capsule.is_running();
        if !free {
            self.git.notice = "Pare o programa em execução antes.".into();
        }
        free
    }

    pub fn push(&mut self) {
        let Some(snapshot) = self.git.snapshot.clone().filter(|_| self.can_start_git()) else { return };
        if snapshot.status.head.is_none() {
            return self.git.notice = "Faça um commit antes de enviar.".into();
        }
        let Some(remote) = snapshot.remotes.first() else {
            let body = "Cole o endereço do repositório, como https://github.com/voce/projeto.git";
            self.dialog = Some(Dialog::new("Para onde enviar?", body).input("", check_url).button("Conectar", move |app, url| {
                match Git::new(&snapshot.top).add_remote(url.trim()) {
                    Ok(_) => app.push_with("git push -u origin HEAD".into()),
                    Err(error) => app.git.notice = error,
                }
            }));
            return;
        };
        if snapshot.status.upstream.is_some() {
            self.push_with("git push".into());
        } else if git::is_safe_ref(remote) {
            self.push_with(format!("git push -u {remote} HEAD"));
        } else {
            self.git.notice = "O nome deste remoto não é seguro para enviar por aqui.".into();
        }
    }

    fn push_with(&mut self, command: String) {
        let then = |app: &mut App, code: i32| {
            app.refresh_git();
            if code == 0 {
                app.git.notice = "Enviado.".into();
                return;
            }
            app.git.notice = "O Git não conseguiu concluir. Veja a saída no terminal.".into();
            // Só explica quando o motivo é mesmo esse: falta de permissão não se resolve com Receber.
            let Some(git) = app.git_client() else { return };
            app.mail.work(
                move || git.fetch_quietly().ok().and_then(|_| git.snapshot()).is_some_and(|s| s.status.behind > 0),
                |app, behind| {
                    if behind {
                        app.git.notice = "O repositório remoto tem commits novos. Clique em Receber e depois em Enviar.".into();
                        app.refresh_git();
                    }
                },
            );
        };
        self.start_task(&command, None, &[], Some(Box::new(then)));
    }

    pub fn pull(&mut self) {
        let Some(snapshot) = self.git.snapshot.clone().filter(|_| self.can_start_git()) else { return };
        // Receber mexe nos arquivos do disco, então o que está só na tela vai para lá antes.
        let dirty: Vec<u64> = self.docs().filter(|d| d.path.is_some() && d.buffer.is_dirty()).map(|d| d.id).collect();
        if dirty.into_iter().any(|id| !self.write_doc(id)) {
            return;
        }
        if snapshot.status.upstream.is_some() {
            return self.pull_with("git pull --no-rebase --no-edit", "Atualizado.");
        }
        // Um branch sem ligação só recebe o de mesmo nome: um branch novo nunca recebe o main sem a pessoa pedir.
        const UNLINKED: &str = "Este branch ainda não está ligado ao remoto. Envie primeiro.";
        let (Some(remote), Some(branch)) = (snapshot.remotes.first().cloned(), snapshot.status.branch.clone()) else {
            return self.git.notice = UNLINKED.into();
        };
        if !git::is_safe_ref(&remote) || !git::is_safe_ref(&branch) {
            return self.git.notice = UNLINKED.into();
        }
        self.git.notice = "Consultando o repositório remoto…".into();
        let command = format!("git pull --no-rebase --no-edit --allow-unrelated-histories {remote} {branch}");
        let git = Git::new(&snapshot.top);
        self.mail.work(move || git.remote_has_branch(&remote, &branch), move |app, exists| {
            if !exists {
                return app.git.notice = UNLINKED.into();
            }
            app.git.notice.clear();
            app.with_identity(move |app| app.pull_with(&command, "Recebido. Agora clique em Enviar."));
        });
    }

    fn pull_with(&mut self, command: &str, success: &'static str) {
        let then = move |app: &mut App, code: i32| {
            app.git.notice = if code == 0 { success } else { "O Git não conseguiu concluir. Veja a saída no terminal." }.into();
            app.tree.refresh();
            app.refresh_git();
        };
        self.start_task(command, None, &[], Some(Box::new(then)));
    }

    pub fn change_remote(&mut self) {
        let Some((git, remote)) = self.git_client().zip(self.git.snapshot.as_ref().and_then(|s| s.remotes.first().cloned())) else { return };
        let current = git.remote_url(&remote).unwrap_or_default();
        let body = "Cole o endereço novo, como https://github.com/voce/projeto.git";
        self.dialog = Some(Dialog::new("Trocar o endereço do remoto", body).input(current, check_url).button("Trocar", move |app, url| {
            app.git.notice = match git.set_remote_url(&remote, url.trim()) {
                Ok(_) => "Endereço trocado. Agora clique em Enviar.".into(),
                Err(error) => error,
            };
            app.refresh_git();
        }));
    }

    // Branches

    pub fn open_branches(&mut self) {
        let Some(git) = self.git_client() else { return };
        let current = self.git.snapshot.as_ref().and_then(|s| s.status.branch.clone());
        let mut entries = vec![Entry::new("Criar branch", "", Icon::Plus, App::create_branch)];
        for branch in git.branches() {
            let here = Some(&branch) == current.as_ref();
            let name = branch.clone();
            entries.push(Entry::new(branch, if here { "atual" } else { "" }, Icon::Git, move |app| {
                if !here {
                    app.change_branch(move |git| git.switch(&name));
                }
            }));
        }
        self.palette = Some(Palette::list("Trocar de branch", entries));
    }

    pub fn create_branch(&mut self) {
        let body = "O branch nasce a partir do ponto atual, e você passa a trabalhar nele.";
        let check = |v: &str| (!git::is_safe_ref(v.trim())).then(|| "Use letras, números, - e /, sem espaços.".to_owned());
        self.dialog = Some(Dialog::new("Criar branch", body).input("", check).button("Criar", |app, name| {
            app.change_branch(move |git| git.create_branch(name.trim()));
        }));
    }

    fn change_branch(&mut self, act: impl FnOnce(&Git) -> git::Done + Send + 'static) {
        let Some(git) = self.git_client() else { return };
        let dirty: Vec<u64> = self.docs().filter(|d| d.path.is_some() && d.buffer.is_dirty()).map(|d| d.id).collect();
        if dirty.into_iter().any(|id| !self.write_doc(id)) {
            return;
        }
        self.mail.work(move || act(&git), |app, done| {
            if let Err(error) = done {
                app.status(error);
            }
            app.tree.refresh();
            app.refresh_git();
        });
    }

    // Histórico

    pub fn open_history(&mut self) {
        self.panel = Panel::Git;
        self.git.history = true;
        self.load_log(false);
    }

    fn load_log(&mut self, more: bool) {
        let Some(snapshot) = &self.git.snapshot else { return };
        let head = snapshot.status.head.clone();
        if head.is_none() {
            self.git.commits.clear();
            self.git.more = false;
            return;
        }
        if self.git.log_loading || (!more && self.git.log_head == head) {
            return;
        }
        self.git.log_loading = true;
        let skip = if more { self.git.commits.len() } else { 0 };
        let git = Git::new(&snapshot.top);
        self.mail.work(move || git.log(skip, PAGE), move |app, log| {
            app.git.log_loading = false;
            match log {
                Ok(list) => {
                    app.git.commits.truncate(skip);
                    app.git.more = list.len() == PAGE;
                    app.git.commits.extend(list);
                    app.git.log_head = head;
                }
                Err(_) => app.git.notice = "Não foi possível ler o histórico.".into(),
            }
        });
    }

    fn open_commit(&mut self, commit: Commit) {
        if self.git.opened.as_ref().is_some_and(|(oid, _)| *oid == commit.oid) {
            self.git.opened = None;
            return;
        }
        let Some(git) = self.git_client() else { return };
        self.mail.work(move || (git.commit_changes(&commit), commit.oid), |app, (changes, oid)| match changes {
            Ok(changes) => app.git.opened = Some((oid, changes)),
            Err(_) => app.git.notice = "Não foi possível ler os arquivos deste commit.".into(),
        });
    }

    // Comparar

    /// `commit` vazio compara o disco com o último commit.
    fn open_diff(&mut self, change: FileChange, commit: Option<Commit>) {
        let Some(top) = self.git.snapshot.as_ref().map(|s| s.top.clone()) else { return };
        let path = top.join(&change.path);
        let now = self.docs().find(|d| d.path.as_ref() == Some(&path)).map(|d| d.buffer.text().to_owned());
        self.git.notice.clear();
        self.mail.work(
            move || {
                let git = Git::new(&top);
                let source = change.original.clone().unwrap_or_else(|| change.path.clone());
                let title = change.original.as_ref().map_or_else(|| change.path.clone(), |old| format!("{old} → {}", change.path));
                let path = top.join(&change.path);
                // Um arquivo que não existia é um texto vazio. Um binário não tem texto nenhum.
                let text = |bytes: Option<Vec<u8>>| bytes.map_or(Some(String::new()), |b| text_file::text_of(&b));
                if change.kind == Kind::Conflict && commit.is_none() {
                    let marked = now.or_else(|| text(std::fs::read(&path).ok()))?;
                    let sides = git::conflict_sides(&marked)?;
                    let starts = sides.starts.clone();
                    let mut diff = Diff::new(title, path, ["O meu", "O recebido"], sides.mine, sides.received);
                    let rows = starts.iter().map(|(a, b)| diff.rows.iter().position(|r| r.left == Some(*a) || r.right == Some(*b)).unwrap_or(0)).collect();
                    diff.conflict = Some((marked, rows));
                    return Some(diff);
                }
                let (labels, old, new) = match &commit {
                    Some(commit) => {
                        let old = commit.parent.as_ref().and_then(|parent| git.show(parent, &source));
                        (["Antes", "Neste commit"], text(old)?, text(git.show(&commit.oid, &change.path))?)
                    }
                    None => (["Último commit", "Agora"], text(git.show("HEAD", &source))?, now.or_else(|| text(std::fs::read(&path).ok()))?),
                };
                (old.len().max(new.len()) <= MAX_DIFF).then(|| Diff::new(title, path, labels, old, new))
            },
            |app, diff| match diff {
                Some(diff) => app.git.diff = Some(diff),
                None => app.git.notice = "Este arquivo é grande demais ou binário e não pode ser comparado.".into(),
            },
        );
    }

    fn resolve(&mut self, side: Side, only: Option<usize>) {
        let Some(diff) = &self.git.diff else { return };
        let Some((marked, rows)) = &diff.conflict else { return };
        let path = diff.path.clone();
        let now = self.docs().find(|d| d.path.as_ref() == Some(&path)).map(|d| d.buffer.text().to_owned());
        let now = now.or_else(|| text_file::load(&path).ok().map(|l| l.text));
        if now.as_ref() != Some(marked) {
            self.git.diff = None;
            return self.git.notice = "As marcas de conflito deste arquivo mudaram. Edite à mão ou clique nele de novo.".into();
        }
        let Some(text) = git::resolve_conflict(marked, side, only) else { return };
        let left = if only.is_some() { rows.len() - 1 } else { 0 };
        let whole = [Edit::new(0..marked.len(), text)];
        if self.tab_of(&path).is_none() {
            self.open_file(&path);
        }
        if let Err(error) = self.apply_text(&path, &whole) {
            return self.git.notice = error;
        }
        let id = self.tab_of(&path).map(super::app::Tab::id);
        if let Some(id) = id {
            self.write_doc(id);
        }
        let kept = match side {
            Side::Mine => "ficou o seu",
            Side::Received => "ficou o recebido",
            Side::Both => "ficaram os dois",
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.git.diff = None;
        self.git.notice = match left {
            0 => format!("{name}: {kept}. Confira e faça o commit. Ctrl Z desfaz."),
            1 => format!("{name}: {kept}. Falta 1 conflito neste arquivo."),
            n => format!("{name}: {kept}. Faltam {n} conflitos neste arquivo."),
        };
        if left > 0 {
            let change = self.git.snapshot.as_ref().and_then(|s| s.status.changes.iter().find(|c| s.top.join(&c.path) == path).cloned());
            if let Some(change) = change {
                let notice = self.git.notice.clone();
                self.open_diff(change, None);
                self.git.notice = notice;
            }
        }
    }

    // Trechos mudados no editor

    pub fn show_before(&mut self, line: usize) {
        let Some(doc) = self.active_mut() else { return };
        doc.refresh(0);
        let count = doc.buffer.line_count();
        let found = diff::change_at(&doc.changes, line, count).zip(doc.base.clone());
        let Some((index, base)) = found else { return self.status("Nada mudou nesta linha desde o último commit.") };
        let change = &doc.changes[index];
        let text = diff::lines(&base)[change.old.clone()].concat();
        let before = Before { id: doc.id, line: change.new.start.min(count - 1), text, added: change.new.len(), opened: false };
        self.before = Some(before);
    }

    pub fn move_to_change(&mut self, forward: bool) {
        let side = self.side;
        let Some(doc) = self.active_mut() else { return };
        doc.refresh(0);
        let line = doc.buffer.line_of(doc.buffer.caret);
        let starts = doc.changes.iter().map(|c| c.new.start);
        let next = if forward { starts.clone().find(|l| *l > line).or(starts.clone().next()) } else { starts.clone().rfind(|l| *l < line).or(starts.clone().last()) };
        let Some(next) = next else { return self.status("Nada mudou neste arquivo desde o último commit.") };
        let at = doc.buffer.line_range(next.min(doc.buffer.line_count() - 1)).start;
        doc.buffer.move_to(at, false);
        self.panes[side].reveal = Reveal::Center;
    }

    pub fn revert_selection(&mut self) {
        let Some(doc) = self.active_mut() else { return };
        let range = doc.buffer.selection();
        let count = doc.revert_lines(doc.buffer.line_of(range.start), doc.buffer.line_of(range.end));
        self.status(match count {
            0 => "A seleção não pega nenhum trecho alterado. As faixas coloridas na margem mostram onde estão.".into(),
            1 => "Trecho de volta como no último commit. Salve para gravar, ou Ctrl Z para desfazer.".to_owned(),
            n => format!("{n} trechos de volta como no último commit. Salve para gravar, ou Ctrl Z para desfazer."),
        });
    }

    pub fn before_view(&mut self, ui: &mut Ui) {
        let Some(before) = &self.before else { return };
        let p = theme::current();
        let pane = &self.panes[self.side];
        let Some(doc) = self.doc(before.id).filter(|_| pane.doc == Some(before.id)) else { return self.before = None };
        let typing = self.typing();
        let style = self.editor_style(&typing, None);
        let at = view::place(ui, pane, doc, &style, doc.buffer.line_range(before.line).start);
        let (mut undo, mut close) = (false, false);
        let area = egui::Area::new(Id::unique("como-era")).order(egui::Order::Foreground).fixed_pos(at + vec2(0.0, 4.0)).constrain_to(self.sheet.shrink(8.0));
        let response = area.show(ui.ctx(), |ui| {
            widgets::pop_frame().show(ui, |ui| {
                ui.set_width(460f32.min(self.sheet.width() - 40.0));
                ui.horizontal(|ui| {
                    let title = if before.text.is_empty() { "Este trecho é novo" } else { "Como era no último commit" };
                    ui.label(egui::RichText::new(title).font(theme::font(theme::MEDIUM, 12.5)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = widgets::icon_button(ui, Icon::Close, 11.0, "Fechar").clicked();
                        undo = widgets::link(ui, if before.added == 0 { "Trazer de volta" } else { "Desfazer" }, p.accent).clicked();
                    });
                });
                if !before.text.is_empty() {
                    egui::ScrollArea::both().max_height(220.0).show(ui, |ui| {
                        ui.add(egui::Label::new(egui::RichText::new(before.text.trim_end_matches('\n')).font(theme::mono(12.5))).extend().selectable(true));
                    });
                }
            });
        });
        let outside = before.opened && ui.input(|i| i.pointer.any_pressed()) && !response.response.contains_pointer();
        let line = before.line;
        if undo {
            self.edit(|doc| {
                doc.revert_lines(line, line);
            });
            self.before = None;
        } else if close || outside || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.before = None;
        } else if let Some(before) = &mut self.before {
            before.opened = true;
        }
    }

    // Desenho

    pub fn git_view(&mut self, ui: &mut Ui) {
        let p = theme::current();
        ui.spacing_mut().item_spacing.y = 4.0;
        let Some(snapshot) = self.git.snapshot.clone() else { return self.no_git(ui) };
        ui.horizontal(|ui| {
            ui.set_height(28.0);
            if widgets::link(ui, &snapshot.branch_label(), p.ink).on_hover_text("Trocar de branch").clicked() {
                self.open_branches();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if widgets::icon_button(ui, Icon::Close, 11.0, "Fechar o Git").clicked() {
                    self.toggle_git();
                }
                let label = |name: &str, count: u32| if count > 0 { format!("{name} {count}") } else { name.to_owned() };
                if widgets::link(ui, &label("Enviar", snapshot.status.ahead), p.accent).on_hover_text("git push").clicked() {
                    self.push();
                }
                if widgets::link(ui, &label("Receber", snapshot.status.behind), p.accent).on_hover_text("git pull").clicked() {
                    self.pull();
                }
            });
        });
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing.x = 2.0;
            let count = snapshot.status.changes.len();
            let changes = if count > 0 { format!("Mudanças {count}") } else { "Mudanças".into() };
            if widgets::tab(ui, &changes, !self.git.history, p.ink, p.muted, p.tint).clicked() {
                self.git.history = false;
            }
            if widgets::tab(ui, "Histórico", self.git.history, p.ink, p.muted, p.tint).clicked() {
                self.open_history();
            }
        });
        if self.git.history {
            self.history_view(ui);
        } else {
            self.changes_view(ui, &snapshot);
        }
    }

    fn no_git(&mut self, ui: &mut Ui) {
        let p = theme::current();
        ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
            if widgets::icon_button(ui, Icon::Close, 11.0, "Fechar o Git").clicked() {
                self.toggle_git();
            }
        });
        if !self.git.known && self.root.is_some() {
            return;
        }
        let installed = process::which("git").is_some();
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            let title = match (self.root.is_some(), installed) {
                (false, _) => "Abra uma pasta para usar o Git",
                (_, true) => "Esta pasta não usa Git",
                _ => "O Git não está instalado",
            };
            ui.label(egui::RichText::new(title).font(theme::font(theme::SEMIBOLD, 14.0)));
            ui.label(egui::RichText::new("O Git guarda o histórico do projeto e permite publicar no GitHub.").color(p.muted).size(12.5));
            ui.add_space(8.0);
            let Some(root) = self.root.clone() else { return };
            if installed && widgets::primary(ui, "Iniciar repositório", true, None).clicked() {
                if let Err(error) = Git::new(&root).init() {
                    self.status(error);
                }
                self.refresh_git();
            }
            if !installed && widgets::primary(ui, "Instalar o Git", true, None).clicked() {
                self.offer_install("Instalar o Git?", "O Git guarda o histórico do projeto.", "sudo pacman -S --needed git".into(), |app, _| app.refresh_git());
            }
        });
    }

    fn changes_view(&mut self, ui: &mut Ui, snapshot: &Snapshot) {
        let p = theme::current();
        let mut submit = false;
        widgets::field_frame().show(ui, |ui| {
            let hint = egui::RichText::new("Mensagem do commit").color(p.faint);
            let editor = egui::TextEdit::multiline(&mut self.git.message).hint_text(hint).frame(egui::Frame::NONE).font(theme::ui(13.0)).desired_width(f32::INFINITY).desired_rows(2);
            let response = ui.add(editor);
            if std::mem::take(&mut self.git.focus_message) {
                response.request_focus();
            }
            submit = response.has_focus() && ui.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Enter));
        });
        let width = ui.available_width();
        if widgets::primary(ui, "Fazer commit", true, Some(width)).on_hover_text("Ctrl Enter na mensagem").clicked() || submit {
            self.commit();
        }
        if snapshot.in_conflict() {
            let text = "Há conflitos: os arquivos com ! mudaram dos dois lados. Clique em cada um, escolha o que fica e depois faça o commit.";
            ui.add(egui::Label::new(egui::RichText::new(text).color(p.error).size(12.0)).wrap());
        }
        if !self.git.notice.is_empty() {
            ui.add(egui::Label::new(egui::RichText::new(&self.git.notice).color(p.muted).size(12.0)).wrap());
        }
        ui.add_space(6.0);
        if snapshot.status.changes.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(20.0);
                ui.label(egui::RichText::new("Nenhuma mudança desde o último commit.").color(p.muted).size(12.5));
            });
            return;
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        let (mut open, mut discard) = (None, None);
        let changes = &snapshot.status.changes;
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, 26.0, changes.len(), |ui, range| {
            for change in &changes[range] {
                let shown = self.git.diff.as_ref().is_some_and(|d| d.path == snapshot.top.join(&change.path));
                let (row, response) = change_row(ui, change, shown, 30.0, 52.0);
                let check = Rect::from_center_size(row.left_center() + vec2(14.0, 0.0), vec2(13.0, 13.0));
                let on = !self.git.unchecked.contains(&change.path);
                if widgets::checkbox(ui, check, on, response.id.with("marca"), &format!("Incluir {} no commit", change.path)).clicked() && !self.git.unchecked.remove(&change.path) {
                    self.git.unchecked.insert(change.path.clone());
                }
                let undo = Rect::from_center_size(row.right_center() - vec2(32.0, 0.0), vec2(22.0, 22.0));
                let undone = ui.interact(undo, response.id.with("desfazer"), Sense::click()).on_hover_text("Descartar as mudanças");
                undone.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Descartar {}", change.path)));
                if undone.hovered() {
                    ui.painter().rect_filled(undo, 6.0, p.tint);
                }
                icons::icon(ui.painter(), Icon::Discard, undo.center(), 12.0, p.muted);
                if undone.clicked() {
                    discard = Some(change.clone());
                } else if response.clicked() {
                    open = Some(change.clone());
                }
            }
        });
        if let Some(change) = open {
            self.open_diff(change, None);
        }
        if let Some(change) = discard {
            self.discard(change);
        }
    }

    fn history_view(&mut self, ui: &mut Ui) {
        let p = theme::current();
        if !self.git.notice.is_empty() {
            ui.add(egui::Label::new(egui::RichText::new(&self.git.notice).color(p.muted).size(12.0)).wrap());
        }
        if self.git.commits.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(30.0);
                let text = if self.git.log_loading { "Lendo o histórico…" } else { "Nenhum commit ainda." };
                ui.label(egui::RichText::new(text).color(p.muted).size(12.5));
            });
            return;
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        let now = git::now();
        let (mut open, mut file, mut copy, mut more) = (None, None, None, false);
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for commit in &self.git.commits {
                let opened = self.git.opened.as_ref().filter(|(oid, _)| *oid == commit.oid);
                let (row, response) = widgets::row(ui, 42.0, opened.is_some(), &commit.subject);
                if !ui.is_rect_visible(row) && opened.is_none() {
                    continue;
                }
                widgets::text(ui.painter(), row.left_top() + vec2(10.0, 13.0), Align2::LEFT_CENTER, &commit.subject, theme::ui(13.0), p.ink, row.width() - 20.0);
                let when = git::relative_date(commit.seconds, now, local_offset());
                let about = format!("{} · {when}", commit.author);
                let short = &commit.oid[..commit.oid.len().min(7)];
                let used = widgets::text(ui.painter(), row.right_top() + vec2(-10.0, 30.0), Align2::RIGHT_CENTER, short, theme::mono(11.0), p.faint, 80.0);
                widgets::text(ui.painter(), row.left_top() + vec2(10.0, 30.0), Align2::LEFT_CENTER, &about, theme::ui(11.5), p.muted, row.width() - used - 30.0);
                let response = response.on_hover_text(format!("{}\n\nBotão direito copia o código.", commit.message.trim()));
                if response.clicked() {
                    open = Some(commit.clone());
                }
                if response.secondary_clicked() {
                    copy = Some(commit.oid.clone());
                }
                for change in opened.iter().flat_map(|(_, changes)| changes) {
                    let (_, response) = change_row(ui, change, false, 14.0, 24.0);
                    if response.clicked() {
                        file = Some((change.clone(), commit.clone()));
                    }
                }
            }
            if self.git.more {
                ui.vertical_centered(|ui| more = widgets::link(ui, "Carregar mais", p.accent).clicked());
            }
            ui.add_space(50.0);
        });
        if let Some(commit) = open {
            self.open_commit(commit);
        }
        if let Some((change, commit)) = file {
            self.open_diff(change, Some(commit));
        }
        if let Some(oid) = copy {
            self.git.notice = format!("Código {} copiado.", &oid[..oid.len().min(7)]);
            self.ctx.copy_text(oid);
        }
        if more {
            self.load_log(true);
        }
    }

    pub fn diff_view(&mut self, ui: &mut Ui) {
        let p = theme::current();
        let size = self.settings.font_size;
        let Some(diff) = &mut self.git.diff else { return };
        let rect = ui.max_rect();
        let (head, body) = rect.split_top_bottom_at_y(rect.top() + 32.0);
        let (mut close, mut open, mut resolve) = (false, false, None);
        region(ui, head.shrink2(vec2(14.0, 0.0)), "comparacao-topo", |ui| {
            ui.horizontal_centered(|ui| {
                ui.label(egui::RichText::new(&diff.title).font(theme::font(theme::SEMIBOLD, 13.0)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    close = widgets::icon_button(ui, Icon::Close, 12.0, "Fechar a comparação (Esc)").clicked();
                    open = diff.openable && widgets::link(ui, "Abrir arquivo", p.muted).clicked();
                    if let Some((_, rows)) = &diff.conflict {
                        let only = (rows.len() > 1).then_some(diff.block.min(rows.len() - 1));
                        for (label, side) in [("Juntar os dois", Side::Both), ("Ficar com o recebido", Side::Received), ("Ficar com o meu", Side::Mine)] {
                            if widgets::link(ui, label, p.accent).clicked() {
                                resolve = Some((side, only));
                            }
                        }
                    }
                    let stops = diff.conflict.as_ref().map_or(&diff.blocks, |(_, rows)| rows);
                    if stops.len() > 1 {
                        let count = stops.len();
                        if widgets::icon_button(ui, Icon::ChevronDown, 11.0, "Próximo trecho").clicked() {
                            diff.block = (diff.block + 1) % count;
                            diff.jump = Some(stops[diff.block]);
                        }
                        if widgets::icon_button(ui, Icon::ChevronUp, 11.0, "Trecho anterior").clicked() {
                            diff.block = (diff.block + count - 1) % count;
                            diff.jump = Some(stops[diff.block]);
                        }
                        ui.label(egui::RichText::new(format!("{} de {count}", diff.block.min(count - 1) + 1)).color(p.muted).size(12.0));
                    }
                });
            });
        });
        let middle = body.center().x;
        for (i, label) in diff.labels.iter().enumerate() {
            let x = if i == 0 { body.left() } else { middle } + 14.0;
            ui.painter().text(pos2(x, body.top() + 9.0), Align2::LEFT_CENTER, label, theme::ui(12.0), p.muted);
        }
        let body = Rect::from_min_max(body.min + vec2(0.0, 20.0), body.max);
        let height = view::row_height(size);
        let digits = diff.rows.len().max(100).to_string().len() as f32;
        let gutter = digits * size * 0.6 + 26.0;
        let tab = self.settings.indent_size;
        let hovered = ui.rect_contains_pointer(body);
        region(ui, body, "comparacao-texto", |ui| {
            let mut scroll = egui::ScrollArea::vertical().auto_shrink(false);
            if let Some(row) = diff.jump.take() {
                scroll = scroll.vertical_scroll_offset((row as f32 * height - body.height() / 3.0).max(0.0));
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            let extra = (70.0 / height).ceil() as usize;
            let mut widest = 0f32;
            scroll.show_rows(ui, height, diff.rows.len() + extra, |ui, range| {
                let top = ui.max_rect().top();
                for (i, row) in diff.rows.iter().enumerate().take(range.end).skip(range.start) {
                    let y = top + (i - range.start) as f32 * height;
                    for (side, line) in [row.left, row.right].into_iter().enumerate() {
                        let x = if side == 0 { body.left() } else { middle };
                        let code = Rect::from_min_max(pos2(x + gutter, y), pos2(if side == 0 { middle - 1.0 } else { body.right() }, y + height));
                        if row.changed {
                            let color = if line.is_none() { p.tint } else if side == 0 { p.removed } else { p.added };
                            ui.painter().rect_filled(code, 0.0, color);
                        }
                        let Some(line) = line else { continue };
                        ui.painter().text(pos2(code.left() - 10.0, y + height / 2.0), Align2::RIGHT_CENTER, line + 1, theme::mono(size - 1.5), p.faint);
                        let text = &diff.sides[side];
                        let range = text.buffer.line_range(line);
                        let spans = text.highlighter.as_ref().map_or(&[][..], |h| h.spans(line));
                        let job = view::colored(&text.buffer.text()[range], 0, spans, &[], size, height, tab);
                        let galley = ui.fonts_mut(|f| f.layout_job(job));
                        widest = widest.max(galley.size().x - code.width() + 20.0);
                        ui.painter().with_clip_rect(code.intersect(ui.clip_rect())).galley(pos2(code.left() + 4.0 - diff.x, y), galley, p.ink);
                    }
                }
                ui.allocate_space(vec2(ui.available_width(), (range.end - range.start) as f32 * height));
            });
            if hovered {
                diff.x -= ui.input(|i| i.smooth_scroll_delta().x);
            }
            diff.x = diff.x.clamp(0.0, widest.max(0.0));
        });
        ui.painter().vline(middle, body.y_range(), Stroke::new(1.0, p.tint));
        if let Some((side, only)) = resolve {
            return self.resolve(side, only);
        }
        if open {
            let path = self.git.diff.take().unwrap().path;
            self.open_file(&path);
        } else if close || (!self.is_blocked() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))) {
            self.git.diff = None;
            self.focus_editor();
        }
    }
}

fn change_row(ui: &mut Ui, change: &FileChange, selected: bool, left: f32, right: f32) -> (Rect, egui::Response) {
    let p = theme::current();
    let (row, response) = widgets::row(ui, 26.0, selected, &change.path);
    let (folder, name) = change.path.rsplit_once('/').unwrap_or(("", &change.path));
    icons::file(ui.painter(), name, row.left_center() + vec2(left + 7.0, 0.0), 16.0);
    let room = row.width() - left - 22.0 - right;
    let used = widgets::text(ui.painter(), row.left_center() + vec2(left + 21.0, 0.0), Align2::LEFT_CENTER, name, theme::ui(13.0), p.ink, room);
    widgets::text(ui.painter(), row.left_center() + vec2(left + 28.0 + used, 0.0), Align2::LEFT_CENTER, folder, theme::ui(11.5), p.muted, room - used - 8.0);
    widgets::text(ui.painter(), row.right_center() - vec2(12.0, 0.0), Align2::CENTER_CENTER, change.kind.letter(), theme::font(theme::SEMIBOLD, 11.5), kind_color(change.kind), 20.0);
    (row, response)
}

fn check_url(value: &str) -> Option<String> {
    let value = value.trim();
    (value.is_empty() || value.starts_with('-')).then(|| "Digite um endereço válido.".into())
}

/// Quantos segundos o relógio daqui está à frente do UTC.
fn local_offset() -> i64 {
    static OFFSET: std::sync::LazyLock<i64> = std::sync::LazyLock::new(|| {
        let mut date = process::command("date");
        date.arg("+%z");
        let output = process::run(date, None, Duration::from_secs(2)).ok();
        let text = output.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned()).unwrap_or_default();
        let number: i64 = text.parse().unwrap_or(0);
        (number / 100) * 3600 + (number % 100) * 60
    });
    *OFFSET
}
