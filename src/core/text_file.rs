//! Lê e grava mantendo a codificação e as quebras de linha originais, para salvar nunca estragar o arquivo.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const MAX_BYTES: u64 = 50 * 1024 * 1024;
const BINARY_PROBE: usize = 8192;
pub const TEMP_SUFFIX: &str = ".aurora-tmp";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Latin1,
}

impl Encoding {
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 com BOM",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Latin1 => "Latin-1",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Loaded {
    /// Com "\n" quando o arquivo inteiro usa "\r\n". Um arquivo misturado fica exatamente como está.
    pub text: String,
    pub encoding: Encoding,
    pub crlf: bool,
    pub modified: Option<SystemTime>,
}

pub fn load(path: &Path) -> Result<Loaded, String> {
    let info = fs::metadata(path).map_err(|e| describe(&e))?;
    // Um pipe ou dispositivo travaria a leitura para sempre.
    if !info.is_file() {
        return Err("Isto não é um arquivo comum e não pode ser aberto.".into());
    }
    if info.len() > MAX_BYTES {
        return Err("Este arquivo tem mais de 50 MB e não pode ser aberto.".into());
    }
    let bytes = fs::read(path).map_err(|e| describe(&e))?;
    let (raw, encoding) =
        decode(&bytes).ok_or("Este arquivo é binário e não pode ser aberto como texto.")?;
    let (text, crlf) = normalize(raw);
    Ok(Loaded { text, encoding, crlf, modified: info.modified().ok() })
}

pub fn describe(error: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match error.kind() {
        NotFound => "O arquivo ou a pasta não existe mais.".into(),
        PermissionDenied => "Você não tem permissão para isso.".into(),
        AlreadyExists => "Já existe um item com este nome.".into(),
        StorageFull => "O disco está cheio.".into(),
        ReadOnlyFilesystem => "Este disco é somente leitura.".into(),
        _ => error.to_string(),
    }
}

/// Só troca quando todas as quebras são "\r\n": assim gravar devolve o mesmo arquivo, byte a byte.
pub fn normalize(text: String) -> (String, bool) {
    let bytes = text.as_bytes();
    let pairs = text.matches("\r\n").count();
    let all = pairs > 0
        && bytes.iter().filter(|b| **b == b'\n').count() == pairs
        && bytes.iter().filter(|b| **b == b'\r').count() == pairs;
    if all { (text.replace("\r\n", "\n"), true) } else { (text, false) }
}

/// None quando o conteúdo é binário.
/// O texto de um arquivo guardado no Git, já com "\n".
pub fn text_of(bytes: &[u8]) -> Option<String> {
    decode(bytes).map(|(text, _)| normalize(text).0)
}

pub fn decode(bytes: &[u8]) -> Option<(String, Encoding)> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return Some((String::from_utf8_lossy(rest).into_owned(), Encoding::Utf8Bom));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return Some((utf16(rest, u16::from_le_bytes), Encoding::Utf16Le));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return Some((utf16(rest, u16::from_be_bytes), Encoding::Utf16Be));
    }
    if bytes[..bytes.len().min(BINARY_PROBE)].contains(&0) {
        return None;
    }
    Some(match std::str::from_utf8(bytes) {
        Ok(text) => (text.to_owned(), Encoding::Utf8),
        Err(_) => (bytes.iter().map(|b| *b as char).collect(), Encoding::Latin1),
    })
}

fn utf16(bytes: &[u8], read: fn([u8; 2]) -> u16) -> String {
    let units: Vec<u16> = bytes.chunks_exact(2).map(|c| read([c[0], c[1]])).collect();
    String::from_utf16_lossy(&units)
}

/// None quando o texto tem um caractere que a codificação original não consegue guardar.
pub fn encode(text: &str, encoding: Encoding) -> Option<Vec<u8>> {
    Some(match encoding {
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf8Bom => [&[0xEF, 0xBB, 0xBF], text.as_bytes()].concat(),
        Encoding::Utf16Le => {
            [0xFF, 0xFE].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect()
        }
        Encoding::Utf16Be => {
            [0xFE, 0xFF].into_iter().chain(text.encode_utf16().flat_map(u16::to_be_bytes)).collect()
        }
        Encoding::Latin1 => {
            text.chars().map(|c| u8::try_from(c as u32).ok()).collect::<Option<Vec<u8>>>()?
        }
    })
}

#[derive(Debug)]
pub struct Saved {
    pub modified: Option<SystemTime>,
    /// Muda para UTF-8 quando o texto novo não cabe mais em Latin-1.
    pub encoding: Encoding,
}

pub fn save(path: &Path, text: &str, encoding: Encoding, crlf: bool) -> Result<Saved, String> {
    let body = if crlf { text.replace('\n', "\r\n") } else { text.to_owned() };
    let (bytes, encoding) = match encode(&body, encoding) {
        Some(bytes) => (bytes, encoding),
        None => (body.into_bytes(), Encoding::Utf8),
    };
    // Um link simbólico continua sendo link: quem muda é o arquivo para onde ele aponta.
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    write_atomic(&target, &bytes).map_err(|e| describe(&e))?;
    Ok(Saved { modified: fs::metadata(&target).and_then(|m| m.modified()).ok(), encoding })
}

/// Grava primeiro em um arquivo temporário: uma falha no meio não destrói o original.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let existing = fs::metadata(path).ok();
    if existing.as_ref().is_some_and(|m| m.permissions().readonly()) {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    let temp = temp_path(path);
    let attempt = (|| {
        // create_new: nunca segue nem sobrescreve algo que já esteja com o nome do temporário.
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
        if let Some(info) = &existing {
            file.set_permissions(info.permissions())?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temp, path)
    })();
    match attempt {
        Ok(()) => Ok(()),
        // Numa pasta em que não se pode criar arquivos, mas o arquivo em si é gravável, grava direto.
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && existing.is_some() => {
            fs::write(path, bytes)
        }
        Err(e) => {
            if e.kind() != std::io::ErrorKind::AlreadyExists {
                let _ = fs::remove_file(&temp);
            }
            Err(e)
        }
    }
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}{TEMP_SUFFIX}", std::process::id()));
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volta(bytes: &[u8]) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, bytes).unwrap();
        let loaded = load(&path).unwrap();
        save(&path, &loaded.text, loaded.encoding, loaded.crlf).unwrap();
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "sobrou um temporário");
    }

    #[test]
    fn salvar_devolve_os_mesmos_bytes_em_cada_codificacao() {
        volta("ação\n".as_bytes());
        volta("\u{feff}ação\r\nfim".as_bytes());
        volta(b"a\xe7\xe3o\n");
        volta(&[0xFF, 0xFE, b'a', 0, 0xE7, 0]);
        volta(&[0xFE, 0xFF, 0, b'a', 0, 0xE7]);
        volta(b"");
    }

    #[test]
    fn quebras_misturadas_nao_sao_mexidas() {
        volta(b"a\r\nb\nc\r\n");
        volta(b"a\rb\r\n");
        volta(b"a\r\nb\r\n");
    }

    #[test]
    fn binario_e_recusado() {
        assert!(decode(b"PK\x03\x04\x00\x00").is_none());
    }

    #[test]
    fn latin1_vira_utf8_quando_o_texto_nao_cabe() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        let saved = save(&path, "preço €", Encoding::Latin1, false).unwrap();
        assert_eq!(saved.encoding, Encoding::Utf8);
        assert_eq!(fs::read_to_string(&path).unwrap(), "preço €");
    }

    #[test]
    fn salvar_mantem_permissao_e_link() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("script.sh");
        let link = dir.path().join("atalho.sh");
        fs::write(&real, "a").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        save(&link, "b", Encoding::Utf8, false).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(&real).unwrap(), "b");
        assert_eq!(fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o755);
    }

    #[test]
    fn arquivo_somente_leitura_nao_e_trocado() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, "a").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        assert!(save(&path, "b", Encoding::Utf8, false).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "a");
    }
}
