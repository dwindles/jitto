//! Everything the model can do to the project. File access is fenced to the project folder.
use crate::chats::ToolCall;
use crate::config::Config;
use crate::ui::{Stopped, Ui};
use crate::undo::Journal;
use crate::{clip, diff, docs, head, paths, risk};
use regex::{Regex, RegexBuilder};
use serde_json::{json, Map, Value};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Default)]
pub struct Outcome {
    pub output: String,
    pub error: bool,
    /// A file was written, which triggers the self-check.
    pub changed: bool,
    pub summary: String,
}

impl Outcome {
    fn ok(output: impl Into<String>, summary: impl Into<String>) -> Self {
        Outcome { output: output.into(), summary: summary.into(), ..Default::default() }
    }
}

enum Bad {
    Input(String),
    Stopped,
}
impl From<Stopped> for Bad {
    fn from(_: Stopped) -> Self { Bad::Stopped }
}
impl From<std::io::Error> for Bad {
    fn from(e: std::io::Error) -> Self { Bad::Input(e.to_string()) }
}
fn bad<T>(s: impl Into<String>) -> Result<T, Bad> { Err(Bad::Input(s.into())) }

const SKIP_DIRS: &[&str] = &[
    ".git", ".vs", ".vscode", ".idea", "node_modules", "bin", "obj", "dist", "build", "out", "__pycache__", ".venv", "venv", "env",
    "target", "packages", ".next", ".cache", ".gradle", "coverage",
];
const BINARY: &[&str] = &[
    "exe", "dll", "pdb", "obj", "lib", "so", "dylib", "bin", "dat", "zip", "7z", "rar", "gz", "png", "jpg", "jpeg", "gif", "bmp", "ico",
    "webp", "mp3", "wav", "ogg", "mp4", "mkv", "avi", "pdf", "ttf", "otf", "woff", "woff2", "db", "sqlite", "rbxl", "rbxm", "iso", "nupkg",
    "class", "jar", "gguf", "safetensors",
];
pub const NAMES: &[&str] = &["list_files", "read_file", "search", "edit_file", "write_file", "run_command", "remember", "read_memory", "search_docs"];

/// `manuals` are the documentation sets on this PC; without any, there is no search_docs.
pub fn definitions(manuals: &[String]) -> Value {
    fn def(name: &str, about: &str, props: &[(&str, &str, &str, bool)]) -> Value {
        let mut p = Map::new();
        for (n, t, d, _) in props {
            p.insert((*n).into(), json!({"type": t, "description": d}));
        }
        let need: Vec<_> = props.iter().filter(|x| x.3).map(|x| x.0).collect();
        json!({"type": "function", "function": {"name": name, "description": about, "parameters": {"type": "object", "properties": p, "required": need}}})
    }
    const PATH: &str = "File path relative to the project root.";
    let mut all = json!([
        def("list_files", "List files and folders in the project (or a sub-folder). Build/output folders are skipped.", &[
            ("path", "string", "Folder relative to the project root. Empty for the root.", false),
            ("depth", "integer", "How many folder levels to show, 1-4. Default 2.", false)]),
        def("read_file", "Read a text file. Lines are numbered. Read only the part you need for big files.", &[
            ("path", "string", PATH, true),
            ("start_line", "integer", "First line to read (1-based). Optional.", false),
            ("end_line", "integer", "Last line to read. Optional.", false)]),
        def("search", "Search file contents with a regular expression. Returns path:line: text for each hit.", &[
            ("pattern", "string", "Regex or plain text to look for.", true),
            ("glob", "string", "Only search files matching this, e.g. *.cs or src/*.ts. Optional.", false)]),
        def("edit_file", "Replace one exact piece of text in a file. old_text must match the file exactly and only once; include a few surrounding lines to make it unique. Leave out the line numbers that read_file adds. The user approves every edit.", &[
            ("path", "string", PATH, true),
            ("old_text", "string", "The exact text to replace, copied from the file.", true),
            ("new_text", "string", "The replacement text.", true),
            ("line", "integer", "Optional. If old_text appears more than once, the line number of the one to replace.", false)]),
        def("write_file", "Create a new file or fully overwrite one. Prefer edit_file for changes to existing files. The user approves it.", &[
            ("path", "string", PATH, true),
            ("content", "string", "The complete file content.", true)]),
        def("run_command", "Run a shell command (cmd.exe) in the project folder, e.g. a build, tests or git. The user approves it. Returns exit code and output.", &[
            ("command", "string", "The command line to run.", true)]),
        def("remember", "Save a short note to this project's long-term memory (a preference, a decision, a gotcha). Use sparingly.", &[
            ("note", "string", "One or two sentences.", true)]),
        def("read_memory", "Read one saved memory file in full by its name (as listed in the memory index you were given).", &[
            ("name", "string", "Memory file name, with or without .md.", true)]),
    ]);
    if let (false, Some(a)) = (manuals.is_empty(), all.as_array_mut()) {
        a.push(def("search_docs", &format!("Look up a function, class or topic in the official documentation kept on this PC: {}.", manuals.join(", ")), &[
            ("query", "string", "The exact name if you know it, e.g. asyncio.gather or Array.prototype.flat.", true),
            ("manual", "string", "Only look in this one. Optional.", false)]));
    }
    all
}

fn text(a: &Value, k: &str) -> Option<String> {
    match &a[k] {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        v => Some(v.to_string()),
    }
}
fn need(a: &Value, k: &str) -> Result<String, Bad> { text(a, k).filter(|s| !s.is_empty()).map_or_else(|| bad(format!("Missing \"{k}\".")), Ok) }
fn number(a: &Value, k: &str) -> Option<usize> {
    let n = match &a[k] {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse().ok()?,
        _ => return None,
    };
    (n >= 0.0).then_some(n as usize)
}

/// A text file as it is on disk: what it says, and how to write it back the same way.
struct Text {
    body: String,
    bom: bool,
}
fn load(p: &Path) -> Result<Text, Bad> {
    let raw = std::fs::read(p)?;
    let bom = raw.starts_with(&[0xef, 0xbb, 0xbf]);
    match String::from_utf8(if bom { raw[3..].to_vec() } else { raw }) {
        Ok(body) => Ok(Text { body, bom }),
        // Guessing the encoding here would quietly wreck the file on save.
        Err(_) => bad("This file isn't UTF-8 text, so it can't be edited safely with this tool."),
    }
}
fn read_lossy(p: &Path) -> Option<String> { std::fs::read(p).ok().map(|b| String::from_utf8_lossy(b.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&b)).into_owned()) }

fn ext_is_binary(p: &Path) -> bool { p.extension().is_some_and(|e| BINARY.contains(&e.to_string_lossy().to_lowercase().as_str())) }
pub fn is_text(p: &Path) -> bool {
    use std::io::Read;
    if ext_is_binary(p) || std::fs::metadata(p).map_or(true, |m| m.len() > 2_000_000) {
        return false;
    }
    let mut b = vec![];
    std::fs::File::open(p).and_then(|f| f.take(8192).read_to_end(&mut b)).is_ok() && !b.contains(&0)
}
fn skipped(name: &str) -> bool { name.starts_with('.') || SKIP_DIRS.contains(&name.to_lowercase().as_str()) }
fn size(b: u64) -> String {
    match b {
        0..=1023 => format!("{b} B"),
        1024..=1_048_575 => format!("{:.1} KB", b as f64 / 1024.0),
        _ => format!("{:.1} MB", b as f64 / 1_048_576.0),
    }
}
fn file_name(p: &Path) -> String { p.file_name().unwrap_or_default().to_string_lossy().into_owned() }

/// Folders and files in a folder, each sorted by name. Links are left out so nothing leads elsewhere.
fn entries(dir: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (mut d, mut f) = (vec![], vec![]);
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        match e.file_type() {
            Ok(t) if t.is_dir() => d.push(e.path()),
            Ok(t) if t.is_file() => f.push(e.path()),
            _ => {}
        }
    }
    d.sort_by_key(|p| file_name(p).to_lowercase());
    f.sort_by_key(|p| file_name(p).to_lowercase());
    (d, f)
}

fn real(p: &Path) -> std::io::Result<PathBuf> {
    let c = std::fs::canonicalize(p)?;
    let s = c.to_string_lossy();
    Ok(match s.strip_prefix(r"\\?\UNC\") {
        Some(r) => PathBuf::from(format!(r"\\{r}")),
        None => PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s)),
    })
}

#[derive(Clone)]
pub struct Workspace {
    pub root: PathBuf,
    pub cfg: Config,
    pub journal: Arc<Mutex<Journal>>,
}

impl Workspace {
    pub fn open(root: &str, cfg: Config) -> std::io::Result<Self> {
        let root = real(Path::new(root))?;
        if !root.is_dir() {
            return Err(std::io::Error::other("not a folder"));
        }
        Ok(Workspace { root, cfg, journal: Default::default() })
    }
    pub fn root_str(&self) -> String { self.root.to_string_lossy().trim_end_matches('\\').to_string() }
    pub fn name(&self) -> String { self.root.file_name().map_or_else(|| self.root_str(), |n| n.to_string_lossy().into_owned()) }

    pub async fn run(&self, call: &ToolCall, ui: &Ui, stop: &CancellationToken) -> Result<Outcome, Stopped> {
        let fail = |m: String| Outcome { output: format!("ERROR: {m}"), error: true, summary: head(m.lines().next().unwrap_or(""), 160).into(), changed: false };
        let args: Value = match serde_json::from_str(if call.arguments.trim().is_empty() { "{}" } else { &call.arguments }) {
            Ok(v @ Value::Object(_)) => v,
            _ => return Ok(fail(format!("The arguments for {} were not valid JSON. Send a JSON object.", call.name))),
        };
        let r = match call.name.as_str() {
            "list_files" => self.list(&text(&args, "path").unwrap_or_default(), number(&args, "depth").unwrap_or(2)),
            "read_file" => self.read(&args),
            "search" => self.search(&args),
            "edit_file" => self.edit(&args, ui, stop).await,
            "write_file" => self.write(&args, ui, stop).await,
            "run_command" => self.command(&args, ui, stop).await,
            "remember" => self.remember(&args),
            "read_memory" => self.read_memory(&args),
            "search_docs" => need(&args, "query").map(|q| Outcome::ok(docs::search(&q, text(&args, "manual").as_deref().filter(|m| !m.trim().is_empty())), head(&q, 80))),
            n => bad(format!("There is no tool called {n}. Use one of: {}.", NAMES.join(", "))),
        };
        match r {
            Ok(o) => Ok(o),
            Err(Bad::Input(m)) => Ok(fail(m)),
            Err(Bad::Stopped) => Err(Stopped),
        }
    }

    // ---- the fence

    fn inside(&self, p: &Path) -> bool {
        let root = self.root_str().to_lowercase();
        let p = p.to_string_lossy().to_lowercase();
        p == root || p.starts_with(&format!("{root}\\"))
    }

    /// Turn what the model wrote into a real path, or refuse if it leads out of the project.
    fn resolve(&self, rel: &str) -> Result<PathBuf, Bad> {
        let rel = rel.trim().trim_matches('"').replace('/', "\\");
        let outside = || bad(format!("{rel} is outside the project folder. Only files inside {} can be used.", self.root_str()));
        let joined = self.root.join(&rel);
        if !joined.is_absolute() {
            return outside();
        }
        let mut full = PathBuf::new();
        for c in joined.components() {
            match c {
                Component::ParentDir => {
                    if !full.pop() {
                        return outside();
                    }
                }
                Component::CurDir => {}
                Component::Normal(n) => {
                    let n = n.to_string_lossy();
                    // Windows drops trailing dots and spaces, and ":" opens a hidden stream. Neither is ever meant.
                    if n.ends_with(['.', ' ']) || n.contains(':') {
                        return bad(format!("{rel} is not a usable file name."));
                    }
                    full.push(&*n);
                }
                c => full.push(c),
            }
        }
        if !self.inside(&full) {
            return outside();
        }
        // A link or junction inside the project can still point out of it, so check the real place too.
        let mut there = full.as_path();
        while std::fs::symlink_metadata(there).is_err() {
            match there.parent() {
                Some(p) => there = p,
                None => return outside(),
            }
        }
        if !real(there).is_ok_and(|r| self.inside(&r)) {
            return outside();
        }
        Ok(full)
    }

    pub fn rel(&self, p: &Path) -> String { p.strip_prefix(&self.root).unwrap_or(p).to_string_lossy().replace('\\', "/") }

    // ---- looking

    fn list(&self, rel: &str, depth: usize) -> Result<Outcome, Bad> {
        let rel = rel.trim().trim_matches(['/', '\\']);
        let dir = if rel.is_empty() || rel == "." { self.root.clone() } else { self.resolve(rel)? };
        if !dir.is_dir() {
            return bad(format!("No folder {rel}."));
        }
        let (mut out, mut n) = (String::new(), 0);
        self.tree(&dir, 0, depth.clamp(1, 4), &mut out, &mut n, 400);
        if n >= 400 {
            out.push_str("... (more not shown; list a sub-folder)\n");
        }
        if out.is_empty() {
            out = "(empty)".into();
        }
        Ok(Outcome::ok(out, format!("{n} entries")))
    }

    pub fn tree(&self, dir: &Path, level: usize, depth: usize, out: &mut String, n: &mut usize, max: usize) {
        let (dirs, files) = entries(dir);
        let pad = "  ".repeat(level);
        for d in dirs.iter().filter(|d| !skipped(&file_name(d))) {
            if *n >= max {
                return;
            }
            out.push_str(&format!("{pad}{}/\n", file_name(d)));
            *n += 1;
            if level + 1 < depth {
                self.tree(d, level + 1, depth, out, n, max);
            }
        }
        for f in files {
            if *n >= max {
                return;
            }
            out.push_str(&format!("{pad}{}  ({})\n", file_name(&f), size(f.metadata().map_or(0, |m| m.len()))));
            *n += 1;
        }
    }

    pub fn text_files(&self, max: usize) -> Vec<PathBuf> {
        let (mut out, mut todo) = (vec![], vec![self.root.clone()]);
        while let Some(dir) = todo.pop() {
            let (dirs, files) = entries(&dir);
            for f in files.into_iter().filter(|f| !ext_is_binary(f)) {
                if out.len() >= max {
                    return out;
                }
                out.push(f);
            }
            todo.extend(dirs.into_iter().rev().filter(|d| !skipped(&file_name(d))));
        }
        out
    }

    fn read(&self, a: &Value) -> Result<Outcome, Bad> {
        let rel = need(a, "path")?;
        let p = self.resolve(&rel)?;
        if p.is_dir() {
            return bad(format!("{rel} is a folder. Use list_files."));
        }
        if !p.is_file() {
            return bad(format!("No file {rel}. Use list_files or search to find the right path."));
        }
        if !is_text(&p) {
            return bad(format!("{rel} is not a text file, or is over 2 MB."));
        }
        let body = read_lossy(&p).unwrap_or_default();
        let lines: Vec<&str> = body.lines().collect();
        if lines.is_empty() {
            return Ok(Outcome::ok("(empty file)", "empty file"));
        }
        let s = number(a, "start_line").unwrap_or(1).max(1);
        if s > lines.len() {
            return bad(format!("{rel} has only {} lines.", lines.len()));
        }
        let want = number(a, "end_line").unwrap_or(lines.len()).clamp(s, lines.len());
        let e = want.min(s + 499);
        let mut out: String = lines[s - 1..e].iter().enumerate().map(|(i, l)| format!("{}: {l}\n", s + i)).collect();
        if e < want {
            out.push_str(&format!("... file has {} lines. Call read_file again with start_line={} to see more.\n", lines.len(), e + 1));
        }
        Ok(Outcome::ok(out, format!("{}  lines {s}-{e} of {}", self.rel(&p), lines.len())))
    }

    fn search(&self, a: &Value) -> Result<Outcome, Bad> {
        let pattern = need(a, "pattern")?;
        let build = |p: &str| RegexBuilder::new(p).case_insensitive(true).size_limit(4 << 20).build();
        let rx = build(&pattern).or_else(|_| build(&regex::escape(&pattern))).map_err(|e| Bad::Input(e.to_string()))?;
        let glob = text(a, "glob").filter(|g| !g.trim().is_empty()).and_then(|g| {
            let p = regex::escape(&g.trim().replace('\\', "/")).replace(r"\*\*/", "(.*/)?").replace(r"\*\*", ".*").replace(r"\*", "[^/]*").replace(r"\?", ".");
            Regex::new(&format!("(?i)^{p}$")).ok()
        });
        let (mut out, mut hits, mut files) = (String::new(), 0, 0);
        'all: for f in self.text_files(4000) {
            let rel = self.rel(&f);
            if glob.as_ref().is_some_and(|g| !g.is_match(&rel) && !g.is_match(&file_name(&f))) || !is_text(&f) {
                continue;
            }
            let Some(body) = read_lossy(&f) else { continue };
            let mut any = false;
            for (i, l) in body.lines().enumerate().filter(|(_, l)| rx.is_match(l)) {
                files += usize::from(!any);
                any = true;
                let t = l.trim();
                out.push_str(&format!("{rel}:{}: {}{}\n", i + 1, head(t, 200), if t.chars().count() > 200 { "..." } else { "" }));
                hits += 1;
                if hits >= 100 {
                    out.push_str("... stopped at 100 hits; narrow the pattern or use glob.\n");
                    break 'all;
                }
            }
        }
        if hits == 0 {
            out = "No matches.".into();
        }
        Ok(Outcome::ok(out, format!("{hits} {} in {files} {}", if hits == 1 { "hit" } else { "hits" }, if files == 1 { "file" } else { "files" })))
    }

    // ---- changing

    async fn edit(&self, a: &Value, ui: &Ui, stop: &CancellationToken) -> Result<Outcome, Bad> {
        let rel = need(a, "path")?;
        let p = self.resolve(&rel)?;
        if !p.is_file() {
            return bad(format!("No file {rel}. To create a file use write_file."));
        }
        let before = load(&p)?;
        let crlf = before.body.contains("\r\n");
        let body = before.body.replace("\r\n", "\n");
        let old = need(a, "old_text")?.replace("\r\n", "\n");
        let new = text(a, "new_text").unwrap_or_default().replace("\r\n", "\n");
        let after = replace_once(&rel, &body, &old, &new, number(a, "line")).map_err(Bad::Input)?;
        if after == body {
            return bad("new_text is the same as old_text; nothing to change.");
        }
        let after = if crlf { after.replace('\n', "\r\n") } else { after };
        self.apply(&p, Some(before), after, "Edit", ui, stop).await
    }

    async fn write(&self, a: &Value, ui: &Ui, stop: &CancellationToken) -> Result<Outcome, Bad> {
        let rel = need(a, "path")?;
        let p = self.resolve(&rel)?;
        if p.is_dir() {
            return bad(format!("{rel} is a folder."));
        }
        let Some(mut body) = text(a, "content") else { return bad("Missing \"content\".") };
        let before = if p.exists() { Some(load(&p)?) } else { None };
        if let Some(b) = &before {
            if b.body.contains("\r\n") && !body.contains("\r\n") {
                body = body.replace('\n', "\r\n");
            }
            if b.body == body {
                return Ok(Outcome::ok("File already has this content.", "unchanged"));
            }
        }
        let verb = if before.is_some() { "Overwrite" } else { "Create" };
        self.apply(&p, before, body, verb, ui, stop).await
    }

    async fn apply(&self, p: &Path, before: Option<Text>, after: String, verb: &str, ui: &Ui, stop: &CancellationToken) -> Result<Outcome, Bad> {
        let old = before.as_ref().map_or("", |b| b.body.as_str());
        let d = diff::lines(old, &after);
        let (add, del) = diff::count(&d);
        let rel = self.rel(p);
        // Files in a dot-folder (git hooks, editor tasks) can run by themselves later.
        let risk = rel.split('/').rev().skip(1).any(|s| s.starts_with('.')).then_some("changes a hidden settings folder");
        if !self.cfg.auto_approve_edits || risk.is_some() {
            let rows: Vec<Value> = d.iter().take(3000).map(|l| json!([l.kind.to_string(), l.text, l.old, l.new])).collect();
            let a = ui.ask(json!({"kind": "edit", "verb": verb, "path": rel, "diff": rows, "more": d.len().saturating_sub(3000), "add": add, "del": del, "risk": risk}), stop).await?;
            if !a.ok {
                return Ok(refused("The user rejected this change.", a.note));
            }
            // The person may have edited the file while the question was up.
            let now = if p.exists() { Some(load(p)?.body) } else { None };
            if now.as_deref() != before.as_ref().map(|b| b.body.as_str()) {
                return bad(format!("{rel} changed on disk while waiting for approval. Read it again before editing."));
            }
        }
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // A byte order mark reads as this character, so whole files round-trip as text.
        let mark = |b: bool, s: &str| if b { format!("\u{feff}{s}") } else { s.to_string() };
        let bom = before.as_ref().is_some_and(|b| b.bom);
        let full = mark(bom, &after);
        std::fs::write(p, &full)?;
        self.journal.lock().unwrap().note(&rel, before.as_ref().map(|b| mark(b.bom, &b.body)), full);
        let broken = match syntax(p).await {
            Some(e) if before.is_none_or(|b| !b.body.is_empty()) => format!("\nWARNING: the file now has a syntax error. Fix it before anything else:\n{e}"),
            _ => String::new(),
        };
        Ok(Outcome { output: format!("{verb} done: {rel} (+{add} -{del}).{broken}"), error: false, changed: true, summary: format!("{rel}  +{add} -{del}") })
    }

    // ---- commands

    async fn command(&self, a: &Value, ui: &Ui, stop: &CancellationToken) -> Result<Outcome, Bad> {
        let cmd = need(a, "command")?;
        if cmd.contains(['\n', '\r', '\0']) {
            return bad("Send one command on one line. Join steps with && or make separate calls.");
        }
        let risk = risk::why(&cmd, &self.root_str());
        if !self.cfg.auto_approve_commands || risk.is_some() {
            let a = ui.ask(json!({"kind": "command", "command": cmd, "risk": risk}), stop).await?;
            if !a.ok {
                return Ok(refused("The user did not allow this command.", a.note));
            }
        }
        let (code, out) = self.shell(&cmd, stop).await?;
        Ok(Outcome { output: format!("exit code {code}\n{out}"), error: code != 0, changed: false, summary: format!("exit {code}") })
    }

    pub async fn shell(&self, cmd: &str, stop: &CancellationToken) -> Result<(i32, String), Stopped> {
        let mut c = tokio::process::Command::new("cmd.exe");
        c.raw_arg(format!("/d /s /c \"{cmd}\"")).current_dir(&self.root).creation_flags(0x0800_0000)
            .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1").env("NO_COLOR", "1").env("PYTHONIOENCODING", "utf-8")
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
        let mut child = match c.spawn() {
            Ok(k) => k,
            Err(e) => return Ok((-1, format!("Could not start cmd.exe: {e}"))),
        };
        let buf = Arc::new(Mutex::new(Vec::new()));
        let mut readers = [
            tokio::spawn(collect(child.stdout.take(), buf.clone())),
            tokio::spawn(collect(child.stderr.take(), buf.clone())),
        ];
        let limit = self.cfg.command_timeout_seconds.max(1) as u64;
        let pid = child.id();
        let done = tokio::select! {
            r = child.wait() => Some(r),
            _ = tokio::time::sleep(Duration::from_secs(limit)) => None,
            _ = stop.cancelled() => {
                kill_tree(pid).await;
                return Err(Stopped);
            }
        };
        if done.is_none() {
            kill_tree(pid).await;
        }
        // A program left running in the background can hold the pipes open; don't wait on it for long.
        for r in &mut readers {
            let _ = tokio::time::timeout(Duration::from_millis(800), r).await;
        }
        let mut out = clip(&String::from_utf8_lossy(&buf.lock().unwrap()).replace("\r\n", "\n"), 2500, 5500);
        let code = match done {
            Some(Ok(s)) => s.code().unwrap_or(-1),
            Some(Err(e)) => {
                out.push_str(&format!("\n[{e}]"));
                -1
            }
            None => {
                out.push_str(&format!("\n[stopped after {limit} s]"));
                -1
            }
        };
        Ok((code, out))
    }

    // ---- memory

    pub fn own_memory(&self) -> PathBuf { paths::memory().join(format!("{}.md", paths::project_id(&self.root))) }

    pub fn note(&self, note: &str) -> bool { self.remember(&json!({"note": note})).is_ok() }

    fn remember(&self, a: &Value) -> Result<Outcome, Bad> {
        use std::io::Write;
        let note = need(a, "note")?.replace(['\r', '\n'], " ").trim().to_string();
        let f = self.own_memory();
        let old = std::fs::read_to_string(&f).unwrap_or_default();
        if old.contains(&note) {
            return Ok(Outcome::ok("Already in project memory.", head(&note, 80)));
        }
        let fresh = old.trim().is_empty();
        let mut h = std::fs::OpenOptions::new().create(true).append(true).open(f)?;
        if fresh {
            write!(h, "# Jitto memory for {}\n\n", self.root_str())?;
        }
        writeln!(h, "- {note} ({})", chrono::Local::now().format("%Y-%m-%d"))?;
        Ok(Outcome::ok("Saved to project memory.", head(&note, 80)))
    }

    /// Saved memory folders that belong to this project: its own, then each parent folder's.
    pub fn saved_memory(&self) -> Vec<PathBuf> {
        if !self.cfg.use_claude_memory || self.cfg.claude_memory_root.is_empty() {
            return vec![];
        }
        let base = Path::new(&self.cfg.claude_memory_root);
        self.root.ancestors().map(|d| base.join(paths::project_key(d)).join("memory")).filter(|m| m.is_dir()).collect()
    }

    fn read_memory(&self, a: &Value) -> Result<Outcome, Bad> {
        let asked = need(a, "name")?;
        let mut name = asked.trim().rsplit(['/', '\\']).next().unwrap_or("").to_string();
        if !name.to_lowercase().ends_with(".md") {
            name.push_str(".md");
        }
        if name.contains(':') || name.starts_with("..") {
            return bad("That is not a memory name.");
        }
        let own = self.own_memory();
        let places = [own.parent().map(Path::to_path_buf)].into_iter().flatten().filter(|_| file_name(&own).eq_ignore_ascii_case(&name)).chain(self.saved_memory());
        for dir in places {
            if let Some(t) = Some(dir.join(&name)).filter(|f| f.is_file()).and_then(|f| read_lossy(&f)) {
                let cut = t.chars().count() > 24000;
                return Ok(Outcome::ok(format!("{}{}", head(&t, 24000), if cut { "\n... (cut; the file is long)" } else { "" }), name));
            }
        }
        bad(format!("No memory called {name}. Use a name from the memory index."))
    }
}

/// A quick look at a file that was just written. None if it is fine or there is no quick way to tell.
async fn syntax(p: &Path) -> Option<String> {
    let ext = p.extension()?.to_string_lossy().to_lowercase();
    let name = file_name(p).to_lowercase();
    let mut c = match ext.as_str() {
        // These allow comments, which plain JSON doesn't.
        "json" if name.starts_with("tsconfig") || name.starts_with("jsconfig") => return None,
        "json" => return serde_json::from_str::<serde::de::IgnoredAny>(read_lossy(p)?.trim()).err().map(|e| e.to_string()),
        "py" => {
            let mut c = tokio::process::Command::new("python");
            // -I: nothing in the project gets loaded. It is parsed, never run.
            c.args(["-I", "-c", "import ast,sys;ast.parse(open(sys.argv[1],encoding='utf-8-sig').read(),sys.argv[1])"]).arg(p);
            c
        }
        "js" | "mjs" | "cjs" => {
            let mut c = tokio::process::Command::new("node");
            c.arg("--check").arg(p);
            c
        }
        _ => return None,
    };
    c.current_dir(std::env::temp_dir()).creation_flags(0x0800_0000).stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(8), c.output()).await.ok()?.ok()?;
    let e = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    // Module and JSX files can look wrong to a plain check.
    let real = ["SyntaxError", "IndentationError", "TabError"].iter().any(|w| e.contains(w)) && !["import statement", "token 'export'", "token '<'", "import.meta"].iter().any(|w| e.contains(w));
    (!out.status.success() && real).then(|| {
        let l: Vec<&str> = e.lines().filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with("at ") && !l.starts_with("Node.js") && !l.starts_with("Traceback")).collect();
        head(&l[l.len().saturating_sub(5)..].join("\n"), 600).to_string()
    })
}

fn refused(what: &str, note: Option<String>) -> Outcome {
    let note = note.filter(|n| !n.trim().is_empty()).map(|n| format!(" Their note: {n}")).unwrap_or_default();
    Outcome { output: format!("{what}{note}"), error: true, changed: false, summary: "not allowed".into() }
}

async fn collect(pipe: Option<impl AsyncRead + Unpin>, into: Arc<Mutex<Vec<u8>>>) {
    let Some(mut p) = pipe else { return };
    let mut b = [0u8; 8192];
    while let Ok(n) = p.read(&mut b).await {
        if n == 0 {
            break;
        }
        let mut v = into.lock().unwrap();
        v.extend_from_slice(&b[..n]);
        // A runaway program can print forever. Keep the start and the most recent part.
        if v.len() > 2_000_000 {
            v.drain(100_000..1_100_000);
        }
    }
}

async fn kill_tree(pid: Option<u32>) {
    if let Some(pid) = pid {
        let _ = tokio::process::Command::new("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).creation_flags(0x0800_0000)
            .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().await;
    }
}

fn nearest(lines: &[usize], want: Option<usize>) -> Option<usize> {
    if lines.len() == 1 {
        return Some(0);
    }
    let want = want?;
    (0..lines.len()).min_by_key(|&i| lines[i].abs_diff(want))
}

/// Replace one match of `old`. Forgives indentation and line-end spaces, which small models often get wrong.
pub fn replace_once(rel: &str, body: &str, old: &str, new: &str, line: Option<usize>) -> Result<String, String> {
    let file: Vec<&str> = body.split('\n').collect();
    let many = |at: &[usize]| {
        let list: Vec<_> = at.iter().map(usize::to_string).collect();
        let mut s = format!("old_text matches {} places in {rel}, at lines {}. Call edit_file again with the same old_text and line set to the one you mean (or include more surrounding lines).\n", at.len(), list.join(", "));
        for &n in at.iter().take(6) {
            s.push_str(&format!("\nAround line {n}:\n"));
            for i in n.saturating_sub(2).max(1)..=(n + 1).min(file.len()) {
                s.push_str(&format!("{i}: {}\n", file[i - 1]));
            }
        }
        s
    };
    if old.trim().is_empty() {
        return Err("old_text is empty. Copy the lines you want to replace.".into());
    }
    let exact: Vec<usize> = body.match_indices(old).map(|(i, _)| i).collect();
    if !exact.is_empty() {
        let at: Vec<usize> = exact.iter().map(|&i| body[..i].matches('\n').count() + 1).collect();
        let i = exact[nearest(&at, line).ok_or_else(|| many(&at))?];
        return Ok(format!("{}{new}{}", &body[..i], &body[i + old.len()..]));
    }
    let want: Vec<&str> = old.trim_matches('\n').split('\n').collect();
    let hits: Vec<usize> = (0..(file.len() + 1).saturating_sub(want.len())).filter(|&i| want.iter().zip(&file[i..]).all(|(a, b)| a.trim() == b.trim())).collect();
    if hits.is_empty() {
        return Err(format!("old_text was not found in {rel}. Read the file again and copy the exact lines, without the line numbers."));
    }
    let at: Vec<usize> = hits.iter().map(|i| i + 1).collect();
    let start = hits[nearest(&at, line).ok_or_else(|| many(&at))?];
    // Give the new text the file's indentation if the model dropped it.
    let lead = |s: &str| s[..s.len() - s.trim_start().len()].to_string();
    let (have, gave) = (lead(file[start]), lead(want[0]));
    let add = have.strip_suffix(gave.as_str()).unwrap_or("").to_string();
    let mut out: Vec<String> = file[..start].iter().map(|s| s.to_string()).collect();
    if !new.is_empty() {
        out.extend(new.trim_matches('\n').split('\n').map(|l| if l.trim().is_empty() { l.to_string() } else { format!("{add}{l}") }));
    }
    out.extend(file[start + want.len()..].iter().map(|s| s.to_string()));
    Ok(out.join("\n"))
}
