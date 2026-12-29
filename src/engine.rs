//! Jitto's own engine: llama.cpp's server, started when a message is sent and stopped with the app.
//! It listens on this PC only, on a random port, behind a random key, so web pages can't use it.
use crate::config::Config;
use crate::paths;
use serde_json::{json, Value};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

struct Running { child: Child, key: String, url: String, token: String }
static RUN: Mutex<Option<Running>> = Mutex::new(None);

fn beside_exe(name: &str) -> Option<PathBuf> { Some(std::env::current_exe().ok()?.parent()?.join(name)) }

pub fn exe() -> Option<PathBuf> {
    std::env::var_os("JITTO_ENGINE").map(PathBuf::from).into_iter().chain(beside_exe("engine\\llama-server.exe")).find(|p| p.is_file())
}

pub fn folder(c: &Config) -> PathBuf {
    if !c.models_folder.is_empty() {
        return PathBuf::from(&c.models_folder);
    }
    let d = paths::local().join("models");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub struct Model { pub name: String, pub file: PathBuf, pub bytes: u64 }

/// Every usable model in the models folder. Big ones come in numbered parts; only whole sets count.
pub fn models(c: &Config) -> Vec<Model> {
    fn walk(d: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() && depth > 0 {
                walk(&p, depth - 1, out);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("gguf")) {
                out.push(p);
            }
        }
    }
    let mut files = vec![];
    walk(&folder(c), 3, &mut files);
    let part = regex::Regex::new(r"^(.*)-(\d{5})-of-(\d{5})$").expect("pattern");
    let size = |p: &Path| p.metadata().map_or(0, |m| m.len());
    let mut out: Vec<Model> = files.iter().filter_map(|f| {
        let stem = f.file_stem()?.to_string_lossy().into_owned();
        if stem.to_lowercase().contains("mmproj") {
            return None; // reads pictures, isn't a model by itself
        }
        let Some(m) = part.captures(&stem) else { return Some(Model { bytes: size(f), name: stem, file: f.clone() }) };
        if &m[2] != "00001" {
            return None;
        }
        let all: Vec<PathBuf> = (1..=m[3].parse::<u32>().ok()?).map(|i| f.with_file_name(format!("{}-{i:05}-of-{}.gguf", &m[1], &m[3]))).collect();
        all.iter().all(|p| p.is_file()).then(|| Model { name: m[1].into(), file: f.clone(), bytes: all.iter().map(|p| size(p)).sum() })
    }).collect();
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

pub fn address() -> Option<(String, String)> { RUN.lock().unwrap().as_ref().map(|r| (r.url.clone(), r.token.clone())) }

/// RandomState is seeded by the system's random numbers, which is all this needs.
fn secret() -> String {
    use std::hash::{BuildHasher, RandomState};
    (0..3u8).map(|i| format!("{:016x}", RandomState::new().hash_one(i))).collect()
}

fn log_file() -> PathBuf { paths::local().join("engine.log") }

/// Make sure the chosen model is loaded. `say` gets a line to show while it loads.
pub async fn start(c: &Config, stop: &CancellationToken, say: impl Fn(&str)) -> Result<(), String> {
    let key = format!("{}|{}|{}", c.model, c.context_tokens, c.device);
    {
        let mut run = RUN.lock().unwrap();
        if let Some(r) = run.as_mut() {
            if r.key == key && matches!(r.child.try_wait(), Ok(None)) {
                return Ok(());
            }
        }
    }
    self::stop();
    let exe = exe().ok_or("The engine is missing. Unpack Jitto again, keeping its engine folder beside the app.")?;
    let model = models(c).into_iter().find(|m| m.name == c.model).ok_or_else(|| format!("{} isn't in the models folder. Pick another model at the top.", c.model))?;
    let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_err(|e| e.to_string())?.port();
    let token = secret();
    let log = std::fs::File::create(log_file()).map_err(|e| format!("Couldn't write the engine's log: {e}"))?;
    let mut cmd = Command::new(&exe);
    cmd.arg("-m").arg(&model.file).args(["-c", &c.context_tokens.to_string(), "--host", "127.0.0.1", "--port", &port.to_string()])
        .args(["--parallel", "1", "--no-ui", "--no-slots", "--jinja", "--cache-ram", "1024"])
        // Measured on a 32 GB PC with an 8 GB AMD card: mapping the file, or using memory shared with the card,
        // left no memory free and it crawled or failed to load.
        .args(["--load-mode", "none", "--no-host"])
        // Reading big files is quicker in bigger bites, with every thread helping.
        .args(["-ub", "1024", "-tb", &std::thread::available_parallelism().map_or(4, |n| n.get()).to_string()])
        // Out of reach of other programs' process lists.
        .env("LLAMA_API_KEY", &token).current_dir(exe.parent().unwrap_or(Path::new(".")));
    if c.device == "cpu" {
        cmd.args(["-dev", "none", "-ngl", "0"]);
    } else {
        // It works out by itself which parts fit on the card and keeps the rest in normal memory.
        cmd.args(["--fit", "on", "--fit-target", "900"]);
    }
    cmd.args(["--reasoning-budget-message", "\nThat is enough thinking. I'll go with the best answer I have.\n"]);
    if guesses_ahead(&model.file) {
        cmd.args(["--spec-type", "draft-mtp", "--spec-draft-n-max", "3"]);
    }
    if let Ok(extra) = std::env::var("JITTO_ENGINE_ARGS") {
        cmd.args(extra.split_whitespace());
    }
    let err = log.try_clone().map_err(|e| e.to_string())?;
    let child = cmd.stdin(Stdio::null()).stdout(log).stderr(err).creation_flags(0x0800_0000).spawn().map_err(|e| format!("The engine didn't start: {e}"))?;
    die_with_us(&child);
    let url = format!("http://127.0.0.1:{port}");
    *RUN.lock().unwrap() = Some(Running { child, key, url: url.clone(), token });

    let t0 = Instant::now();
    loop {
        let secs = t0.elapsed().as_secs();
        say(&if secs < 3 { "Loading the model".to_string() } else { format!("Loading the model, {secs} s so far") });
        tokio::select! {
            _ = stop.cancelled() => { self::stop(); return Err(String::new()); }
            _ = tokio::time::sleep(Duration::from_millis(400)) => {}
        }
        let gone = RUN.lock().unwrap().as_mut().is_none_or(|r| !matches!(r.child.try_wait(), Ok(None)));
        if gone {
            self::stop();
            return Err(why());
        }
        if crate::llm::http().get(format!("{url}/health")).timeout(Duration::from_secs(2)).send().await.is_ok_and(|r| r.status().is_success()) {
            return Ok(());
        }
        // The biggest ones are hundreds of GB, so they get longer: enough for a slow drive.
        let limit = (model.bytes / 100_000_000).max(900);
        if secs > limit {
            self::stop();
            return Err(format!("The model took more than {} minutes to load, so it was stopped. Try a smaller one.", limit / 60));
        }
    }
}

/// Some models come with a small part that guesses the next few words. Using it about doubled Qwen4's writing speed.
/// The list of parts sits near the start of the file, after the vocabulary.
fn guesses_ahead(file: &Path) -> bool {
    use std::io::Read;
    let mut head = vec![];
    let part = b".nextn.eh_proj.weight";
    std::fs::File::open(file).and_then(|f| f.take(48 << 20).read_to_end(&mut head)).is_ok() && head.windows(part.len()).any(|w| w == part)
}

/// Turn the end of the engine's log into something a person can act on.
fn why() -> String {
    let log = std::fs::read(log_file()).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    paths::log_error("engine", crate::tail(&log, 3000));
    let low = log.to_lowercase();
    if low.contains("unknown model architecture") {
        "This engine is too old for that model. Pick another one.".into()
    } else if ["out of memory", "failed to allocate", "bad alloc", "erroroutofdevicememory", "unable to allocate"].iter().any(|w| low.contains(w)) {
        "Not enough free memory for this model. Close some big programs, or pick a smaller model.".into()
    } else {
        let line = log.lines().rev().find(|l| l.to_lowercase().contains("error")).unwrap_or("no reason given");
        format!("The model wouldn't load: {}", crate::head(line.trim(), 220))
    }
}

pub fn stop() {
    if let Some(mut r) = RUN.lock().unwrap().take() {
        let _ = r.child.kill();
        let _ = r.child.wait();
    }
}

/// If Jitto crashes, Windows closes the engine too, so it can't sit there holding all the memory.
fn die_with_us(child: &Child) {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::*;
    static JOB: std::sync::OnceLock<isize> = std::sync::OnceLock::new();
    let job = *JOB.get_or_init(|| unsafe {
        let Ok(h) = CreateJobObjectW(None, None) else { return 0 };
        let mut i = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        i.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let _ = SetInformationJobObject(h, JobObjectExtendedLimitInformation, &i as *const _ as *const _, std::mem::size_of_val(&i) as u32);
        h.0 as isize
    });
    if job != 0 {
        unsafe {
            let _ = AssignProcessToJobObject(HANDLE(job as _), HANDLE(child.as_raw_handle() as _));
        }
    }
}

// ---------------------------------------------------------------- this PC

pub fn ram_gb() -> f64 {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    let _ = unsafe { GlobalMemoryStatusEx(&mut m) };
    m.ullTotalPhys as f64 / 1073741824.0
}
pub fn disk_free(p: &Path) -> u64 {
    use windows::core::HSTRING;
    let mut free = 0u64;
    // The models folder may not be made yet.
    let p = p.ancestors().find(|a| a.is_dir()).unwrap_or(p);
    let _ = unsafe { windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(&HSTRING::from(p.as_os_str()), Some(&mut free), None, None) };
    free
}
/// (name, its own memory in GB) of the biggest graphics card. Built-in graphics borrow normal memory, so they count as almost none.
pub fn card() -> Option<(String, f64)> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    let all: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    (0..).map_while(|i| unsafe { all.EnumAdapters1(i) }.ok()).filter_map(|a| unsafe { a.GetDesc1() }.ok())
        .map(|d| (String::from_utf16_lossy(&d.Description).trim_end_matches('\0').trim().to_string(), d.DedicatedVideoMemory as f64 / 1073741824.0))
        .filter(|c| c.1 >= 1.5).max_by(|a, b| a.1.total_cmp(&b.1))
}
pub fn about_pc(c: &Config) -> Value {
    let card = card().filter(|_| c.device != "cpu");
    json!({"ram": ram_gb().round(), "card": card.as_ref().map(|k| &k.0), "vram": card.as_ref().map_or(0.0, |k| k.1.round()), "free": disk_free(&folder(c)), "folder": folder(c).to_string_lossy()})
}
