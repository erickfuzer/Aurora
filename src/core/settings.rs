//! As preferências, em ~/.config/aurora/settings.json.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const RECENT_LIMIT: usize = 8;
pub const DEFAULT_FONT: f32 = 13.5;
pub const MIN_FONT: f32 = 8.0;
pub const MAX_FONT: f32 = 36.0;

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(default)]
pub struct SessionFile {
    pub path: PathBuf,
    pub caret: usize,
    pub scroll: f32,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(default)]
pub struct Session {
    pub files: Vec<SessionFile>,
    pub active: Option<PathBuf>,
    /// Linhas a partir de 1, mesmo de arquivos que não estão abertos.
    pub breakpoints: BTreeMap<PathBuf, BTreeMap<u32, String>>,
    pub watches: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub theme: String,
    pub last_folder: Option<PathBuf>,
    pub sidebar_width: f32,
    pub font_size: f32,
    pub word_wrap: bool,
    pub indent_size: usize,
    pub indent_with_tabs: bool,
    pub auto_close_pairs: bool,
    pub svg_preview: bool,
    pub auto_save: bool,
    pub live_reload: bool,
    pub listen_to_server: bool,
    pub recent_folders: Vec<PathBuf>,
    pub check_for_updates: bool,
    pub latest_version: Option<String>,
    pub dismissed_version: Option<String>,
    /// Guardado aqui, e não no projeto: abrir um repositório de terceiros nunca define o que o Executar faz.
    pub run_commands: BTreeMap<PathBuf, String>,
    pub sessions: BTreeMap<PathBuf, Session>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "grafite".into(),
            last_folder: None,
            sidebar_width: 232.0,
            font_size: DEFAULT_FONT,
            word_wrap: false,
            indent_size: 4,
            indent_with_tabs: false,
            auto_close_pairs: true,
            svg_preview: true,
            auto_save: false,
            live_reload: true,
            listen_to_server: false,
            recent_folders: Vec::new(),
            check_for_updates: true,
            latest_version: None,
            dismissed_version: None,
            run_commands: BTreeMap::new(),
            sessions: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn default_path() -> PathBuf {
        if let Some(path) = std::env::var_os("AURORA_SETTINGS") {
            return path.into();
        }
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| std::env::home_dir().unwrap_or_default().join(".config"))
            .join("aurora/settings.json")
    }

    pub fn load(path: &Path) -> Self {
        let mut settings: Self =
            std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        settings.font_size = settings.font_size.clamp(MIN_FONT, MAX_FONT);
        settings.indent_size = settings.indent_size.clamp(1, 8);
        settings.sidebar_width = settings.sidebar_width.clamp(160.0, 520.0);
        settings
    }

    /// Passa por um arquivo temporário: um desligamento no meio não perde as preferências.
    pub fn save(&self, path: &Path) {
        // Perder a preferência não deve impedir o uso da IDE.
        let _ = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(path.parent().unwrap_or(Path::new("/")))?;
            let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
            std::fs::write(&temporary, serde_json::to_string_pretty(self).unwrap_or_default())?;
            std::fs::rename(temporary, path)
        })();
    }

    pub fn remember_folder(&mut self, folder: &Path) {
        self.recent_folders.retain(|f| f != folder);
        self.recent_folders.insert(0, folder.to_owned());
        self.recent_folders.truncate(RECENT_LIMIT);
        self.last_folder = Some(folder.to_owned());
    }

    pub fn indent_unit(&self) -> String {
        if self.indent_with_tabs { "\t".into() } else { " ".repeat(self.indent_size) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn salva_e_le_igual() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a/settings.json");
        let mut settings = Settings::default();
        for n in 0..12 {
            settings.remember_folder(Path::new(&format!("/p{n}")));
        }
        settings.remember_folder(Path::new("/p9"));
        assert_eq!(settings.recent_folders.len(), RECENT_LIMIT);
        assert_eq!(settings.recent_folders[0], Path::new("/p9"));
        let session = settings.sessions.entry("/p9".into()).or_default();
        session.breakpoints.entry("/p9/a.php".into()).or_default().insert(3, "$i == 5".into());
        settings.save(&path);
        assert_eq!(Settings::load(&path), settings);
        std::fs::write(&path, "{ quebrado").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        std::fs::write(&path, r#"{"theme":"claro"}"#).unwrap();
        assert_eq!(Settings::load(&path).indent_size, 4);
    }
}
