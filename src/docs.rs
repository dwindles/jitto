//! Programming documentation kept on this PC, from devdocs.io. The model looks things up here instead of guessing.
//! Nothing about the project is sent anywhere: whole manuals are downloaded once, then searched locally.
use crate::{fetch, head, paths};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

fn root() -> PathBuf { paths::local().join("docs") }
fn slug_ok(s: &str) -> bool { !s.is_empty() && !s.contains("..") && s.chars().all(|c| c.is_ascii_alphanumeric() || "~._-".contains(c)) }

async fn fetch_json(url: String) -> Result<Value, String> {
    let r = fetch::web().get(url).timeout(Duration::from_secs(300)).send().await.map_err(|_| "Couldn't reach devdocs.io. Check your internet connection.".to_string())?;
    if !r.status().is_success() {
        return Err(format!("devdocs.io answered {}.", r.status()));
    }
    serde_json::from_slice(&r.bytes().await.map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

/// Everything on offer: name, version, size.
pub async fn offers() -> Result<Value, String> {
    let v = fetch_json("https://devdocs.io/docs.json".into()).await?;
    Ok(v.as_array().into_iter().flatten().map(|d| json!({"slug": d["slug"], "name": d["name"], "version": d["version"], "release": d["release"], "bytes": d["db_size"], "credit": text(d["attribution"].as_str().unwrap_or(""))})).collect())
}

pub fn installed() -> Vec<Value> {
    let mut out: Vec<Value> = std::fs::read_dir(root()).into_iter().flatten().flatten()
        .filter_map(|e| serde_json::from_slice(&std::fs::read(e.path().join("about.json")).ok()?).ok()).collect();
    out.sort_by_key(|v| v["name"].as_str().unwrap_or("").to_lowercase());
    out
}
fn label(v: &Value) -> String { format!("{} {}", v["name"].as_str().unwrap_or(""), v["version"].as_str().unwrap_or("")).trim().into() }
pub fn names() -> Vec<String> { installed().iter().map(label).collect() }

pub async fn install(about: &Value) -> Result<(), String> {
    let slug = about["slug"].as_str().filter(|s| slug_ok(s)).ok_or("That manual has a name Jitto can't use.")?;
    let base = format!("https://documents.devdocs.io/{slug}");
    let (index, pages) = (fetch_json(format!("{base}/index.json")).await?, fetch_json(format!("{base}/db.json")).await?);
    store(about, slug, &index, &pages).map_err(|e| format!("Couldn't save it: {e}"))
}

/// One file with every page end to end, and an index that says where each one starts.
pub fn store(about: &Value, slug: &str, index: &Value, pages: &Value) -> std::io::Result<()> {
    let d = root().join(slug);
    std::fs::create_dir_all(&d)?;
    let (mut all, mut at) = (Vec::new(), Map::new());
    for (k, v) in pages.as_object().into_iter().flatten() {
        let t = v.as_str().unwrap_or("");
        at.insert(k.clone(), json!([all.len(), t.len()]));
        all.extend_from_slice(t.as_bytes());
    }
    let entries: Vec<Value> = index["entries"].as_array().into_iter().flatten().map(|e| json!([e["name"], e["path"]])).collect();
    std::fs::write(d.join("pages.bin"), all)?;
    std::fs::write(d.join("index.json"), json!({"entries": entries, "at": at}).to_string())?;
    std::fs::write(d.join("about.json"), about.to_string())
}

pub fn remove(slug: &str) {
    if slug_ok(slug) {
        let _ = std::fs::remove_dir_all(root().join(slug));
    }
}

/// The best page for a query, cut to the part it points at, plus the names of near misses.
pub fn search(query: &str, only: Option<&str>) -> String {
    let words: Vec<String> = query.to_lowercase().split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| w.len() > 1).map(String::from).collect();
    let whole = query.trim().trim_end_matches("()").to_lowercase();
    let mut hits: Vec<(i64, String, String, String)> = vec![]; // score, manual, entry, path
    let mut indexes = std::collections::HashMap::new();
    for d in installed() {
        let (name, slug) = (label(&d), d["slug"].as_str().unwrap_or("").to_string());
        if only.is_some_and(|o| !name.to_lowercase().contains(&o.to_lowercase()) && !slug.contains(&o.to_lowercase())) {
            continue;
        }
        let Some(ix) = std::fs::read(root().join(&slug).join("index.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { continue };
        for e in ix["entries"].as_array().into_iter().flatten() {
            let n = e[0].as_str().unwrap_or("");
            let low = n.to_lowercase();
            let bare = low.split('(').next().unwrap_or("").trim();
            let mut s = if bare == whole { 1000 } else if bare.ends_with(&format!(".{whole}")) || bare.ends_with(&format!("::{whole}")) { 700 } else { 0 };
            let found = words.iter().filter(|w| low.contains(w.as_str())).count() as i64;
            s += found * 100 + if found == words.len() as i64 && found > 0 { 200 } else { 0 };
            s += words.iter().filter(|w| name.to_lowercase().contains(w.as_str())).count() as i64 * 40;
            if s >= 100 {
                hits.push((s - low.len() as i64, slug.clone(), n.into(), e[1].as_str().unwrap_or("").into()));
            }
        }
        indexes.insert(slug, ix);
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0));
    let Some((_, slug, entry, path)) = hits.first().cloned() else {
        return format!("Nothing found for \"{query}\". Manuals here: {}. Try one exact name, like a function or class.", names().join(", "));
    };
    let (page, anchor) = path.split_once('#').unwrap_or((&path, ""));
    let html = read_page(&slug, &indexes[&slug]["at"][page]).unwrap_or_default();
    let from = (!anchor.is_empty()).then(|| html.find(&format!("id=\"{anchor}\""))).flatten().and_then(|i| html[..i].rfind('<')).unwrap_or(0);
    let mut end = (from + 14_000).min(html.len());
    while !html.is_char_boundary(end) {
        end -= 1;
    }
    let body = text(&html[from..end]);
    let more: Vec<_> = hits.iter().skip(1).take(8).map(|h| format!("{} ({})", h.2, h.1)).collect();
    format!("{entry} (from {slug})\n\n{}{}", head(&body, 4500), if more.is_empty() { String::new() } else { format!("\n\nOther matches: {}", more.join(", ")) })
}

fn read_page(slug: &str, at: &Value) -> Option<String> {
    let mut f = std::fs::File::open(root().join(slug).join("pages.bin")).ok()?;
    f.seek(SeekFrom::Start(at[0].as_u64()?)).ok()?;
    let mut b = vec![0; at[1].as_u64()? as usize];
    f.read_exact(&mut b).ok()?;
    Some(String::from_utf8_lossy(&b).into_owned())
}

/// HTML to plain text that still reads like a manual.
pub fn text(html: &str) -> String {
    static R: OnceLock<[Regex; 4]> = OnceLock::new();
    let [block, item, tag, gap] = R.get_or_init(|| [r"(?i)</?(p|div|h\d|pre|tr|table|dt|dd|ul|ol|section|br)\b[^>]*>", r"(?i)<li\b[^>]*>", r"(?s)<[^>]*>", r"\s*\n\s*\n\s*"].map(|p| Regex::new(p).expect("pattern")));
    let s = block.replace_all(html, "\n");
    let s = item.replace_all(&s, "\n- ");
    let s = tag.replace_all(&s, "");
    let mut s = s.into_owned();
    for (a, b) in [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"), ("&nbsp;", " "), ("&copy;", "(c)"), ("&ndash;", "-"), ("&mdash;", "-"), ("&amp;", "&")] {
        s = s.replace(a, b);
    }
    gap.replace_all(s.trim(), "\n\n").into_owned()
}
