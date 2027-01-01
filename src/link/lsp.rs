//! Um servidor por linguagem, com os documentos abertos em dia. As respostas chegam pelo canal de eventos da janela.

use super::lsp_models::{self as models, Diagnostic, Position, to_uri};
use crate::core::edit::extension;
use crate::core::process::{self, which};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const MAX_MESSAGE: usize = 128 * 1024 * 1024;

pub enum Installer {
    DotNet,
    Npm(&'static str),
    Manual(&'static str),
}

pub struct Server {
    pub id: &'static str,
    pub name: &'static str,
    pub program: &'static str,
    pub args: &'static [&'static str],
    pub installer: Installer,
}

const WEB: Installer = Installer::Npm("vscode-langservers-extracted");
pub static SERVERS: [Server; 9] = [
    Server { id: "csharp", name: "C#", program: "csharp-ls", args: &[], installer: Installer::DotNet },
    Server { id: "php", name: "PHP", program: "intelephense", args: &["--stdio"], installer: Installer::Npm("intelephense") },
    Server {
        id: "typescript",
        name: "JavaScript e TypeScript",
        program: "typescript-language-server",
        args: &["--stdio"],
        installer: Installer::Npm("typescript typescript-language-server"),
    },
    Server { id: "python", name: "Python", program: "pyright-langserver", args: &["--stdio"], installer: Installer::Npm("pyright") },
    Server { id: "html", name: "HTML", program: "vscode-html-language-server", args: &["--stdio"], installer: WEB },
    Server { id: "css", name: "CSS", program: "vscode-css-language-server", args: &["--stdio"], installer: WEB },
    Server { id: "go", name: "Go", program: "gopls", args: &[], installer: Installer::Manual("gopls") },
    Server { id: "rust", name: "Rust", program: "rust-analyzer", args: &[], installer: Installer::Manual("rust-analyzer") },
    Server { id: "cpp", name: "C e C++", program: "clangd", args: &[], installer: Installer::Manual("clang") },
];

pub fn server_for(path: &Path) -> Option<(&'static Server, &'static str)> {
    let (id, language) = match extension(path).as_str() {
        "cs" => ("csharp", "csharp"),
        "php" => ("php", "php"),
        "html" | "htm" => ("html", "html"),
        "css" => ("css", "css"),
        "scss" => ("css", "scss"),
        "less" => ("css", "less"),
        "ts" => ("typescript", "typescript"),
        "tsx" => ("typescript", "typescriptreact"),
        "js" | "mjs" => ("typescript", "javascript"),
        "jsx" => ("typescript", "javascriptreact"),
        "py" => ("python", "python"),
        "go" => ("go", "go"),
        "rs" => ("rust", "rust"),
        "c" | "h" => ("cpp", "c"),
        "cpp" | "hpp" | "cc" => ("cpp", "cpp"),
        _ => return None,
    };
    SERVERS.iter().find(|s| s.id == id).map(|s| (s, language))
}

impl Server {
    pub fn installed(&self) -> bool {
        which(self.program).is_some()
    }

    /// O servidor de HTML só entende <style> e <script> se for avisado. Os de HTML e CSS só formatam com provideFormatter.
    fn options(&self) -> Value {
        match self.id {
            "html" => json!({"embeddedLanguages":{"css":true,"javascript":true},
                "configurationSection":["html","css","javascript"],"provideFormatter":true}),
            "css" => json!({"provideFormatter":true}),
            _ => Value::Null,
        }
    }

    /// O comando que instala o servidor, para rodar à vista no terminal. Os do npm ficam numa pasta da Aurora, sem sudo.
    pub fn install_command(&self) -> String {
        let pacman = which("pacman").is_some();
        match self.installer {
            Installer::DotNet => format!("dotnet tool install -g {}", self.program),
            Installer::Npm(packages) => {
                let install = format!("npm install -g --prefix \"$HOME/.local/share/aurora/npm\" {packages}");
                match which("npm") {
                    None if pacman => format!("sudo pacman -S --needed nodejs npm && {install}"),
                    _ => install,
                }
            }
            Installer::Manual(package) if pacman => format!("sudo pacman -S --needed {package}"),
            Installer::Manual(package) => format!("echo 'Instale o pacote {package} pelo gerenciador da sua distribuição.'"),
        }
    }
}

pub enum LspEvent {
    Ready(&'static str),
    Diagnostics(PathBuf, Vec<Diagnostic>),
    Response { id: u64, result: Result<Value, String> },
    Closed { server: &'static str, generation: u64 },
}

pub type Sink = Arc<dyn Fn(LspEvent) + Send + Sync>;

/// Mensagens JSON precedidas do tamanho em bytes.
pub fn write_message(out: &mut dyn Write, message: &Value) -> std::io::Result<()> {
    let body = message.to_string();
    write!(out, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    out.flush()
}

pub fn read_message(input: &mut dyn BufRead) -> Option<Value> {
    loop {
        let mut length = None;
        loop {
            let mut line = Vec::new();
            if Read::take(&mut *input, 4096).read_until(b'\n', &mut line).ok()? == 0 {
                return None;
            }
            let line = String::from_utf8_lossy(&line);
            let line = line.trim();
            if line.is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = value.trim().parse::<usize>().ok();
            }
        }
        let length = length.filter(|n| *n <= MAX_MESSAGE)?;
        let mut body = vec![0; length];
        input.read_exact(&mut body).ok()?;
        if let Ok(message) = serde_json::from_slice(&body) {
            return Some(message);
        }
    }
}

struct Client {
    server: &'static Server,
    generation: u64,
    child: Child,
    stdin: Arc<Mutex<ChildStdin>>,
    ready: Arc<AtomicBool>,
    capabilities: Arc<Mutex<Value>>,
    /// O que foi pedido antes de o servidor ficar pronto.
    queue: Vec<Value>,
}

impl Client {
    fn start(server: &'static Server, root: &Path, generation: u64, sink: Sink) -> Option<Self> {
        use std::os::unix::process::CommandExt;
        let mut command = process::command(which(server.program)?);
        command.args(server.args).current_dir(root).process_group(0);
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let stdin = Arc::new(Mutex::new(child.stdin.take()?));
        let stdout = child.stdout.take()?;
        let (ready, capabilities) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(Value::Null)));

        let (reply, is_ready, caps) = (stdin.clone(), ready.clone(), capabilities.clone());
        let id = server.id;
        std::thread::spawn(move || {
            let mut input = BufReader::new(stdout);
            while let Some(message) = read_message(&mut input) {
                let number = message.get("id").and_then(Value::as_u64);
                match message.get("method").and_then(Value::as_str) {
                    Some(method) if message.get("id").is_some() => {
                        let answer = json!({"jsonrpc":"2.0","id":message["id"],"result":answer(method, &message["params"])});
                        let _ = write_message(&mut *reply.lock().unwrap(), &answer);
                    }
                    Some("textDocument/publishDiagnostics") => {
                        let uri = message.pointer("/params/uri").and_then(Value::as_str);
                        if let Some(path) = uri.and_then(models::to_path) {
                            sink(LspEvent::Diagnostics(path, models::diagnostics(&message["params"])));
                        }
                    }
                    Some(_) => {}
                    None if number == Some(0) => {
                        *caps.lock().unwrap() = message.pointer("/result/capabilities").cloned().unwrap_or_default();
                        let _ = write_message(&mut *reply.lock().unwrap(), &json!({"jsonrpc":"2.0","method":"initialized","params":{}}));
                        is_ready.store(true, Ordering::SeqCst);
                        sink(LspEvent::Ready(id));
                    }
                    None => {
                        let Some(id) = number else { continue };
                        let result = match message.get("error") {
                            Some(error) => Err(error.get("message").and_then(Value::as_str).unwrap_or("Erro do servidor.").to_owned()),
                            None => Ok(message.get("result").cloned().unwrap_or_default()),
                        };
                        sink(LspEvent::Response { id, result });
                    }
                }
            }
            sink(LspEvent::Closed { server: id, generation });
        });

        let name = root.file_name().unwrap_or_default().to_string_lossy();
        let initialize = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
            "processId": std::process::id(), "rootUri": to_uri(root), "rootPath": root,
            "workspaceFolders": [{"uri": to_uri(root), "name": name}],
            "initializationOptions": server.options(),
            "capabilities": {
                "textDocument": {
                    "synchronization": {"didSave": true},
                    "publishDiagnostics": {"relatedInformation": false},
                    "completion": {"completionItem": {"snippetSupport": true, "documentationFormat": ["plaintext"]}},
                    "hover": {"contentFormat": ["plaintext", "markdown"]},
                    "definition": {"linkSupport": false}, "rename": {"prepareSupport": false},
                    "formatting": {}, "references": {},
                    "documentSymbol": {"hierarchicalDocumentSymbolSupport": true},
                },
                "workspace": {"workspaceFolders": true, "configuration": true},
            }}});
        let _ = write_message(&mut *stdin.lock().unwrap(), &initialize);
        Some(Self { server, generation, child, stdin, ready, capabilities, queue: Vec::new() })
    }

    fn send(&mut self, message: Value) {
        if self.ready.load(Ordering::SeqCst) {
            self.flush();
            let _ = write_message(&mut *self.stdin.lock().unwrap(), &message);
        } else {
            self.queue.push(message);
        }
    }

    fn flush(&mut self) {
        for message in self.queue.drain(..) {
            let _ = write_message(&mut *self.stdin.lock().unwrap(), &message);
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        process::kill_group(&mut self.child);
    }
}

fn answer(method: &str, params: &Value) -> Value {
    // Cada item pedido recebe um objeto vazio, e o servidor usa o padrão.
    // Com null, o servidor de CSS quebra ao validar, e os erros do arquivo nunca aparecem.
    match (method, params.get("items").and_then(Value::as_array)) {
        ("workspace/configuration", Some(items)) => items.iter().map(|_| json!({})).collect(),
        _ => Value::Null,
    }
}

struct Open {
    server: &'static str,
    version: i64,
}

/// Vive na thread da interface; quem espera é sempre outra.
pub struct Languages {
    root: Option<PathBuf>,
    clients: HashMap<&'static str, Client>,
    open: HashMap<PathBuf, Open>,
    next_id: u64,
    generation: u64,
    sink: Sink,
}

impl Languages {
    pub fn new(sink: Sink) -> Self {
        Self { root: None, clients: HashMap::new(), open: HashMap::new(), next_id: 1, generation: 0, sink }
    }

    /// Encerrar espera o servidor sair: vai para outra thread, para a janela não parar.
    fn shut(client: Client) {
        std::thread::spawn(move || drop(client));
    }

    pub fn set_root(&mut self, root: Option<PathBuf>) {
        self.clients.drain().for_each(|(_, client)| Self::shut(client));
        self.open.clear();
        self.root = root;
    }

    /// Encerra na hora, ao fechar a janela.
    pub fn stop(&mut self) {
        let clients: Vec<_> = self.clients.drain().collect();
        let threads: Vec<_> = clients.into_iter().map(|c| std::thread::spawn(move || drop(c))).collect();
        threads.into_iter().for_each(|t| drop(t.join()));
    }

    pub fn missing(&self, path: &Path) -> Option<&'static Server> {
        server_for(path).map(|(server, _)| server).filter(|s| !s.installed())
    }

    fn notify(&mut self, server: &'static str, method: &str, params: Value) {
        if let Some(client) = self.clients.get_mut(server) {
            client.send(json!({"jsonrpc":"2.0","method":method,"params":params}));
        }
    }

    pub fn opened(&mut self, path: &Path, text: &str) {
        let (Some(root), Some((server, language))) = (self.root.clone(), server_for(path)) else { return };
        if self.open.contains_key(path) {
            return;
        }
        if !self.clients.contains_key(server.id) {
            self.generation += 1;
            let Some(client) = Client::start(server, &root, self.generation, self.sink.clone()) else { return };
            self.clients.insert(server.id, client);
        }
        self.open.insert(path.to_owned(), Open { server: server.id, version: 1 });
        let document = json!({"uri": to_uri(path), "languageId": language, "version": 1, "text": text});
        self.notify(server.id, "textDocument/didOpen", json!({"textDocument": document}));
    }

    /// Envia o texto inteiro, que todo servidor aceita, em vez de calcular cada diferença.
    pub fn changed(&mut self, path: &Path, text: &str) {
        let Some(open) = self.open.get_mut(path) else { return };
        open.version += 1;
        let (server, version) = (open.server, open.version);
        let params = json!({"textDocument":{"uri":to_uri(path),"version":version},"contentChanges":[{"text":text}]});
        self.notify(server, "textDocument/didChange", params);
    }

    pub fn saved(&mut self, path: &Path) {
        if let Some(server) = self.open.get(path).map(|o| o.server) {
            self.notify(server, "textDocument/didSave", json!({"textDocument":{"uri":to_uri(path)}}));
        }
    }

    pub fn closed(&mut self, path: &Path) {
        if let Some(open) = self.open.remove(path) {
            self.notify(open.server, "textDocument/didClose", json!({"textDocument":{"uri":to_uri(path)}}));
        }
    }

    /// Chamado quando o servidor termina de iniciar: manda o que esperava na fila.
    pub fn ready(&mut self, server: &str) {
        if let Some(client) = self.clients.get_mut(server) {
            client.flush();
        }
    }

    /// Devolve o nome se ele caiu sozinho. Um encerramento pedido por nós já o tirou da lista.
    pub fn server_closed(&mut self, server: &'static str, generation: u64) -> Option<&'static str> {
        if self.clients.get(server)?.generation != generation {
            return None;
        }
        let client = self.clients.remove(server)?;
        let name = client.server.name;
        Self::shut(client);
        self.open.retain(|_, open| open.server != server);
        Some(name)
    }

    pub fn supports(&self, path: &Path, capability: &str) -> bool {
        self.open.get(path).and_then(|open| self.clients.get(open.server)).is_some_and(|client| {
            client.ready.load(Ordering::SeqCst)
                && !matches!(client.capabilities.lock().unwrap().get(capability), None | Some(Value::Null | Value::Bool(false)))
        })
    }

    pub fn triggers(&self, path: &Path) -> Vec<char> {
        let Some(client) = self.open.get(path).and_then(|open| self.clients.get(open.server)) else { return Vec::new() };
        let capabilities = client.capabilities.lock().unwrap();
        let list = capabilities.pointer("/completionProvider/triggerCharacters").and_then(Value::as_array);
        list.into_iter().flatten().filter_map(|t| t.as_str()?.chars().next()).collect()
    }

    /// A resposta chega como LspEvent::Response com este número.
    fn request(&mut self, path: &Path, method: &str, mut params: Value) -> Option<u64> {
        let server = self.open.get(path)?.server;
        params["textDocument"] = json!({"uri": to_uri(path)});
        let id = self.next_id;
        self.next_id += 1;
        self.clients.get_mut(server)?.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        Some(id)
    }

    fn at(position: Position) -> Value {
        json!({"position":{"line":position.line,"character":position.character}})
    }

    pub fn completion(&mut self, path: &Path, at: Position) -> Option<u64> {
        self.request(path, "textDocument/completion", Self::at(at))
    }
    pub fn definition(&mut self, path: &Path, at: Position) -> Option<u64> {
        self.request(path, "textDocument/definition", Self::at(at))
    }
    pub fn hover(&mut self, path: &Path, at: Position) -> Option<u64> {
        self.request(path, "textDocument/hover", Self::at(at))
    }
    pub fn references(&mut self, path: &Path, at: Position) -> Option<u64> {
        let mut params = Self::at(at);
        params["context"] = json!({"includeDeclaration":true});
        self.request(path, "textDocument/references", params)
    }
    pub fn rename(&mut self, path: &Path, at: Position, name: &str) -> Option<u64> {
        let mut params = Self::at(at);
        params["newName"] = name.into();
        self.request(path, "textDocument/rename", params)
    }
    pub fn symbols(&mut self, path: &Path) -> Option<u64> {
        self.request(path, "textDocument/documentSymbol", json!({}))
    }
    pub fn format(&mut self, path: &Path, tab: usize, spaces: bool) -> Option<u64> {
        let options = json!({"tabSize":tab,"insertSpaces":spaces,"trimTrailingWhitespace":true,"insertFinalNewline":true,"trimFinalNewlines":true});
        self.request(path, "textDocument/formatting", json!({"options":options}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn mensagens_vao_e_voltam() {
        let message = json!({"a":"ção","b":[1,2]});
        let mut bytes = Vec::new();
        write_message(&mut bytes, &message).unwrap();
        bytes.extend(b"Content-Type: x\r\ncontent-length: 4\r\n\r\nnull");
        let mut input = BufReader::new(&bytes[..]);
        assert_eq!(read_message(&mut input), Some(message));
        assert_eq!(read_message(&mut input), Some(Value::Null));
        assert_eq!(read_message(&mut input), None);
        assert_eq!(answer("workspace/configuration", &json!({"items":[1,2]})), json!([{},{}]));
    }

    /// Com um servidor de verdade: o clangd desta máquina, se houver.
    #[test]
    fn clangd_de_verdade() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.c");
        let text = "int soma(int a) { return a; }\nint main(void) { return som(1); }\n";
        std::fs::write(&path, text).unwrap();
        if which("clangd").is_none() {
            eprintln!("clangd não instalado");
            return;
        }
        let (send, events) = std::sync::mpsc::channel();
        let send = Mutex::new(send);
        let mut languages = Languages::new(Arc::new(move |e| drop(send.lock().unwrap().send(e))));
        languages.set_root(Some(folder.path().into()));
        languages.opened(&path, text);
        let (mut error, mut symbols, mut asked) = (false, None, None);
        while !error || symbols.is_none() {
            match events.recv_timeout(Duration::from_secs(20)).expect("o clangd não respondeu") {
                LspEvent::Ready(server) => {
                    languages.ready(server);
                    assert!(languages.supports(&path, "definitionProvider"));
                    asked = languages.symbols(&path);
                }
                LspEvent::Diagnostics(at, list) => error |= at == path && list.iter().any(|d| d.span.start.line == 1),
                LspEvent::Response { id, result } if Some(id) == asked => symbols = Some(models::symbols(&result.unwrap())),
                _ => {}
            }
        }
        assert_eq!(symbols.unwrap().iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["soma", "main"]);
        languages.stop();
    }
}
