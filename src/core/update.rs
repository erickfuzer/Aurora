//! Versão nova: pergunta à API pública do GitHub qual é a última e, só com o clique da pessoa, baixa e confere.

use super::process::{self, command, which};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES: &str = "https://github.com/erickfuzer/Aurora/releases";
const API: &str = "https://api.github.com/repos/erickfuzer/Aurora/releases/latest";
const DOWNLOADS: &str = "https://github.com/erickfuzer/Aurora/releases/download/";
pub const ASSET: &str = "aurora-linux-x86_64.tar.gz";
const MAX_BYTES: &str = "209715200";

/// Versão no formato 1.2.3-alpha.4, com a ordem do versionamento semântico.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<String>,
    pub text: String,
}

impl Version {
    /// A forma rígida também protege o endereço: uma etiqueta aceita aqui nunca tem barra nem espaço.
    pub fn parse(tag: &str) -> Option<Self> {
        let text = tag.strip_prefix('v').unwrap_or(tag).split('+').next()?;
        let (core, pre) = text.split_once('-').map_or((text, None), |(a, b)| (a, Some(b)));
        let numbers: Vec<u64> = core
            .split('.')
            .map(|n| if (1..=9).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()) { n.parse().ok() } else { None })
            .collect::<Option<_>>()?;
        let pre: Vec<String> = pre.map(|p| p.split('.').map(String::from).collect()).unwrap_or_default();
        if pre.iter().any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')) {
            return None;
        }
        Some(Self { core: numbers.try_into().ok()?, pre, text: text.into() })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let part = |a: &String, b: &String| match (a.parse::<u64>(), b.parse::<u64>()) {
            (Ok(a), Ok(b)) => a.cmp(&b),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            _ => a.cmp(b),
        };
        self.core.cmp(&other.core).then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
            // A versão final vem depois de qualquer pré-versão dela.
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            _ => self
                .pre
                .iter()
                .zip(&other.pre)
                .map(|(a, b)| part(a, b))
                .find(|o| o.is_ne())
                .unwrap_or(self.pre.len().cmp(&other.pre.len())),
        })
    }
}

/// A versão a anunciar, ou nada se a pessoa já está nela ou decidiu ignorá-la.
pub fn pending(current: &str, latest: Option<&str>, dismissed: Option<&str>) -> Option<Version> {
    let latest = Version::parse(latest?)?;
    let newer = |than: Option<&str>| than.and_then(Version::parse).is_none_or(|v| latest > v);
    (newer(Some(current)) && newer(dismissed)).then(|| latest.clone())
}

fn curl(args: &[&str], timeout: u64) -> Option<Vec<u8>> {
    let mut curl = command("curl");
    curl.args(["--silent", "--fail", "--location", "--proto", "=https", "--proto-redir", "=https"]);
    curl.args(["--user-agent", concat!("Aurora/", env!("CARGO_PKG_VERSION")), "--max-time", &timeout.to_string()]);
    curl.args(args);
    process::run(curl, None, Duration::from_secs(timeout + 2)).ok().filter(|o| o.code == 0).map(|o| o.stdout)
}

fn latest_release() -> Option<serde_json::Value> {
    serde_json::from_slice(&curl(&["--max-filesize", "2097152", "-H", "Accept: application/vnd.github+json", API], 10)?).ok()
}

/// Nada quando não dá para saber: sem internet ou com o limite atingido, ninguém é atrapalhado.
pub fn fetch_latest() -> Option<String> {
    let tag = latest_release()?.get("tag_name")?.as_str()?.to_owned();
    Version::parse(&tag).map(|_| tag)
}

/// O endereço e o código SHA-256 que o GitHub registrou para o pacote.
fn asset(release: &serde_json::Value) -> Option<(String, String)> {
    let item = release.get("assets")?.as_array()?.iter().find(|a| a["name"] == ASSET)?;
    let url = item["browser_download_url"].as_str().filter(|u| u.starts_with(DOWNLOADS))?;
    let hash = item["digest"].as_str()?.strip_prefix("sha256:").filter(|h| h.len() == 64)?;
    Some((url.into(), hash.to_lowercase()))
}

/// Baixa a última versão, confere e troca o programa em uso. Devolve o caminho dele, para abrir de novo.
pub fn install() -> Result<PathBuf, String> {
    let target = std::env::current_exe().map_err(|e| e.to_string())?;
    let release = latest_release().ok_or("Não foi possível falar com o GitHub.")?;
    let (url, expected) = asset(&release).ok_or("Esta versão não traz um pacote para Linux.")?;
    let package = curl(&["--max-filesize", MAX_BYTES, &url], 600).ok_or("O download não terminou.")?;
    let actual: String = Sha256::digest(&package).iter().map(|b| format!("{b:02x}")).collect();
    if actual != expected {
        return Err("O arquivo baixado não é o que o GitHub registrou, então nada foi instalado.".into());
    }
    replace_program(&target, package)?;
    Ok(target)
}

/// O programa em uso continua valendo até a troca, que é uma operação só.
fn replace_program(target: &Path, package: Vec<u8>) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    which("tar").ok_or("O programa tar não foi encontrado.")?;
    let mut tar = command("tar");
    tar.args(["-xzO", "-f", "-", "aurora/aurora"]);
    let program = process::run(tar, Some(package), Duration::from_secs(60))
        .ok()
        .filter(|o| o.code == 0 && o.stdout.starts_with(b"\x7fELF"))
        .ok_or("O pacote veio incompleto.")?
        .stdout;
    let temporary = target.with_extension("nova");
    let done = std::fs::write(&temporary, program)
        .and_then(|_| std::fs::set_permissions(&temporary, PermissionsExt::from_mode(0o755)))
        .and_then(|_| std::fs::rename(&temporary, target));
    done.map_err(|e| {
        let _ = std::fs::remove_file(&temporary);
        format!("Não foi possível trocar o programa: {}.", super::text_file::describe(&e))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordem_das_versoes() {
        let order = ["1.0.0-alpha", "1.0.0-alpha.9", "1.0.0-alpha.10", "1.0.0-beta", "1.0.0", "1.9.0", "v2.0.0", "2.0.1+abc"];
        for pair in order.windows(2) {
            assert!(Version::parse(pair[0]) < Version::parse(pair[1]), "{pair:?}");
        }
        for bad in ["", "1.2", "1.2.3/..", "1.2.3-", "1.2.3 4", "v", "1.2.x"] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        assert!(pending("2.0.0", Some("v2.1.0"), None).is_some());
        assert!(pending("2.0.0", Some("v2.1.0"), Some("v2.1.0")).is_none());
        assert!(pending("2.0.0", Some("v2.0.0"), None).is_none());
    }

    #[test]
    fn so_aceita_pacote_do_proprio_repo() {
        let hash = "a".repeat(64);
        let release = |url: &str| serde_json::json!({"assets":[{"name":ASSET,"browser_download_url":url,"digest":format!("sha256:{hash}")}]});
        assert!(asset(&release(&format!("{DOWNLOADS}v2.0.0/{ASSET}"))).is_some());
        assert!(asset(&release("https://exemplo.com/aurora.tar.gz")).is_none());
    }

    #[test]
    fn troca_o_programa() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("aurora")).unwrap();
        std::fs::write(folder.path().join("aurora/aurora"), b"\x7fELFnovo").unwrap();
        let pack = command("tar").args(["-czf", "-", "-C"]).arg(folder.path()).arg("aurora").output().unwrap().stdout;
        let target = folder.path().join("instalada");
        std::fs::write(&target, "velha").unwrap();
        assert!(replace_program(&target, b"lixo".to_vec()).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"velha");
        replace_program(&target, pack).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"\x7fELFnovo");
    }
}
