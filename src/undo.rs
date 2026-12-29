//! What each request changed, so it can be put back. One request per chat: the latest.
use crate::{diff, paths};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Change {
    /// None if the file is new.
    pub before: Option<String>,
    pub after: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Journal { pub files: BTreeMap<String, Change> }

fn file(chat: &str) -> Option<PathBuf> {
    let ok = !chat.is_empty() && chat.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    let d = paths::data().join("undo");
    let _ = std::fs::create_dir_all(&d);
    ok.then(|| d.join(format!("{chat}.json")))
}

impl Journal {
    pub fn note(&mut self, rel: &str, before: Option<String>, after: String) {
        match self.files.get_mut(rel) {
            Some(c) => c.after = after,
            None => {
                self.files.insert(rel.into(), Change { before, after });
            }
        }
    }
    /// Files that really ended up different: (path, lines added, lines removed).
    pub fn summary(&self) -> Vec<(String, usize, usize)> {
        self.files.iter().filter(|(_, c)| c.before.as_ref() != Some(&c.after)).map(|(p, c)| {
            let (a, d) = diff::count(&diff::lines(c.before.as_deref().unwrap_or(""), &c.after));
            (p.clone(), a, d)
        }).collect()
    }
    /// The whole change as one plain diff, for reviewing.
    pub fn diff(&self) -> String {
        self.files.iter().filter(|(_, c)| c.before.as_ref() != Some(&c.after)).map(|(p, c)| {
            let mut s = format!("=== {p}{}\n", if c.before.is_none() { " (new file)" } else { "" });
            for l in diff::lines(c.before.as_deref().unwrap_or(""), &c.after) {
                s.push_str(&format!("{}{}\n", l.kind, l.text));
            }
            s
        }).collect::<Vec<_>>().join("\n")
    }
    pub fn save(&self, chat: &str) {
        let Some(f) = file(chat) else { return };
        let r = serde_json::to_vec(self).map_err(std::io::Error::other).and_then(|b| paths::write_safely(&f, &b));
        if let Err(e) = r {
            paths::log_error("undo save", e);
        }
    }
    pub fn load(chat: &str) -> Option<Journal> { serde_json::from_slice(&std::fs::read(file(chat)?).ok()?).ok() }
}

pub fn forget(chat: &str) {
    if let Some(f) = file(chat) {
        let _ = std::fs::remove_file(f);
    }
}

/// Put everything back. A file that was edited since is left alone and named. Returns (put back, left alone).
pub fn put_back(chat: &str, root: &Path) -> (Vec<String>, Vec<String>) {
    let (mut done, mut left) = (vec![], vec![]);
    for (rel, c) in Journal::load(chat).unwrap_or_default().files {
        let p = root.join(&rel);
        let same = std::fs::read(&p).is_ok_and(|b| b == c.after.as_bytes());
        let ok = same && match &c.before {
            Some(b) => paths::write_safely(&p, b.as_bytes()).is_ok(),
            None => std::fs::remove_file(&p).is_ok(),
        };
        if ok { done.push(rel) } else { left.push(rel) }
    }
    forget(chat);
    (done, left)
}
