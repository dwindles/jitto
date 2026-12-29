use crate::paths;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Config {
    /// "own" (the engine that comes with Jitto), "ollama", or "openai" (LM Studio and similar).
    pub backend: String,
    pub ollama_url: String,
    /// Where the built-in engine looks for .gguf files. Empty = Jitto's own folder.
    pub models_folder: String,
    pub open_ai_url: String,
    pub model: String,
    pub context_tokens: i64,
    pub temperature: f64,
    /// "gpu" lets Ollama decide, "cpu" keeps the model off the graphics card.
    pub device: String,
    /// How long to think before answering, for models that can: "off", "low" or "high".
    pub effort: String,
    /// Read the finished change with fresh eyes before handing it over.
    pub review: bool,
    /// Keep a one-line note when a mistake was made and fixed.
    pub learn: bool,
    /// "auto" (as Windows is), "day" or "night".
    pub paper: String,
    pub look: Look,
    /// A picture for one project, by folder. The rest use the one in `look`.
    pub covers: BTreeMap<String, String>,
    pub plan_first: bool,
    pub auto_approve_edits: bool,
    pub auto_approve_commands: bool,
    pub auto_check: bool,
    pub max_fix_attempts: i64,
    pub max_steps: i64,
    pub command_timeout_seconds: i64,
    pub use_claude_memory: bool,
    pub claude_memory_root: String,
    pub personality: String,
    pub last_project: Option<String>,
    pub recent_projects: Vec<String>,
    /// Per-project check command. Missing = auto-detect, "off" = disabled.
    pub check_commands: BTreeMap<String, String>,
}

/// How the window looks. The page works out every colour from this.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Look {
    /// "blossom", "eye", "eye-night", "none", or the name of a file in the pictures folder.
    pub picture: String,
    /// Take the colour from the picture instead of `accent`.
    pub match_picture: bool,
    pub accent: String,
    /// Show the picture behind the window, not just its colours.
    pub behind: bool,
    pub blur: i64,
    pub dark: i64,
    pub panels: i64,
    pub corners: i64,
    pub font: String,
    pub code_font: String,
    pub text_size: i64,
    /// Which side the chats are on: "left" or "right".
    pub chats: String,
}

impl Default for Look {
    fn default() -> Self {
        Look { picture: "blossom".into(), match_picture: true, accent: "#cf2f77".into(), behind: false, blur: 20, dark: 30, panels: 92, corners: 5,
            font: "Trebuchet MS".into(), code_font: "Cascadia Mono".into(), text_size: 15, chats: "left".into() }
    }
}

/// A picture's name is only ever one plain file name, so it can't point outside the pictures folder.
pub fn picture_ok(p: &str) -> bool {
    !p.is_empty() && p.len() < 80 && !p.starts_with('.') && !p.contains("..") && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
}

impl Look {
    fn tidy(&mut self) {
        let d = Look::default();
        if !picture_ok(&self.picture) { self.picture = d.picture; }
        if !(self.accent.len() == 7 && self.accent.starts_with('#') && self.accent[1..].chars().all(|c| c.is_ascii_hexdigit())) { self.accent = d.accent; }
        let font = |f: &mut String, or: String| if f.trim().is_empty() || f.len() > 80 || f.contains(['"', '\\', ';', '{', '}', '<', '>']) { *f = or };
        font(&mut self.font, d.font);
        font(&mut self.code_font, d.code_font);
        self.blur = self.blur.clamp(0, 100);
        self.dark = self.dark.clamp(0, 90);
        self.panels = self.panels.clamp(30, 100);
        self.corners = self.corners.clamp(0, 14);
        self.text_size = self.text_size.clamp(12, 22);
        if self.chats != "right" { self.chats = "left".into(); }
    }
}

impl Default for Config {
    fn default() -> Self {
        let home = std::env::var("USERPROFILE").unwrap_or_default();
        Config {
            backend: "own".into(),
            ollama_url: "http://127.0.0.1:11434".into(),
            models_folder: String::new(),
            open_ai_url: "http://127.0.0.1:1234/v1".into(),
            model: String::new(),
            context_tokens: 32768,
            temperature: 0.2,
            device: "gpu".into(),
            effort: "low".into(),
            review: true,
            learn: true,
            paper: "auto".into(),
            look: Look::default(),
            covers: BTreeMap::new(),
            plan_first: true,
            auto_approve_edits: false,
            auto_approve_commands: false,
            auto_check: true,
            max_fix_attempts: 3,
            max_steps: 40,
            command_timeout_seconds: 180,
            use_claude_memory: false,
            claude_memory_root: format!("{home}\\.claude\\projects"),
            personality: String::new(),
            last_project: None,
            recent_projects: vec![],
            check_commands: BTreeMap::new(),
        }
    }
}

impl Config {
    pub fn load() -> Self {
        match std::fs::read_to_string(paths::config_file()) {
            Ok(t) => serde_json::from_str(t.trim_start_matches('\u{feff}')).unwrap_or_else(|e| {
                // Keep the unreadable file for the user instead of overwriting it.
                paths::log_error("settings", &e);
                let _ = std::fs::copy(paths::config_file(), paths::data().join("settings.broken.json"));
                Config::default()
            }),
            Err(_) => Config::default(),
        }
    }
    pub fn save(&self) {
        let r = serde_json::to_vec_pretty(self).map_err(std::io::Error::other).and_then(|b| paths::write_safely(&paths::config_file(), &b));
        if let Err(e) = r {
            paths::log_error("settings save", e);
        }
    }
    /// Pull numbers and choices back into range after they were typed by hand.
    pub fn tidy(&mut self) {
        let pick = |v: &str, all: &[&str]| if all.contains(&v) { v } else { all[0] }.to_string();
        self.backend = pick(&self.backend, &["own", "ollama", "openai"]);
        self.effort = pick(&self.effort, &["low", "off", "high"]);
        self.paper = pick(&self.paper, &["auto", "day", "night"]);
        self.look.tidy();
        self.covers.retain(|_, p| picture_ok(p));
        self.device = if self.device == "cpu" { "cpu" } else { "gpu" }.into();
        self.models_folder = self.models_folder.trim().trim_matches('"').into();
        self.ollama_url = self.ollama_url.trim().trim_end_matches('/').into();
        self.open_ai_url = self.open_ai_url.trim().trim_end_matches('/').into();
        self.context_tokens = self.context_tokens.clamp(2048, 262_144);
        self.temperature = if self.temperature.is_finite() { self.temperature.clamp(0.0, 2.0) } else { 0.2 };
        self.max_fix_attempts = self.max_fix_attempts.clamp(0, 10);
        self.max_steps = self.max_steps.clamp(5, 200);
        self.command_timeout_seconds = self.command_timeout_seconds.clamp(10, 3600);
    }
    /// Very first start. A defaults.json beside the app can change what a new copy starts with.
    pub fn first_start(&mut self) {
        let extra = std::env::current_exe().ok().and_then(|e| std::fs::read(e.parent()?.join("defaults.json")).ok());
        if let Some(serde_json::Value::Object(o)) = extra.and_then(|b| serde_json::from_slice(&b).ok()) {
            if let Ok(serde_json::Value::Object(mut me)) = serde_json::to_value(&*self) {
                me.extend(o);
                if let Ok(c) = serde_json::from_value(me.into()) {
                    *self = c;
                }
            }
        }
        self.tidy();
        self.save();
    }
    pub fn touch_project(&mut self, path: &str) {
        self.last_project = Some(path.into());
        self.recent_projects.retain(|p| !p.eq_ignore_ascii_case(path));
        self.recent_projects.insert(0, path.into());
        self.recent_projects.truncate(12);
    }
    /// The picture this project is shown with.
    pub fn set_cover(&mut self, root: &str, picture: Option<&str>) {
        self.covers.retain(|k, _| !k.eq_ignore_ascii_case(root));
        if let Some(p) = picture {
            self.covers.insert(root.into(), p.into());
        }
    }
    pub fn check_for(&self, root: &str) -> Option<&str> {
        self.check_commands.iter().find(|(k, _)| k.eq_ignore_ascii_case(root)).map(|(_, v)| v.as_str())
    }
    pub fn set_check(&mut self, root: &str, cmd: &str) {
        self.check_commands.retain(|k, _| !k.eq_ignore_ascii_case(root));
        if !cmd.is_empty() {
            self.check_commands.insert(root.into(), cmd.into());
        }
    }
}
