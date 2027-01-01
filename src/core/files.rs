//! Criar, renomear e excluir, a lista do projeto e quem mudou de lugar. Criar nunca sobrescreve, e excluir vai para a Lixeira.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::text_file::{TEMP_SUFFIX, describe};

/// O motivo de o nome não servir, ou None quando ele é válido.
pub fn validate_name(name: &str) -> Option<&'static str> {
    if name.trim().is_empty() {
        return Some("Digite um nome.");
    }
    if name.contains(['/', '\0']) || name.chars().any(char::is_control) {
        return Some("O nome não pode ter barra nem quebra de linha.");
    }
    if matches!(name, "." | "..") || name.starts_with(' ') || name.ends_with(' ') {
        return Some("O nome não pode começar nem terminar com espaço.");
    }
    if name.len() > 255 {
        return Some("O nome é comprido demais.");
    }
    None
}

/// Conta também um link quebrado, que exists() não vê.
pub fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

pub fn create_file(folder: &Path, name: &str) -> Result<PathBuf, String> {
    let path = folder.join(name);
    fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| describe(&e))?;
    Ok(path)
}

pub fn create_folder(folder: &Path, name: &str) -> Result<PathBuf, String> {
    let path = folder.join(name);
    fs::create_dir(&path).map_err(|e| describe(&e))?;
    Ok(path)
}

pub fn rename(path: &Path, new_name: &str) -> Result<PathBuf, String> {
    let target = path.with_file_name(new_name);
    if target == path {
        return Ok(target);
    }
    if exists(&target) {
        return Err("Já existe um item com este nome.".into());
    }
    fs::rename(path, &target).map_err(|e| describe(&e))?;
    Ok(target)
}

pub fn move_to_trash(path: &Path) -> Result<(), String> {
    trash::delete(path).map_err(|e| format!("Não foi possível mover para a Lixeira: {e}"))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub folder: bool,
}

const IGNORED: [&str; 5] = [".git", ".vs", ".idea", "node_modules", "__pycache__"];

/// Verdadeiro para o que fica em pastas ignoradas, como target e .git, e para os temporários da Aurora.
pub fn is_ignored(root: &Path, path: &Path) -> bool {
    if path.to_string_lossy().ends_with(TEMP_SUFFIX) {
        return true;
    }
    let mut parent = root.to_path_buf();
    for part in path.strip_prefix(root).unwrap_or(path).components() {
        if ignored_folder(&parent, &part.as_os_str().to_string_lossy()) {
            return true;
        }
        parent.push(part);
    }
    false
}

/// "target" só é pasta de compilação ao lado de um Cargo.toml ou pom.xml; "bin" e "obj", sem scripts dentro, idem.
fn ignored_folder(parent: &Path, name: &str) -> bool {
    match name {
        "target" => parent.join("Cargo.toml").exists() || parent.join("pom.xml").exists(),
        "bin" | "obj" => fs::read_dir(parent).is_ok_and(|entries| {
            entries.flatten().any(|e| e.file_name().to_string_lossy().ends_with("proj"))
        }),
        _ => IGNORED.contains(&name),
    }
}

/// Pastas sem permissão aparecem vazias em vez de derrubar a IDE.
pub fn list(folder: &Path) -> Vec<Entry> {
    let Ok(entries) = fs::read_dir(folder) else { return Vec::new() };
    let mut list: Vec<Entry> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            let is_folder = path.is_dir();
            let skip = if is_folder { ignored_folder(folder, &name) } else { name.ends_with(TEMP_SUFFIX) };
            (!skip).then_some(Entry { name, path, folder: is_folder })
        })
        .collect();
    list.sort_by_cached_key(|e| (!e.folder, e.name.to_lowercase()));
    list
}

pub fn find_files(root: &Path, limit: usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in list(&folder) {
            if found.len() >= limit {
                return found;
            }
            if !entry.folder {
                found.push(entry.path);
            } else if !entry.path.is_symlink() {
                // Um link para uma pasta de cima faria a busca andar em círculos.
                pending.push(entry.path);
            }
        }
    }
    found
}

/// Aplica as renomeações na ordem em que chegaram. Uma pasta renomeada leva junto tudo o que está dentro dela.
pub fn apply_renames(path: &Path, renames: &[(PathBuf, PathBuf)]) -> PathBuf {
    let mut path = path.to_path_buf();
    for (old, new) in renames {
        if let Ok(rest) = path.strip_prefix(old) {
            path = if rest.as_os_str().is_empty() { new.clone() } else { new.join(rest) };
        }
    }
    path
}

/// O novo caminho de um arquivo aberto, ou None se ele continua onde estava ou não dá para saber para onde foi.
pub fn follow(
    path: &Path,
    modified: Option<SystemTime>,
    renames: &[(PathBuf, PathBuf)],
    created: &[PathBuf],
) -> Option<PathBuf> {
    // Quem salva por um arquivo temporário renomeia o original e põe outro no lugar: aí a aba fica onde está.
    if path.exists() {
        return None;
    }
    let renamed = apply_renames(path, renames);
    if renamed != path && renamed.is_file() {
        return Some(renamed);
    }
    // Mover entre pastas vigiadas pode chegar como apagar e criar, e mover mantém a data da última gravação.
    let mut found: Option<PathBuf> = None;
    for target in created {
        let Some(name) = target.file_name() else { continue };
        for above in path.ancestors().filter(|a| a.file_name() == Some(name)) {
            let rest = path.strip_prefix(above).unwrap_or(Path::new(""));
            let candidate =
                if rest.as_os_str().is_empty() { target.clone() } else { target.join(rest) };
            let same_date = fs::metadata(&candidate).and_then(|m| m.modified()).ok() == modified;
            if !candidate.is_file() || !same_date || modified.is_none() {
                continue;
            }
            if found.as_ref().is_some_and(|f| *f != candidate) {
                return None;
            }
            found = Some(candidate);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn criar_nunca_sobrescreve() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a"), "conteúdo").unwrap();
        assert!(create_file(dir.path(), "a").is_err());
        assert!(create_folder(dir.path(), "a").is_err());
        assert_eq!(fs::read_to_string(dir.path().join("a")).unwrap(), "conteúdo");
    }

    #[test]
    fn renomear_nao_passa_por_cima() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a"), "1").unwrap();
        fs::write(dir.path().join("b"), "2").unwrap();
        assert!(rename(&dir.path().join("a"), "b").is_err());
        assert_eq!(fs::read_to_string(dir.path().join("b")).unwrap(), "2");
        assert!(rename(&dir.path().join("a"), "A").is_ok());
    }

    #[test]
    fn nomes_validos_e_invalidos() {
        for bad in ["", " ", "a/b", "..", " a", "a ", "a\nb"] {
            assert!(validate_name(bad).is_some(), "{bad:?}");
        }
        for good in ["a", ".env", "a:b", "index.blade.php"] {
            assert!(validate_name(good).is_none(), "{good:?}");
        }
    }

    #[test]
    fn lista_pastas_primeiro_e_pula_as_geradas() {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["src", ".git", "node_modules", "target", "bin"] {
            fs::create_dir(dir.path().join(folder)).unwrap();
        }
        fs::write(dir.path().join("Cargo.toml"), "").unwrap();
        fs::write(dir.path().join("a.rs"), "").unwrap();
        let names: Vec<_> = list(dir.path()).into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["bin", "src", "a.rs", "Cargo.toml"]);
    }

    #[test]
    fn busca_nao_anda_em_circulos_por_link() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a"), "").unwrap();
        std::os::unix::fs::symlink(dir.path(), dir.path().join("volta")).unwrap();
        assert_eq!(find_files(dir.path(), 100).len(), 1);
    }

    #[test]
    fn aba_segue_pasta_renomeada_e_arquivo_movido() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("novo")).unwrap();
        fs::write(root.join("novo/x.php"), "").unwrap();
        let old = root.join("velho/x.php");
        let renames = [(root.join("velho"), root.join("novo"))];
        assert_eq!(follow(&old, None, &renames, &[]), Some(root.join("novo/x.php")));
        let when = fs::metadata(root.join("novo/x.php")).unwrap().modified().ok();
        assert_eq!(follow(&old, when, &[], &[root.join("novo/x.php")]), Some(root.join("novo/x.php")));
        assert_eq!(follow(&root.join("novo/x.php"), when, &renames, &[]), None);
    }
}
