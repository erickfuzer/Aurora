//! O navegador que recarrega sozinho, como o Live Server do VS Code. Um pequeno servidor, só no próprio computador,
//! fica entre o navegador e o site: repassa as páginas do servidor de verdade, ou serve os arquivos da pasta, e põe no
//! fim de cada página um script que escuta a Aurora. Mudou um arquivo, a página recarrega; só CSS, troca só o estilo.

use crate::core::edit::extension;
use crate::core::run::{unescape, url_path};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const FIRST_PORT: u16 = 5500;
const SCRIPT_PATH: &str = "/__aurora/recarga.js";
const EVENTS_PATH: &str = "/__aurora/eventos";
const MAX_HEAD: u64 = 64 * 1024;
const SCRIPT: &str = r#"(function () {
  if (window.__auroraRecarga) return;
  window.__auroraRecarga = true;
  var atual = document.currentScript;
  var depoisDeEnviar = atual && atual.getAttribute('data-post') === '1';
  var eventos = new EventSource('/__aurora/eventos');
  eventos.onmessage = function (e) {
    if (e.data === 'css') {
      var links = document.querySelectorAll('link[rel~="stylesheet"]');
      for (var i = 0; i < links.length; i++) {
        var url = new URL(links[i].href, location.href);
        if (url.origin !== location.origin) continue;
        url.searchParams.set('aurora', Date.now());
        links[i].href = url.href;
      }
    } else if (depoisDeEnviar) {
      location.href = location.href;
    } else {
      location.reload();
    }
  };
})();
"#;

/// De onde vêm as páginas.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// Outro servidor, como http://localhost:8000.
    Server(String),
    Folder(PathBuf),
}

struct State {
    source: Mutex<Source>,
    pages: Mutex<Vec<TcpStream>>,
    port: u16,
}

pub struct LiveServer {
    state: Arc<State>,
}

impl LiveServer {
    /// A primeira porta livre a partir da 5500, a mesma do Live Server.
    pub fn start(first_port: u16, source: Source) -> Option<Self> {
        let listener = (first_port..first_port.saturating_add(100)).find_map(|port| TcpListener::bind(("127.0.0.1", port)).ok())?;
        let state = Arc::new(State { source: Mutex::new(source), pages: Mutex::default(), port: listener.local_addr().ok()?.port() });
        let shared = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let state = shared.clone();
                std::thread::spawn(move || state.handle(stream));
            }
        });
        let beat = Arc::downgrade(&state);
        std::thread::spawn(move || {
            while let Some(state) = beat.upgrade() {
                state.send(": aurora\n\n");
                drop(state);
                std::thread::sleep(Duration::from_secs(15));
            }
        });
        Some(Self { state })
    }

    pub fn origin(&self) -> String {
        format!("http://localhost:{}", self.state.port)
    }


    pub fn set_source(&self, source: Source) {
        *self.state.source.lock().unwrap() = source;
    }

    /// css_only troca só o estilo, sem recarregar a página.
    pub fn notify(&self, css_only: bool) {
        self.state.send(if css_only { "data: css\n\n" } else { "data: recarregar\n\n" });
    }
}

/// O que muda o que se vê na página. Imagens e dados ficam de fora: uma página que grava um envio ou um
/// .json a cada visita recarregaria sem parar.
pub fn should_reload(root: &Path, path: &Path) -> bool {
    matches!(extension(path).as_str(), "html" | "htm" | "php" | "css" | "js" | "mjs")
        && path
            .strip_prefix(root)
            .is_ok_and(|p| !p.components().any(|c| c.as_os_str() == ".git" || c.as_os_str() == "node_modules"))
}

type Headers = Vec<(String, String)>;

/// A primeira linha e os cabeçalhos. Nada, se a conexão fechou ou mandou algo que não é HTTP.
fn read_head(input: &mut BufReader<TcpStream>) -> Option<(String, Headers)> {
    let mut limited = input.take(MAX_HEAD);
    let mut next = || {
        let mut line = Vec::new();
        limited.read_until(b'\n', &mut line).ok()?;
        line.ends_with(b"\n").then(|| String::from_utf8_lossy(&line).trim_end().to_owned())
    };
    let first = next().filter(|l| !l.is_empty())?;
    let mut headers = Vec::new();
    loop {
        let line = next()?;
        if line.is_empty() {
            return Some((first, headers));
        }
        let (name, value) = line.split_once(':')?;
        headers.push((name.trim().to_owned(), value.trim().to_owned()));
    }
}

fn header<'a>(headers: &'a Headers, name: &str) -> Option<&'a str> {
    headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

fn is_any(name: &str, list: &[&str]) -> bool {
    list.iter().any(|item| name.eq_ignore_ascii_case(item))
}

const HOP: [&str; 9] = [
    "connection", "keep-alive", "proxy-connection", "proxy-authenticate", "proxy-authorization", "te", "trailer", "transfer-encoding", "upgrade",
];

struct Request {
    method: String,
    target: String,
    headers: Headers,
    input: BufReader<TcpStream>,
}

impl State {
    fn handle(&self, stream: TcpStream) -> Option<()> {
        let mut out = stream.try_clone().ok()?;
        let mut input = BufReader::new(stream);
        let (first, headers) = read_head(&mut input)?;
        let mut parts = first.split(' ');
        let (method, target) = (parts.next()?.to_owned(), parts.next()?.to_owned());
        // Um site de fora que aponte o nome dele para este computador não lê o projeto.
        let host = header(&headers, "host").unwrap_or_default();
        if host != format!("localhost:{}", self.port) && host != format!("127.0.0.1:{}", self.port) || !target.starts_with('/') {
            return respond(&mut out, 403, "text/plain; charset=utf-8", b"Pedido recusado.", false);
        }
        let path = target.split('?').next().unwrap_or("/").to_owned();
        match path.as_str() {
            SCRIPT_PATH => return respond(&mut out, 200, "text/javascript; charset=utf-8", SCRIPT.as_bytes(), false),
            EVENTS_PATH => {
                let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\nretry: 1000\n\n";
                out.write_all(head.as_bytes()).ok()?;
                out.set_write_timeout(Some(Duration::from_secs(2))).ok()?;
                self.pages.lock().unwrap().push(out);
                return Some(());
            }
            _ => {}
        }
        let request = Request { method, target, headers, input };
        let source = self.source.lock().unwrap().clone();
        match source {
            Source::Server(origin) => self.proxy(request, out, &origin),
            Source::Folder(root) => serve_file(&request, out, &root, &path),
        }
    }

    fn proxy(&self, mut request: Request, mut out: TcpStream, origin: &str) -> Option<()> {
        let host = origin.trim_start_matches("http://").trim_end_matches('/');
        let address = if host.contains(':') { host.to_owned() } else { format!("{host}:80") };
        // O php -S escuta só em IPv6 ou só em IPv4, conforme o sistema resolve "localhost".
        let connected = address.to_socket_addrs().ok().and_then(|mut list| list.find_map(|a| TcpStream::connect_timeout(&a, Duration::from_secs(3)).ok()));
        let Some(mut server) = connected else {
            let text = format!("A Aurora tentou buscar esta página em {}, mas ninguém respondeu. Se ela vem do Executar, clique em Executar; se vem do Apache, ligue o Apache. A página recarrega sozinha quando você salvar um arquivo.", html(origin));
            return page(&mut out, 502, "O servidor não respondeu", &text, request.method == "HEAD");
        };
        let mut head = format!("{} {} HTTP/1.1\r\nConnection: close\r\n", request.method, request.target);
        for (name, value) in &request.headers {
            // O endereço da Aurora segue no Host: um PHP que monta links com ele continua por aqui.
            if !is_any(name, &HOP) && !is_any(name, &["accept-encoding", "expect"]) {
                head += &format!("{name}: {value}\r\n");
            }
        }
        let chunked = header(&request.headers, "transfer-encoding").is_some();
        let length: u64 = header(&request.headers, "content-length").and_then(|l| l.parse().ok()).unwrap_or(0);
        if chunked {
            return respond(&mut out, 411, "text/plain; charset=utf-8", "Envio sem tamanho não é aceito.".as_bytes(), false);
        }
        server.write_all(format!("{head}\r\n").as_bytes()).ok()?;
        std::io::copy(&mut (&mut request.input).take(length), &mut server).ok()?;

        // Uma página parada num ponto da depuração espera o tempo que for preciso: sem limite aqui.
        let mut answer = BufReader::new(server);
        let (status, headers) = read_head(&mut answer)?;
        let is_html = header(&headers, "content-type").is_some_and(|t| t.trim().to_ascii_lowercase().starts_with("text/html"));
        let code: u16 = status.split(' ').nth(1)?.parse().ok()?;
        let empty = request.method == "HEAD" || code == 304 || code == 204;
        let inject = is_html && !empty;

        let mut head = format!("{status}\r\nConnection: close\r\nCache-Control: no-cache\r\n");
        for (name, value) in &headers {
            // O Apache manda o CSS sem dizer por quanto tempo vale, e o navegador o guardaria. Aqui tudo é conferido
            // de novo; o ETag e o Last-Modified ficam, então o que não mudou volta com um 304 rápido.
            if is_any(name, &HOP) || is_any(name, &["cache-control", "expires", "pragma"]) || (inject && is_any(name, &["content-length"])) {
                continue;
            }
            match value.strip_prefix(origin).filter(|rest| name.eq_ignore_ascii_case("location") && (rest.is_empty() || rest.starts_with('/'))) {
                Some(rest) => head += &format!("{name}: http://localhost:{}{rest}\r\n", self.port),
                None => head += &format!("{name}: {value}\r\n"),
            }
        }
        let length = header(&headers, "content-length").and_then(|l| l.parse::<u64>().ok());
        let chunked = header(&headers, "transfer-encoding").is_some_and(|t| t.to_ascii_lowercase().contains("chunked"));
        let mut body: Box<dyn Read> = match length {
            _ if empty => Box::new(std::io::empty()),
            _ if chunked => Box::new(Chunked { input: answer, left: 0, done: false }),
            Some(length) => Box::new(answer.take(length)),
            None => Box::new(answer),
        };
        if inject {
            let mut bytes = Vec::new();
            body.read_to_end(&mut bytes).ok()?;
            let bytes = inject_script(&bytes, request.method == "POST");
            out.write_all(format!("{head}Content-Length: {}\r\n\r\n", bytes.len()).as_bytes()).ok()?;
            return out.write_all(&bytes).ok();
        }
        out.write_all(format!("{head}\r\n").as_bytes()).ok()?;
        std::io::copy(&mut body, &mut out).ok().map(drop)
    }

    fn send(&self, message: &str) {
        self.pages.lock().unwrap().retain_mut(|page| page.write_all(message.as_bytes()).is_ok());
    }
}

struct Chunked<R> {
    input: R,
    left: u64,
    done: bool,
}

impl<R: BufRead> Read for Chunked<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.left == 0 && !self.done {
            let mut line = String::new();
            self.input.read_line(&mut line)?;
            if line.trim().is_empty() {
                line.clear();
                self.input.read_line(&mut line)?;
            }
            let size = line.trim().split(';').next().unwrap_or_default();
            self.left = u64::from_str_radix(size, 16).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            self.done = self.left == 0;
        }
        if self.done {
            return Ok(0);
        }
        let read = (&mut self.input).take(self.left).read(buffer)?;
        self.left -= read as u64;
        self.done = read == 0;
        Ok(read)
    }
}

fn respond(out: &mut TcpStream, status: u16, kind: &str, body: &[u8], head_only: bool) -> Option<()> {
    let head = format!("HTTP/1.1 {status} Aurora\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len());
    out.write_all(head.as_bytes()).ok()?;
    if head_only { Some(()) } else { out.write_all(body).ok() }
}

fn serve_file(request: &Request, mut out: TcpStream, root: &Path, path: &str) -> Option<()> {
    let head_only = request.method == "HEAD";
    let missing = |out: &mut TcpStream| {
        let text = format!("Não há nada em {} na pasta do projeto.", html(&unescape(path)));
        page(out, 404, "Página não encontrada", &text, head_only)
    };
    // Resolvido com os atalhos do sistema: nada fora da pasta do projeto, nem por "..", nem por um link.
    let full = root.canonicalize().ok().and_then(|root| {
        let full = root.join(unescape(path).trim_start_matches('/')).canonicalize().ok()?;
        full.starts_with(&root).then_some(full)
    });
    let Some(mut full) = full else { return missing(&mut out) };
    if full.is_dir() {
        // Sem a barra no fim, os links relativos da página apontariam para a pasta de cima.
        if !path.ends_with('/') {
            let place = url_path(root, &root.join(unescape(path).trim_start_matches('/')))?;
            let head = format!("HTTP/1.1 302 Aurora\r\nLocation: {place}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return out.write_all(head.as_bytes()).ok();
        }
        match ["index.html", "index.htm"].iter().map(|name| full.join(name)).find(|p| p.is_file()) {
            Some(index) => full = index,
            None => return missing(&mut out),
        }
    }
    if extension(&full) == "php" {
        let text = "Para ver o resultado do PHP, clique em Executar na Aurora e abra a página de novo pelo botão Navegador.";
        return page(&mut out, 503, "Esta página é PHP", text, head_only);
    }
    let Ok(mut bytes) = std::fs::read(&full) else { return missing(&mut out) };
    let kind = content_type(&full);
    if kind.starts_with("text/html") {
        bytes = inject_script(&bytes, false);
    }
    respond(&mut out, 200, kind, &bytes, head_only)
}

fn content_type(path: &Path) -> &'static str {
    match extension(path).as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "txt" | "md" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "bmp" => "image/bmp",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "xml" => "application/xml",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// Antes do último </body>, ou no fim. Em bytes, para não depender da codificação da página.
fn inject_script(page: &[u8], post: bool) -> Vec<u8> {
    let tag = format!("<script src=\"{SCRIPT_PATH}\"{}></script>", if post { " data-post=\"1\"" } else { "" });
    let at = page.windows(6).rposition(|w| w.eq_ignore_ascii_case(b"</body")).unwrap_or(page.len());
    [&page[..at], tag.as_bytes(), &page[at..]].concat()
}

fn html(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn page(out: &mut TcpStream, status: u16, title: &str, text: &str, head_only: bool) -> Option<()> {
    let body = format!(
        "<!doctype html>\n<html lang=\"pt-BR\"><head><meta charset=\"utf-8\"><title>{title}</title>\n<style>body{{font:15px/1.5 system-ui,sans-serif;color:#16171A;background:#E8E9EC;margin:0;display:grid;place-items:center;min-height:100vh}}\nmain{{background:#fff;border-radius:14px;padding:28px 32px;max-width:520px;box-shadow:0 14px 36px #14141620}}\nh1{{font-size:18px;margin:0 0 8px}}p{{margin:0;color:#5C5F67}}</style></head>\n<body><main><h1>{title}</h1><p>{text}</p></main></body></html>\n"
    );
    respond(out, status, "text/html; charset=utf-8", &inject_script(body.as_bytes(), false), head_only)
}

/// Onde o Apache mostra os arquivos: a porta do Listen e a pasta do DocumentRoot.
#[derive(Debug, PartialEq, Clone)]
pub struct Apache {
    pub origin: String,
    pub root: PathBuf,
}

impl Apache {
    pub fn running() -> Option<Self> {
        let running = std::fs::read_dir("/proc").ok()?.flatten().any(|entry| {
            std::fs::read_to_string(entry.path().join("comm")).is_ok_and(|name| matches!(name.trim(), "httpd" | "apache2"))
        });
        if !running {
            return None;
        }
        let files = ["/etc/httpd/conf/httpd.conf", "/opt/lampp/etc/httpd.conf"];
        files.iter().find_map(|path| Self::from_config(&std::fs::read_to_string(path).ok()?))
    }

    /// Só o que vale para o servidor todo: o DocumentRoot de um VirtualHost é de outro endereço.
    pub fn from_config(text: &str) -> Option<Self> {
        let (mut inside, mut port, mut root) = (0, None, None);
        for line in text.lines().map(str::trim) {
            let lower = line.to_ascii_lowercase();
            if lower.starts_with("<virtualhost") {
                inside += 1;
            } else if lower.starts_with("</virtualhost") {
                inside -= 1;
            } else if inside == 0
                && let Some((name, value)) = line.split_once(char::is_whitespace)
            {
                let value = value.trim();
                if name.eq_ignore_ascii_case("listen") && port.is_none() {
                    // "80", "127.0.0.1:8080" ou "[::]:80".
                    port = value.split(' ').next()?.rsplit(':').next()?.parse::<u16>().ok();
                } else if name.eq_ignore_ascii_case("documentroot") && root.is_none() {
                    root = Some(PathBuf::from(value.trim_matches('"')));
                }
            }
        }
        let origin = match port.unwrap_or(80) {
            80 => "http://localhost".into(),
            port => format!("http://localhost:{port}"),
        };
        Some(Self { origin, root: root.filter(|r| r.is_absolute())? })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(port: u16, request: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream.write_all(request.replace("HOST", &format!("localhost:{port}")).as_bytes()).unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).unwrap();
        String::from_utf8_lossy(&answer).into_owned()
    }

    #[test]
    fn serve_a_pasta_sem_sair_dela() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("site");
        std::fs::create_dir_all(root.join("sub dir")).unwrap();
        std::fs::write(folder.path().join("segredo.txt"), "segredo").unwrap();
        std::os::unix::fs::symlink(folder.path().join("segredo.txt"), root.join("atalho.txt")).unwrap();
        std::fs::write(root.join("sub dir/index.html"), "<body>olá</BODY>").unwrap();
        std::fs::write(root.join("a.php"), "<?php").unwrap();
        let server = LiveServer::start(42500, Source::Folder(root)).unwrap();
        let port = server.state.port;
        let page = |path: &str| get(port, &format!("GET {path} HTTP/1.1\r\nHost: HOST\r\n\r\n"));
        assert!(page("/sub%20dir/").ends_with("<body>olá<script src=\"/__aurora/recarga.js\"></script></BODY>"));
        assert!(page("/sub%20dir").contains("Location: /sub%20dir/\r\n"));
        for path in ["/../segredo.txt", "/%2e%2e/segredo.txt", "/atalho.txt", "/nada"] {
            let answer = page(path);
            assert!(answer.starts_with("HTTP/1.1 404") && !answer.contains("\r\n\r\nsegredo"), "{path}: {answer}");
        }
        assert!(page("/a.php").starts_with("HTTP/1.1 503"));
        assert!(get(port, "GET / HTTP/1.1\r\nHost: ataque.com\r\n\r\n").starts_with("HTTP/1.1 403"));
    }

    #[test]
    fn repassa_e_avisa() {
        let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://127.0.0.1:{}", upstream.local_addr().unwrap().port());
        let place = origin.clone();
        std::thread::spawn(move || {
            for stream in upstream.incoming().flatten() {
                let mut out = stream.try_clone().unwrap();
                let mut input = BufReader::new(stream);
                let (first, headers) = read_head(&mut input).unwrap();
                let length = header(&headers, "content-length").map_or(0, |l| l.parse().unwrap());
                let mut body = vec![0; length];
                input.read_exact(&mut body).unwrap();
                let answer = if first.starts_with("POST") {
                    format!("HTTP/1.1 302 Found\r\nLocation: {place}/ok\r\nX-Corpo: {}\r\nContent-Length: 0\r\n\r\n", String::from_utf8(body).unwrap())
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nExpires: 1\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n<p>\r\n2\r\noi\r\n0\r\n\r\n".into()
                };
                out.write_all(answer.as_bytes()).unwrap();
            }
        });
        let server = LiveServer::start(42700, Source::Server(origin)).unwrap();
        let port = server.state.port;
        let page = get(port, "GET /x?y=1 HTTP/1.1\r\nHost: HOST\r\n\r\n");
        assert!(page.ends_with("<p>oi<script src=\"/__aurora/recarga.js\"></script>") && !page.contains("Expires"), "{page}");
        let post = get(port, "POST / HTTP/1.1\r\nHost: HOST\r\nContent-Length: 3\r\n\r\na=1");
        assert!(post.contains(&format!("Location: http://localhost:{port}/ok")) && post.contains("X-Corpo: a=1"), "{post}");

        let mut events = TcpStream::connect(("127.0.0.1", port)).unwrap();
        events.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        events.write_all(format!("GET {EVENTS_PATH} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n").as_bytes()).unwrap();
        let mut lines = BufReader::new(events).lines();
        assert!(lines.by_ref().any(|l| l.unwrap().starts_with("retry")));
        while server.state.pages.lock().unwrap().is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
        server.notify(true);
        assert!(lines.by_ref().any(|l| l.unwrap() == "data: css"));
        server.set_source(Source::Server("http://127.0.0.1:1".into()));
        assert!(get(port, "GET / HTTP/1.1\r\nHost: HOST\r\n\r\n").starts_with("HTTP/1.1 502"));
    }

    #[test]
    fn o_que_recarrega_e_o_apache() {
        let root = Path::new("/p");
        assert!(should_reload(root, Path::new("/p/a/b.PHP")));
        for path in ["/p/dados.json", "/p/.git/x.js", "/p/node_modules/a/b.js", "/fora/a.php"] {
            assert!(!should_reload(root, Path::new(path)), "{path}");
        }
        let text = "# DocumentRoot /x\n<VirtualHost *:81>\nDocumentRoot /v\n</VirtualHost>\nListen [::]:8080\nDocumentRoot \"/srv/http\"\n";
        assert_eq!(Apache::from_config(text), Some(Apache { origin: "http://localhost:8080".into(), root: "/srv/http".into() }));
    }
}
