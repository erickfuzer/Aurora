//! O aviso de versão nova. Nada é baixado sem um clique.

use super::app::{App, Dialog};
use crate::core::settings::Settings;
use crate::core::update;

#[derive(Default)]
pub struct Updates {
    checked: bool,
    busy: bool,
}

impl Updates {
    pub fn pending(&self, settings: &Settings) -> Option<String> {
        if !settings.check_for_updates || self.busy {
            return None;
        }
        update::pending(update::CURRENT, settings.latest_version.as_deref(), settings.dismissed_version.as_deref()).map(|v| v.text)
    }
}

impl App {
    /// Uma consulta por abertura, só no programa de verdade.
    pub fn tick_updates(&mut self) {
        if !self.updates.checked && self.settings.check_for_updates && self.online {
            self.check_updates(false);
        }
    }

    pub fn check_updates(&mut self, manual: bool) {
        self.updates.checked = true;
        if manual {
            self.status("Procurando versão nova...");
        }
        self.mail.work(update::fetch_latest, move |app, latest| {
            let Some(latest) = latest else {
                if manual {
                    app.status("Não foi possível consultar as versões. Confira a internet.");
                }
                return;
            };
            if manual {
                app.settings.dismissed_version = None;
            }
            let found = update::pending(update::CURRENT, Some(&latest), None);
            app.settings.latest_version = Some(latest);
            app.save_settings();
            if manual {
                app.status(found.map_or("Esta é a versão mais nova.".into(), |v| format!("A versão {} está disponível.", v.text)));
            }
        });
    }

    pub fn dismiss_update(&mut self) {
        self.settings.dismissed_version = self.updates.pending(&self.settings);
        self.save_settings();
    }

    pub fn install_update(&mut self) {
        let Some(version) = self.updates.pending(&self.settings) else { return };
        let body = "A Aurora baixa a versão nova do GitHub e troca o programa. Ela vale na próxima vez que você abrir.";
        self.dialog = Some(Dialog::new(format!("Atualizar para a {version}?"), body).button("Atualizar", |app, _| {
            app.updates.busy = true;
            app.status("Baixando a versão nova...");
            app.mail.work(update::install, |app, done| {
                app.updates.busy = false;
                match done {
                    Ok(_) => {
                        app.settings.latest_version = None;
                        app.save_settings();
                        app.status("Pronto. Feche e abra a Aurora para usar a versão nova.");
                    }
                    Err(error) => app.status(error),
                }
            });
        }));
    }
}
