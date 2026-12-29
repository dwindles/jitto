//! Runs one request without the window, for testing: headless <project> <model> <ctx> <gpu|cpu> <off|low|high> <request>
//! Says yes to edits and ordinary commands, no to anything flagged as risky.
//! Uses the built-in engine unless JITTO_OLLAMA is set. JITTO_MODELS is the models folder.
use jitto_core::{agent::Agent, chats::Chat, config::Config, tools::Workspace, ui::{Answer, Ui}};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let cfg = Config { model: a[2].clone(), context_tokens: a[3].parse().unwrap(), device: a[4].clone(), 
        backend: if std::env::var_os("JITTO_OLLAMA").is_some() { "ollama" } else { "own" }.into(), ollama_url: std::env::var("JITTO_OLLAMA").unwrap_or_default(),
        models_folder: std::env::var("JITTO_MODELS").unwrap_or_default(), effort: a[5].clone(), review: std::env::var_os("JITTO_NO_REVIEW").is_none(), ..Default::default() };
    let slot: Arc<Mutex<Option<Ui>>> = Default::default();
    let (l, t0) = (slot.clone(), Instant::now());
    let ui = Ui::new(move |v| {
        let t = t0.elapsed().as_secs();
        match v["type"].as_str().unwrap() {
            "token" | "status" | "assistantStart" | "title" => return,
            "approval" => {
                let ok = v["risk"].is_null();
                println!("[{t}s] approval {} {} risk={} -> {}", v["kind"], if v["command"].is_null() { &v["path"] } else { &v["command"] }, v["risk"], if ok { "yes" } else { "no" });
                let u = l.lock().unwrap().clone().unwrap();
                u.answer(v["id"].as_str().unwrap(), Answer { ok, note: None });
            }
            _ => println!("[{t}s] {}", jitto_core::clip(&v.to_string(), 700, 200)),
        }
    });
    *slot.lock().unwrap() = Some(ui.clone());
    let ws = Workspace::open(&a[1], cfg.clone()).unwrap();
    let chat = Chat::for_project(&ws.root_str());
    let mut agent = Agent::new(cfg, ws, ui, Default::default(), chat);
    let r = agent.run(&a[6], true).await;
    println!("finished in {}s: {r:?}", t0.elapsed().as_secs());
    jitto_core::engine::stop();
}
