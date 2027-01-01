//! Roda um programa com limite de tempo, sem deixar filhos para trás.

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    NotFound,
    TimedOut,
    Io(String),
}

pub fn run(mut command: Command, input: Option<Vec<u8>>, timeout: Duration) -> Result<Output, Failure> {
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    let mut child = command.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => Failure::NotFound,
        _ => Failure::Io(e.to_string()),
    })?;
    // Cada ponta em uma thread: um programa que enche um lado enquanto espera o outro travaria.
    let mut stdin = child.stdin.take().unwrap();
    std::thread::spawn(move || {
        let _ = stdin.write_all(&input.unwrap_or_default());
    });
    let stdout = collect(child.stdout.take().unwrap());
    let stderr = collect(child.stderr.take().unwrap());

    let deadline = Instant::now() + timeout;
    let left = || deadline.saturating_duration_since(Instant::now());
    let done = (|| {
        let out = stdout.recv_timeout(left()).ok()?;
        let err = stderr.recv_timeout(left()).ok()?;
        while Instant::now() < deadline {
            if let Ok(Some(status)) = child.try_wait() {
                return Some((status, out, err));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        None
    })();
    match done {
        Some((status, stdout, stderr)) => Ok(Output {
            code: status.code().unwrap_or(-1),
            stdout,
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        }),
        None => {
            kill_group(&mut child);
            Err(Failure::TimedOut)
        }
    }
}

fn collect(mut from: impl Read + Send + 'static) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = from.read_to_end(&mut bytes);
        let _ = send.send(bytes);
    });
    receive
}

/// Encerra o processo e os filhos dele. Só vale para quem nasceu em grupo próprio (process_group(0)).
pub fn kill_group(child: &mut Child) {
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    if let Ok(None) = child.try_wait() {
        let pid = child.id() as i32;
        if pid > 1 {
            // SAFETY: chamada simples do sistema; o filho ainda não foi recolhido, então o número é dele.
            unsafe { kill(-pid, 15) };
            for _ in 0..50 {
                if let Ok(Some(_)) = child.try_wait() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            unsafe { kill(-pid, 9) };
        }
    }
    let _ = child.wait();
}

/// Onde está um programa. Além do PATH, olha as pastas em que as ferramentas do usuário costumam ficar.
pub fn which(name: &str) -> Option<PathBuf> {
    let is_program = |path: &Path| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    search_path().into_iter().map(|folder| folder.join(name)).find(|path| is_program(path))
}

fn search_path() -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> =
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .filter(|p| p.is_absolute())
            .collect();
    if let Some(home) = std::env::home_dir() {
        for extra in [".local/bin", ".cargo/bin", "go/bin", ".dotnet/tools", ".local/share/aurora/npm/bin", ".npm-global/bin", ".config/composer/vendor/bin"] {
            let folder = home.join(extra);
            if !folders.contains(&folder) {
                folders.push(folder);
            }
        }
    }
    folders
}

/// O PATH com as pastas do usuário, para programas instalados com a Aurora aberta funcionarem na hora.
pub fn full_path() -> std::ffi::OsString {
    std::env::join_paths(search_path()).unwrap_or_else(|_| std::env::var_os("PATH").unwrap_or_default())
}

pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    command.env("PATH", full_path());
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        c
    }

    #[test]
    fn devolve_saida_erro_e_codigo() {
        let out = run(sh("cat; echo ops >&2; exit 3"), Some(b"oi".to_vec()), Duration::from_secs(5)).unwrap();
        assert_eq!((out.code, out.stdout.as_slice(), out.stderr.as_str()), (3, &b"oi"[..], "ops\n"));
    }

    #[test]
    fn entrada_grande_nao_trava() {
        let big = vec![b'a'; 3_000_000];
        let out = run(sh("cat"), Some(big.clone()), Duration::from_secs(10)).unwrap();
        assert_eq!(out.stdout.len(), big.len());
    }

    #[test]
    fn tempo_esgotado_encerra_os_filhos() {
        let start = Instant::now();
        assert_eq!(run(sh("sleep 30 & sleep 30"), None, Duration::from_millis(200)).unwrap_err(), Failure::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn programa_que_nao_existe() {
        let missing = Command::new("aurora-nao-existe");
        assert_eq!(run(missing, None, Duration::from_secs(1)).unwrap_err(), Failure::NotFound);
        assert!(which("sh").is_some() && which("aurora-nao-existe").is_none());
    }
}
