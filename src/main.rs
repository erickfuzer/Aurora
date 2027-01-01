mod core;
mod editor;
mod link;
mod ui;

use eframe::egui;
use std::path::PathBuf;

const HELP: &str = "Aurora, uma IDE leve.

Uso: aurora [pasta ou arquivos]

  --nova      abre outra janela, vazia
  --mcp       conversa com o Claude Code, sem janela
  --version   mostra a versão
  --help      mostra esta ajuda";

fn main() -> eframe::Result {
    let mut paths = Vec::new();
    let mut fresh = false;
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("--mcp") => {
                let folder = std::env::current_dir().unwrap_or_default();
                link::mcp::bridge(std::io::stdin().lock(), std::io::stdout(), link::instance::folder().as_deref(), &folder);
                return Ok(());
            }
            Some("--version" | "-V") => return Ok(println!("Aurora {}", core::update::CURRENT)),
            Some("--help" | "-h") => return Ok(println!("{HELP}")),
            Some("--nova") => fresh = true,
            _ => {
                let path = std::path::absolute(&arg).unwrap_or_else(|_| PathBuf::from(&arg));
                if path.exists() {
                    paths.push(path);
                } else {
                    eprintln!("Não existe: {}", path.display());
                }
            }
        }
    }
    // Arquivos soltos vão para a Aurora que já está aberta. Uma pasta abre a própria janela.
    let socket = link::instance::folder().map(|folder| folder.join("janela"));
    let only_files = !paths.is_empty() && paths.iter().all(|p| p.is_file());
    if only_files && !fresh && socket.as_ref().is_some_and(|s| link::instance::send(s, &paths)) {
        return Ok(());
    }

    let icon = eframe::icon_data::from_png_bytes(ui::icons::LOGO).expect("o ícone vem dentro do programa");
    let viewport = egui::ViewportBuilder::default()
        .with_app_id("aurora")
        .with_title("Aurora")
        .with_icon(icon)
        .with_decorations(false)
        .with_transparent(true)
        .with_inner_size([1320.0, 860.0])
        .with_min_inner_size([640.0, 420.0])
        .with_drag_and_drop(true);
    let options = eframe::NativeOptions { viewport, renderer: eframe::Renderer::Wgpu, centered: true, ..Default::default() };
    let create: eframe::AppCreator = Box::new(move |cc| {
        let mut app = ui::app::App::new(&cc.egui_ctx, core::settings::Settings::default_path());
        app.online = true;
        if let Some(listener) = socket.and_then(|s| link::instance::Listener::bind(&s)) {
            app.listen(listener);
        }
        if !paths.iter().any(|p| p.is_dir()) && !fresh && let Some(last) = app.settings.last_folder.clone().filter(|f| f.is_dir()) {
            app.open_folder(&last);
        }
        app.open_paths(&paths);
        Ok(Box::new(app))
    });
    eframe::run_native("aurora", options, create)
}
