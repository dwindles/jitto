use crate::paths;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// A JSON object, as text.
    pub arguments: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Message {
    /// system | user | assistant | tool
    pub role: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    /// What the chat shows for a user message (the model also sees added context).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    /// "nudge", "check" or "plan": messages the chat shows differently or not at all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// What it thought before this reply. Sent back during the same request, so it doesn't have to work it out again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thought: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
}

impl Message {
    pub fn new(role: &str, content: impl Into<String>) -> Self {
        Message { role: role.into(), content: content.into(), ..Default::default() }
    }
    pub fn kind(mut self, k: &str) -> Self {
        self.kind = Some(k.into());
        self
    }
    pub fn display(mut self, d: impl Into<String>) -> Self {
        self.display = Some(d.into());
        self
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Chat {
    pub id: String,
    pub project: String,
    pub title: String,
    pub created: String,
    pub updated: String,
    pub messages: Vec<Message>,
}

fn now() -> String { chrono::Local::now().to_rfc3339() }

impl Default for Chat {
    fn default() -> Self {
        let id = format!("{}-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"), crate::new_id());
        Chat { id, project: String::new(), title: String::new(), created: now(), updated: now(), messages: vec![] }
    }
}

/// None for anything that isn't a plain id, so a chat id can never point outside the folder.
fn file(id: &str) -> Option<PathBuf> {
    let ok = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    ok.then(|| paths::chats().join(format!("{id}.json")))
}

impl Chat {
    pub fn for_project(p: &str) -> Self { Chat { project: p.into(), ..Default::default() } }

    pub fn save(&mut self) {
        if self.messages.iter().all(|m| m.role == "system") {
            return;
        }
        self.updated = now();
        let Some(f) = file(&self.id) else { return };
        let r = serde_json::to_vec(self).map_err(std::io::Error::other).and_then(|b| paths::write_safely(&f, &b));
        if let Err(e) = r {
            paths::log_error("chat save", e);
        }
    }
    pub fn load(id: &str) -> Option<Chat> {
        let t = std::fs::read_to_string(file(id)?).ok()?;
        serde_json::from_str(&t).map_err(|e| paths::log_error("chat load", e)).ok()
    }
    pub fn delete(id: &str) {
        if let Some(f) = file(id) {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// (id, title, updated), newest first.
pub fn list(project: &str) -> Vec<(String, String, String)> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Head { id: String, project: String, title: String, updated: String }
    let mut out: Vec<_> = std::fs::read_dir(paths::chats()).into_iter().flatten().flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_str::<Head>(&std::fs::read_to_string(e.path()).ok()?).ok())
        .filter(|h| h.project.eq_ignore_ascii_case(project))
        .map(|h| (h.id, h.title, h.updated))
        .collect();
    out.sort_by(|a, b| b.2.cmp(&a.2));
    out.truncate(60);
    out
}
