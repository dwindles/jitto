//! The engine behind Jitto. The window (main.rs) only draws what this reports.
pub mod agent;
pub mod chats;
pub mod config;
pub mod context;
pub mod diff;
pub mod docs;
pub mod engine;
pub mod fetch;
pub mod llm;
pub mod paths;
pub mod risk;
pub mod tools;
pub mod undo;
pub mod ui;

/// Cut text to at most `max` characters without splitting one.
pub fn head(s: &str, max: usize) -> &str {
    match s.char_indices().nth(max) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// The last `max` characters.
pub fn tail(s: &str, max: usize) -> &str {
    let n = s.chars().count();
    if n <= max {
        return s;
    }
    let i = s.char_indices().nth(n - max).map_or(0, |(i, _)| i);
    &s[i..]
}

/// Keep the start and the end of long output; errors are usually at the end.
pub fn clip(s: &str, first: usize, last: usize) -> String {
    let n = s.chars().count();
    if n <= first + last {
        return s.trim_end().to_string();
    }
    format!("{}\n... [{} characters cut] ...\n{}", head(s, first), n - first - last, tail(s, last).trim_end())
}

pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    format!("{:x}{:x}", t & 0xff_ffff_ffff, N.fetch_add(1, Ordering::Relaxed))
}
