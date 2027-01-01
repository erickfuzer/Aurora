//! O protocolo DBGp, que o Xdebug fala: é ele quem conecta aqui a cada página que começa.

use super::lsp_models::{to_path, to_uri};
use base64::{Engine, engine::general_purpose::STANDARD};
use regex::Regex;
use roxmltree::{Document, Node};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, LazyLock, Mutex};

/// A porta padrão do Xdebug, para páginas de outro servidor. O Executar usa uma livre qualquer.
pub const SERVER_PORT: u16 = 9003;
const MAX_MESSAGE: usize = 32 * 1024 * 1024;
const MAX_FRAMES: usize = 20;
/// Só as que mudam o que a página faz. $_SERVER e $_ENV trazem dezenas de itens que atrapalham.
const SUPERGLOBALS: [&str; 5] = ["$_GET", "$_POST", "$_FILES", "$_COOKIE", "$_SESSION"];

/// Linhas a partir de 1, com a condição em PHP de cada ponto, ou vazia.
pub type Breakpoints = BTreeMap<PathBuf, BTreeMap<u32, String>>;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Variable {
    pub name: String,
    /// O nome completo para achar no PHP, como $pessoa["nome"].
    pub full: String,
    pub kind: String,
    pub value: String,
    pub children: Vec<Variable>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub path: PathBuf,
    pub line: u32,
    pub name: String,
    pub variables: Vec<Variable>,
}

/// A pilha começa onde o programa parou e segue por quem chamou, até o arquivo principal.
#[derive(Debug, Clone, PartialEq)]
pub struct Pause {
    pub frames: Vec<Frame>,
    pub watches: Vec<Variable>,
    /// O que a página escreveu e o PHP ainda segura, por causa do output_buffering.
    pub held: String,
}

pub enum DebugEvent {
    Paused(Pause),
    Resumed,
    PageEnded,
    Output(String),
    /// Arquivo, linha marcada e linha onde o Xdebug pôs o ponto, a próxima com código.
    Moved(PathBuf, u32, u32),
}

pub type Sink = Arc<dyn Fn(DebugEvent) + Send + Sync>;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Step {
    Continue,
    Over,
    Into,
    Out,
}

enum Order {
    Step(Step),
    Sync,
    Refresh,
    Stop,
}

fn elements<'a, 'i>(node: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children().filter(move |n| n.is_element() && n.tag_name().name() == name)
}

fn decode(text: &str) -> Option<Vec<u8>> {
    STANDARD.decode(text.split_whitespace().collect::<String>()).ok()
}

fn variable(node: Node) -> Variable {
    let attribute = |name| node.attribute(name).unwrap_or_default().to_owned();
    let (full, kind) = (attribute("fullname"), attribute("type"));
    let name = node.attribute("name").map_or_else(|| full.clone(), String::from);
    let children: Vec<Variable> = variables(node);
    let count = attribute("numchildren").parse().unwrap_or(children.len());
    // Só o texto direto: o de um array estaria nos filhos.
    let mut raw: String = node.children().filter(|n| n.is_text()).filter_map(|n| n.text()).collect();
    if node.attribute("encoding") == Some("base64")
        && let Some(bytes) = decode(&raw)
    {
        raw = String::from_utf8_lossy(&bytes).into_owned();
    }
    let value = match kind.as_str() {
        "string" => format!("'{raw}'"),
        "bool" => if raw.trim() == "1" { "true" } else { "false" }.into(),
        "null" => "null".into(),
        "array" => format!("array({count})"),
        "object" => node.attribute("classname").filter(|c| !c.is_empty()).unwrap_or("objeto").into(),
        _ => raw,
    };
    Variable { full: if full.is_empty() { name.clone() } else { full }, name, kind, value, children }
}

fn variables(node: Node) -> Vec<Variable> {
    elements(node, "property").map(variable).filter(|v| v.kind != "uninitialized").collect()
}

/// O resultado de uma expressão vigiada. Um erro, como variável que não existe, vira um aviso no lugar do valor.
fn watch_result(response: Node, expression: &str) -> Variable {
    let (name, full) = (expression.to_owned(), format!("vigiar:{expression}"));
    if let Some(property) = elements(response, "property").next() {
        return Variable { name, full, ..variable(property) };
    }
    let message = elements(response, "error").flat_map(|e| elements(e, "message")).find_map(|m| m.text());
    let value = message.map(str::trim).filter(|m| !m.is_empty()).unwrap_or("não dá para calcular aqui").to_owned();
    Variable { name, full, value, ..Default::default() }
}

/// O nome que a pessoa lê na lista. Métodos chegam como Classe->metodo ou Classe::metodo.
fn frame_name(place: Option<&str>) -> String {
    match place {
        None | Some("{main}") => "Arquivo principal".into(),
        Some(w) if w.starts_with("{closure") => "Função sem nome".into(),
        Some(w) if w.starts_with('{') => w.trim_matches(['{', '}']).into(),
        Some(w @ ("include" | "include_once" | "require" | "require_once")) => w.into(),
        Some(w) => format!("{w}()"),
    }
}

/// Um ponto que o Xdebug levou para outra linha, porque a marcada não tinha código, como HTML puro.
fn resolved(message: Node) -> Option<(String, u32)> {
    let point = if message.tag_name().name() == "breakpoint" { message } else { elements(message, "breakpoint").next()? };
    (point.attribute("resolved") == Some("resolved")).then_some(())?;
    Some((point.attribute("id")?.into(), point.attribute("lineno")?.parse().ok()?))
}

#[derive(Default)]
struct Wanted {
    breakpoints: Breakpoints,
    watches: Vec<String>,
}

struct Shared {
    wanted: Mutex<Wanted>,
    paused: AtomicBool,
    stopped: AtomicBool,
    stream: Mutex<Option<TcpStream>>,
    sink: Sink,
}

/// Ouve só neste computador.
pub struct Debugger {
    pub port: u16,
    shared: Arc<Shared>,
    orders: Sender<Order>,
}

impl Debugger {
    pub fn start(port: u16, sink: Sink) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        let port = listener.local_addr()?.port();
        let (orders, receiver) = channel();
        let shared = Arc::new(Shared {
            wanted: Mutex::default(),
            paused: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            stream: Mutex::new(None),
            sink,
        });
        let state = shared.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if state.stopped.load(Ordering::SeqCst) {
                    return;
                }
                *state.stream.lock().unwrap() = stream.try_clone().ok();
                if let Ok(writer) = stream.try_clone() {
                    let connection = Connection {
                        shared: &state,
                        orders: &receiver,
                        input: BufReader::new(stream),
                        output: writer,
                        applied: HashMap::new(),
                        orphans: Vec::new(),
                        partial: Vec::new(),
                        next: 1,
                    };
                    // A página pode fechar no meio, como ao parar o servidor. A próxima conecta de novo.
                    let _ = connection.run();
                }
                *state.stream.lock().unwrap() = None;
                state.paused.store(false, Ordering::SeqCst);
                if state.stopped.load(Ordering::SeqCst) {
                    return;
                }
                (state.sink)(DebugEvent::PageEnded);
            }
        });
        Ok(Self { port, shared, orders })
    }

    fn order(&self, order: Order) {
        // Com o programa rodando, o Xdebug não escuta: vale a partir da próxima parada.
        if self.shared.paused.load(Ordering::SeqCst) {
            let _ = self.orders.send(order);
        }
    }

    pub fn set_breakpoints(&self, breakpoints: Breakpoints) {
        self.shared.wanted.lock().unwrap().breakpoints = breakpoints;
        self.order(Order::Sync);
    }

    /// Mudar as expressões durante uma parada recalcula na hora.
    pub fn set_watches(&self, watches: Vec<String>) {
        self.shared.wanted.lock().unwrap().watches = watches;
        self.order(Order::Refresh);
    }

    pub fn step(&self, step: Step) {
        self.order(Order::Step(step));
    }
}

impl Drop for Debugger {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::SeqCst);
        let _ = self.orders.send(Order::Stop);
        if let Some(stream) = self.shared.stream.lock().unwrap().take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        // Acorda quem espera a próxima página, para a porta ficar livre.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn invalid() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, "Mensagem inválida do Xdebug.")
}

type Point = (PathBuf, u32, String);

struct Connection<'a> {
    shared: &'a Shared,
    orders: &'a Receiver<Order>,
    input: BufReader<TcpStream>,
    output: TcpStream,
    /// A condição faz parte da chave: trocá-la apaga o ponto antigo e cria outro.
    applied: HashMap<Point, String>,
    orphans: Vec<String>,
    /// Um acento pode vir partido entre dois pedaços da saída.
    partial: Vec<u8>,
    next: u32,
}

impl Connection<'_> {
    fn run(mut self) -> std::io::Result<()> {
        self.read()?; // A apresentação do Xdebug, sem nada a responder.
        for feature in [
            "max_depth -v 3",
            "max_children -v 100",
            "max_data -v 4096",
            // Ponto numa linha sem PHP vai para a linha com código mais próxima, como no VS Code.
            "resolved_breakpoints -v 1",
            // Sem isto, o Xdebug não avisa quando acha a linha certa num arquivo ainda não carregado.
            "notify_ok -v 1",
        ] {
            self.request(&format!("feature_set -n {feature}"))?;
        }
        // Copia: a saída continua indo para o navegador normalmente.
        self.request("stdout -c 1")?;
        self.sync()?;

        let mut command = "run";
        loop {
            let response = self.request(command)?;
            if !status_is_break(&response) {
                break;
            }
            let pause = self.pause()?;
            self.sync()?;
            let Some(pause) = pause else {
                command = "run";
                continue;
            };
            // Nada que chegou antes desta parada vale para ela.
            while self.orders.try_recv().is_ok() {}
            self.shared.paused.store(true, Ordering::SeqCst);
            (self.shared.sink)(DebugEvent::Paused(pause));
            let Some(next) = self.next_step()? else { return Ok(()) };
            self.shared.paused.store(false, Ordering::SeqCst);
            (self.shared.sink)(DebugEvent::Resumed);
            command = match next {
                Step::Continue => "run",
                Step::Over => "step_over",
                Step::Into => "step_into",
                Step::Out => "step_out",
            };
        }
        // O programa acabou, mas o Xdebug segura a página até receber isto.
        self.request("stop").map(drop)
    }

    fn next_step(&mut self) -> std::io::Result<Option<Step>> {
        loop {
            match self.orders.recv() {
                Ok(Order::Step(step)) => return Ok(Some(step)),
                Ok(Order::Sync) => self.sync()?,
                Ok(Order::Refresh) => {
                    // A mesma parada, lida de novo: as expressões vigiadas mudaram.
                    if let Some(pause) = self.pause()? {
                        (self.shared.sink)(DebugEvent::Paused(pause));
                    }
                }
                Ok(Order::Stop) | Err(_) => return Ok(None),
            }
        }
    }

    fn pause(&mut self) -> std::io::Result<Option<Pause>> {
        let stack = self.request("stack_get")?;
        let places: Vec<(Option<PathBuf>, u32, String, String)> = {
            let document = parse(&stack)?;
            elements(document.root_element(), "stack")
                .enumerate()
                .map(|(i, s)| {
                    let level = s.attribute("level").map_or_else(|| i.to_string(), String::from);
                    let line = s.attribute("lineno").and_then(|l| l.parse().ok()).unwrap_or(1);
                    (s.attribute("filename").and_then(to_path), line, frame_name(s.attribute("where")), level)
                })
                .collect()
        };
        // Código sem arquivo, como um eval: nada para mostrar.
        if places.first().is_none_or(|p| p.0.is_none()) {
            return Ok(None);
        }
        // As superglobais são as mesmas em todos os níveis da pilha.
        let mut globals = self.variables("context_get -d 0 -c 1")?;
        globals.retain(|v| SUPERGLOBALS.contains(&v.full.as_str()) && !v.children.is_empty());
        let mut frames = Vec::new();
        for (path, line, name, level) in places {
            let (Some(path), true) = (path, frames.len() < MAX_FRAMES) else { continue };
            let mut variables = self.variables(&format!("context_get -d {} -c 0", level.parse::<u32>().unwrap_or(0)))?;
            variables.extend(globals.iter().cloned());
            frames.push(Frame { path, line, name, variables });
        }
        // Só lê o buffer, sem esvaziar: mudar o output_buffering faria header() se comportar diferente aqui.
        let held = self.eval("ob_get_contents()")?;
        let held = {
            let document = parse(&held)?;
            let property = elements(document.root_element(), "property").next().filter(|p| p.attribute("type") == Some("string"));
            property.and_then(|p| decode(p.text()?)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
        };
        let expressions = self.shared.wanted.lock().unwrap().watches.clone();
        let mut watches = Vec::new();
        for expression in expressions {
            let answer = self.eval(&expression)?;
            watches.push(watch_result(parse(&answer)?.root_element(), &expression));
        }
        Ok(Some(Pause { frames, watches, held }))
    }

    fn variables(&mut self, command: &str) -> std::io::Result<Vec<Variable>> {
        let answer = self.request(command)?;
        Ok(variables(parse(&answer)?.root_element()))
    }

    fn eval(&mut self, code: &str) -> std::io::Result<String> {
        self.request(&format!("eval -- {}", STANDARD.encode(code)))
    }

    fn sync(&mut self) -> std::io::Result<()> {
        let wanted: Vec<Point> = {
            let wanted = self.shared.wanted.lock().unwrap();
            let point = |(file, lines): (&PathBuf, &BTreeMap<u32, String>)| {
                lines.iter().map(|(line, condition)| (file.clone(), *line, condition.trim().to_owned())).collect::<Vec<_>>()
            };
            wanted.breakpoints.iter().flat_map(point).collect()
        };
        for id in std::mem::take(&mut self.orphans) {
            self.request(&format!("breakpoint_remove -d {id}"))?;
        }
        let old: Vec<Point> = self.applied.keys().filter(|key| !wanted.contains(key)).cloned().collect();
        for key in old {
            if let Some(id) = self.applied.remove(&key) {
                self.request(&format!("breakpoint_remove -d {id}"))?;
            }
        }
        for key in wanted {
            if self.applied.contains_key(&key) {
                continue;
            }
            let (uri, line, condition) = (to_uri(&key.0), key.1, &key.2);
            // A condição vai em base64, como pede o protocolo: aspas e espaços passam sem estragar o comando.
            let answer = self.request(&if condition.is_empty() {
                format!("breakpoint_set -t line -f {uri} -n {line}")
            } else {
                format!("breakpoint_set -t conditional -f {uri} -n {line} -- {}", STANDARD.encode(condition))
            })?;
            let (id, done) = {
                let document = parse(&answer)?;
                let root = document.root_element();
                (root.attribute("id").map(String::from), root.attribute("resolved") == Some("resolved"))
            };
            let Some(id) = id else { continue };
            self.applied.insert(key, id.clone());
            // Arquivo já carregado: o Xdebug acha a linha na hora, e a resposta só diz que achou.
            if done {
                let answer = self.request(&format!("breakpoint_get -d {id}"))?;
                let found = resolved(parse(&answer)?.root_element());
                if let Some((id, line)) = found {
                    self.moved(&id, line);
                }
            }
        }
        Ok(())
    }

    /// O ponto continua o mesmo no Xdebug, só em outra linha. Recriá-lo ali faria a página parar duas vezes na
    /// mesma linha, então a lista dos aplicados e a desejada mudam aqui mesmo, antes de a janela responder.
    fn moved(&mut self, id: &str, line: u32) {
        let keys: Vec<Point> = self.applied.iter().filter(|(k, v)| *v == id && k.1 != line).map(|(k, _)| k.clone()).collect();
        for key in keys {
            self.applied.remove(&key);
            let target = (key.0.clone(), line, key.2.clone());
            // Já havia outro ponto ali: este sobra e sai na próxima sincronia.
            if self.applied.contains_key(&target) {
                self.orphans.push(id.into());
            } else {
                self.applied.insert(target, id.into());
            }
            if let Some(lines) = self.shared.wanted.lock().unwrap().breakpoints.get_mut(&key.0)
                && let Some(condition) = lines.remove(&key.1)
            {
                lines.entry(line).or_insert(condition);
            }
            (self.shared.sink)(DebugEvent::Moved(key.0, key.1, line));
        }
    }

    fn request(&mut self, command: &str) -> std::io::Result<String> {
        let id = self.next.to_string();
        self.next += 1;
        let (name, rest) = command.split_once(' ').map_or((command, String::new()), |(n, r)| (n, format!(" {r}")));
        self.output.write_all(format!("{name} -i {id}{rest}\0").as_bytes())?;
        loop {
            let text = self.read()?;
            let notice = {
                let document = parse(&text)?;
                let root = document.root_element();
                let notice = match root.tag_name().name() {
                    "response" if root.attribute("transaction_id") == Some(&id) => None,
                    "stream" if root.attribute("type") == Some("stdout") => {
                        self.partial.extend(root.text().and_then(decode).unwrap_or_default());
                        let ready = complete_utf8(&self.partial);
                        let rest = self.partial.split_off(ready);
                        let text = String::from_utf8_lossy(&std::mem::replace(&mut self.partial, rest)).into_owned();
                        if !text.is_empty() {
                            (self.shared.sink)(DebugEvent::Output(text));
                        }
                        Some(None)
                    }
                    "notify" if root.attribute("name") == Some("breakpoint_resolved") => Some(resolved(root)),
                    _ => Some(None),
                };
                notice
            };
            // Avisos do Xdebug podem chegar antes da resposta, como a linha que um ponto assumiu.
            match notice {
                None => return Ok(text),
                Some(Some((id, line))) => self.moved(&id, line),
                Some(None) => {}
            }
        }
    }

    /// Cada mensagem vem como: tamanho em texto, zero, o XML, zero.
    fn read(&mut self) -> std::io::Result<String> {
        let mut head = Vec::new();
        (&mut self.input).take(12).read_until(0, &mut head)?;
        if head.pop() != Some(0) {
            return Err(invalid());
        }
        let length: usize = std::str::from_utf8(&head).ok().and_then(|t| t.parse().ok()).ok_or_else(invalid)?;
        if length > MAX_MESSAGE {
            return Err(invalid());
        }
        let mut body = vec![0; length + 1];
        self.input.read_exact(&mut body)?;
        if body.pop() != Some(0) {
            return Err(invalid());
        }
        Ok(String::from_utf8_lossy(&body).into_owned())
    }
}

fn parse(text: &str) -> std::io::Result<Document<'_>> {
    Document::parse(text).map_err(|_| invalid())
}

fn status_is_break(text: &str) -> bool {
    parse(text).is_ok_and(|d| d.root_element().attribute("status") == Some("break"))
}

/// Até onde os bytes formam letras inteiras.
fn complete_utf8(bytes: &[u8]) -> usize {
    match std::str::from_utf8(bytes) {
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        _ => bytes.len(),
    }
}

/// O valor sob o mouse. Em $a['b']['c'], o mouse no $a mostra $a, e no 'c' mostra o item inteiro até ali.
pub fn value_at<'a>(variables: &'a [Variable], line: &str, column: usize) -> Option<&'a Variable> {
    static CHAIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\$[A-Za-z_]\w*((\[('[^']*'|"[^"]*"|\d+)\]|->[A-Za-z_]\w*)*)"#).unwrap());
    static STEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\[('[^']*'|"[^"]*"|\d+)\]|->[A-Za-z_]\w*"#).unwrap());
    fn find<'a>(list: &'a [Variable], full: &str) -> Option<&'a Variable> {
        list.iter().find_map(|v| if v.full == full { Some(v) } else { find(&v.children, full) })
    }
    let chain = CHAIN.find_iter(line).find(|m| m.range().contains(&column))?;
    let (text, at) = (chain.as_str(), column - chain.start());
    let end = match STEP.find(text) {
        Some(first) if at < first.start() => first.start(),
        _ => STEP.find_iter(text).find(|m| m.range().contains(&at)).map_or(text.len(), |m| m.end()),
    };
    // O Xdebug sempre escreve as chaves com aspas duplas.
    find(variables, &text[..end].replace('\'', "\""))
}

pub fn describe(variable: &Variable) -> String {
    const MAX: usize = 12;
    let mut text = format!("{} = {}", variable.full, variable.value);
    for child in variable.children.iter().take(MAX) {
        text += &format!("\n{}: {}", child.name, child.value);
    }
    if variable.children.len() > MAX {
        text += &format!("\nE mais {}", variable.children.len() - MAX);
    }
    text
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::time::Duration;

    /// Um Xdebug de mentira, que responde como o de verdade e anota o que foi pedido.
    pub fn fake(port: u16) -> std::thread::JoinHandle<Vec<String>> {
        std::thread::spawn(move || {
            let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let mut out = stream.try_clone().unwrap();
            let mut input = BufReader::new(stream);
            let mut send = |xml: String| out.write_all(format!("{}\0{xml}\0", xml.len()).as_bytes()).unwrap();
            send("<init xmlns=\"urn:debugger_protocol_v1\"/>".into());
            let (mut asked, mut runs) = (Vec::new(), 0);
            loop {
                let mut bytes = Vec::new();
                if input.read_until(0, &mut bytes).unwrap_or(0) == 0 {
                    return asked;
                }
                let text = String::from_utf8(bytes).unwrap().trim_end_matches('\0').to_owned();
                let parts: Vec<&str> = text.split(' ').collect();
                let (name, id) = (parts[0], parts[2]);
                let (mut attributes, mut body) = (String::new(), String::new());
                match name {
                    "breakpoint_set" => attributes = "id=\"7\" resolved=\"resolved\"".into(),
                    "breakpoint_get" => body = "<breakpoint id=\"7\" resolved=\"resolved\" lineno=\"4\"/>".into(),
                    "run" | "step_over" => {
                        runs += 1;
                        for piece in [&"é".as_bytes()[..1], &"é".as_bytes()[1..]] {
                            send(format!("<stream xmlns=\"urn:debugger_protocol_v1\" type=\"stdout\">{}</stream>", STANDARD.encode(piece)));
                        }
                        attributes = format!("status=\"{}\"", if runs < 3 { "break" } else { "stopping" });
                    }
                    "stack_get" => body = "<stack level=\"0\" filename=\"file:///s/a%20b.php\" lineno=\"4\" where=\"soma\"/><stack level=\"1\" filename=\"file:///s/i.php\" lineno=\"9\" where=\"{main}\"/>".into(),
                    "context_get" if text.contains("-c 1") => body = "<property name=\"$_POST\" fullname=\"$_POST\" type=\"array\" numchildren=\"1\"><property name=\"x\" fullname=\"$_POST[&quot;x&quot;]\" type=\"int\">1</property></property><property name=\"$_ENV\" fullname=\"$_ENV\" type=\"array\" numchildren=\"0\"/>".into(),
                    "context_get" => body = format!("<property name=\"$nome\" fullname=\"$nome\" type=\"string\" encoding=\"base64\">{}</property><property name=\"$u\" type=\"uninitialized\"/>", STANDARD.encode("José")),
                    "eval" if text.ends_with(&STANDARD.encode("$x * 2")) => body = "<error code=\"206\"><message>Undefined variable</message></error>".into(),
                    "eval" => body = "<property type=\"bool\">0</property>".into(),
                    _ => {}
                }
                send(format!("<response xmlns=\"urn:debugger_protocol_v1\" command=\"{name}\" transaction_id=\"{id}\" {attributes}>{body}</response>"));
                asked.push(text.clone());
                if name == "stop" {
                    return asked;
                }
            }
        })
    }

    #[test]
    fn uma_sessao_inteira() {
        let (send, events) = channel();
        let send = Mutex::new(send);
        let debugger = Debugger::start(0, Arc::new(move |e| drop(send.lock().unwrap().send(e)))).unwrap();
        let points = BTreeMap::from([(PathBuf::from("/s/a b.php"), BTreeMap::from([(3, "$i == 5".to_owned())]))]);
        debugger.set_breakpoints(points);
        debugger.set_watches(vec!["$x * 2".into()]);
        let xdebug = fake(debugger.port);
        let (mut output, mut pauses, mut moved) = (String::new(), 0, None);
        loop {
            match events.recv_timeout(Duration::from_secs(5)).unwrap() {
                DebugEvent::Output(text) => output += &text,
                DebugEvent::Moved(_, from, to) => moved = Some((from, to)),
                DebugEvent::Paused(pause) => {
                    pauses += 1;
                    assert_eq!(pause.frames[0].path, PathBuf::from("/s/a b.php"));
                    assert_eq!((pause.frames[0].name.as_str(), pause.frames[1].name.as_str()), ("soma()", "Arquivo principal"));
                    let variables = &pause.frames[0].variables;
                    assert_eq!(variables.iter().map(|v| v.value.as_str()).collect::<Vec<_>>(), ["'José'", "array(1)"]);
                    assert_eq!(pause.watches[0].value, "Undefined variable");
                    debugger.step(Step::Over);
                }
                DebugEvent::Resumed => {}
                DebugEvent::PageEnded => break,
            }
        }
        assert_eq!((output.as_str(), pauses, moved), ("ééé", 2, Some((3, 4))));
        let asked = xdebug.join().unwrap();
        let condition = STANDARD.encode("$i == 5");
        assert!(asked.iter().any(|a| a.ends_with(&format!("-t conditional -f file:///s/a%20b.php -n 3 -- {condition}"))), "{asked:#?}");
        // O ponto que mudou de linha não é criado de novo.
        assert_eq!(asked.iter().filter(|a| a.starts_with("breakpoint_set")).count(), 1);
    }

    #[test]
    fn valor_sob_o_mouse() {
        let item = |full: &str| Variable { full: full.into(), name: full.into(), value: "v".into(), ..Default::default() };
        let list = [Variable { children: vec![item("$a[\"b\"]"), item("$a[\"b\"][\"c\"]")], ..item("$a") }];
        let line = "echo $a['b']['c'];";
        let at = |column| value_at(&list, line, column).map(|v| v.full.as_str());
        assert_eq!((at(5), at(9), at(13), at(1)), (Some("$a"), Some("$a[\"b\"]"), Some("$a[\"b\"][\"c\"]"), None));
        assert_eq!(describe(&list[0]).lines().count(), 3);
    }
}
