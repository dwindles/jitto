//! Talks to the model server: Ollama's own API, or anything OpenAI-style.
use crate::chats::{Message, ToolCall};
use crate::config::Config;
use crate::ui::Stopped;
use futures_util::StreamExt;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::os::windows::process::CommandExt;
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(Debug)]
pub enum Fail {
    Stopped,
    /// Worth another try: the connection dropped or the server fell over.
    Dropped(String),
    /// The server understood and said no.
    Refused(String),
}
impl From<Stopped> for Fail {
    fn from(_: Stopped) -> Self { Fail::Stopped }
}

#[derive(Debug, Default, Clone)]
pub struct Reply {
    pub content: String,
    pub thought: String,
    pub calls: Vec<ToolCall>,
    pub prompt_tokens: u64,
    pub reply_tokens: u64,
    pub per_second: f64,
    /// The reply hit the length limit and was cut.
    pub cut: bool,
}

pub enum Piece<'a> {
    Text(&'a str),
    Thought(&'a str),
    /// How much of the request it has read so far, 0 to 1.
    Reading(f64),
}

pub fn http() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| reqwest::Client::builder().no_proxy().connect_timeout(Duration::from_secs(5)).build().expect("http client"))
}

pub async fn models(c: &Config) -> Result<Vec<String>, String> {
    if c.backend == "own" {
        return Ok(crate::engine::models(c).into_iter().map(|m| m.name).collect());
    }
    let (url, list, key) = if c.backend == "openai" { (format!("{}/models", c.open_ai_url), "data", "id") } else { (format!("{}/api/tags", c.ollama_url), "models", "name") };
    let r = http().get(url).timeout(Duration::from_secs(10)).send().await.map_err(plain)?;
    if !r.status().is_success() {
        return Err(format!("it answered {}", r.status()));
    }
    let v: Value = serde_json::from_slice(&r.bytes().await.map_err(plain)?).map_err(|e| e.to_string())?;
    let mut out: Vec<String> = v[list].as_array().into_iter().flatten().filter_map(|m| m[key].as_str().map(String::from)).collect();
    out.sort();
    Ok(out)
}

fn plain(e: reqwest::Error) -> String {
    if e.is_connect() {
        "nothing is answering at that address".into()
    } else if e.is_timeout() {
        "it took too long to answer".into()
    } else {
        let mut s = e.to_string();
        let mut src = std::error::Error::source(&e);
        while let Some(x) = src {
            s = format!("{s}: {x}");
            src = x.source();
        }
        s
    }
}

pub async fn chat(c: &Config, messages: &[Message], tools: Option<&Value>, stop: &CancellationToken, mut on: impl FnMut(Piece)) -> Result<Reply, Fail> {
    let own = c.backend == "own";
    let openai = own || c.backend == "openai";
    let asked = messages.iter().rposition(|m| m.role == "user" && m.kind.is_none()).unwrap_or(0);
    let msgs: Vec<Value> = messages.iter().enumerate().map(|(i, m)| {
        let mut o = json!({"role": m.role, "content": m.content});
        if let Some(t) = m.thought.as_ref().filter(|_| own && i > asked) {
            o["reasoning_content"] = t.clone().into();
        }
        if let Some(calls) = m.tool_calls.as_ref().filter(|c| !c.is_empty()) {
            o["tool_calls"] = calls.iter().map(|k| {
                if openai {
                    json!({"id": k.id, "type": "function", "function": {"name": k.name, "arguments": k.arguments}})
                } else {
                    let args = serde_json::from_str::<Value>(&k.arguments).ok().filter(Value::is_object).unwrap_or_else(|| json!({}));
                    json!({"function": {"name": k.name, "arguments": args}})
                }
            }).collect();
        }
        if m.role == "tool" {
            if openai {
                o["tool_call_id"] = m.tool_call_id.clone().unwrap_or_default().into();
            } else if let Some(n) = &m.tool_name {
                o["tool_name"] = n.clone().into();
            }
        }
        o
    }).collect();

    let mut body = json!({"model": c.model, "messages": msgs, "stream": true});
    let mut key = String::new();
    let url = if own {
        let think = c.effort != "off";
        body["temperature"] = if think { 0.6 } else { 0.3 }.into();
        body["top_p"] = 0.95.into();
        body["top_k"] = 20.into();
        body["min_p"] = 0.0.into();
        body["return_progress"] = true.into();
        body["chat_template_kwargs"] = json!({"enable_thinking": think, "reasoning_effort": c.effort});
        // Left alone, it can go round in circles for ten minutes over something it already got right.
        if think {
            body["thinking_budget_tokens"] = if c.effort == "high" { 6000 } else { 1500 }.into();
        }
        let Some((url, token)) = crate::engine::address() else { return Err(Fail::Dropped("the engine isn't running".into())) };
        key = token;
        format!("{url}/v1/chat/completions")
    } else if openai {
        body["temperature"] = c.temperature.into();
        format!("{}/chat/completions", c.open_ai_url)
    } else {
        body["keep_alive"] = "30m".into();
        body["options"] = json!({"num_ctx": c.context_tokens, "temperature": c.temperature});
        if c.device == "cpu" {
            body["options"]["num_gpu"] = 0.into();
        }
        if c.effort == "off" {
            body["think"] = false.into();
        }
        format!("{}/api/chat", c.ollama_url)
    };
    if let Some(t) = tools {
        body["tools"] = t.clone();
    }

    let mut send = http().post(url).header("content-type", "application/json").body(body.to_string());
    if !key.is_empty() {
        send = send.bearer_auth(key);
    }
    let send = send.send();
    // Dropping the request closes the connection, which is what makes the server stop working on it.
    let res = tokio::select! {
        _ = stop.cancelled() => return Err(Fail::Stopped),
        r = send => r.map_err(|e| Fail::Dropped(plain(e)))?,
    };
    let status = res.status();
    if !status.is_success() {
        let text = res.text().await.unwrap_or_default();
        let said = serde_json::from_str::<Value>(&text).ok()
            .and_then(|v| v["error"].as_str().or(v["error"]["message"].as_str()).map(String::from)).unwrap_or(text);
        let said = format!("The model server said {}: {}", status.as_u16(), crate::head(&said, 400));
        return Err(if status.is_server_error() { Fail::Dropped(said) } else { Fail::Refused(said) });
    }

    let mut reply = Reply::default();
    let mut partial: BTreeMap<u64, ToolCall> = BTreeMap::new();
    let mut buf: Vec<u8> = vec![];
    let mut finished = false;
    let mut body = res.bytes_stream();
    'read: loop {
        let chunk = tokio::select! {
            _ = stop.cancelled() => return Err(Fail::Stopped),
            c = body.next() => c,
        };
        match chunk {
            Some(Ok(b)) => buf.extend_from_slice(&b),
            Some(Err(e)) => return Err(Fail::Dropped(plain(e))),
            None if buf.is_empty() => break,
            None => buf.push(b'\n'),
        }
        while let Some(i) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=i).collect();
            let line = String::from_utf8_lossy(&line);
            let mut line = line.trim();
            if openai {
                let Some(d) = line.strip_prefix("data:") else { continue };
                line = d.trim();
                if line == "[DONE]" {
                    finished = true;
                    break 'read;
                }
            }
            let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
            if !v["error"].is_null() {
                let e = v["error"].as_str().map(String::from).unwrap_or_else(|| v["error"].to_string());
                return Err(Fail::Dropped(e));
            }
            let m = if openai { &v["choices"][0]["delta"] } else { &v["message"] };
            if let Some(t) = m["thinking"].as_str().or(m["reasoning_content"].as_str()).filter(|t| !t.is_empty()) {
                reply.thought.push_str(t);
                on(Piece::Thought(t));
            }
            if let Some(t) = m["content"].as_str().filter(|t| !t.is_empty()) {
                reply.content.push_str(t);
                on(Piece::Text(t));
            }
            for k in m["tool_calls"].as_array().into_iter().flatten() {
                let f = &k["function"];
                let args = match &f["arguments"] {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                };
                if openai {
                    let p = partial.entry(k["index"].as_u64().unwrap_or(0)).or_default();
                    if let Some(id) = k["id"].as_str().filter(|s| !s.is_empty()) {
                        p.id = id.into();
                    }
                    p.name.push_str(f["name"].as_str().unwrap_or(""));
                    p.arguments.push_str(&args);
                } else {
                    reply.calls.push(ToolCall { id: String::new(), name: f["name"].as_str().unwrap_or("").into(), arguments: args });
                }
            }
            let p = &v["prompt_progress"];
            if let (Some(n), Some(t)) = (p["processed"].as_f64(), p["total"].as_f64()) {
                on(Piece::Reading(n / t.max(1.0)));
            }
            let t = &v["timings"];
            if t.is_object() {
                let n = |k: &str| t[k].as_u64().unwrap_or(0);
                reply.prompt_tokens = n("prompt_n") + n("cache_n");
                reply.reply_tokens = n("predicted_n");
                reply.per_second = t["predicted_per_second"].as_f64().unwrap_or(0.0);
            }
            if openai {
                if let Some(r) = v["choices"][0]["finish_reason"].as_str() {
                    finished = true;
                    reply.cut = r == "length";
                }
            } else if v["done"] == true {
                finished = true;
                reply.prompt_tokens = v["prompt_eval_count"].as_u64().unwrap_or(0);
                reply.reply_tokens = v["eval_count"].as_u64().unwrap_or(0);
                let ns = v["eval_duration"].as_f64().unwrap_or(0.0);
                if ns > 0.0 {
                    reply.per_second = reply.reply_tokens as f64 / (ns / 1e9);
                }
                reply.cut = v["done_reason"] == "length";
                break 'read;
            }
        }
    }
    // Half a reply must not be acted on as if it were the whole one.
    if !finished {
        return Err(Fail::Dropped("the reply stopped halfway".into()));
    }
    reply.calls.extend(partial.into_values());
    reply.calls.retain(|k| !k.name.is_empty());
    for k in &mut reply.calls {
        if k.id.is_empty() {
            k.id = format!("t{}", crate::new_id());
        }
        if k.arguments.trim().is_empty() {
            k.arguments = "{}".into();
        }
    }
    Ok(reply)
}

fn re(cell: &'static OnceLock<Regex>, p: &str) -> &'static Regex { cell.get_or_init(|| Regex::new(p).expect("pattern")) }

pub fn strip_thinking(s: &str) -> String {
    static A: OnceLock<Regex> = OnceLock::new();
    let s = re(&A, r"(?s)<think>.*?(</think>|$)").replace_all(s, "");
    // Some templates open the tag themselves, so only the closing one shows up.
    s.rsplit("</think>").next().unwrap_or("").trim().to_string()
}

/// The first balanced {...}, ignoring braces inside strings. Small models often add a stray brace after it.
pub fn first_object(s: &str) -> Option<&str> {
    let start = s.find('{')?;
    let (mut depth, mut text, mut esc) = (0, false, false);
    for (i, b) in s.bytes().enumerate().skip(start) {
        if text {
            match b {
                _ if esc => esc = false,
                b'\\' => esc = true,
                b'"' => text = false,
                _ => {}
            }
            continue;
        }
        match b {
            b'"' => text = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&s[start..=i]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Small local models often write a tool call as text instead of using the tool field.
/// Returns the calls and the text with them taken out.
pub fn calls_in_text(content: &str, known: &[&str]) -> (String, Vec<ToolCall>) {
    fn read(json: &str, known: &[&str]) -> Vec<ToolCall> {
        let v = if json.trim_start().starts_with('[') { serde_json::from_str(json).ok() } else { first_object(json).and_then(|j| serde_json::from_str(j).ok()) };
        let items = match v {
            Some(Value::Array(a)) => a,
            Some(o) => vec![o],
            None => vec![],
        };
        items.iter().filter_map(|o| {
            let f = if o["function"].is_object() { &o["function"] } else { o };
            let name = f["name"].as_str().filter(|n| known.contains(n))?;
            let args = if f["arguments"].is_null() { &f["parameters"] } else { &f["arguments"] };
            let arguments = match args {
                Value::String(s) => s.clone(),
                Value::Null => "{}".into(),
                a => a.to_string(),
            };
            Some(ToolCall { id: format!("t{}", crate::new_id()), name: name.into(), arguments })
        }).collect()
    }
    static TAG: OnceLock<Regex> = OnceLock::new();
    static FENCE: OnceLock<Regex> = OnceLock::new();
    static BARE: OnceLock<Regex> = OnceLock::new();
    static GAP: OnceLock<Regex> = OnceLock::new();
    let mut found = vec![];
    let mut text = content.to_string();
    for r in [re(&TAG, r"(?s)<tool_call>\s*(.*?)\s*(?:</tool_call>|$)"), re(&FENCE, r"(?s)```[\w-]*\s*([\{\[].*?)```")] {
        for m in r.captures_iter(content) {
            let k = read(&m[1], known);
            if !k.is_empty() {
                text = text.replace(&m[0], "");
                found.extend(k);
            }
        }
        if !found.is_empty() {
            break;
        }
    }
    if found.is_empty() {
        let mut at = 0;
        while let Some(m) = re(&BARE, r#"\{\s*"(name|function)"\s*:"#).find(&content[at..]) {
            let Some(o) = first_object(&content[at + m.start()..]) else { break };
            let k = read(o, known);
            if !k.is_empty() {
                text = text.replace(o, "");
                found.extend(k);
            }
            at += m.start() + o.len();
        }
    }
    if !found.is_empty() {
        text = re(&GAP, r"\n{3,}").replace_all(&text, "\n\n").trim().to_string();
    }
    (text, found)
}

// ---------------------------------------------------------------- starting Ollama

pub fn ollama_exe() -> Option<std::path::PathBuf> {
    let own = std::env::var_os("LOCALAPPDATA").map(|p| std::path::PathBuf::from(p).join("Programs\\Ollama\\ollama.exe"));
    let path = std::env::var_os("PATH").unwrap_or_default();
    own.into_iter().chain(std::env::split_paths(&path).map(|d| d.join("ollama.exe"))).find(|p| p.is_file())
}

pub async fn ollama_up(c: &Config) -> bool {
    http().get(format!("{}/api/version", c.ollama_url)).timeout(Duration::from_millis(1500)).send().await.is_ok_and(|r| r.status().is_success())
}

/// Only ever called because the person sent something or pressed refresh.
pub async fn ollama_start(c: &Config) -> bool {
    if ollama_up(c).await {
        return true;
    }
    // "ollama serve" listens on its usual address, so it only helps if that is the one in Settings.
    let usual = ["http://127.0.0.1:11434", "http://localhost:11434"].contains(&c.ollama_url.as_str());
    let Some(exe) = ollama_exe().filter(|_| usual) else { return false };
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("serve").creation_flags(0x0800_0000).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Err(e) = cmd.spawn() {
        crate::paths::log_error("start ollama", e);
        return false;
    }
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if ollama_up(c).await {
            return true;
        }
    }
    false
}
