//! O Git instalado na máquina, sem biblioteca no meio.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::diff;
use super::process::{self, Failure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflict,
}

impl Kind {
    pub fn letter(self) -> &'static str {
        match self {
            Kind::Modified => "M",
            Kind::Added | Kind::Untracked => "N",
            Kind::Deleted => "E",
            Kind::Renamed => "R",
            Kind::Conflict => "!",
        }
    }
}

/// `path` é relativo à raiz do repositório. `unstaged` marca a renomeação que só a Aurora percebeu:
/// para o Git, ainda um arquivo apagado e outro novo.
#[derive(Clone, Debug, PartialEq)]
pub struct FileChange {
    pub path: String,
    pub original: Option<String>,
    pub kind: Kind,
    pub deleted_in_worktree: bool,
    pub index_oid: Option<String>,
    pub unstaged: bool,
}

impl FileChange {
    fn new(path: &str, kind: Kind) -> Self {
        Self { path: path.into(), original: None, kind, deleted_in_worktree: false, index_oid: None, unstaged: false }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub branch: Option<String>,
    pub head: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub changes: Vec<FileChange>,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub top: PathBuf,
    pub merging: bool,
    pub status: Status,
    pub remotes: Vec<String>,
}

impl Snapshot {
    pub fn branch_label(&self) -> String {
        self.status.branch.clone().unwrap_or_else(|| "sem branch".into())
    }
    pub fn in_conflict(&self) -> bool {
        self.status.changes.iter().any(|c| c.kind == Kind::Conflict)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Commit {
    pub oid: String,
    /// Em um merge, o commit anterior é o primeiro pai: a comparação mostra o que entrou no branch.
    pub parent: Option<String>,
    pub author: String,
    pub seconds: i64,
    pub subject: String,
    pub message: String,
}

/// Lê a saída de "git status --porcelain=v2 --branch -z".
pub fn parse_status(output: &str) -> Status {
    let mut status = Status::default();
    let mut records = output.split('\0');
    while let Some(record) = records.next() {
        match record.as_bytes().first() {
            Some(b'#') => {
                let parts: Vec<&str> = record.split(' ').collect();
                match parts[..] {
                    [_, "branch.oid", oid, ..] => status.head = (oid != "(initial)").then(|| oid.into()),
                    [_, "branch.head", name, ..] => status.branch = (name != "(detached)").then(|| name.into()),
                    [_, "branch.upstream", name, ..] => status.upstream = Some(name.into()),
                    [_, "branch.ab", ahead, behind, ..] => {
                        status.ahead = ahead.trim_start_matches('+').parse().unwrap_or(0);
                        status.behind = behind.trim_start_matches('-').parse().unwrap_or(0);
                    }
                    _ => {}
                }
            }
            Some(b'1') => {
                let parts: Vec<&str> = record.splitn(9, ' ').collect();
                if let [_, xy, .., oid, path] = parts[..] {
                    let kind = if xy.contains('D') {
                        Kind::Deleted
                    } else if xy.contains('A') {
                        Kind::Added
                    } else {
                        Kind::Modified
                    };
                    let mut change = FileChange::new(path, kind);
                    change.deleted_in_worktree = xy.ends_with('D');
                    change.index_oid = Some(oid.into());
                    status.changes.push(change);
                }
            }
            Some(b'2') => {
                let parts: Vec<&str> = record.splitn(10, ' ').collect();
                if let ([_, xy, .., path], Some(original)) = (&parts[..], records.next()) {
                    let mut change = FileChange::new(path, Kind::Renamed);
                    change.original = Some(original.into());
                    change.deleted_in_worktree = xy.ends_with('D');
                    status.changes.push(change);
                }
            }
            Some(b'u') => {
                if let Some(path) = record.splitn(11, ' ').nth(10) {
                    status.changes.push(FileChange::new(path, Kind::Conflict));
                }
            }
            Some(b'?') if record.len() > 2 => status.changes.push(FileChange::new(&record[2..], Kind::Untracked)),
            _ => {}
        }
    }
    status
}

const LOG_FORMAT: &str = "--format=tformat:%H%x00%P%x00%an%x00%at%x00%s%x00%B%x00";

pub fn parse_log(output: &str) -> Vec<Commit> {
    // Um commit estranho não pode travar a lista desenhando um assunto enorme.
    let clip = |text: &str, limit: usize| match text.char_indices().nth(limit) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    };
    let parts: Vec<&str> = output.split('\0').collect();
    parts
        .chunks_exact(6)
        .filter_map(|p| {
            let oid = p[0].trim();
            Some(Commit {
                oid: (!oid.is_empty()).then(|| oid.to_owned())?,
                parent: p[1].split(' ').find(|s| !s.is_empty()).map(Into::into),
                author: p[2].into(),
                seconds: p[3].parse().ok()?,
                subject: clip(p[4], 300),
                message: clip(p[5].trim(), 2000),
            })
        })
        .collect()
}

/// Lê a saída de "git diff-tree --name-status -z".
pub fn parse_name_status(output: &str) -> Vec<FileChange> {
    let mut changes = Vec::new();
    let mut parts = output.split('\0').filter(|p| !p.is_empty());
    while let (Some(letter), Some(path)) = (parts.next(), parts.next()) {
        match letter.as_bytes()[0] {
            moved @ (b'R' | b'C') => {
                let Some(target) = parts.next() else { break };
                let mut change = FileChange::new(target, if moved == b'R' { Kind::Renamed } else { Kind::Added });
                change.original = (moved == b'R').then(|| path.into());
                changes.push(change);
            }
            b'A' => changes.push(FileChange::new(path, Kind::Added)),
            b'D' => changes.push(FileChange::new(path, Kind::Deleted)),
            _ => changes.push(FileChange::new(path, Kind::Modified)),
        }
    }
    changes
}

/// "<oid> blob <tamanho>", quebra, o conteúdo e outra quebra para cada um, ou "<oid> missing".
fn parse_batch(output: &[u8]) -> HashMap<String, Vec<u8>> {
    let mut contents = HashMap::new();
    let mut at = 0;
    while let Some(end) = output[at.min(output.len())..].iter().position(|b| *b == b'\n') {
        let header = String::from_utf8_lossy(&output[at..at + end]).into_owned();
        at += end + 1;
        let parts: Vec<&str> = header.split(' ').collect();
        if let [oid, _, size] = parts[..]
            && let Ok(size) = size.parse::<usize>()
            && let Some(content) = output.get(at..at + size)
        {
            contents.insert(oid.to_owned(), content.to_vec());
            at += size + 1;
        }
    }
    contents
}

#[derive(Clone, Debug)]
pub struct Git {
    folder: PathBuf,
    env: Vec<(String, String)>,
}

pub type Done = Result<Vec<u8>, String>;

const SHORT: Duration = Duration::from_secs(60);
const LONG: Duration = Duration::from_secs(300);

impl Git {
    pub fn new(folder: &Path) -> Self {
        Self { folder: folder.into(), env: Vec::new() }
    }

    #[cfg(test)]
    fn with_env(mut self, key: &str, value: &str) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    fn run(&self, args: &[&str]) -> Done {
        self.run_with(args, None, SHORT)
    }

    fn run_with(&self, args: &[&str], input: Option<Vec<u8>>, timeout: Duration) -> Done {
        let mut command = process::command("git");
        // Abrir uma pasta já consulta o status, então a consulta não pode executar
        // programas definidos na configuração de um repositório desconhecido.
        command
            .args(["--no-pager", "--literal-pathspecs", "-c", "core.quotepath=false", "-c", "core.fsmonitor=false"])
            .args(args)
            .current_dir(&self.folder)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_EDITOR", "true")
            .envs(self.env.iter().map(|(k, v)| (k, v)));
        // Variáveis herdadas de quem abriu a Aurora apontariam para outro repositório.
        for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
            command.env_remove(name);
        }
        match process::run(command, input, timeout) {
            Ok(out) if out.code == 0 => Ok(out.stdout),
            // A primeira linha útil do erro, que é o que a pessoa precisa ler.
            Ok(out) => Err(out
                .stderr
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("O Git não conseguiu concluir.")
                .to_owned()),
            Err(Failure::TimedOut) => Err("O Git demorou demais para responder.".into()),
            Err(Failure::NotFound) => Err("O programa git não foi encontrado.".into()),
            Err(Failure::Io(e)) => Err(e),
        }
    }

    fn text(&self, args: &[&str]) -> Result<String, String> {
        self.run(args).map(|out| String::from_utf8_lossy(&out).into_owned())
    }

    /// None quando a pasta não é um repositório ou o git não está disponível.
    pub fn snapshot(&self) -> Option<Snapshot> {
        let location = self.text(&["rev-parse", "--show-toplevel", "--absolute-git-dir"]).ok()?;
        let mut lines = location.lines();
        let (top, git_dir) = (PathBuf::from(lines.next()?), PathBuf::from(lines.next()?));
        let output = self
            .text(&["--no-optional-locks", "status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all"])
            .ok()?;
        let mut status = parse_status(&output);
        self.find_renames(&mut status, &top);
        let remotes = self.text(&["remote"]).unwrap_or_default();
        Some(Snapshot {
            merging: git_dir.join("MERGE_HEAD").exists(),
            remotes: remotes.lines().map(Into::into).collect(),
            top,
            status,
        })
    }

    /// Junta o apagado e o novo que são o mesmo arquivo renomeado por fora. O conteúdo apagado vem do que está
    /// preparado, por "cat-file", que não executa nada da configuração do repositório.
    fn find_renames(&self, status: &mut Status, top: &Path) {
        let deleted: Vec<(String, String)> = status
            .changes
            .iter()
            .filter(|c| c.kind == Kind::Deleted && c.deleted_in_worktree)
            .filter_map(|c| Some((c.path.clone(), c.index_oid.clone()?)))
            .collect();
        let added: Vec<String> =
            status.changes.iter().filter(|c| c.kind == Kind::Untracked).map(|c| c.path.clone()).collect();
        if deleted.is_empty() || added.is_empty() || deleted.len() > diff::MAX_DELETED || added.len() > diff::MAX_ADDED {
            return;
        }
        let input: String = deleted.iter().map(|(_, oid)| format!("{oid}\n")).collect();
        let Ok(blobs) = self.run_with(&["cat-file", "--batch"], Some(input.into_bytes()), SHORT) else { return };
        let contents = parse_batch(&blobs);
        let small = |content: &Vec<u8>| content.len() as u64 <= diff::MAX_RENAME_BYTES;
        let old: Vec<_> = deleted
            .iter()
            .filter_map(|(path, oid)| Some((path.clone(), contents.get(oid).filter(|c| small(c))?.clone())))
            .collect();
        let new: Vec<_> = added
            .iter()
            .filter_map(|path| {
                let full = top.join(path);
                let info = std::fs::symlink_metadata(&full).ok()?;
                let fits = info.is_file() && info.len() <= diff::MAX_RENAME_BYTES;
                Some((path.clone(), fits.then(|| std::fs::read(full).ok())??))
            })
            .collect();
        for (from, to) in diff::pair_renames(&old, &new) {
            status.changes.retain(|c| !(c.kind == Kind::Deleted && c.path == from));
            if let Some(change) = status.changes.iter_mut().find(|c| c.path == to) {
                change.kind = Kind::Renamed;
                change.original = Some(from);
                change.unstaged = true;
            }
        }
    }

    /// O conteúdo do arquivo em um commit. None quando ele não existe lá.
    pub fn show(&self, revision: &str, path: &str) -> Option<Vec<u8>> {
        self.run(&["show", "--no-textconv", &format!("{revision}:{path}")]).ok()
    }

    /// Do mais novo ao mais antigo. Sem assinatura: mostrá-la executaria o programa que a configuração indicar.
    pub fn log(&self, skip: usize, count: usize) -> Result<Vec<Commit>, String> {
        let (skip, count) = (format!("--skip={skip}"), format!("--max-count={count}"));
        self.text(&[
            "log", "--no-show-signature", "--no-notes", "--no-color", "--encoding=UTF-8", LOG_FORMAT, &skip, &count, "HEAD", "--",
        ])
        .map(|out| parse_log(&out))
    }

    pub fn commit_changes(&self, commit: &Commit) -> Result<Vec<FileChange>, String> {
        // O primeiro commit do repositório não tem com o que comparar, e aí vale o "--root".
        let parent = commit.parent.as_deref().unwrap_or("--root");
        self.text(&["diff-tree", "--no-ext-diff", "--no-commit-id", "-r", "-z", "-M", "--name-status", parent, &commit.oid])
            .map(|out| parse_name_status(&out))
    }

    pub fn commit(&self, message: &str, changes: &[FileChange], merging: bool) -> Done {
        let nul = |paths: Vec<&str>| Some(paths.iter().flat_map(|p| p.bytes().chain([0])).collect::<Vec<u8>>());
        // Um apagamento que já está preparado não existe mais para o "git add" encontrar. Na renomeação feita
        // por fora, o nome antigo ainda está preparado e precisa sair junto.
        let to_add: Vec<&str> = changes
            .iter()
            .filter(|c| c.kind != Kind::Deleted || c.deleted_in_worktree)
            .flat_map(|c| [Some(c.path.as_str()), c.original.as_deref().filter(|_| c.unstaged)])
            .flatten()
            .collect();
        if !to_add.is_empty() {
            self.run_with(&["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"], nul(to_add), SHORT)?;
        }
        // Durante um merge o commit precisa levar tudo, e não só os arquivos escolhidos.
        if merging {
            return self.run_with(&["commit", "-m", message], None, LONG);
        }
        let paths = changes.iter().flat_map(|c| [Some(c.path.as_str()), c.original.as_deref()]).flatten().collect();
        self.run_with(&["commit", "-m", message, "--pathspec-from-file=-", "--pathspec-file-nul"], nul(paths), LONG)
    }

    /// Devolve o arquivo ao último commit. O que é novo só sai da área de preparação: quem chama decide sobre a Lixeira.
    pub fn discard(&self, change: &FileChange) -> Done {
        if matches!(change.kind, Kind::Added | Kind::Renamed) && !change.unstaged {
            self.run(&["rm", "--cached", "-q", "-f", "--ignore-unmatch", "--", &change.path])?;
        }
        let restore = match change.kind {
            Kind::Renamed => change.original.as_deref(),
            Kind::Modified | Kind::Deleted | Kind::Conflict => Some(change.path.as_str()),
            _ => None,
        };
        match restore {
            Some(path) => self.run(&["restore", "--source=HEAD", "--staged", "--worktree", "--", path]),
            None => Ok(Vec::new()),
        }
    }

    pub fn branches(&self) -> Vec<String> {
        self.text(&["for-each-ref", "--format=%(refname:short)", "refs/heads"])
            .map(|out| out.lines().map(Into::into).collect())
            .unwrap_or_default()
    }

    pub fn switch(&self, branch: &str) -> Done {
        self.run(&["switch", "--no-guess", "--", branch])
    }

    pub fn create_branch(&self, branch: &str) -> Done {
        if branch.starts_with('-') || self.run(&["check-ref-format", "--branch", branch]).is_err() {
            return Err("Este nome não serve para um branch. Use letras, números, - e /.".into());
        }
        self.run(&["switch", "-c", branch])
    }

    pub fn init(&self) -> Done {
        self.run(&["init", "-b", "main"])
    }

    pub fn add_remote(&self, url: &str) -> Done {
        if url.starts_with('-') || url.contains("::") {
            return Err("Este endereço não é de um repositório.".into());
        }
        self.run(&["remote", "add", "origin", "--", url])
    }

    pub fn remote_url(&self, remote: &str) -> Option<String> {
        self.text(&["remote", "get-url", "--", remote]).ok().map(|url| url.trim().to_owned())
    }

    pub fn set_remote_url(&self, remote: &str, url: &str) -> Done {
        if url.starts_with('-') || url.contains("::") {
            return Err("Este endereço não é de um repositório.".into());
        }
        self.run(&["remote", "set-url", "--", remote, url])
    }

    pub fn fetch_quietly(&self) -> Done {
        self.run_with(&["fetch", "--quiet", "--no-tags", "--no-write-fetch-head"], None, Duration::from_secs(30))
    }

    /// Já existe este branch no remoto? Falhar vale como não saber.
    pub fn remote_has_branch(&self, remote: &str, branch: &str) -> bool {
        let reference = format!("refs/heads/{branch}");
        self.run_with(&["ls-remote", "--exit-code", "--heads", "--", remote, &reference], None, Duration::from_secs(30)).is_ok()
    }

    pub fn config(&self, key: &str) -> Option<String> {
        let value = self.text(&["config", "--get", key]).ok()?.trim().to_owned();
        (!value.is_empty()).then_some(value)
    }

    pub fn set_global(&self, key: &str, value: &str) -> Done {
        self.run(&["config", "--global", key, value])
    }
}

/// Nomes que podem ir para uma linha de comando do terminal sem virar outra coisa.
pub fn is_safe_ref(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '/' | '.' | '+' | '#' | '@'))
}

/// Os dias desde 1970 viram dia, mês e ano (algoritmo de Howard Hinnant).
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (doy - (153 * mp + 2) / 5 + 1, month, yoe + era * 400 + i64::from(month <= 2))
}

/// `offset` é a diferença do fuso em segundos.
pub fn relative_date(seconds: i64, now: i64, offset: i64) -> String {
    let day = |s: i64| (s + offset).div_euclid(86_400);
    let (d, m, y) = civil(day(seconds));
    let full = format!("{d:02}/{m:02}/{y}");
    let elapsed = now - seconds;
    match day(now) - day(seconds) {
        // Relógios diferentes podem pôr um commit no futuro: a data certa é melhor que um "há -3 h".
        _ if elapsed < -300 => full,
        _ if elapsed < 60 => "agora".into(),
        _ if elapsed < 3600 => format!("há {} min", elapsed / 60),
        0 => format!("há {} h", elapsed / 3600),
        1 => "ontem".into(),
        days @ 2..=30 => format!("há {days} dias"),
        _ => full,
    }
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

// As marcas que o Git deixa num arquivo em conflito. Um arquivo com marca solta, sem o fechamento,
// não é tratado: escolher às cegas apagaria texto.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Mine,
    Received,
    Both,
}

enum Piece<'a> {
    Outside(&'a str),
    Conflict { mine: Vec<&'a str>, received: Vec<&'a str>, raw: &'a str },
}

fn conflict_pieces(text: &str) -> Option<Vec<Piece<'_>>> {
    #[derive(PartialEq)]
    enum Part {
        Outside,
        Mine,
        Base,
        Received,
    }
    let marker = |line: &str, c: char| {
        let content = line.trim_end_matches(['\r', '\n']);
        let rest = content.trim_start_matches(c);
        content.len() - rest.len() == 7 && (rest.is_empty() || rest.starts_with(' '))
    };
    let mut pieces = Vec::new();
    let mut part = Part::Outside;
    let (mut mine, mut received, mut start, mut at) = (Vec::new(), Vec::new(), 0, 0);
    for line in text.split_inclusive('\n') {
        let begin = at;
        at += line.len();
        let (open, base, middle, close) = (marker(line, '<'), marker(line, '|'), marker(line, '='), marker(line, '>'));
        match part {
            Part::Outside if open => (part, start) = (Part::Mine, begin),
            Part::Outside if base || middle || close => return None,
            Part::Outside => pieces.push(Piece::Outside(line)),
            _ if open => return None,
            Part::Mine if base => part = Part::Base,
            Part::Mine | Part::Base if middle => part = Part::Received,
            Part::Received if close => {
                part = Part::Outside;
                let raw = &text[start..at];
                pieces.push(Piece::Conflict { mine: std::mem::take(&mut mine), received: std::mem::take(&mut received), raw });
            }
            Part::Mine => mine.push(line),
            Part::Received => received.push(line),
            Part::Base => {}
        }
    }
    (part == Part::Outside && pieces.iter().any(|p| matches!(p, Piece::Conflict { .. }))).then_some(pieces)
}

/// Os dois lados inteiros de um arquivo em conflito, e a linha em que cada conflito começa em cada um.
pub struct Sides {
    pub mine: String,
    pub received: String,
    pub starts: Vec<(usize, usize)>,
}

pub fn conflict_sides(text: &str) -> Option<Sides> {
    let mut sides = Sides { mine: String::new(), received: String::new(), starts: Vec::new() };
    let (mut a, mut b) = (0, 0);
    for piece in conflict_pieces(text)? {
        match piece {
            Piece::Outside(line) => {
                sides.mine += line;
                sides.received += line;
                (a, b) = (a + 1, b + 1);
            }
            Piece::Conflict { mine, received, .. } => {
                sides.starts.push((a, b));
                (a, b) = (a + mine.len(), b + received.len());
                sides.mine.extend(mine);
                sides.received.extend(received);
            }
        }
    }
    Some(sides)
}

/// O arquivo com o lado escolhido no lugar das marcas, em todos os conflitos ou só em um.
pub fn resolve_conflict(text: &str, side: Side, only: Option<usize>) -> Option<String> {
    let mut result = String::with_capacity(text.len());
    let mut index = 0;
    for piece in conflict_pieces(text)? {
        match piece {
            Piece::Outside(line) => result += line,
            Piece::Conflict { mine, received, raw } => {
                if only.is_some_and(|wanted| wanted != index) {
                    result += raw;
                } else {
                    if side != Side::Received {
                        result.extend(mine);
                    }
                    if side != Side::Mine {
                        result.extend(received);
                    }
                }
                index += 1;
            }
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Repo {
        dir: tempfile::TempDir,
        git: Git,
    }

    fn repo() -> Repo {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join(".config-teste");
        fs::write(&config, "[user]\nname = Teste\nemail = teste@example.com\n[commit]\ngpgsign = false\n").unwrap();
        let folder = dir.path().join("projeto");
        fs::create_dir(&folder).unwrap();
        let git = Git::new(&folder).with_env("GIT_CONFIG_GLOBAL", config.to_str().unwrap()).with_env("GIT_CONFIG_NOSYSTEM", "1");
        git.init().unwrap();
        Repo { dir, git }
    }

    impl Repo {
        fn write(&self, name: &str, text: &str) {
            let path = self.dir.path().join("projeto").join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.dir.path().join("projeto").join(name)).unwrap()
        }
        fn changes(&self) -> Vec<FileChange> {
            self.git.snapshot().unwrap().status.changes
        }
        fn commit_all(&self, message: &str) {
            self.git.commit(message, &self.changes(), false).unwrap();
        }
    }

    #[test]
    fn commit_so_dos_arquivos_escolhidos() {
        let r = repo();
        r.write("ação.php", "um\n");
        r.write("b.txt", "dois\n");
        let all = r.changes();
        assert_eq!(all.len(), 2);
        let chosen: Vec<_> = all.into_iter().filter(|c| c.path == "ação.php").collect();
        r.git.commit("Primeiro\n\ncorpo", &chosen, false).unwrap();
        let left = r.changes();
        assert_eq!((left.len(), left[0].path.as_str(), left[0].kind), (1, "b.txt", Kind::Untracked));
        let log = r.git.log(0, 10).unwrap();
        assert_eq!((log.len(), log[0].subject.as_str(), log[0].parent.clone()), (1, "Primeiro", None));
        assert_eq!(r.git.commit_changes(&log[0]).unwrap()[0].path, "ação.php");
        assert_eq!(r.git.show("HEAD", "ação.php").unwrap(), "um\n".as_bytes());
    }

    #[test]
    fn apagar_renomear_e_descartar() {
        let r = repo();
        r.write("a.txt", "um\ndois\ntrês\n");
        r.write("b.txt", "fica\n");
        r.commit_all("base");

        let top = r.dir.path().join("projeto");
        fs::rename(top.join("a.txt"), top.join("novo.txt")).unwrap();
        let changes = r.changes();
        assert_eq!(changes.len(), 1);
        assert_eq!((changes[0].kind, changes[0].original.as_deref(), changes[0].unstaged), (Kind::Renamed, Some("a.txt"), true));
        r.git.commit("renomeia", &changes, false).unwrap();
        assert!(r.changes().is_empty());
        assert_eq!(r.git.commit_changes(&r.git.log(0, 1).unwrap()[0]).unwrap()[0].kind, Kind::Renamed);

        r.write("b.txt", "mudou\n");
        r.git.discard(&r.changes()[0]).unwrap();
        assert_eq!(r.read("b.txt"), "fica\n");
        fs::remove_file(top.join("b.txt")).unwrap();
        assert_eq!(r.changes()[0].kind, Kind::Deleted);
        r.git.discard(&r.changes()[0]).unwrap();
        assert_eq!(r.read("b.txt"), "fica\n");
    }

    #[test]
    fn conflito_de_verdade() {
        let r = repo();
        r.write("a.txt", "um\nbase\nfim\n");
        r.commit_all("base");
        r.git.create_branch("outro").unwrap();
        r.write("a.txt", "um\nrecebido\nfim\n");
        r.commit_all("recebido");
        r.git.switch("main").unwrap();
        r.write("a.txt", "um\nmeu\nfim\n");
        r.commit_all("meu");
        assert!(r.git.run(&["merge", "outro"]).is_err());
        let snapshot = r.git.snapshot().unwrap();
        assert!(snapshot.merging);
        assert_eq!(snapshot.status.changes[0].kind, Kind::Conflict);
        let text = r.read("a.txt");
        assert_eq!(resolve_conflict(&text, Side::Mine, None).unwrap(), "um\nmeu\nfim\n");
        let both = resolve_conflict(&text, Side::Both, Some(0)).unwrap();
        assert_eq!(both, "um\nmeu\nrecebido\nfim\n");
        r.write("a.txt", &both);
        r.git.commit("junta", &snapshot.status.changes, true).unwrap();
        assert!(!r.git.snapshot().unwrap().merging);
        assert_eq!(r.git.branches(), ["main", "outro"]);
    }

    #[test]
    fn conflito_com_base_e_marca_solta() {
        let text = "a\n<<<<<<< HEAD\nm\n||||||| base\nb\n=======\nr\n>>>>>>> x\nz\n<<<<<<< HEAD\n=======\nn\n>>>>>>> x\n";
        assert_eq!(resolve_conflict(text, Side::Received, None).unwrap(), "a\nr\nz\nn\n");
        assert!(resolve_conflict(text, Side::Mine, Some(0)).unwrap().starts_with("a\nm\nz\n<<<<<<<"));
        let sides = conflict_sides(text).unwrap();
        assert_eq!((sides.mine.as_str(), sides.received.as_str()), ("a\nm\nz\n", "a\nr\nz\nn\n"));
        assert_eq!(sides.starts, [(1, 1), (3, 3)]);
        assert!(resolve_conflict("a\n<<<<<<< HEAD\nm\n", Side::Mine, None).is_none());
        assert!(resolve_conflict("título\n=======\n", Side::Mine, None).is_none());
    }

    #[test]
    fn nomes_perigosos_sao_recusados() {
        let r = repo();
        assert!(r.git.create_branch("--orphan").is_err());
        assert!(r.git.create_branch("a b").is_err());
        assert!(r.git.add_remote("ext::sh -c touch% /tmp/x").is_err());
        assert!(is_safe_ref("recurso/novo-1") && !is_safe_ref("a;rm") && !is_safe_ref("-x") && !is_safe_ref("$(x)"));
    }

    #[test]
    fn datas_relativas() {
        let now = 1_798_761_600; // 01/01/2027 00:00 UTC
        assert_eq!(relative_date(now - 30, now, 0), "agora");
        assert_eq!(relative_date(now - 600, now, 0), "há 10 min");
        assert_eq!(relative_date(now - 7200, now, 0), "ontem");
        assert_eq!(relative_date(now - 7200, now, -10800), "há 2 h");
        assert_eq!(relative_date(now - 86_400 * 5, now, 0), "há 5 dias");
        assert_eq!(relative_date(now - 86_400 * 60, now, 0), "02/11/2026");
        assert_eq!(relative_date(now + 86_400, now, 0), "02/01/2027");
    }
}
