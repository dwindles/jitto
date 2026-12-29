//! How the engine talks to whoever is watching: events out, approvals back.
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Default)]
pub struct Answer {
    pub ok: bool,
    pub note: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct Stopped;

#[derive(Clone)]
pub struct Ui {
    out: Arc<dyn Fn(Value) + Send + Sync>,
    waiting: Arc<Mutex<HashMap<String, oneshot::Sender<Answer>>>>,
}

impl Ui {
    pub fn new(out: impl Fn(Value) + Send + Sync + 'static) -> Self {
        Ui { out: Arc::new(out), waiting: Default::default() }
    }
    pub fn emit(&self, v: Value) { (self.out)(v) }
    pub fn status(&self, text: &str, busy: bool) { self.emit(json!({"type": "status", "text": text, "busy": busy})) }
    pub fn notice(&self, text: &str) { self.emit(json!({"type": "notice", "text": text})) }

    /// Show a request and wait for the person. A closed window or a stop counts as stopped, never as yes.
    pub async fn ask(&self, mut request: Value, stop: &CancellationToken) -> Result<Answer, Stopped> {
        let id = crate::new_id();
        let (tx, rx) = oneshot::channel();
        self.waiting.lock().unwrap().insert(id.clone(), tx);
        request["type"] = "approval".into();
        request["id"] = id.clone().into();
        self.emit(request);
        self.status("Waiting for you", true);
        let got = tokio::select! {
            _ = stop.cancelled() => Err(Stopped),
            a = rx => a.map_err(|_| Stopped),
        };
        self.waiting.lock().unwrap().remove(&id);
        self.status("Working", true);
        got
    }
    pub fn answer(&self, id: &str, a: Answer) {
        if let Some(tx) = self.waiting.lock().unwrap().remove(id) {
            let _ = tx.send(a);
        }
    }
}
