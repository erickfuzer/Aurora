//! Descobre como executar um projeto olhando os arquivos dele.

use super::edit::extension;
use super::files;
use regex::Regex;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const PHP_ADDRESS: &str = "localhost:8000";

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap()
}

static EXECUTABLE_PROJECT: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)<OutputType>\s*(Win)?Exe\s*</OutputType>"));
/// Só nome de máquina e porta: o endereço vira um link que abre no navegador.
static PHP_SERVER: LazyLock<Regex> = LazyLock::new(|| regex(r#"(?i)\bphp"?\s+-S\s+([A-Za-z0-9.-]+):(\d{1,5})\b"#));
static ARTISAN: LazyLock<Regex> = LazyLock::new(|| regex(r#"(?i)\bphp"?\s+artisan\s+serve\b(?:.*?--port[= ](\d{1,5})\b)?"#));
static CALLS_PHP: LazyLock<Regex> = LazyLock::new(|| regex(r#"(?i)^\s*"?php"?(?:\s|$)"#));
static DOCUMENT_FOLDER: LazyLock<Regex> = LazyLock::new(|| regex(r#"(?i)\s-t\s+(?:"([^"]+)"|'([^']+)'|(\S+))"#));

pub fn needs_php(command: &str) -> bool {
    CALLS_PHP.is_match(command)
}

pub fn is_php(file: &Path) -> bool {
    extension(file) == "php"
}

/// Um caminho seguro para o sh, entre aspas só quando precisa.
pub fn quote(text: &str) -> String {
    if !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || "-_./+=:@%,".contains(c)) {
        return text.into();
    }
    format!("'{}'", text.replace('\'', r"'\''"))
}

pub fn detect(root: &Path, active: Option<&Path>) -> Option<String> {
    let has = |name: &str| root.join(name).is_file();
    // PHP vem antes do Node: um projeto Laravel também tem package.json, mas aquele
    // script sobe só a parte visual, e o site não funcionaria.
    dotnet(root)
        .or_else(|| php(root))
        .or_else(|| node(root))
        .or_else(|| has("Cargo.toml").then(|| "cargo run".into()))
        .or_else(|| has("go.mod").then(|| "go run .".into()))
        .or_else(|| has("main.py").then(|| "python3 main.py".into()))
        .or_else(|| (has("Makefile") || has("makefile")).then(|| "make".into()))
        .or_else(|| active_script(root, active?))
}

fn dotnet(root: &Path) -> Option<String> {
    let depth = |path: &Path| path.strip_prefix(root).map_or(99, |p| p.components().count() - 1);
    let mut projects: Vec<PathBuf> =
        files::find_files(root, 5000).into_iter().filter(|p| extension(p) == "csproj" && depth(p) <= 3).collect();
    projects.sort_by_key(|p| depth(p));
    let executable = projects.iter().find(|path| {
        !path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase().contains("test")
            && std::fs::read_to_string(path).is_ok_and(|text| EXECUTABLE_PROJECT.is_match(&text))
    });
    if let Some(path) = executable {
        return Some(format!("dotnet run --project {}", quote(&path.strip_prefix(root).ok()?.to_string_lossy())));
    }
    projects.iter().any(|p| depth(p) == 0).then(|| "dotnet run".into())
}

fn node(root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(root.join("package.json")).ok()?;
    let has = |name: &str| root.join(name).is_file();
    let runner = if has("pnpm-lock.yaml") {
        "pnpm"
    } else if has("yarn.lock") {
        "yarn"
    } else if has("bun.lockb") || has("bun.lock") {
        "bun"
    } else {
        "npm"
    };
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    let scripts = json.get("scripts")?.as_object()?;
    ["dev", "start"].into_iter().find(|name| scripts.contains_key(*name)).map(|name| format!("{runner} run {name}"))
}

fn php(root: &Path) -> Option<String> {
    if root.join("artisan").is_file() {
        return Some("php artisan serve".into());
    }
    if root.join("public/index.php").is_file() {
        return Some(format!("php -S {PHP_ADDRESS} -t public"));
    }
    root.join("index.php").is_file().then(|| format!("php -S {PHP_ADDRESS}"))
}

fn active_script(root: &Path, file: &Path) -> Option<String> {
    // Um .php solto costuma ser página: no terminal, o HTML sairia como texto.
    if is_php(file) && file.starts_with(root) {
        return Some(format!("php -S {PHP_ADDRESS}"));
    }
    let name = quote(&file.strip_prefix(root).unwrap_or(file).to_string_lossy());
    let program = match extension(file).as_str() {
        "py" => "python3",
        "js" | "mjs" => "node",
        "php" => "php",
        "sh" | "bash" => "bash",
        "fish" => "fish",
        "rb" => "ruby",
        "lua" => "lua",
        _ => return None,
    };
    Some(format!("{program} {name}"))
}

/// O endereço do site, quando o comando sobe um servidor PHP.
pub fn site_url(command: &str) -> Option<String> {
    if let Some(server) = PHP_SERVER.captures(command) {
        // 0.0.0.0 significa "aceitar de qualquer lugar", mas não abre no navegador.
        let host = if &server[1] == "0.0.0.0" { "localhost" } else { &server[1] };
        return Some(format!("http://{host}:{}", &server[2]));
    }
    let artisan = ARTISAN.captures(command)?;
    Some(format!("http://127.0.0.1:{}", artisan.get(1).map_or("8000", |p| p.as_str())))
}

/// A página a abrir: em uma pasta de arquivos soltos, como exercícios, é o arquivo em uso.
/// Com página inicial, é sempre ela, para não abrir por engano um arquivo interno do projeto.
pub fn site_page_path(command: &str, root: &Path, file: Option<&Path>) -> String {
    let own_root = PHP_SERVER.is_match(command) && !DOCUMENT_FOLDER.is_match(command) && !root.join("index.php").is_file();
    match file {
        Some(file) if own_root && is_php(file) => url_path(root, file).unwrap_or_else(|| "/".into()),
        _ => "/".into(),
    }
}

/// A pasta que o servidor do PHP mostra: a do projeto, ou a do -t.
pub fn served_root(command: &str, folder: &Path) -> PathBuf {
    match DOCUMENT_FOLDER.captures(command) {
        Some(found) => folder.join(found.iter().skip(1).flatten().next().map_or("", |m| m.as_str())),
        None => folder.to_owned(),
    }
}

pub fn escape(part: &str) -> String {
    let mut out = String::new();
    for byte in part.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%').then(|| text.get(i + 1..i + 3)).flatten();
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// O caminho no endereço de um arquivo dentro da pasta servida, como /trabalho/index.php.
pub fn url_path(root: &Path, file: &Path) -> Option<String> {
    let relative = file.strip_prefix(root).ok()?;
    let parts: Vec<String> = relative.components().map(|c| escape(&c.as_os_str().to_string_lossy())).collect();
    Some(format!("/{}", parts.join("/")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::write;

    #[test]
    fn detecta_cada_projeto() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        assert_eq!(detect(root, None), None);
        let script = root.join("meu script.py");
        write(&script, "").unwrap();
        assert_eq!(detect(root, Some(&script)).unwrap(), "python3 'meu script.py'");
        assert_eq!(detect(root, Some(&root.join("a.php"))).unwrap(), "php -S localhost:8000");
        write(root.join("Makefile"), "").unwrap();
        assert_eq!(detect(root, Some(&script)).unwrap(), "make");
        write(root.join("Cargo.toml"), "").unwrap();
        assert_eq!(detect(root, None).unwrap(), "cargo run");
        write(root.join("package.json"), r#"{"scripts":{"start":"x","dev":"y"}}"#).unwrap();
        write(root.join("yarn.lock"), "").unwrap();
        assert_eq!(detect(root, None).unwrap(), "yarn run dev");
        write(root.join("index.php"), "").unwrap();
        assert_eq!(detect(root, None).unwrap(), "php -S localhost:8000");
        write(root.join("artisan"), "").unwrap();
        assert_eq!(detect(root, None).unwrap(), "php artisan serve");
        write(root.join("App.Tests.csproj"), "<OutputType>Exe</OutputType>").unwrap();
        std::fs::create_dir(root.join("src")).unwrap();
        write(root.join("src/App.csproj"), "<OutputType>WinExe</OutputType>").unwrap();
        assert_eq!(detect(root, None).unwrap(), "dotnet run --project src/App.csproj");
    }

    #[test]
    fn endereco_do_site() {
        assert_eq!(site_url("php -S 0.0.0.0:9000 -t public").unwrap(), "http://localhost:9000");
        assert_eq!(site_url("php artisan serve").unwrap(), "http://127.0.0.1:8000");
        assert_eq!(site_url("php artisan serve --port=81").unwrap(), "http://127.0.0.1:81");
        assert_eq!(site_url("cargo run"), None);
        let root = Path::new("/nada");
        let file = Path::new("/nada/a b/ção.php");
        assert_eq!(site_page_path("php -S localhost:8000", root, Some(file)), "/a%20b/%C3%A7%C3%A3o.php");
        assert_eq!(site_page_path("php -S localhost:8000 -t public", root, Some(file)), "/");
        assert_eq!(served_root("php -S localhost:8000 -t public", root), Path::new("/nada/public"));
        assert_eq!(unescape("/a%20b/%C3%A7%C3%A3o%"), "/a b/ção%");
        assert!(needs_php("php -S x:1") && !needs_php("phpunit"));
    }
}
