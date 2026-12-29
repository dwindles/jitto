//! Where Jitto keeps its own files. JITTO_DATA moves all of it (used by tests).
use sha1::{Digest, Sha1};
use std::path::{Path, PathBuf};

fn ensure(p: PathBuf) -> PathBuf {
    let _ = std::fs::create_dir_all(&p);
    p
}
fn env_dir(name: &str) -> PathBuf {
    std::env::var_os(name).map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}
/// Settings, chats and memory.
pub fn data() -> PathBuf {
    ensure(std::env::var_os("JITTO_DATA").map(PathBuf::from).unwrap_or_else(|| env_dir("APPDATA").join("jitto")))
}
/// Browser profile and error log.
pub fn local() -> PathBuf {
    ensure(std::env::var_os("JITTO_DATA").map(|p| PathBuf::from(p).join("local")).unwrap_or_else(|| env_dir("LOCALAPPDATA").join("jitto")))
}
pub fn config_file() -> PathBuf { data().join("settings.json") }
pub fn pictures() -> PathBuf { ensure(data().join("pictures")) }
pub fn chats() -> PathBuf { ensure(data().join("chats")) }
pub fn memory() -> PathBuf { ensure(data().join("memory")) }

/// Saved-memory folder name for a project path: every symbol becomes a dash.
pub fn project_key(p: &Path) -> String {
    p.to_string_lossy().trim_end_matches(['\\', '/']).chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect()
}
/// Short stable id for a project path, used to name its own memory file.
pub fn project_id(p: &Path) -> String {
    let full = p.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase();
    let hash = Sha1::digest(full.as_bytes());
    let name: String = full.rsplit(['\\', '/']).next().unwrap_or("").chars().filter(|c| c.is_alphanumeric()).take(24).collect();
    format!("{name}-{:02x}{:02x}{:02x}{:02x}", hash[0], hash[1], hash[2], hash[3])
}

pub fn short_hash(b: &[u8]) -> String { Sha1::digest(b)[..8].iter().map(|x| format!("{x:02x}")).collect() }

/// Write beside the target, then swap it in, so a crash can't leave half a file.
pub fn write_safely(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// Errors only, to a local file. No events, no usage tracking.
pub fn log_error(place: &str, e: impl std::fmt::Display) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(local().join("errors.log")) {
        let _ = writeln!(f, "[{}] {place}: {e}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
    }
}

/// First start only: bring settings, chats and models over from when the app was called hoq code.
pub fn bring_over() {
    if std::env::var_os("JITTO_DATA").is_some() {
        return;
    }
    let (old, new) = (env_dir("APPDATA").join("hoq-code-2"), env_dir("APPDATA").join("jitto"));
    if new.exists() || !old.is_dir() {
        return;
    }
    fn copy(from: &Path, to: &Path) {
        let _ = std::fs::create_dir_all(to);
        for e in std::fs::read_dir(from).into_iter().flatten().flatten() {
            let (a, b) = (e.path(), to.join(e.file_name()));
            if a.is_dir() {
                copy(&a, &b);
            } else if let Err(err) = std::fs::copy(&a, &b) {
                log_error("bring over", err);
            }
        }
    }
    copy(&old, &new);
    // Models are big, so they move instead.
    let models = env_dir("LOCALAPPDATA").join("hoq-code-2").join("models");
    if models.is_dir() {
        if let Err(err) = std::fs::rename(models, local().join("models")) {
            log_error("bring over models", err);
        }
    }
}
