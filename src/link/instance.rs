//! "Abrir com Aurora" num arquivo, com a Aurora já aberta: a nova entrega o caminho à que está aberta e fecha.
//! Cada canal é um socket na pasta particular da sessão, que só a mesma pessoa alcança.

use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

const MAX_PATHS: usize = 64;
const TIMEOUT: Duration = Duration::from_secs(5);

/// $XDG_RUNTIME_DIR/aurora, com acesso só do dono.
pub fn folder() -> Option<PathBuf> {
    if let Some(folder) = std::env::var_os("AURORA_RUNTIME") {
        return Some(folder.into());
    }
    // Os testes nunca encontram a Aurora de verdade.
    let name = if cfg!(test) { format!("aurora-teste-{}", std::process::id()) } else { "aurora".into() };
    let folder = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join(name);
    std::fs::DirBuilder::new().mode(0o700).recursive(true).create(&folder).ok()?;
    let info = std::fs::symlink_metadata(&folder).ok()?;
    (info.is_dir() && info.mode() & 0o077 == 0).then_some(folder)
}

pub fn project_socket(folder: &Path, project: &Path) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    let hash = Sha256::digest(project.as_os_str().as_bytes());
    folder.join(format!("mcp-{}", hash.iter().take(8).map(|b| format!("{b:02x}")).collect::<String>()))
}

/// Um socket que some junto com quem o criou.
pub struct Listener {
    pub listener: UnixListener,
    path: PathBuf,
    inode: u64,
}

impl Listener {
    /// Nada quando outra Aurora já ouve ali. Um socket sem ninguém atrás, de um fim brusco, é trocado.
    pub fn bind(path: &Path) -> Option<Self> {
        let listener = match UnixListener::bind(path) {
            Ok(listener) => listener,
            Err(_) if UnixStream::connect(path).is_ok() => return None,
            Err(_) => {
                std::fs::remove_file(path).ok()?;
                UnixListener::bind(path).ok()?
            }
        };
        let inode = std::fs::metadata(path).ok()?.ino();
        Some(Self { listener, path: path.to_owned(), inode })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // O de outra Aurora, que tomou o lugar, fica.
        if std::fs::metadata(&self.path).is_ok_and(|m| m.ino() == self.inode) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub fn send(path: &Path, files: &[PathBuf]) -> bool {
    let attempt = || -> std::io::Result<bool> {
        let mut stream = UnixStream::connect(path)?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        let list: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
        stream.write_all(format!("{}\n", serde_json::to_string(&list)?).as_bytes())?;
        let mut answer = String::new();
        BufReader::new(stream).take(16).read_line(&mut answer)?;
        Ok(answer.trim() == "ok")
    };
    attempt().unwrap_or(false)
}

/// Só caminhos completos: nada aqui é interpretado como comando.
pub fn receive(mut stream: UnixStream) -> Vec<PathBuf> {
    let mut attempt = || -> std::io::Result<Vec<PathBuf>> {
        stream.set_read_timeout(Some(TIMEOUT))?;
        let mut line = String::new();
        BufReader::new(stream.try_clone()?).take(1 << 20).read_line(&mut line)?;
        let list: Vec<PathBuf> = serde_json::from_str(&line)?;
        stream.write_all(b"ok\n")?;
        Ok(list.into_iter().filter(|p| p.is_absolute()).take(MAX_PATHS).collect())
    };
    attempt().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn so_uma_ouve_e_a_outra_entrega() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("s");
        assert!(!send(&path, &["/a".into()]));
        let first = Listener::bind(&path).unwrap();
        assert!(Listener::bind(&path).is_none());
        let server = first.listener.try_clone().unwrap();
        let thread = std::thread::spawn(move || {
            server.accept().unwrap(); // a sondagem do bind
            receive(server.accept().unwrap().0)
        });
        assert!(send(&path, &["/a b\nc".into(), "relativo".into()]));
        assert_eq!(thread.join().unwrap(), [PathBuf::from("/a b\nc")]);
        drop(first);
        assert!(!path.exists());
        // Um socket deixado para trás não impede a próxima.
        drop(UnixListener::bind(&path).unwrap());
        assert!(Listener::bind(&path).is_some());
    }
}
