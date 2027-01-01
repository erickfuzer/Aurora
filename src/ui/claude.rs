//! O que o Claude Code vê da Aurora. Nada aqui muda o projeto nem a janela: ele só lê.

use super::app::{App, Tab};
use crate::core::process;
use crate::link::dbgp::Variable;
use crate::link::lsp_models::Severity;
use crate::link::{instance, mcp};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

const MAX_VARIABLES: usize = 150;
const MAX_VALUE: usize = 300;
const UNSAVED: &str = "Atenção: as alterações não salvas só existem na tela da Aurora, e o arquivo no disco ainda não as tem. Antes de editar este arquivo, peça para a pessoa salvar (Ctrl S), ou ligar Salvar sozinho nas Configurações.";

#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub enum State {
    #[default]
    Unknown,
    Busy,
    Missing,
    Connected,
    Disconnected,
}

#[derive(Default)]
pub struct Claude {
    pub host: Option<mcp::Host>,
    pub state: State,
    pub status: String,
}

/// Roda o Claude Code e devolve se deu certo e o que ele escreveu.
fn claude(folder: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = process::command("claude");
    command.args(args).current_dir(folder);
    match process::run(command, None, Duration::from_secs(30)) {
        Ok(output) if output.code == 0 => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        Ok(output) => Err(format!("{}{}", output.stderr, String::from_utf8_lossy(&output.stdout))),
        Err(process::Failure::TimedOut) => Err("O Claude Code demorou demais para responder.".into()),
        Err(_) => Err("Não foi possível abrir o Claude Code.".into()),
    }
}

impl App {
    pub fn start_claude_host(&mut self) {
        self.claude.host = None;
        let (Some(sockets), Some(root)) = (instance::folder(), self.root.clone()) else { return };
        let mail = self.mail.clone();
        let sink = Arc::new(move |question: mcp::Question| {
            mail.send(move |app| {
                let _ = question.reply.send(app.claude_answer(&question.tool));
            });
        });
        self.claude.host = mcp::Host::start(&sockets, &root, sink);
    }

    pub fn check_claude(&mut self) {
        if process::which("claude").is_none() {
            self.claude.state = State::Missing;
            self.claude.status = "O Claude Code não está instalado neste computador. Depois de instalar, volte aqui para conectar.".into();
            return;
        }
        if self.claude.state == State::Busy {
            return;
        }
        self.claude.state = State::Busy;
        self.claude.status = "Verificando...".into();
        let folder = self.working_folder();
        self.mail.work(move || claude(&folder, &["mcp", "get", "aurora"]).is_ok(), |app, connected| app.claude_known(connected));
    }

    fn claude_known(&mut self, connected: bool) {
        (self.claude.state, self.claude.status) = if connected {
            (State::Connected, "Conectado. Vale para o Claude Code aberto a partir de agora; um que já estava aberto precisa ser reiniciado.".into())
        } else {
            (State::Disconnected, "Desconectado. O Claude Code não vê nada da Aurora.".into())
        };
    }

    /// Só com o clique da pessoa: grava ou tira a Aurora da configuração do Claude Code.
    pub fn connect_claude(&mut self, connect: bool) {
        if matches!(self.claude.state, State::Busy | State::Missing) {
            return;
        }
        self.claude.state = State::Busy;
        self.claude.status = if connect { "Conectando..." } else { "Desconectando..." }.into();
        let folder = self.working_folder();
        self.mail.work(
            move || {
                // Tira a anterior, que pode apontar para outro lugar, antes de gravar a nova.
                let _ = claude(&folder, &["mcp", "remove", "--scope", "user", "aurora"]);
                if !connect {
                    return Ok(false);
                }
                let program = std::env::current_exe().map_err(|e| e.to_string())?;
                let program = program.to_str().ok_or("O caminho da Aurora tem letras que o Claude Code não aceita.")?;
                claude(&folder, &["mcp", "add", "--scope", "user", "aurora", "--", program, "--mcp"]).map(|_| true)
            },
            |app, result: Result<bool, String>| match result {
                Ok(connected) => app.claude_known(connected),
                Err(error) => {
                    app.claude.state = State::Disconnected;
                    app.claude.status = format!("Não foi possível conectar: {}", error.trim().lines().next().unwrap_or_default());
                }
            },
        );
    }

    pub fn claude_answer(&self, tool: &str) -> String {
        let text = match tool {
            "editor_atual" => self.claude_editor(),
            "problemas" => self.claude_problems(),
            "depuracao" => self.claude_debug(),
            "saida_execucao" => self.claude_output(),
            _ => format!("Ferramenta desconhecida: {tool}"),
        };
        text.trim_end().to_owned()
    }

    fn claude_editor(&self) -> String {
        let mut text = format!("Pasta do projeto: {}\n", self.root.as_deref().map_or("nenhuma".into(), |r| r.display().to_string()));
        let Some(tab) = self.active_id().and_then(|id| self.tab(id)) else { return text + "Nenhum arquivo aberto." };
        let label = |tab: &Tab| tab.path().map_or_else(|| tab.name(), |p| self.relative(p));
        match tab {
            Tab::Picture(_) => _ = writeln!(text, "Arquivo aberto: {}, uma imagem.", label(tab)),
            Tab::Text(doc) => {
                let buffer = &doc.buffer;
                let line = buffer.line_of(buffer.caret);
                let column = buffer.text()[buffer.line_range(line).start..buffer.caret].chars().count() + 1;
                let name = if doc.path.is_none() { format!("{} (aba sem nome, nunca salva)", doc.name()) } else { label(tab) };
                let dirty = if buffer.is_dirty() { ", com alterações ainda não salvas" } else { "" };
                _ = writeln!(text, "Arquivo aberto: {name}, cursor na linha {}, coluna {column}{dirty}.", line + 1);
                if buffer.has_selection() {
                    let range = buffer.selection();
                    let (first, last) = (buffer.line_of(range.start), buffer.line_of(range.end));
                    _ = writeln!(text, "Selecionado: \"{}\"\nNas linhas {} a {}:", shorten(buffer.selected(), 2000), first + 1, last + 1);
                    for line in first..=last.min(first + 79) {
                        _ = writeln!(text, "{}: {}", line + 1, buffer.line(line));
                    }
                } else {
                    _ = writeln!(text, "Nada selecionado. A linha do cursor:\n{}: {}", line + 1, buffer.line(line));
                }
                if buffer.is_dirty() && doc.path.is_some() {
                    _ = writeln!(text, "{UNSAVED}");
                }
            }
        }
        let others: Vec<String> =
            self.tabs.iter().filter(|t| t.id() != tab.id()).map(|t| label(t) + if t.dirty() { " (não salvo)" } else { "" }).collect();
        if !others.is_empty() {
            _ = write!(text, "Outras abas: {}.", others.join(", "));
        }
        text
    }

    fn claude_problems(&self) -> String {
        if self.language.problems.values().all(Vec::is_empty) {
            return if self.tabs.is_empty() { "Nenhum arquivo aberto, e a Aurora só verifica os arquivos abertos." } else { "Nenhum erro ou aviso nos arquivos abertos." }.into();
        }
        let mut text = String::new();
        let mut unsaved = false;
        for (path, list) in self.language.problems.iter().filter(|(_, list)| !list.is_empty()) {
            let dirty = self.tab_of(path).is_some_and(Tab::dirty);
            unsaved |= dirty;
            _ = writeln!(text, "{}{}", self.relative(path), if dirty { " (com alterações não salvas)" } else { "" });
            for problem in list {
                let kind = match problem.severity {
                    Severity::Error => "erro",
                    Severity::Warning => "aviso",
                    _ => "dica",
                };
                let at = problem.span.start;
                _ = writeln!(text, "  linha {}, coluna {}, {kind}: {}", at.line + 1, at.character + 1, problem.message);
            }
        }
        if unsaved {
            text += UNSAVED;
        }
        text
    }

    fn claude_debug(&self) -> String {
        let mut text = String::new();
        let debug = &self.debug;
        match &debug.pause {
            None if debug.server.is_none() => text += "A depuração não está ligada.\n",
            None if debug.listening => text += "A Aurora está ouvindo o servidor, esperando uma página parar.\n",
            None => text += "A depuração está ligada, mas o programa não está parado: falta abrir a página ou chegar a um ponto de parada.\n",
            Some(pause) => {
                if let Some(top) = pause.frames.first() {
                    _ = writeln!(text, "Parado em {}, linha {}, em {}.", self.relative(&top.path), top.line, top.name);
                    if let Some(line) = self.source_line(&top.path, top.line) {
                        _ = writeln!(text, "{}: {}", top.line, line.trim());
                    }
                }
                if pause.frames.len() > 1 {
                    text += "Pilha de chamadas, de onde parou até o começo:\n";
                    for frame in &pause.frames {
                        _ = writeln!(text, "  {} em {}, linha {}", frame.name, self.relative(&frame.path), frame.line);
                    }
                }
                let mut lines = 0;
                if let Some(frame) = pause.frames.get(debug.frame) {
                    if debug.frame == 0 {
                        text += "Variáveis:\n";
                    } else {
                        _ = writeln!(text, "Variáveis do nível escolhido na tela ({}):", frame.name);
                    }
                    frame.variables.iter().for_each(|v| describe(&mut text, v, 1, &mut lines));
                    if frame.variables.is_empty() {
                        text += "  nenhuma\n";
                    }
                }
                if !pause.watches.is_empty() {
                    text += "Expressões vigiadas:\n";
                    pause.watches.iter().for_each(|v| describe(&mut text, v, 1, &mut lines));
                }
                let output: Vec<char> = debug.output.chars().chain(debug.held.chars()).collect();
                if !output.is_empty() {
                    let tail: String = output[output.len().saturating_sub(3000)..].iter().collect();
                    _ = writeln!(text, "O que a página já escreveu:\n{tail}");
                }
            }
        }
        let points = self.all_breakpoints();
        text += if points.is_empty() { "Nenhum ponto de parada marcado." } else { "Pontos de parada:\n" };
        for (path, lines) in &points {
            for (line, condition) in lines {
                let when = if condition.is_empty() { String::new() } else { format!(", só quando {condition}") };
                _ = writeln!(text, "  {}, linha {line}{when}", self.relative(path));
            }
        }
        text
    }

    fn source_line(&self, path: &Path, line: u32) -> Option<String> {
        let line = (line as usize).checked_sub(1)?;
        if let Some(doc) = self.docs().find(|d| d.path.as_deref() == Some(path)) {
            return (line < doc.buffer.line_count()).then(|| doc.buffer.line(line).to_owned());
        }
        std::fs::read_to_string(path).ok()?.lines().nth(line).map(Into::into)
    }

    fn claude_output(&self) -> String {
        let Some(task) = &self.capsule.task else { return "Nada foi executado nesta janela ainda.".into() };
        let state = if task.terminal.is_running() { "ainda está rodando" } else { "já terminou" };
        format!("Comando: {}, {state}.\nÚltimas linhas da saída:\n{}", task.command, task.terminal.tail(60))
    }
}

fn describe(text: &mut String, variable: &Variable, depth: usize, lines: &mut usize) {
    *lines += 1;
    if *lines > MAX_VARIABLES {
        if *lines == MAX_VARIABLES + 1 {
            text.push_str("  (mais variáveis, cortadas)\n");
        }
        return;
    }
    let value = if variable.value.is_empty() && !variable.children.is_empty() { String::new() } else { format!(" = {}", shorten(&variable.value, MAX_VALUE)) };
    _ = writeln!(text, "{}{}{value} ({})", "  ".repeat(depth), variable.name, variable.kind);
    if depth < 4 {
        variable.children.iter().for_each(|child| describe(text, child, depth + 1, lines));
    }
}

fn shorten(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}...", &text[..cut]),
        None => text.to_owned(),
    }
}
