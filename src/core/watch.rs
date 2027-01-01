//! Acompanha o que outros programas mudam na pasta do projeto.

use super::files;
use notify::event::{EventKind, ModifyKind, RenameMode};
use notify::{RecursiveMode, Watcher as _};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const QUIET: Duration = Duration::from_millis(120);
const MAX_WAIT: Duration = Duration::from_millis(800);
/// Um projeto com mais pastas que isto é acompanhado só em parte.
const MAX_FOLDERS: usize = 8000;

#[derive(Default, Debug)]
pub struct Batch {
    pub changed: BTreeSet<PathBuf>,
    pub created: Vec<PathBuf>,
    pub renames: Vec<(PathBuf, PathBuf)>,
    /// O commit, o branch ou o que está preparado mudou.
    pub git: bool,
}

/// Soltar encerra a vigia.
pub struct Watcher {
    _stop: mpsc::Sender<()>,
}

impl Watcher {
    pub fn start(root: &Path, sink: impl Fn(Batch) + Send + 'static) -> Self {
        let (stop, stopped) = mpsc::channel::<()>();
        let root = root.to_owned();
        std::thread::spawn(move || {
            let (send, events) = mpsc::channel();
            let Ok(mut watcher) = notify::recommended_watcher(move |event| drop(send.send(event))) else { return };
            let git = root.join(".git");
            let mut count = 0;
            let mut watch = |watcher: &mut notify::RecommendedWatcher, folder: &Path| {
                let mut pending = vec![folder.to_owned()];
                while let Some(folder) = pending.pop() {
                    if count >= MAX_FOLDERS || watcher.watch(&folder, RecursiveMode::NonRecursive).is_err() {
                        return;
                    }
                    count += 1;
                    pending.extend(files::list(&folder).into_iter().filter(|e| e.folder && !e.path.is_symlink()).map(|e| e.path));
                }
            };
            watch(&mut watcher, &root);
            let _ = watcher.watch(&git, RecursiveMode::NonRecursive);
            let _ = watcher.watch(&git.join("refs/heads"), RecursiveMode::NonRecursive);
            let mut batch = Batch::default();
            let mut since: Option<Instant> = None;
            let mut from: Option<PathBuf> = None;
            loop {
                if matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Disconnected)) {
                    return;
                }
                let event = events.recv_timeout(if since.is_some() { QUIET } else { Duration::from_millis(500) });
                let quiet = event.is_err();
                if let Ok(Ok(event)) = event {
                    let event: notify::Event = event;
                    if matches!(event.kind, EventKind::Access(_)) {
                        continue;
                    }
                    for (i, path) in event.paths.iter().enumerate() {
                        if path.starts_with(&git) {
                            // O Git cria e apaga travas o tempo todo: só o resultado importa.
                            let name = path.file_name().unwrap_or_default().to_string_lossy();
                            batch.git |= !name.ends_with(".lock") && name != "FETCH_HEAD" && name != "gc.log";
                            continue;
                        }
                        if files::is_ignored(&root, path) {
                            continue;
                        }
                        batch.changed.insert(path.clone());
                        match event.kind {
                            EventKind::Create(_) => batch.created.push(path.clone()),
                            EventKind::Modify(ModifyKind::Name(RenameMode::From)) => from = Some(path.clone()),
                            EventKind::Modify(ModifyKind::Name(RenameMode::To)) => {
                                batch.created.push(path.clone());
                                if let Some(old) = from.take() {
                                    batch.renames.push((old, path.clone()));
                                }
                            }
                            EventKind::Modify(ModifyKind::Name(RenameMode::Both)) if i == 1 => {
                                batch.renames.push((event.paths[0].clone(), path.clone()));
                            }
                            _ => {}
                        }
                        if batch.created.last() == Some(path) && path.is_dir() {
                            watch(&mut watcher, path);
                        }
                    }
                    // A mesma troca de nome chega em pedaços e depois inteira.
                    batch.renames.dedup();
                    if batch.git || !batch.changed.is_empty() {
                        since.get_or_insert_with(Instant::now);
                    }
                }
                if since.is_some_and(|s| quiet || s.elapsed() > MAX_WAIT) {
                    since = None;
                    sink(std::mem::take(&mut batch));
                }
            }
        });
        Self { _stop: stop }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avisa_mudancas_e_renomeacoes() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        std::fs::write(root.join("a.txt"), "1").unwrap();
        let (send, batches) = mpsc::channel();
        let _watcher = Watcher::start(root, move |batch| drop(send.send(batch)));
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(root.join("node_modules/x.js"), "1").unwrap();
        std::fs::rename(root.join("a.txt"), root.join("b.txt")).unwrap();
        let batch = batches.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(batch.renames, [(root.join("a.txt"), root.join("b.txt"))]);
        assert!(!batch.changed.iter().any(|p| p.starts_with(root.join("node_modules"))));
        // Uma pasta criada depois também é acompanhada.
        std::fs::create_dir(root.join("nova")).unwrap();
        batches.recv_timeout(Duration::from_secs(5)).unwrap();
        std::fs::write(root.join("nova/c.txt"), "1").unwrap();
        let batch = batches.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(batch.changed.contains(&root.join("nova/c.txt")));
    }
}
