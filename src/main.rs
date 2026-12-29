#![windows_subsystem = "windows"]
//! The window. All state lives on this thread; the agent runs on its own and reports back as events.
use jitto_core::agent::{check_command, Agent};
use jitto_core::chats::{self, Chat};
use jitto_core::config::{picture_ok, Config};
use jitto_core::llm::{self, Fail};
use jitto_core::tools::Workspace;
use jitto_core::ui::{Answer, Ui};
use jitto_core::{clip, context, docs, engine, fetch, paths, undo};
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Mutex;
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::windows::{IconExtWindows, WindowBuilderExtWindows, WindowExtWindows};
use tao::window::{Icon, ResizeDirection, Window, WindowBuilder};
use tokio_util::sync::CancellationToken;
use wry::http::{header::CONTENT_TYPE, Request, Response};
use wry::{NewWindowResponse, WebContext, WebViewBuilder, WebViewBuilderExtWindows};

enum Ev {
    /// From the page.
    Page(String),
    /// To the page.
    Post(Value),
    Models(Result<Vec<String>, String>),
    /// A model download ended. An empty error means the person stopped it.
    Fetched(&'static fetch::Offer, Result<(), String>),
    Docs(Result<(), String>),
    Done(Box<Chat>, Result<(), Fail>),
}

struct App {
    cfg: Config,
    ws: Option<Workspace>,
    chat: Chat,
    run: Option<CancellationToken>,
    /// The model being downloaded, and its stop button.
    getting: Option<(&'static str, CancellationToken)>,
    ui: Ui,
    proxy: EventLoopProxy<Ev>,
    rt: tokio::runtime::Runtime,
}

const PICTURES: &[(&str, &str)] = &[("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("webp", "image/webp"), ("gif", "image/gif"), ("bmp", "image/bmp")];

/// Every lettering on this PC, for the picker in Settings.
fn fonts() -> Vec<String> {
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::Graphics::Gdi::{EnumFontFamiliesExW, GetDC, ReleaseDC, DEFAULT_CHARSET, LOGFONTW, TEXTMETRICW};
    unsafe extern "system" fn one(f: *const LOGFONTW, _: *const TEXTMETRICW, _: u32, out: LPARAM) -> i32 {
        let (name, out) = (&(*f).lfFaceName, &mut *(out.0 as *mut Vec<String>));
        let n = String::from_utf16_lossy(&name[..name.iter().position(|c| *c == 0).unwrap_or(name.len())]);
        if !n.starts_with('@') {
            out.push(n);
        }
        1
    }
    let mut v: Vec<String> = vec![];
    unsafe {
        let dc = GetDC(None);
        EnumFontFamiliesExW(dc, &LOGFONTW { lfCharSet: DEFAULT_CHARSET, ..Default::default() }, Some(one), LPARAM(&mut v as *mut _ as isize), 0);
        ReleaseDC(None, dc);
    }
    v.sort_by_key(|n| n.to_lowercase());
    v.dedup();
    v
}

fn serve(r: Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    macro_rules! page { ($f:literal) => { &include_bytes!(concat!("../web/", $f))[..] }; }
    let (kind, body) = match r.uri().path() {
        "/" | "/index.html" => ("text/html; charset=utf-8", page!("index.html")),
        "/app.css" => ("text/css; charset=utf-8", page!("app.css")),
        "/app.js" => ("text/javascript; charset=utf-8", page!("app.js")),
        "/logo.webp" => ("image/webp", page!("logo.webp")),
        "/blossom.webp" => ("image/webp", page!("blossom.webp")),
        "/eye.webp" => ("image/webp", page!("eye.webp")),
        "/eye-night.webp" => ("image/webp", page!("eye-night.webp")),
        "/mark.png" => ("image/png", page!("mark.png")),
        p if p.starts_with("/pictures/") => {
            let name = &p[10..];
            let kind = PICTURES.iter().find(|k| name.ends_with(&format!(".{}", k.0))).map(|k| k.1);
            let file = kind.filter(|_| picture_ok(name)).and_then(|k| Some((k, std::fs::read(paths::pictures().join(name)).ok()?)));
            return match file {
                Some((k, b)) => Response::builder().header(CONTENT_TYPE, k).body(Cow::Owned(b)).expect("response"),
                None => Response::builder().status(404).body(Cow::Borrowed(&b""[..])).expect("response"),
            };
        }
        _ => return Response::builder().status(404).body(Cow::Borrowed(&b""[..])).expect("response"),
    };
    Response::builder().header(CONTENT_TYPE, kind)
        // Model output is shown as text; this stops anything in it from loading or running.
        .header("Content-Security-Policy", "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'")
        .body(Cow::Borrowed(body)).expect("response")
}
fn ours(u: &str) -> bool { u.starts_with("http://jitto.localhost/") || u.starts_with("jitto://localhost/") }

/// The page draws its own top bar; Windows still rounds the corners and draws the thin edge.
fn frame(w: &Window) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
    let set = |a: i32, v: i32| unsafe {
        let _ = DwmSetWindowAttribute(HWND(w.hwnd() as _), DWMWINDOWATTRIBUTE(a), &v as *const i32 as *const _, 4);
    };
    set(20, 1); // dark edge
    set(33, 2); // rounded corners
    set(34, 0x0063_583B); // edge colour, written blue-green-red
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let away = args.iter().any(|a| a == "--away");
    let port = args.iter().position(|a| a == "--debug-port").and_then(|i| args.get(i + 1)).and_then(|p| p.parse::<u16>().ok());

    paths::bring_over();
    let first = !paths::config_file().exists();
    let mut cfg = Config::load();
    if first {
        cfg.first_start();
    }
    let events = EventLoopBuilder::<Ev>::with_user_event().build();
    let mut wb = WindowBuilder::new().with_title("Jitto, coding agent").with_inner_size(LogicalSize::new(1220.0, 800.0))
        .with_min_inner_size(LogicalSize::new(760.0, 480.0)).with_background_color((0x12, 0x24, 0x2b, 255)).with_window_icon(Icon::from_resource(1, None).ok())
        .with_decorations(false).with_undecorated_shadow(true);
    if away {
        wb = wb.with_position(LogicalPosition::new(-6000.0, 0.0)).with_focused(false);
    }
    let window = wb.build(&events).expect("window");
    frame(&window);

    let mut flags = String::from("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection");
    if let Some(p) = port {
        flags.push_str(&format!(" --remote-debugging-port={p} --remote-allow-origins=*"));
    }
    let mut ctx = WebContext::new(Some(paths::local().join("webview")));
    let p = events.create_proxy();
    let view = WebViewBuilder::new_with_web_context(&mut ctx).with_theme(wry::Theme::Auto).with_background_color((0x12, 0x24, 0x2b, 255))
        .with_hotkeys_zoom(true).with_browser_accelerator_keys(false).with_default_context_menus(false).with_additional_browser_args(flags)
        .with_custom_protocol("jitto".into(), |_, r| serve(r))
        .with_navigation_handler(|u| ours(&u))
        .with_new_window_req_handler(|u, _| {
            if u.starts_with("https://") || u.starts_with("http://") {
                let _ = std::process::Command::new("explorer.exe").arg(&u).spawn();
            }
            NewWindowResponse::Deny
        })
        .with_ipc_handler(move |r| {
            if ours(&r.uri().to_string()) {
                let _ = p.send_event(Ev::Page(r.into_body()));
            }
        })
        .with_url("jitto://localhost/index.html").build(&window);
    let view = match view {
        Ok(v) => v,
        Err(e) => {
            paths::log_error("webview", &e);
            rfd::MessageDialog::new().set_title("Jitto").set_description(format!("The WebView2 runtime is missing or didn't start.\n\n{e}")).show();
            return;
        }
    };

    let proxy = events.create_proxy();
    let out = Mutex::new(events.create_proxy());
    let ui = Ui::new(move |v| {
        let _ = out.lock().unwrap().send_event(Ev::Post(v));
    });
    let mut app = App { cfg, ws: None, chat: Chat::default(), run: None, getting: None, ui, proxy, rt: tokio::runtime::Runtime::new().expect("runtime") };
    if let Some(last) = app.cfg.last_project.clone() {
        app.open_project(&last);
    }

    events.run(move |ev, _, flow| {
        *flow = ControlFlow::Wait;
        match ev {
            Event::UserEvent(Ev::Post(v)) => {
                let _ = view.evaluate_script(&format!("window.jittoRecv&&jittoRecv({v})"));
            }
            Event::UserEvent(Ev::Page(s)) => {
                if let Ok(m) = serde_json::from_str::<Value>(&s) {
                    match m["cmd"].as_str().unwrap_or("") {
                        "winMin" => window.set_minimized(true),
                        "winMax" => window.set_maximized(!window.is_maximized()),
                        "winTop" => { let _ = window.drag_resize_window(ResizeDirection::North); }
                        "winClose" => {
                            app.close();
                            *flow = ControlFlow::Exit;
                        }
                        _ => app.page(&m, &window),
                    }
                }
            }
            Event::UserEvent(Ev::Models(r)) => app.got_models(r),
            Event::UserEvent(Ev::Done(chat, r)) => app.done(*chat, r),
            Event::UserEvent(Ev::Fetched(o, r)) => app.fetched(o, r),
            Event::UserEvent(Ev::Docs(r)) => {
                app.push_docs();
                if let Err(e) = r {
                    app.ui.emit(json!({"type": "docsError", "text": e}));
                }
            }
            Event::WindowEvent { event: WindowEvent::Resized(_), .. } => app.ui.emit(json!({"type": "window", "max": window.is_maximized()})),
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                app.close();
                *flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
}

impl App {
    fn close(&mut self) {
        if let Some((_, s)) = self.getting.take() {
            s.cancel();
        }
        if let Some(s) = self.run.take() {
            s.cancel();
            // Give a running command a moment to be stopped properly.
            std::thread::sleep(std::time::Duration::from_millis(400));
        } else {
            self.chat.save();
        }
        self.cfg.save();
        engine::stop();
    }

    fn error(&self, t: &str) { self.ui.emit(json!({"type": "error", "text": t})) }

    fn page(&mut self, m: &Value, window: &Window) {
        let s = |k: &str| m[k].as_str().unwrap_or("").to_string();
        let on = |k: &str| m[k].as_bool().unwrap_or(false);
        match m["cmd"].as_str().unwrap_or("") {
            "ready" => {
                self.push_all();
                self.models(false); // opening the app never starts Ollama
            }
            "pickProject" => {
                let mut d = rfd::FileDialog::new().set_title("Pick a project folder").set_parent(window);
                if let Some(p) = self.ws.as_ref().and_then(|w| w.root.parent()) {
                    d = d.set_directory(p);
                }
                if let Some(p) = d.pick_folder() {
                    self.switch(&p.to_string_lossy());
                }
            }
            "openProject" => self.switch(&s("path")),
            "openFolder" => {
                if let Some(w) = &self.ws {
                    let _ = std::process::Command::new("explorer.exe").arg(&w.root).spawn();
                }
            }
            "newChat" if self.run.is_none() => {
                self.chat.save();
                self.chat = Chat::for_project(&self.root());
                self.push_chats();
                self.push_chat();
            }
            "openChat" if self.run.is_none() => {
                self.chat.save();
                if let Some(c) = Chat::load(&s("id")) {
                    self.chat = c;
                }
                self.push_chats();
                self.push_chat();
            }
            "deleteChat" if self.run.is_none() => {
                Chat::delete(&s("id"));
                undo::forget(&s("id"));
                if s("id") == self.chat.id {
                    self.chat = Chat::for_project(&self.root());
                    self.push_chat();
                }
                self.push_chats();
            }
            "send" => self.send(s("text").trim(), on("plan")),
            "stop" => {
                if let Some(r) = &self.run {
                    r.cancel();
                    self.ui.status("Stopping", true);
                }
            }
            "answer" => self.ui.answer(&s("id"), Answer { ok: on("ok"), note: m["note"].as_str().map(String::from) }),
            "setModel" if !s("model").is_empty() => {
                self.cfg.model = s("model");
                self.cfg.save();
            }
            "setPlan" => {
                self.cfg.plan_first = on("on");
                self.cfg.save();
            }
            "saveSettings" => self.settings(&m["settings"], s("check").trim()),
            "refreshModels" => self.models(true),
            "undo" if self.run.is_none() => {
                let (done, left) = undo::put_back(&self.chat.id, std::path::Path::new(&self.chat.project));
                self.ui.emit(json!({"type": "undone", "done": done, "left": left}));
                if !done.is_empty() {
                    // So the model doesn't think its edits are still there.
                    self.chat.messages.push(chats::Message::new("user", format!("I undid your last changes. These files are back as they were before: {}.", done.join(", "))).kind("nudge"));
                    self.chat.save();
                }
            }
            "getFonts" => self.ui.emit(json!({"type": "fonts", "items": fonts()})),
            "pickPicture" => {
                let ends: Vec<_> = PICTURES.iter().map(|p| p.0).collect();
                let Some(from) = rfd::FileDialog::new().set_title("Pick a picture").add_filter("Pictures", &ends).set_parent(window).pick_file() else { return };
                match self.keep_picture(&from) {
                    Ok(name) => self.show_picture(&name, on("project")),
                    Err(e) => self.ui.emit(json!({"type": "toast", "text": e})),
                }
            }
            "setPicture" if picture_ok(&s("name")) => self.show_picture(&s("name"), on("project")),
            "clearCover" => {
                self.cfg.set_cover(&self.root(), None);
                self.saved_look();
            }
            "getOffers" => {
                let (cfg, ui, busy) = (self.cfg.clone(), self.ui.clone(), self.getting.as_ref().map(|g| g.0));
                // The page can ask about another PC. Whatever it leaves out is this one's.
                let (ram, vram, free, kind) = (m["ram"].as_f64(), m["vram"].as_f64(), m["free"].as_f64(), s("kind"));
                self.rt.spawn_blocking(move || {
                    let mine = engine::models(&cfg);
                    let have: Vec<_> = mine.iter().map(|m| m.name.clone()).collect();
                    let here: Vec<_> = mine.iter().map(|m| json!({"name": m.name, "bytes": m.bytes})).collect();
                    let pc = engine::about_pc(&cfg);
                    let of = fetch::Pc { ram: ram.or(pc["ram"].as_f64()).unwrap_or(0.0), vram: vram.or(pc["vram"].as_f64()).unwrap_or(0.0), free: free.map_or(pc["free"].as_u64().unwrap_or(0), |f| f as u64) };
                    ui.emit(json!({"type": "offers", "pc": pc, "items": fetch::list(&of, &kind, &have), "have": have, "here": here, "busy": busy, "engine": engine::exe().is_some()}));
                });
            }
            "getModel" if self.getting.is_none() => {
                let Some(o) = fetch::OFFERS.iter().find(|o| o.id == s("id")) else { return };
                let stop = CancellationToken::new();
                self.getting = Some((o.id, stop.clone()));
                let (dir, ui, p) = (engine::folder(&self.cfg), self.ui.clone(), self.proxy.clone());
                self.rt.spawn(async move {
                    let r = fetch::get(o, &dir, &stop, |done, of, step| ui.emit(json!({"type": "getting", "id": o.id, "done": done, "of": of, "step": step}))).await;
                    let _ = p.send_event(Ev::Fetched(o, r));
                });
            }
            "stopGetting" => {
                if let Some((_, s)) = &self.getting {
                    s.cancel();
                }
            }
            "pickModels" => {
                if let Some(p) = rfd::FileDialog::new().set_title("Pick the folder with your .gguf models").set_directory(engine::folder(&self.cfg)).set_parent(window).pick_folder() {
                    self.cfg.models_folder = p.to_string_lossy().into_owned();
                    self.cfg.backend = "own".into();
                    self.cfg.save();
                    self.ui.emit(json!({"type": "settings", "settings": self.cfg}));
                    self.models(false);
                }
            }
            "openModels" => {
                let _ = std::process::Command::new("explorer.exe").arg(engine::folder(&self.cfg)).spawn();
            }
            "openLicences" => {
                if let Some(f) = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("licences"))).filter(|p| p.is_dir()) {
                    let _ = std::process::Command::new("explorer.exe").arg(f).spawn();
                } else {
                    self.ui.emit(json!({"type": "toast", "text": "The licences folder is missing"}));
                }
            }
            "openData" => {
                let _ = std::process::Command::new("explorer.exe").arg(paths::data()).spawn();
            }
            "getDocs" => self.push_docs(),
            "docsOffers" => {
                let ui = self.ui.clone();
                self.rt.spawn(async move {
                    match docs::offers().await {
                        Ok(v) => ui.emit(json!({"type": "docsOffers", "items": v})),
                        Err(e) => ui.emit(json!({"type": "docsError", "text": e})),
                    }
                });
            }
            "addDocs" => {
                let (about, p) = (m["about"].clone(), self.proxy.clone());
                self.rt.spawn(async move {
                    let _ = p.send_event(Ev::Docs(docs::install(&about).await));
                });
            }
            "removeDocs" => {
                docs::remove(&s("slug"));
                self.push_docs();
            }
            "getNotes" => {
                let t = self.ws.as_ref().and_then(|w| std::fs::read_to_string(w.own_memory()).ok()).unwrap_or_default();
                self.ui.emit(json!({"type": "notes", "text": t}));
            }
            "saveNotes" => {
                if let Some(w) = &self.ws {
                    if let Err(e) = paths::write_safely(&w.own_memory(), s("text").as_bytes()) {
                        self.error(&format!("Couldn't save the notes: {e}"));
                    }
                }
            }
            _ => {}
        }
    }

    /// Copy a picture in, named after what's in it, so the look survives the original being moved.
    fn keep_picture(&self, from: &std::path::Path) -> Result<String, String> {
        let end = from.extension().map(|e| e.to_string_lossy().to_lowercase()).filter(|e| PICTURES.iter().any(|p| p.0 == e)).ok_or("That isn't a picture Jitto can show")?;
        let b = std::fs::read(from).map_err(|e| format!("Couldn't read that picture: {e}"))?;
        if b.len() > 40_000_000 {
            return Err("That picture is over 40 MB. Pick a smaller one.".into());
        }
        let name = format!("{}.{end}", paths::short_hash(&b));
        paths::write_safely(&paths::pictures().join(&name), &b).map_err(|e| format!("Couldn't keep that picture: {e}"))?;
        Ok(name)
    }
    fn show_picture(&mut self, name: &str, project: bool) {
        if project && self.ws.is_some() {
            self.cfg.set_cover(&self.root(), Some(name));
        } else {
            self.cfg.look.picture = name.into();
        }
        self.saved_look();
    }
    fn saved_look(&mut self) {
        self.cfg.save();
        // Copies nothing uses any more.
        for e in std::fs::read_dir(paths::pictures()).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n != self.cfg.look.picture && !self.cfg.covers.values().any(|c| *c == n) {
                let _ = std::fs::remove_file(e.path());
            }
        }
        self.ui.emit(json!({"type": "settings", "settings": self.cfg}));
    }

    fn push_docs(&self) { self.ui.emit(json!({"type": "docs", "items": docs::installed()})) }

    fn fetched(&mut self, o: &'static fetch::Offer, r: Result<(), String>) {
        self.getting = None;
        self.ui.emit(json!({"type": "got", "id": o.id, "ok": r.is_ok(), "error": r.as_ref().err()}));
        if r.is_ok() {
            self.cfg.model = o.model();
            self.cfg.save();
            self.models(false);
        }
    }

    fn root(&self) -> String { self.ws.as_ref().map(Workspace::root_str).unwrap_or_default() }

    fn switch(&mut self, path: &str) {
        if self.run.is_some() {
            return self.error("Stop the current task before switching projects.");
        }
        self.chat.save();
        if self.open_project(path) {
            self.push_all();
        } else {
            self.error(&format!("Couldn't open {path}. It may have been moved or deleted."));
        }
    }

    fn open_project(&mut self, path: &str) -> bool {
        let Ok(ws) = Workspace::open(path, self.cfg.clone()) else { return false };
        let root = ws.root_str();
        self.ws = Some(ws);
        self.cfg.touch_project(&root);
        self.cfg.save();
        self.chat = chats::list(&root).first().and_then(|c| Chat::load(&c.0)).unwrap_or_else(|| Chat::for_project(&root));
        true
    }

    // ---- what the page shows

    fn push_all(&self) {
        let recent: Vec<_> = self.cfg.recent_projects.iter().filter(|r| std::path::Path::new(r).is_dir())
            .map(|r| json!({"path": r, "name": r.trim_end_matches('\\').rsplit('\\').next()})).collect();
        let project = self.ws.as_ref().map(|w| json!({"path": w.root_str(), "name": w.name(), "memory": !w.saved_memory().is_empty() || w.own_memory().exists()}));
        self.ui.emit(json!({"type": "init", "settings": self.cfg, "recent": recent, "project": project, "version": env!("CARGO_PKG_VERSION")}));
        self.push_check();
        self.push_chats();
        self.push_chat();
    }

    fn push_check(&self) {
        let Some(w) = &self.ws else { return self.ui.emit(json!({"type": "check-config"})) };
        let source = match self.cfg.check_for(&w.root_str()) {
            None => "auto",
            Some(c) if c.eq_ignore_ascii_case("off") => "off",
            Some(_) => "custom",
        };
        self.ui.emit(json!({"type": "check-config", "command": check_command(&self.cfg, w), "detected": context::detect_check(&w.root), "source": source}));
    }

    fn push_chats(&self) {
        let items: Vec<_> = if self.ws.is_some() { chats::list(&self.root()) } else { vec![] }.into_iter()
            .map(|(id, t, u)| json!({"id": id, "title": if t.is_empty() { "Untitled".into() } else { t }, "updated": u})).collect();
        self.ui.emit(json!({"type": "chats", "items": items, "current": self.chat.id}));
    }

    fn push_chat(&self) {
        let results: HashMap<_, _> = self.chat.messages.iter().filter(|m| m.role == "tool").filter_map(|m| Some((m.tool_call_id.clone()?, m))).collect();
        let mut items = vec![];
        for m in &self.chat.messages {
            match (m.role.as_str(), m.kind.as_deref()) {
                ("user", Some("nudge")) => {}
                ("user", Some("check")) => items.push(json!({"kind": "notice", "text": m.display})),
                ("user", _) => items.push(json!({"kind": "user", "text": m.display.as_ref().unwrap_or(&m.content)})),
                ("assistant", k) => {
                    if !m.content.is_empty() {
                        items.push(json!({"kind": "assistant", "content": m.content.strip_prefix("Plan:\n").filter(|_| k == Some("plan")).unwrap_or(&m.content), "plan": k == Some("plan")}));
                    }
                    for c in m.tool_calls.iter().flatten() {
                        let r = results.get(&c.id);
                        let status = r.map_or("stopped", |r| if r.is_error == Some(true) { "error" } else { "done" });
                        items.push(json!({"kind": "tool", "id": c.id, "name": c.name, "args": c.arguments, "status": status,
                            "summary": r.and_then(|r| r.summary.clone()), "output": r.map(|r| clip(&r.content, 1500, 2500))}));
                    }
                }
                _ => {}
            }
        }
        let changed = undo::Journal::load(&self.chat.id).map(|j| j.summary()).filter(|f| !f.is_empty());
        self.ui.emit(json!({"type": "chat", "title": self.chat.title, "items": items, "changed": changed}));
    }

    // ---- models and settings

    fn models(&self, start: bool) {
        let (cfg, p) = (self.cfg.clone(), self.proxy.clone());
        if self.run.is_none() && cfg.backend != "own" {
            self.ui.status(if start { "Looking for the model server" } else { "Ready" }, start);
        }
        self.rt.spawn(async move {
            let r = if cfg.backend == "ollama" && !(if start { llm::ollama_start(&cfg).await } else { llm::ollama_up(&cfg).await }) {
                Err(match (llm::ollama_exe().is_some(), start) {
                    (false, _) => "Ollama isn't installed. Get it from ollama.com, or switch to another model server in Settings.".to_string(),
                    (true, true) => "Ollama didn't start. Open the Ollama app, then choose Look again in the model menu.".into(),
                    (true, false) => "Ollama isn't running. It starts when you send a message, or when you choose Look again in the model menu.".into(),
                })
            } else {
                let at = if cfg.backend == "openai" { &cfg.open_ai_url } else { &cfg.ollama_url };
                llm::models(&cfg).await.map_err(|e| format!("Can't reach the model server at {at}: {e}."))
            };
            let _ = p.send_event(Ev::Models(r));
        });
    }

    fn got_models(&mut self, r: Result<Vec<String>, String>) {
        if self.run.is_none() {
            self.ui.status("Ready", false);
        }
        let (items, error) = match r {
            // The page shows the list of models to get instead of a warning.
            Ok(m) if m.is_empty() && self.cfg.backend == "own" => (m, None),
            Ok(m) if m.is_empty() => (m, Some("That server has no models yet.".to_string())),
            Ok(m) => {
                if self.cfg.model.is_empty() {
                    // The biggest that fits is the smartest that works.
                    let room = engine::ram_gb() * 1e9;
                    let fit = engine::models(&self.cfg).into_iter().filter(|k| k.bytes as f64 <= room).max_by_key(|k| k.bytes).map(|k| k.name);
                    self.cfg.model = fit.filter(|f| m.contains(f)).unwrap_or_else(|| m[0].clone());
                    self.cfg.save();
                }
                let missing = !m.contains(&self.cfg.model);
                let note = missing.then(|| format!("{} isn't here any more. Pick another model.", self.cfg.model));
                (m, note)
            }
            Err(e) => (vec![], Some(e)),
        };
        self.ui.emit(json!({"type": "models", "items": items, "current": self.cfg.model, "error": error, "own": self.cfg.backend == "own"}));
    }

    fn settings(&mut self, v: &Value, check: &str) {
        let Ok(mut n) = serde_json::from_value::<Config>(v.clone()) else {
            return self.error("Those settings couldn't be saved. Check that the number boxes only have numbers in them.");
        };
        n.tidy();
        // The page may hold an older copy of these.
        n.last_project = self.cfg.last_project.clone();
        n.recent_projects = self.cfg.recent_projects.clone();
        n.check_commands = self.cfg.check_commands.clone();
        n.model = self.cfg.model.clone();
        n.covers = self.cfg.covers.clone();
        n.look.picture = self.cfg.look.picture.clone();
        if self.ws.is_some() {
            n.set_check(&self.root(), check);
        }
        let moved = n.backend != self.cfg.backend || n.ollama_url != self.cfg.ollama_url || n.models_folder != self.cfg.models_folder || n.open_ai_url != self.cfg.open_ai_url;
        self.cfg = n;
        self.cfg.save();
        self.ui.emit(json!({"type": "settings", "settings": self.cfg}));
        self.push_check();
        if self.run.is_some() {
            self.ui.emit(json!({"type": "toast", "text": "Used from the next message on"}));
        }
        if moved {
            self.models(false);
        }
    }

    // ---- running

    fn send(&mut self, text: &str, plan: bool) {
        if text.is_empty() || self.run.is_some() {
            return;
        }
        let Some(ws) = &self.ws else { return self.error("Pick a project folder first.") };
        let ws = match Workspace::open(&ws.root_str(), self.cfg.clone()) {
            Ok(w) => w,
            Err(_) => return self.error("The project folder is gone. Pick another one."),
        };
        let stop = CancellationToken::new();
        self.run = Some(stop.clone());
        self.chat.project = ws.root_str();
        let mut agent = Agent::new(self.cfg.clone(), ws, self.ui.clone(), stop, self.chat.clone());
        self.ui.emit(json!({"type": "running", "on": true}));
        let (p, text) = (self.proxy.clone(), text.to_string());
        self.rt.spawn(async move {
            if agent.cfg.backend == "ollama" {
                agent.ui.status("Starting the model", true);
                llm::ollama_start(&agent.cfg).await;
            }
            // Its own task, so a crash in there still hands the window back.
            let (chat, ui) = (agent.chat.clone(), agent.ui.clone());
            let done = tokio::spawn(async move {
                let r = agent.run(&text, plan).await;
                (agent.chat, r)
            }).await;
            let (chat, r) = done.unwrap_or_else(|e| {
                paths::log_error("agent", &e);
                ui.emit(json!({"type": "error", "text": "Something broke inside Jitto and this task stopped. The details are in errors.log."}));
                (Chat::load(&chat.id).unwrap_or(chat), Ok(()))
            });
            let _ = p.send_event(Ev::Done(Box::new(chat), r));
        });
    }

    fn done(&mut self, chat: Chat, r: Result<(), Fail>) {
        self.chat = chat;
        self.run = None;
        match r {
            Ok(()) => {}
            Err(Fail::Stopped) => self.ui.notice("Stopped."),
            Err(Fail::Dropped(e)) => self.error(&format!("Lost the model: {e}. Send your message again to restart it.")),
            Err(Fail::Refused(e)) => self.error(&e),
        }
        self.ui.emit(json!({"type": "running", "on": false}));
        self.ui.status("Ready", false);
        self.push_chats();
    }
}
