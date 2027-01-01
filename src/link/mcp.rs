//! O que o Claude Code vê da Aurora. "aurora --mcp" fala JSON-RPC, uma mensagem por linha, e repassa cada pergunta
//! para a janela aberta na pasta onde o Claude está. Só leitura: nenhuma ferramenta muda nada.

use super::instance::{self, Listener};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX: u64 = 4 * 1024 * 1024;

pub fn tools() -> Value {
    let tool = |name: &str, description: &str| json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":{}}});
    json!([
        tool("editor_atual", "O que a pessoa está vendo na Aurora, a IDE deste terminal: o arquivo aberto, a linha do cursor, o trecho selecionado com os números das linhas, as outras abas e se há alterações não salvas. Use quando ela disser \"isto\", \"esta linha\" ou \"o que selecionei\"."),
        tool("problemas", "Os erros e avisos que a Aurora mostra nos arquivos abertos, vindos do servidor de linguagem, com arquivo, linha e mensagem."),
        tool("depuracao", "O estado da depuração de PHP na Aurora: se está parada, em que arquivo e linha, a pilha de chamadas, as variáveis com os valores, as expressões vigiadas, o que a página já escreveu e os pontos de parada marcados."),
        tool("saida_execucao", "As últimas linhas da saída do botão Executar da Aurora, como o servidor do PHP e os erros dele, e se ainda está rodando."),
    ])
}

/// A ponte que o Claude Code abre, sem janela.
pub fn bridge(input: impl BufRead, mut output: impl Write, sockets: Option<&Path>, folder: &Path) {
    for line in input.lines() {
        let Ok(line) = line else { return };
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
        // Avisos, como "notifications/initialized", não têm resposta.
        let Some(id) = message.get("id").filter(|id| !id.is_null()) else { continue };
        let mut response = answer(&message, sockets, folder);
        response["jsonrpc"] = "2.0".into();
        response["id"] = id.clone();
        if writeln!(output, "{response}").and_then(|_| output.flush()).is_err() {
            return;
        }
    }
}

fn answer(message: &Value, sockets: Option<&Path>, folder: &Path) -> Value {
    let params = &message["params"];
    let text = |text: String, error: bool| json!({"result":{"content":[{"type":"text","text":text}],"isError":error}});
    match message["method"].as_str() {
        Some("initialize") => json!({"result":{
            "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools":{}},
            "serverInfo": {"name":"aurora","version":env!("CARGO_PKG_VERSION")}}}),
        Some("ping") => json!({"result":{}}),
        Some("tools/list") => json!({"result":{"tools":tools()}}),
        Some("tools/call") => {
            let name = params["name"].as_str().unwrap_or_default();
            if !tools().as_array().unwrap().iter().any(|t| t["name"] == name) {
                return text(format!("A Aurora não tem a ferramenta {name}."), true);
            }
            match sockets.and_then(|sockets| ask(sockets, folder, name)) {
                Some(reply) => text(reply, false),
                None => text(
                    format!("Nenhuma Aurora está aberta com a pasta {}. Abra a pasta na Aurora e tente de novo.", folder.display()),
                    true,
                ),
            }
        }
        _ => json!({"error":{"code":-32601,"message":"Método desconhecido."}}),
    }
}

/// A Aurora com esta pasta aberta ou com uma das pastas acima dela: o Claude pode estar numa subpasta do projeto.
fn ask(sockets: &Path, folder: &Path, tool: &str) -> Option<String> {
    let mut stream = folder.ancestors().find_map(|f| UnixStream::connect(instance::project_socket(sockets, f)).ok())?;
    stream.set_read_timeout(Some(TIMEOUT)).ok()?;
    writeln!(stream, "{}", json!({"tool":tool})).ok()?;
    let mut line = String::new();
    BufReader::new(stream).take(MAX).read_line(&mut line).ok()?;
    serde_json::from_str::<Value>(&line).ok()?["text"].as_str().map(String::from)
}

/// Uma pergunta para a janela responder na thread dela.
pub struct Question {
    pub tool: String,
    pub reply: Sender<String>,
}

pub type Sink = Arc<dyn Fn(Question) + Send + Sync>;

/// Ouve pela pasta aberta até ser descartado.
pub struct Host {
    stop: Arc<AtomicBool>,
    path: PathBuf,
}

impl Host {
    pub fn start(sockets: &Path, project: &Path, sink: Sink) -> Option<Self> {
        let path = instance::project_socket(sockets, project);
        let socket = Listener::bind(&path)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        std::thread::spawn(move || {
            for stream in socket.listener.incoming().flatten() {
                if stopped.load(Ordering::SeqCst) {
                    break;
                }
                let sink = sink.clone();
                std::thread::spawn(move || serve(stream, sink));
            }
        });
        Some(Self { stop, path })
    }
}

fn serve(mut stream: UnixStream, sink: Sink) -> Option<()> {
    stream.set_read_timeout(Some(TIMEOUT)).ok()?;
    let mut line = String::new();
    BufReader::new(stream.try_clone().ok()?).take(MAX).read_line(&mut line).ok()?;
    let tool = serde_json::from_str::<Value>(&line).ok()?["tool"].as_str()?.to_owned();
    let (reply, answer) = channel();
    sink(Question { tool, reply });
    let text = answer.recv_timeout(TIMEOUT).ok()?;
    writeln!(stream, "{}", json!({"text":text})).ok()
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Acorda quem espera, para o socket ser apagado.
        let _ = UnixStream::connect(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn da_ponte_ate_a_janela() {
        let sockets = tempfile::tempdir().unwrap();
        let project = Path::new("/projeto");
        let call = |name: &str| format!("{}\n", json!({"id":5,"method":"tools/call","params":{"name":name}}));
        let input = format!(
            "{}\nlixo\n{}\n{}{}",
            json!({"id":1,"method":"initialize","params":{"protocolVersion":"x"}}),
            json!({"method":"notifications/initialized"}),
            call("problemas"),
            call("apagar_tudo")
        );
        let run = || -> Vec<Value> {
            let mut output = Vec::new();
            bridge(input.as_bytes(), &mut output, Some(sockets.path()), &project.join("sub"));
            String::from_utf8(output).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
        };
        let closed = run();
        assert_eq!(closed.len(), 3);
        assert_eq!((&closed[0]["result"]["protocolVersion"], &closed[1]["result"]["isError"]), (&json!("x"), &json!(true)));

        let host = Host::start(sockets.path(), project, Arc::new(|q: Question| drop(q.reply.send(format!("vi {}", q.tool))))).unwrap();
        let open = run();
        assert_eq!(open[1]["result"]["content"][0]["text"], "vi problemas");
        assert_eq!(open[2]["result"]["isError"], true);
        drop(host);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(std::fs::read_dir(sockets.path()).unwrap().count(), 0);
    }
}
