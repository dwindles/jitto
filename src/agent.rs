//! The loop: plan (optional), the model calls tools, results go back, repeat until it answers without one.
//! After edits it runs the project's check command and hands any errors back to fix, a few times at most.
use crate::chats::{Chat, Message, ToolCall};
use crate::config::Config;
use crate::llm::{self, Fail, Piece, Reply};
use crate::tools::{self, Workspace};
use crate::ui::{Answer, Stopped, Ui};
use crate::{clip, context, docs, engine, head, new_id, tail};
use regex::Regex;
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

const PLAN: &str = "Before doing anything, write a short numbered plan (3 to 8 steps) for the request above: which files you will look at and what you will change.
Do not write the code yet and do not call any tools. Keep each step to one line.
If the request is only a question that needs no file changes, reply with just: ANSWER";

// Tried on finished attempts at the test tasks: asking for a worked example per bug found the real mistakes,
// where asking "is this right?" got a list of opinions.
const REVIEW: &str = "You are looking for bugs in another programmer's finished change. Its tests pass, so whatever is still wrong is something the tests don't cover. You get the request, the change as a diff, and the changed files as they are now.
Go through the changed code one branch and one loop at a time. For each, pick an input that would break it if it were wrong, and work out by hand what the code really returns: state built up over several calls, items in an unusual order, an early break or return, text that has a special meaning where it is used, empty and repeated values. Also check each thing the request asks for is done.
Report a bug only if you worked through a specific input that normal use would really produce, and everyone would agree the result is wrong. If it takes an odd or badly formed input nobody asked about, or you have to argue for it, leave it out. Do not report style, missing validation, different but reasonable choices, or anything that is only a maybe.
Answer with at most two bugs, each on one line: file, the input, what comes out, what should come out. If you found none, answer with exactly: OK";

const LESSON: &str = "The check failed at first and passes now. If this taught you something about THIS project that would prevent the same mistake next time (how its tests run, an unusual rule, a trap in its code), write it as one short sentence. It must still be true after today's fix. If it was only an ordinary slip, reply with exactly: NONE";

pub struct Agent {
    pub cfg: Config,
    pub ws: Workspace,
    pub ui: Ui,
    pub stop: CancellationToken,
    pub chat: Chat,
    planned: bool,
}

pub fn check_command(cfg: &Config, ws: &Workspace) -> Option<String> {
    match cfg.check_for(&ws.root_str()) {
        Some(c) if c.trim().is_empty() || c.eq_ignore_ascii_case("off") => None,
        Some(c) => Some(c.into()),
        None => context::detect_check(&ws.root),
    }
}

impl Agent {
    pub fn new(cfg: Config, ws: Workspace, ui: Ui, stop: CancellationToken, chat: Chat) -> Self { Agent { cfg, ws, ui, stop, chat, planned: false } }

    pub async fn run(&mut self, request: &str, plan: bool) -> Result<(), Fail> {
        let check = check_command(&self.cfg, &self.ws);
        let system = Message::new("system", context::system_prompt(&self.ws, &self.cfg, check.as_deref()));
        match self.chat.messages.first_mut() {
            Some(m) if m.role == "system" => *m = system,
            _ => self.chat.messages.insert(0, system),
        }
        self.ui.status("Finding related files", true);
        let picks = context::related(&self.ws, request);
        if !picks.is_empty() {
            self.ui.emit(json!({"type": "context", "files": picks.iter().map(|p| &p.path).collect::<Vec<_>>()}));
        }
        self.chat.messages.push(Message::new("user", format!("{request}{}", context::note(&picks))).display(request));
        if self.chat.title.trim().is_empty() {
            let t = request.split_whitespace().collect::<Vec<_>>().join(" ");
            self.chat.title = if t.chars().count() > 60 { format!("{}...", head(&t, 60).trim_end()) } else { t };
            self.ui.emit(json!({"type": "title", "title": self.chat.title}));
        }
        self.chat.save();
        let r = match if plan { self.plan().await } else { Ok(true) } {
            Ok(true) => self.work(check, request).await,
            Ok(false) => Ok(()),
            Err(e) => Err(e),
        };
        self.chat.save();
        // Also after a stop or a failure: half a change is when undo matters most.
        let journal = self.ws.journal.lock().unwrap().clone();
        let files = journal.summary();
        if !files.is_empty() {
            journal.save(&self.chat.id);
            self.ui.emit(json!({"type": "changed", "files": files}));
        }
        r
    }

    fn nudge(&mut self, text: &str) {
        self.chat.messages.push(Message::new("user", text).kind("nudge"));
        self.chat.save();
    }

    /// False if the person cancelled at the plan.
    async fn plan(&mut self) -> Result<bool, Fail> {
        for _ in 0..6 {
            self.ui.status("Planning", true);
            let mut msgs = self.fit();
            msgs.push(Message::new("user", PLAN));
            let (id, reply) = self.ask_model(&msgs, None, true).await?;
            let plan = llm::strip_thinking(&reply.content);
            if plan.is_empty() || plan.trim_end_matches('.').eq_ignore_ascii_case("answer") {
                self.ui.emit(json!({"type": "assistantEnd", "id": id, "content": "", "remove": true}));
                return Ok(true);
            }
            self.ui.emit(json!({"type": "assistantEnd", "id": id, "content": plan, "plan": true}));
            self.chat.messages.push(Message::new("assistant", format!("Plan:\n{plan}")).kind("plan"));
            let Answer { ok, note } = self.ui.ask(json!({"kind": "plan"}), &self.stop).await?;
            let note = note.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
            match (ok, note) {
                (true, note) => {
                    self.planned = true;
                    let also = note.map(|n| format!(" Also: {n}")).unwrap_or_default();
                    self.nudge(&format!("Plan approved. Carry it out now, one step at a time, using the tools.{also}"));
                    return Ok(true);
                }
                (false, None) => {
                    self.nudge("The user stopped here. Do not continue this plan.");
                    self.ui.notice("Plan cancelled.");
                    return Ok(false);
                }
                (false, Some(n)) => {
                    self.chat.messages.push(Message::new("user", format!("Change the plan: {n}")).display(n.clone()));
                    self.ui.emit(json!({"type": "userEcho", "text": n}));
                    self.chat.save();
                }
            }
        }
        // Never slide into doing the work on a plan nobody approved.
        self.ui.notice("Still no agreed plan after 6 tries, so nothing was changed. Try asking in a different way.");
        Ok(false)
    }

    async fn work(&mut self, check: Option<String>, request: &str) -> Result<(), Fail> {
        // "Next, let's run the tests." with no tool call: it announced a step and stopped.
        let announces = Regex::new(r"(?i)\b(let'?s|let me|i will|i'll|we will|we'll|next,|now,? (i|we|let)|going to)\b").expect("pattern");
        let tools = tools::definitions(&docs::names());
        let mut quiet = 0; // replies in a row without a tool call
        let mut fixes = 0;
        let mut changed = false; // since the last check
        let mut edited = false; // at any point in this request
        let mut owes_fix = false; // a check failed and nothing has changed since
        let mut code_nudged = false;
        let mut reviewed = false;
        let mut last = String::new();
        let mut same = 0;

        for step in 0..self.cfg.max_steps {
            self.ui.status(if step == 0 { "Thinking" } else { "Working" }, true);
            let msgs = self.fit();
            let (id, reply) = self.ask_model(&msgs, Some(&tools), false).await?;
            let mut content = llm::strip_thinking(&reply.content);
            let mut calls = reply.calls;
            if calls.is_empty() {
                (content, calls) = llm::calls_in_text(&content, tools::NAMES);
            }
            self.ui.emit(json!({"type": "assistantEnd", "id": id, "content": content, "remove": content.is_empty()}));
            let mut m = Message::new("assistant", content.clone());
            m.tool_calls = (!calls.is_empty()).then(|| calls.clone());
            m.thought = Some(reply.thought).filter(|t| !t.trim().is_empty());
            self.chat.messages.push(m);
            self.chat.save();

            if calls.is_empty() {
                quiet += 1;
                if reply.cut && quiet <= 3 {
                    self.nudge("Your reply was cut off because it was too long. Continue in smaller steps, one tool call at a time.");
                    continue;
                }
                if owes_fix && quiet <= 3 {
                    self.nudge("The check is still failing and you have not changed any files since. Apply your fix now: call edit_file (copy old_text exactly from the file; if it matches more than once, add line). Do not just describe or show the code.");
                    continue;
                }
                if !edited && !code_nudged && content.contains("```") && !request.trim_end().ends_with('?') {
                    code_nudged = true;
                    self.nudge("You showed code but did not change any files. If the user asked for a change, apply it now with edit_file or write_file. If they only asked a question, reply with your short final answer and no tool call.");
                    continue;
                }
                let idle_plan = self.planned && !edited;
                let announced = announces.is_match(tail(&content, 300)) || content.trim_end().ends_with(':') || content.is_empty();
                if (announced || idle_plan) && quiet <= 3 {
                    self.nudge(if idle_plan {
                        "Continue with the approved plan. Do the next step now by calling a tool. Don't describe it, do it."
                    } else {
                        "Continue. Do the next step now by calling a tool. Don't describe it, do it. If everything is finished, reply with a short summary only."
                    });
                    continue;
                }
                if let (true, true, Some(cmd)) = (changed, self.cfg.auto_check, check.as_deref()) {
                    changed = false;
                    let (ok, out) = self.check(cmd).await?;
                    if !ok && fixes < self.cfg.max_fix_attempts {
                        fixes += 1;
                        owes_fix = true;
                        quiet = 0;
                        let shown = format!("Check failed, sending the errors back (try {fixes} of {})", self.cfg.max_fix_attempts);
                        self.ui.notice(&shown);
                        self.chat.messages.push(Message::new("user", format!("The check `{cmd}` failed after your changes. Fix the errors below, then check again.\n```\n{out}\n```")).kind("check").display(shown));
                        self.chat.save();
                        continue;
                    }
                    if !ok {
                        self.ui.emit(json!({"type": "error", "text": format!("The check still fails after {fixes} tries at fixing it. Over to you.")}));
                        return Ok(());
                    }
                    if fixes > 0 && self.cfg.learn {
                        self.lesson().await?;
                        fixes = 0;
                    }
                }
                if edited && self.cfg.review && !reviewed {
                    reviewed = true;
                    if let Some(found) = self.second_look(request).await? {
                        quiet = 0;
                        let shown = format!("Second look found something to check:\n{found}");
                        self.ui.notice(&shown);
                        self.chat.messages.push(Message::new("user", format!("A second look at your change raised the points below. It can be wrong. If a point is far-fetched or goes beyond what I asked, skip it without looking into it. Fix the ones that are real. Then finish with a short summary of the whole change.\n{found}")).kind("check").display(shown));
                        self.chat.save();
                        continue;
                    }
                }
                return Ok(());
            }

            quiet = 0;
            for call in &calls {
                if self.stop.is_cancelled() {
                    return Err(Fail::Stopped);
                }
                let sig = format!("{}|{}", call.name, call.arguments);
                same = if sig == last { same + 1 } else { 1 };
                last = sig;
                self.ui.emit(json!({"type": "tool", "id": call.id, "name": call.name, "args": call.arguments, "status": "running"}));
                self.ui.status(&describe(call), true);
                let r = if same >= 3 {
                    tools::Outcome { output: "ERROR: You made this exact call three times in a row. Try a different approach, or finish with a summary.".into(), error: true, summary: "repeated call blocked".into(), changed: false }
                } else {
                    self.ws.run(call, &self.ui, &self.stop).await?
                };
                if r.changed {
                    changed = true;
                    edited = true;
                    owes_fix = false;
                    // Running the same test again after a fix is not going in circles.
                    last.clear();
                }
                self.ui.emit(json!({"type": "tool", "id": call.id, "name": call.name, "status": if r.error { "error" } else { "done" }, "summary": r.summary, "output": clip(&r.output, 1500, 2500)}));
                let mut m = Message::new("tool", clip(&r.output, 6000, 8000));
                m.tool_call_id = Some(call.id.clone());
                m.tool_name = Some(call.name.clone());
                m.summary = Some(r.summary);
                m.is_error = Some(r.error);
                self.chat.messages.push(m);
            }
            self.chat.save();
        }
        self.ui.notice(&format!("Stopped after {} steps. Send \"continue\" to keep going.", self.cfg.max_steps));
        Ok(())
    }

    /// One model call, streamed to the chat. A dropped connection gets two more tries.
    async fn ask_model(&self, msgs: &[Message], tools: Option<&Value>, plan: bool) -> Result<(String, Reply), Fail> {
        let mut attempt = 1;
        loop {
            if self.cfg.backend == "own" {
                engine::start(&self.cfg, &self.stop, |s| self.ui.status(s, true)).await.map_err(|e| if e.is_empty() { Fail::Stopped } else { Fail::Refused(e) })?;
            }
            let id = new_id();
            self.ui.emit(json!({"type": "assistantStart", "id": id, "plan": plan}));
            let (mut thought, mut shown) = (String::new(), Instant::now());
            let r = llm::chat(&self.cfg, msgs, tools, &self.stop, |p| match p {
                Piece::Reading(done) => self.ui.status(&format!("Reading, {:.0}% done", done * 100.0), true),
                Piece::Text(t) => self.ui.emit(json!({"type": "token", "id": id, "text": t})),
                Piece::Thought(t) => {
                    thought.push_str(t);
                    if shown.elapsed() > Duration::from_millis(400) {
                        shown = Instant::now();
                        let line = tail(&thought, 90).split_whitespace().collect::<Vec<_>>().join(" ");
                        self.ui.status(&format!("Thinking: {line}"), true);
                    }
                }
            }).await;
            match r {
                Ok(reply) => {
                    self.ui.emit(json!({"type": "stats", "used": reply.prompt_tokens + reply.reply_tokens, "of": self.cfg.context_tokens, "speed": reply.per_second}));
                    return Ok((id, reply));
                }
                Err(Fail::Dropped(why)) if attempt < 3 => {
                    self.ui.emit(json!({"type": "assistantEnd", "id": id, "content": "", "remove": true}));
                    self.ui.notice(&format!("Lost the model ({}). Trying again.", head(&why, 160)));
                    tokio::select! {
                        _ = self.stop.cancelled() => return Err(Fail::Stopped),
                        _ = tokio::time::sleep(Duration::from_secs(3 * attempt)) => {}
                    }
                    attempt += 1;
                }
                Err(e) => {
                    self.ui.emit(json!({"type": "assistantEnd", "id": id, "content": "", "remove": true}));
                    return Err(e);
                }
            }
        }
    }

    /// The same model with none of the conversation, so it judges the change and not its own reasons for it.
    async fn second_look(&self, request: &str) -> Result<Option<String>, Fail> {
        self.ui.status("Taking a second look", true);
        let (diff, names) = {
            let j = self.ws.journal.lock().unwrap();
            (j.diff(), j.summary())
        };
        if diff.is_empty() {
            return Ok(None);
        }
        let room = (self.cfg.context_tokens as usize).clamp(8000, 40000);
        let mut text = format!("THE REQUEST\n{request}\n\nTHE CHANGE\n{}\n\nTHE FILES NOW\n", clip(&diff, room / 2, room / 6));
        for (path, ..) in names {
            let body = std::fs::read(self.ws.root.join(&path)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            if text.len() + body.len() < room * 2 {
                text.push_str(&format!("=== {path}\n{body}\n"));
            }
        }
        text.push_str("\nThat is everything. Find the bugs the tests missed, or answer OK.");
        let msgs = [Message::new("system", REVIEW), Message::new("user", text)];
        // Without thinking it only guesses, so this step always gets some.
        let cfg = Config { effort: if self.cfg.effort == "off" { "low".into() } else { self.cfg.effort.clone() }, ..self.cfg.clone() };
        let r = match llm::chat(&cfg, &msgs, None, &self.stop, |_| {}).await {
            Ok(r) => llm::strip_thinking(&r.content),
            Err(Fail::Stopped) => return Err(Fail::Stopped),
            // The work itself is done; not getting a second opinion is no reason to call it failed.
            Err(_) => return Ok(None),
        };
        let fine = r.trim().lines().last().unwrap_or("").trim().trim_matches(['.', '*', '`', '"']).eq_ignore_ascii_case("ok") || r.trim().is_empty();
        Ok((!fine).then(|| clip(&r, 1800, 400)))
    }

    async fn lesson(&self) -> Result<(), Fail> {
        self.ui.status("Noting what went wrong", true);
        let mut msgs = self.fit();
        msgs.push(Message::new("user", LESSON).kind("nudge"));
        let t = match llm::chat(&self.cfg, &msgs, None, &self.stop, |_| {}).await {
            Ok(r) => llm::strip_thinking(&r.content),
            Err(Fail::Stopped) => return Err(Fail::Stopped),
            Err(_) => return Ok(()),
        };
        let t = t.trim().trim_start_matches("- ");
        if !t.is_empty() && !t.to_lowercase().starts_with("none") && !t.contains('\n') && t.chars().count() < 260 && self.ws.note(t) {
            self.ui.notice(&format!("Noted for next time: {t}"));
        }
        Ok(())
    }

    async fn check(&self, cmd: &str) -> Result<(bool, String), Stopped> {
        let id = new_id();
        self.ui.emit(json!({"type": "check", "id": id, "command": cmd, "status": "running"}));
        self.ui.status(&format!("Checking: {cmd}"), true);
        let (code, out) = self.ws.shell(cmd, &self.stop).await?;
        self.ui.emit(json!({"type": "check", "id": id, "command": cmd, "status": if code == 0 { "passed" } else { "failed" }, "output": clip(&out, 1500, 3000)}));
        Ok((code == 0, clip(&out, 2000, 6000)))
    }

    /// Fit the conversation into the model's window: old tool output goes first, then whole old turns.
    /// The saved chat is never changed, only what is sent.
    pub fn fit(&self) -> Vec<Message> {
        let mut l = self.chat.messages.clone();
        // About 3 characters a token, with a quarter of the window left for the reply.
        let budget = self.cfg.context_tokens as usize * 9 / 4;
        let size = |l: &[Message]| l.iter().map(|m| m.content.len() + m.thought.as_ref().map_or(0, String::len) + 20 + m.tool_calls.iter().flatten().map(|c| c.arguments.len() + c.name.len()).sum::<usize>()).sum::<usize>();
        // A real request has `display` text and isn't a check result; nudges and checks belong to the turn in progress.
        let asked = |m: &Message| m.role == "user" && m.kind.is_none();
        let current = l.iter().rposition(asked).unwrap_or(0);
        l[..current].iter_mut().for_each(|m| m.thought = None);
        // Cut in big steps. Every cut changes the start of what is sent, and the model then has to read it all again.
        let step = (budget / 4).max(1);
        let budget = size(&l).saturating_sub(size(&l).saturating_sub(budget).div_ceil(step) * step);
        for i in 1..current {
            if size(&l) <= budget {
                break;
            }
            if l[i].role == "tool" && l[i].content.len() > 300 {
                l[i].content = "[older tool output removed to save space]".into();
            }
        }
        while size(&l) > budget {
            let turns: Vec<usize> = l.iter().enumerate().filter(|(_, m)| asked(m)).map(|(i, _)| i).collect();
            if turns.len() < 2 {
                break;
            }
            l.drain(turns[0]..turns[1]);
        }
        for i in 1..l.len().saturating_sub(2) {
            if size(&l) <= budget {
                break;
            }
            if l[i].role == "tool" && l[i].content.len() > 1500 {
                l[i].content = clip(&l[i].content, 500, 900);
            }
        }
        l
    }
}

fn describe(c: &ToolCall) -> String {
    let a: Value = serde_json::from_str(&c.arguments).unwrap_or_default();
    let s = |k: &str| head(a[k].as_str().unwrap_or(""), 90).to_string();
    match c.name.as_str() {
        "read_file" => format!("Reading {}", s("path")),
        "list_files" => "Listing files".into(),
        "search" => format!("Searching for {}", s("pattern")),
        "edit_file" | "write_file" => format!("Changing {}", s("path")),
        "run_command" => format!("Running {}", s("command")),
        "search_docs" => format!("Looking up {}", s("query")),
        n => n.replace('_', " "),
    }
}
