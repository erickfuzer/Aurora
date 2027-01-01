//! A janela inteira, desenhada só na memória. Com AURORA_SHOTS=pasta, cada cena vira um PNG em alta definição.

use super::app::{App, Side};
use super::capsule::View;
use super::settings_panel::Section;
use crate::link::dbgp::{DebugEvent, Frame, Pause, Variable};
use eframe::egui::{Key, Modifiers, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const CATALOG: &str = "<?php

namespace Observatorio;

// Estrelas mais brilhantes vistas da Terra.
final class Catalogo
{
    private array $estrelas = [
        'Sirius' => -1.46,
        'Canopus' => -0.74,
        'Arcturus' => -0.05,
    ];

    public function maisBrilhante(): string
    {
        $ordenadas = $this->estrelas;
        asort($ordenadas);

        return array_key_first($ordenadas);
    }
}
";

/// No Linux, a janela de verdade conta o Ctrl nos dois campos.
const CTRL: Modifiers = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };

struct Project {
    _folder: tempfile::TempDir,
    root: PathBuf,
}

fn write(root: &Path, name: &str, text: &str) {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn project() -> Project {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap().join("observatorio");
    write(&root, "public/estilos.css", ".estrela {\n    color: #9db7ff;\n    background: rgba(20, 24, 40, 0.8);\n}\n");
    write(&root, "public/index.php", "<?php require 'src/Catalogo.php'; ?>\n<h1>Observatório</h1>\n");
    write(&root, "src/Catalogo.php", CATALOG);
    write(&root, "README.md", "# Observatório\n\nUm catálogo de estrelas.\n");
    write(&root, ".gitignore", "vendor/\n");
    let git = |args: &[&str]| {
        let ok = Command::new("git").args(["-c", "user.name=Ana", "-c", "user.email=ana@example.com", "-c", "commit.gpgsign=false"]).args(args).current_dir(&root).output().unwrap();
        assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "Primeiro catálogo"]);
    let changed = CATALOG.replace("        'Arcturus'", "        'Alpha Centauri' => -0.27,\n        'Arcturus'").replace("maisBrilhante()", "maisBrilhantes(int $quantas = 3)");
    write(&root, "src/Catalogo.php", &changed);
    write(&root, "src/Constelacao.php", "<?php\n\nfinal class Constelacao {}\n");
    Project { _folder: folder, root }
}

type Window = Harness<'static, App>;

fn window(project: &Project) -> Window {
    let settings = project.root.parent().unwrap().join("ajustes.json");
    // O dobro dos pontos só quando alguém quer as imagens.
    let scale = if std::env::var_os("AURORA_SHOTS").is_some() { 2.0 } else { 1.0 };
    let mut window = Harness::builder().with_size(vec2(1320.0, 860.0)).with_pixels_per_point(scale).with_render_cursor(false).with_max_steps(40).wgpu().build_eframe(move |cc| App::new(&cc.egui_ctx, settings));
    window.state_mut().open_folder(&project.root);
    until(&mut window, "o Git responder", |app| app.git.snapshot.is_some());
    window
}

/// Anda os quadros até o que se espera acontecer.
fn until(window: &mut Window, what: &str, done: impl Fn(&App) -> bool) {
    let start = Instant::now();
    loop {
        window.step();
        if done(window.state()) {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "demorou: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn shot(window: &mut Window, name: &str) {
    window.run_steps(12);
    let image = window.render().unwrap();
    if let Some(folder) = std::env::var_os("AURORA_SHOTS") {
        image.save(Path::new(&folder).join(format!("{name}.png"))).unwrap();
    }
}

fn type_text(window: &mut Window, text: &str) {
    window.event(eframe::egui::Event::Text(text.into()));
    window.step();
}

#[test]
fn mostra_o_editor_e_os_paineis() {
    let p = project();
    let mut w = window(&p);
    w.state_mut().open_file(&p.root.join("public/estilos.css"));
    w.state_mut().open_file(&p.root.join("src/Catalogo.php"));
    until(&mut w, "as marcas do Git", |app| app.active().is_some_and(|d| !d.changes.is_empty()));
    w.state_mut().go_to(&p.root.join("src/Catalogo.php"), 17, 10);
    shot(&mut w, "editor");
    w.state_mut().set_theme("claro");
    shot(&mut w, "editor-claro");
    w.state_mut().set_theme("grafite");
    w.state_mut().open_palette();
    shot(&mut w, "comando");
    w.state_mut().palette = None;
    w.state_mut().toggle_git();
    shot(&mut w, "git");
    w.get_by_label("src/Catalogo.php").click();
    until(&mut w, "a comparação", |app| app.git.diff.is_some());
    shot(&mut w, "comparacao");
    w.state_mut().set_theme("claro");
    shot(&mut w, "claro");
}

#[test]
fn mostra_configuracoes_e_busca() {
    let p = project();
    let mut w = window(&p);
    shot(&mut w, "vazio");
    w.state_mut().open_file(&p.root.join("public/estilos.css"));
    w.state_mut().toggle_settings(Some(Section::Editor));
    shot(&mut w, "configuracoes");
    w.state_mut().toggle_settings(None);
    w.state_mut().toggle_split();
    w.state_mut().open_file(&p.root.join("README.md"));
    w.run_steps(2);
    w.state_mut().open_search();
    w.run_steps(3);
    type_text(&mut w, "estrelas");
    until(&mut w, "a busca", |app| app.search.has_results());
    shot(&mut w, "busca");
    assert_eq!(w.state().panel, Side::Search);
    w.get_by_label_contains("private array").click();
    w.run_steps(3);
    let doc = w.state().active().unwrap();
    assert!(doc.is_php());
    assert_eq!((&doc.buffer.text()[doc.buffer.selection()], doc.buffer.line_of(doc.buffer.caret)), ("estrelas", 7));
}

#[test]
fn mostra_a_depuracao() {
    let p = project();
    let mut w = window(&p);
    let path = p.root.join("src/Catalogo.php");
    w.state_mut().open_file(&path);
    w.state_mut().toggle_breakpoint(17);
    let variable = |name: &str, kind: &str, value: &str, children: Vec<Variable>| Variable { name: name.into(), full: name.into(), kind: kind.into(), value: value.into(), children };
    let list = vec![variable("'Sirius'", "float", "-1.46", vec![]), variable("'Canopus'", "float", "-0.74", vec![])];
    let frames = vec![
        Frame { path: path.clone(), line: 18, name: "maisBrilhantes()".into(), variables: vec![variable("$ordenadas", "array", "array(4)", list), variable("$quantas", "int", "3", vec![])] },
        Frame { path: p.root.join("public/index.php"), line: 1, name: "Arquivo principal".into(), variables: vec![] },
    ];
    w.state_mut().debug.watches = vec!["count($ordenadas)".into()];
    w.state_mut().start_debugger_for_test();
    w.state_mut().debug_event(DebugEvent::Paused(Pause { frames, watches: vec![variable("count($ordenadas)", "int", "4", vec![])], held: "<h1>Olá</h1>".into() }));
    assert_eq!(w.state().capsule.view, View::Variables);
    shot(&mut w, "depuracao");
    w.state_mut().set_theme("claro");
    shot(&mut w, "depuracao-claro");
    let answer = w.state().claude_answer("depuracao");
    assert!(answer.contains("Parado em src/Catalogo.php, linha 18, em maisBrilhantes()") && answer.contains("$quantas = 3 (int)"), "{answer}");
}

#[test]
fn escreve_salva_e_desfaz() {
    let p = project();
    let mut w = window(&p);
    let path = p.root.join("README.md");
    w.state_mut().open_file(&path);
    w.run_steps(3);
    type_text(&mut w, "Oi ");
    assert!(w.state().active().unwrap().buffer.is_dirty());
    w.key_press_modifiers(CTRL, Key::S);
    w.step();
    assert!(std::fs::read_to_string(&path).unwrap().starts_with("Oi # Observatório"));
    assert!(!w.state().active().unwrap().buffer.is_dirty());
    w.key_press_modifiers(CTRL, Key::Z);
    w.step();
    let text = w.state().active().unwrap().buffer.text().to_owned();
    assert!(text.starts_with("# Obs"), "{text}");
    // Com algo por salvar, fechar a aba pergunta.
    w.key_press_modifiers(CTRL, Key::W);
    w.step();
    assert!(w.state().dialog.is_some());
    w.key_press(Key::Escape);
    w.step();
    assert!(w.state().dialog.is_none() && w.state().tabs.len() == 1);
}

#[test]
fn acompanha_o_que_muda_no_disco() {
    let p = project();
    let mut w = window(&p);
    let path = p.root.join("README.md");
    w.state_mut().open_file(&path);
    std::thread::sleep(Duration::from_millis(200));
    std::fs::write(&path, "de fora\n").unwrap();
    until(&mut w, "recarregar", |app| app.active().unwrap().buffer.text() == "de fora\n");
    std::fs::rename(&path, p.root.join("LEIA.md")).unwrap();
    until(&mut w, "seguir o nome novo", |app| app.active_path().unwrap().ends_with("LEIA.md"));
    // Mudou dos dois lados: a Aurora não escolhe sozinha.
    w.run_steps(3);
    type_text(&mut w, "meu ");
    std::fs::write(p.root.join("LEIA.md"), "outro\n").unwrap();
    until(&mut w, "notar o conflito", |app| app.active().unwrap().changed_outside);
    w.state_mut().save_active();
    w.step();
    assert!(w.state().dialog.is_some());
    assert_eq!(std::fs::read_to_string(p.root.join("LEIA.md")).unwrap(), "outro\n");
}

#[test]
fn guarda_a_sessao() {
    let p = project();
    let mut w = window(&p);
    w.state_mut().go_to(&p.root.join("src/Catalogo.php"), 6, 3);
    w.state_mut().toggle_breakpoint(4);
    w.state_mut().open_file(&p.root.join("README.md"));
    // Sem fechar a janela: é o que sobra de um desligamento.
    w.step();
    drop(w);
    let w = window(&p);
    let app = w.state();
    assert_eq!(app.tabs.len(), 2);
    assert!(app.active_path().unwrap().ends_with("README.md"));
    let doc = app.docs().find(|d| d.is_php()).unwrap();
    assert_eq!(doc.buffer.line_of(doc.buffer.caret), 5);
    assert!(doc.breakpoints.contains_key(&5));
}

#[test]
fn executa_e_mostra_a_saida() {
    let p = project();
    let mut w = window(&p);
    w.state_mut().settings.run_commands.insert(p.root.clone(), "echo saiu-daqui; ls".into());
    w.key_press(Key::F5);
    until(&mut w, "o programa terminar", |app| app.capsule.task.as_ref().is_some_and(|t| !t.terminal.is_running()) && app.status.is_some());
    let answer = w.state().claude_answer("saida_execucao");
    assert!(answer.contains("saiu-daqui") && answer.contains("README.md") && answer.contains("código 0"), "{answer}");
    shot(&mut w, "terminal");
}

#[test]
fn faz_commit_pelo_painel() {
    let p = project();
    Command::new("git").args(["config", "user.name", "Ana"]).current_dir(&p.root).status().unwrap();
    Command::new("git").args(["config", "user.email", "ana@example.com"]).current_dir(&p.root).status().unwrap();
    Command::new("git").args(["config", "commit.gpgsign", "false"]).current_dir(&p.root).status().unwrap();
    let mut w = window(&p);
    w.key_press_modifiers(CTRL | Modifiers::SHIFT, Key::G);
    w.run_steps(3);
    type_text(&mut w, "Mais estrelas");
    w.get_by_label("Incluir src/Constelacao.php no commit").click();
    w.run_steps(2);
    w.get_by_label("Fazer commit").click();
    until(&mut w, "o commit", |app| app.git.snapshot.as_ref().is_some_and(|s| s.status.changes.len() == 1));
    let log = Command::new("git").args(["log", "-1", "--format=%s", "--name-only"]).current_dir(&p.root).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&log.stdout).trim(), "Mais estrelas\n\nsrc/Catalogo.php");
}

#[test]
fn sugere_e_expande_trechos() {
    let p = project();
    write(&p.root, "pagina.html", "\n");
    let mut w = window(&p);
    w.state_mut().open_file(&p.root.join("pagina.html"));
    w.run_steps(3);
    for c in ["u", "l", ">", "l", "i", "*", "2"] {
        type_text(&mut w, c);
    }
    shot(&mut w, "sugestoes");
    w.key_press(Key::Tab);
    w.step();
    let text = w.state().active().unwrap().buffer.text().to_owned();
    assert_eq!(text, "<ul>\n    <li></li>\n    <li></li>\n</ul>\n");
    w.state_mut().open_file(&p.root.join("src/Constelacao.php"));
    w.run_steps(3);
    w.key_press_modifiers(CTRL, Key::End);
    for c in ["f", "o", "r", "e", "a", "c", "h"] {
        type_text(&mut w, c);
    }
    shot(&mut w, "trechos");
    w.key_press(Key::Enter);
    w.step();
    assert!(w.state().active().unwrap().buffer.text().contains("foreach ($"), "{}", w.state().active().unwrap().buffer.text());
}

#[test]
fn procura_e_troca_no_arquivo() {
    let p = project();
    let mut w = window(&p);
    w.state_mut().open_file(&p.root.join("src/Catalogo.php"));
    w.run_steps(3);
    w.key_press_modifiers(CTRL, Key::H);
    w.run_steps(3);
    type_text(&mut w, "$ordenadas");
    w.step();
    assert_eq!(w.state().find.matches.len(), 3);
    shot(&mut w, "procurar");
    w.get_by_label("Trocar todos").click();
    w.run_steps(2);
    assert!(!w.state().active().unwrap().buffer.text().contains("$ordenadas"));
    w.key_press(Key::Escape);
    w.run_steps(2);
    assert!(!w.state().find.open);
    w.key_press_modifiers(CTRL, Key::Z);
    w.step();
    assert!(w.state().active().unwrap().buffer.text().contains("$ordenadas"));
}

#[test]
fn resolve_um_conflito() {
    let p = project();
    let git = |args: &[&str]| Command::new("git").args(["-c", "user.name=Ana", "-c", "user.email=ana@example.com", "-c", "commit.gpgsign=false"]).args(args).current_dir(&p.root).output().unwrap();
    git(&["stash", "-q", "-u"]);
    git(&["switch", "-q", "-c", "outro"]);
    write(&p.root, "README.md", "# Deles\n");
    git(&["commit", "-qam", "deles"]);
    git(&["switch", "-q", "main"]);
    write(&p.root, "README.md", "# Meu\n");
    git(&["commit", "-qam", "meu"]);
    git(&["merge", "outro"]);
    let mut w = window(&p);
    assert!(w.state().git.snapshot.as_ref().unwrap().in_conflict());
    w.state_mut().toggle_git();
    w.run_steps(3);
    w.get_by_label("README.md").click();
    until(&mut w, "a comparação", |app| app.git.diff.is_some());
    shot(&mut w, "conflito");
    w.get_by_label("Juntar os dois").click();
    w.run_steps(3);
    assert_eq!(std::fs::read_to_string(p.root.join("README.md")).unwrap(), "# Meu\n# Deles\n");
}

#[test]
fn mostra_cores_e_imagens() {
    let p = project();
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='120' height='80'><circle cx='60' cy='40' r='30' fill='#9db7ff'/></svg>\n";
    write(&p.root, "sol.svg", svg);
    std::fs::write(p.root.join("logo.png"), super::icons::LOGO).unwrap();
    let mut w = window(&p);
    let path = p.root.join("public/estilos.css");
    w.state_mut().open_file(&path);
    w.run_steps(3);
    let found = crate::core::css_colors::find(w.state().active().unwrap().buffer.text(), &path).remove(0);
    let id = w.state().active().unwrap().id;
    w.state_mut().open_color(id, found, eframe::egui::pos2(420.0, 120.0));
    shot(&mut w, "cores");
    w.get_by_label("Trocar o formato").click();
    w.run_steps(2);
    assert!(w.state().active().unwrap().buffer.text().contains("color: rgb("), "{}", w.state().active().unwrap().buffer.text());
    w.state_mut().color_picker = None;
    w.state_mut().open_file(&p.root.join("sol.svg"));
    shot(&mut w, "svg");
    w.state_mut().open_file(&p.root.join("logo.png"));
    shot(&mut w, "imagem");
    assert!(w.state().picture.is_some());
}

/// Com um servidor de linguagem de verdade, quando a máquina tem um.
#[test]
fn conversa_com_o_clangd() {
    if crate::core::process::which("clangd").is_none() {
        return;
    }
    let p = project();
    let path = p.root.join("a.c");
    write(&p.root, "a.c", "int soma(int a, int b) { return a + b; }\nint main(void) { return soma(1, x); }\n");
    let mut w = window(&p);
    w.state_mut().open_file(&path);
    until(&mut w, "o erro do x", |app| app.language.problems.get(&path).is_some_and(|l| l.iter().any(|d| d.message.contains('x'))));
    w.state_mut().show_capsule(View::Problems);
    shot(&mut w, "problemas");
    assert!(w.state().claude_answer("problemas").contains("a.c\n  linha 2, coluna 33, erro"), "{}", w.state().claude_answer("problemas"));
    w.state_mut().go_to(&path, 2, 27);
    w.state_mut().go_to_definition();
    until(&mut w, "a definição", |app| app.active().is_some_and(|d| d.buffer.line_of(d.buffer.caret) == 0));
    w.state_mut().find_uses();
    until(&mut w, "os usos", |app| app.search.has_results());
    w.state_mut().rename_symbol();
    w.run_steps(3);
    type_text(&mut w, "total");
    w.key_press(Key::Enter);
    until(&mut w, "renomear", |app| app.active().unwrap().buffer.text().contains("return total(1, x)"));
    assert!(w.state().active().unwrap().buffer.text().starts_with("int total(int a"));
}

#[test]
fn executa_depurando() {
    let p = project();
    let mut w = window(&p);
    w.state_mut().open_file(&p.root.join("src/Catalogo.php"));
    w.state_mut().toggle_breakpoint(17);
    w.state_mut().start_debugging("grep client_port \"${PHP_INI_SCAN_DIR#*:}\"/*.ini; sleep 20", false);
    let port = w.state().debug.server.as_ref().unwrap().port;
    let xdebug = crate::link::dbgp::tests::fake(port);
    until(&mut w, "parar na linha", |app| app.debug.pause.is_some());
    let answer = w.state().claude_answer("saida_execucao");
    assert!(answer.contains(&port.to_string()), "{answer}");
    w.state_mut().run_or_stop();
    until(&mut w, "a execução acabar", |app| !app.capsule.is_running());
    assert!(w.state().debug.server.is_none() && w.state().debug.pause.is_none());
    assert!(xdebug.join().unwrap().iter().any(|asked| asked.contains("Catalogo.php -n 18")));
}

#[test]
fn fechar_uma_aba_mostra_a_vizinha() {
    let p = project();
    let mut w = window(&p);
    let paths = ["public/estilos.css", "src/Catalogo.php", "README.md"].map(|n| p.root.join(n));
    let ids = paths.clone().map(|path| {
        w.state_mut().open_file(&path);
        w.state().active_id().unwrap()
    });
    w.state_mut().activate(ids[1]);
    w.state_mut().drop_tab(ids[1]);
    assert_eq!(w.state().active_id(), Some(ids[0]));
    w.state_mut().drop_tab(ids[0]);
    assert_eq!(w.state().active_id(), Some(ids[2]));
    w.run_steps(2);
    w.state_mut().drop_tab(ids[2]);
    assert_eq!(w.state().active_id(), None);
    w.run_steps(2);
    // Dos dois lados: fechar um não repete o arquivo do outro quando há mais um.
    for path in &paths {
        w.state_mut().open_file(path);
    }
    w.state_mut().toggle_split();
    w.run_steps(2);
    let left = w.state().panes[0].doc;
    let id = w.state().active_id().unwrap();
    w.state_mut().drop_tab(id);
    w.run_steps(2);
    assert!(w.state().panes.iter().all(|pane| pane.doc.is_some() && pane.doc != Some(id)), "{left:?}");
}

#[test]
fn abre_pasta_e_arquivos_de_uma_vez() {
    let p = project();
    let settings = p.root.parent().unwrap().join("ajustes.json");
    let mut w = Harness::builder().with_size(vec2(900.0, 600.0)).wgpu().build_eframe(move |cc| App::new(&cc.egui_ctx, settings));
    w.state_mut().open_paths(&[p.root.join("README.md"), p.root.clone(), p.root.join("public/index.php")]);
    w.step();
    assert_eq!(w.state().root.as_ref(), Some(&p.root));
    assert_eq!(w.state().tabs.len(), 2);
    assert!(w.state().active_path().unwrap().ends_with("index.php"));
}
