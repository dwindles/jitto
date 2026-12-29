"use strict";

const $ = (s, el = document) => el.querySelector(s);
const $$ = (s, el = document) => [...el.querySelectorAll(s)];
const send = (cmd, data = {}) => window.ipc && window.ipc.postMessage(JSON.stringify({ cmd, ...data }));

const state = {
  settings: {}, project: null, recent: [], running: false, check: null, models: [], title: "",
  streams: new Map(),   // reply id -> { el, raw, timer }
  tools: new Map(),     // tool call id -> its line
  checks: new Map(),
  offers: null, docs: [], docsOffers: null, docsBusy: new Set(),
};

// ------------------------------------------------------------------ markdown

function esc(s) {
  return String(s ?? "").replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

function inline(s) {
  // s is already escaped
  const codes = [];
  s = s.replace(/`([^`]+)`/g, (_, c) => { codes.push(c); return `\u0000${codes.length - 1}\u0000`; });
  s = s.replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>")
       .replace(/(^|[^*])\*([^*\s][^*]*)\*/g, "$1<em>$2</em>")
       .replace(/\[([^\]]+)\]\((https?:[^)\s]+)\)/g, '<a href="$2" target="_blank">$1</a>');
  return s.replace(/\u0000(\d+)\u0000/g, (_, i) => `<code>${codes[+i]}</code>`);
}

function md(src) {
  const lines = String(src ?? "").replace(/\r\n/g, "\n").split("\n");
  let out = "", para = [], list = null;
  const flushPara = () => { if (para.length) { out += `<p>${inline(esc(para.join("\n"))).replace(/\n/g, "<br>")}</p>`; para = []; } };
  const flushList = () => { if (list) { out += `</${list}>`; list = null; } };

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const fence = line.match(/^\s*```\s*([\w#+.-]*)/);
    if (fence) {
      flushPara(); flushList();
      const code = [];
      i++;
      while (i < lines.length && !/^\s*```/.test(lines[i])) code.push(lines[i++]);
      out += `<pre><code>${esc(code.join("\n"))}</code></pre>`;
      continue;
    }
    const h = line.match(/^(#{1,4})\s+(.*)$/);
    if (h) { flushPara(); flushList(); out += `<h${h[1].length}>${inline(esc(h[2]))}</h${h[1].length}>`; continue; }
    if (/^\s*([-*_])\s*\1\s*\1\s*$/.test(line)) { flushPara(); flushList(); out += "<hr>"; continue; }
    const ul = line.match(/^\s*[-*+]\s+(.*)$/);
    const ol = line.match(/^\s*(\d+)[.)]\s+(.*)$/);
    if (ul || ol) {
      flushPara();
      const kind = ul ? "ul" : "ol";
      if (list !== kind) { flushList(); out += ol && +ol[1] > 1 ? `<ol start="${+ol[1]}">` : `<${kind}>`; list = kind; }
      out += `<li>${inline(esc(ul ? ul[1] : ol[2]))}</li>`;
      continue;
    }
    const q = line.match(/^>\s?(.*)$/);
    if (q) { flushPara(); flushList(); out += `<blockquote>${inline(esc(q[1]))}</blockquote>`; continue; }
    if (!line.trim()) { flushPara(); flushList(); continue; }
    if (list && /^\s{2,}\S/.test(line)) { out = out.replace(/<\/li>$/, " " + inline(esc(line.trim())) + "</li>"); continue; }
    flushList();
    para.push(line);
  }
  flushPara(); flushList();
  return out;
}

// ------------------------------------------------------------------ the paper

const log = $("#log"), view = $("#chatView");
let stuck = true;
view.addEventListener("scroll", () => { stuck = nearBottom(); });
new ResizeObserver(() => { if (stuck) scrollDown(true); }).observe(log);

function nearBottom() { return view.scrollHeight - view.scrollTop - view.clientHeight < 120; }
function scrollDown(force) { if (force || nearBottom()) view.scrollTop = view.scrollHeight; }
function add(el, force) {
  const stick = force || nearBottom();
  $(".empty", log)?.remove();
  let to = log;
  if (el.classList.contains("step")) to = log.lastElementChild?.classList.contains("steps") ? log.lastElementChild : log.appendChild(div("steps"));
  to.appendChild(el);
  if (stick) { stuck = true; scrollDown(true); }
  return el;
}
function div(cls, html) { const d = document.createElement("div"); d.className = cls; if (html != null) d.innerHTML = html; return d; }
function who(el, name, show) { const w = document.createElement("span"); w.className = "who" + (show ? " show" : ""); w.textContent = name; el.prepend(w); return el; }

function showEmpty() {
  log.innerHTML = "";
  const e = div("empty"), block = div("block"), p = state.project;
  const row = (text, small, act) => { const b = document.createElement("button"); b.append(text); if (small) { const s = document.createElement("small"); s.textContent = small; b.append(s); } b.onclick = act; block.append(b); };
  const through = state.settings.AutoApproveEdits || state.settings.AutoApproveCommands;
  if (p) {
    e.innerHTML = `<h2>${esc(p.name)}</h2>
      <p>Say what you want changed, or ask how something works. ${through ? "It asks first, except for what you let through in Settings." : "Nothing is changed or run until you say yes."}</p>
      <p>${state.check ? `After editing, it runs <code>${esc(state.check)}</code> and fixes what it broke.` : "It found no tests here, so it can't check its own edits. You can give it a test command in Settings."}</p><h3>Not sure where to start?</h3>`;
    for (const t of ["Explain how this project is laid out", "Look for bugs in the main file", "Write tests for the riskiest part"]) row(t, "", () => { input.value = t; input.focus(); autosize(); });
  } else {
    e.innerHTML = `<img src="logo.webp" alt=""><h2>Open a project</h2>
      <p>Pick a folder with code in it. Jitto reads it, changes it and runs things in it, with a model on this PC. You see every edit and command first.</p><button class="key main">Pick a folder</button>${state.recent.length ? "<h3>Recent</h3>" : ""}`;
    $(".key", e).onclick = () => send("pickProject");
    for (const r of state.recent.slice(0, 7)) row(r.name, r.path, () => send("openProject", { path: r.path }));
  }
  e.append(block);
  log.append(e);
}

function addUser(text) { $$(".changed .key", log).forEach(b => b.remove()); add(who(div("msg user", `<span class="words">${esc(text)}</span>`), "You"), true); }
function addNote(text, err) { add(div("note" + (err ? " err" : ""), esc(text))); }
function addReply(content, plan) { if (content) add(who(div("msg md", md(content)), plan ? "Plan" : "Jitto", plan)); }

function addChanged(files) {
  const el = div("changed", `<ul>${files.map(([p, a, d]) => `<li>${esc(p)}<span>+${+a} -${+d}</span></li>`).join("")}</ul><button class="key">Undo</button>`);
  who(el, "Changed", true);
  $("button", el).onclick = () => state.running ? toast("Stop the current task first") : send("undo");
  add(el);
}

function argsSummary(name, args) {
  let a = {};
  try { a = typeof args === "string" ? JSON.parse(args || "{}") : (args || {}); } catch { }
  switch (name) {
    case "read_file": return a.path + (a.start_line ? `  ${a.start_line}-${a.end_line ?? ""}` : "");
    case "list_files": return "/" + (a.path || "");
    case "search": return `"${a.pattern}"` + (a.glob ? `  in ${a.glob}` : "");
    case "edit_file": case "write_file": return a.path || "";
    case "run_command": return a.command || "";
    case "remember": return a.note || "";
    case "read_memory": return a.name || "";
    case "search_docs": return a.query || "";
    default: return typeof args === "string" ? args : JSON.stringify(args);
  }
}

const toolLabel = { read_file: "Read", list_files: "List", search: "Search", edit_file: "Edit", write_file: "Write", run_command: "Run", remember: "Remember", read_memory: "Memory", search_docs: "Look up" };

function stepCard(map, id, label) {
  let card = map.get(id);
  if (card) return card;
  card = div("step", `<button class="head" aria-expanded="false"><svg viewBox="0 0 10 10" aria-hidden="true"><path d="M3 1l4 4-4 4"/></svg><span class="kind"></span><span class="sum"></span><span class="st"></span></button><div class="body"><pre class="args"></pre><pre class="out"></pre></div>`);
  $(".kind", card).textContent = label;
  $(".head", card).onclick = () => openStep(card, !card.classList.contains("open"));
  map.set(id, card);
  return add(card);
}
/** Words at the end of a step's line. */
function mark(st, text) { st.textContent = text; st.closest(".step").classList.toggle("busy", text === "running"); }
function openStep(card, on) { card.classList.toggle("open", on); $(".head", card).setAttribute("aria-expanded", on); }

function toolCard(t) {
  const card = stepCard(state.tools, t.id, toolLabel[t.name] || t.name);
  if (t.args != null) {
    $(".sum", card).textContent = argsSummary(t.name, t.args);
    // Edits and commands are shown in full on their slip; repeat the raw request only for the rest.
    let a = {};
    try { a = JSON.parse(t.args); } catch { }
    const raw = $(".args", card);
    if (raw) raw.textContent = t.name === "write_file" ? String(a.content ?? "").slice(0, 4000) : t.name === "edit_file" ? `- ${a.old_text ?? ""}\n+ ${a.new_text ?? ""}`.slice(0, 4000) : "";
  }
  if (t.status) {
    const st = $(".st", card), sum = t.summary || "";
    st.className = "st " + (sum === "not allowed" ? "" : t.status);
    // Summaries look like "path  details"; the path is already on the line.
    mark(st, t.status === "running" || t.status === "stopped" ? t.status : sum.split("  ").pop() || t.status);
    st.title = sum;
  }
  if (t.output != null) $(".out", card).textContent = t.output;
}

function checkCard(c) {
  const card = stepCard(state.checks, c.id, "Check");
  $(".sum", card).textContent = c.command;
  $(".st", card).className = "st " + c.status;
  mark($(".st", card), c.status);
  if (c.output != null) $(".out", card).textContent = c.output || "It printed nothing.";
  if (c.status === "failed") openStep(card, true);
}

function diffTable(rows) {
  let html = "<table>";
  for (const [k, text, o, n] of rows) {
    if (k === "@") { html += `<tr class="h"><td class="n"></td><td class="n"></td><td class="c">${esc(text)}</td></tr>`; continue; }
    const cls = k === "+" ? "a" : k === "-" ? "d" : "";
    const sign = k === " " ? " " : k;
    html += `<tr class="${cls}"><td class="n">${o ?? ""}</td><td class="n">${n ?? ""}</td><td class="c">${sign} ${esc(text)}</td></tr>`;
  }
  return html + "</table>";
}

function approvalCard(a) {
  const plan = a.kind === "plan", cmd = a.kind === "command";
  const title = plan ? "Go ahead with this plan?" : cmd ? "Run this command?" : `${a.verb} ${a.path}?`;
  const card = div("slip", `<div class="ttl"><span class="q"></span>${a.kind === "edit" ? `<span class="n">+${+a.add} -${+a.del}</span>` : ""}<span class="result"></span></div>
    ${a.risk ? `<p class="risk">Careful: this ${esc(a.risk)}.</p>` : ""}
    ${cmd ? `<div class="cmd">${esc(a.command)}</div>` : ""}
    ${a.kind === "edit" ? `<div class="diff" tabindex="0">${diffTable(a.diff)}</div>` : ""}
    ${a.more ? `<p class="risk">${+a.more} more lines aren't shown here.</p>` : ""}
    <div class="acts"><button class="ok key main">${plan ? "Go ahead" : cmd ? "Run it" : "Save it"}</button>
      <button class="no key">${plan ? "Drop it" : "Don't"}</button>
      <input class="say" aria-label="Note" placeholder="${plan ? "or say what to change" : "or say what to do instead"}"></div>`);
  $(".q", card).textContent = title;
  who(card, "Your call");
  // Nothing is running yet, so don't let the line above say so.
  const step = plan ? null : $$(".step .st.running", log).pop();
  if (step) mark(step, "waiting");
  const say = $(".say", card);
  const done = (ok, label) => {
    if (card.classList.contains("answered")) return;
    const note = say.value.trim();
    send("answer", { id: a.id, ok, note: note || null });
    input.focus();
    if (step) {
      // The line above already says what this was, so the card goes and the line keeps the change.
      const diff = $(".diff", card), line = step.closest(".step");
      if (diff) $(".args", line).replaceWith(diff);
      if (ok) mark(step, "running");
      card.remove();
      if (note) addUser(note);
      return;
    }
    card.classList.add("answered");
    $(".q", card).textContent = title.replace(/\?$/, "");
    $(".result", card).textContent = label;
    $(".who", card).textContent = "You";
  };
  $(".ok", card).onclick = () => done(true, plan ? "approved" : cmd ? "allowed" : "saved");
  $(".no", card).onclick = () => done(false, say.value.trim() ? "asked for something else" : plan ? "dropped" : "not allowed");
  say.onkeydown = e => { if (e.key === "Enter" && say.value.trim()) { e.preventDefault(); $(".no", card).click(); } };
  // With a note typed, "yes" would be misleading: the note says to do something else.
  say.oninput = () => { $(".ok", card).disabled = !plan && !!say.value.trim(); $(".no", card).textContent = say.value.trim() ? "Send that" : plan ? "Drop it" : "Don't"; };
  add(card, true);
  // Risky ones don't get the keyboard, so a stray Enter can't say yes.
  if (!a.risk) $(".ok", card).focus({ preventScroll: true });
}

function renderChat(items, changed) {
  log.innerHTML = "";
  state.tools.clear(); state.checks.clear(); state.streams.clear();
  if (!items.length) return showEmpty();
  for (const it of items) {
    if (it.kind === "user") addUser(it.text);
    else if (it.kind === "assistant") addReply(it.content, it.plan);
    else if (it.kind === "tool") toolCard(it);
    else if (it.kind === "notice") addNote(it.text);
  }
  if (changed) addChanged(changed);
  scrollDown(true);
}

// ------------------------------------------------------------------ replies as they are written

function streamStart(id, plan) {
  const el = div("msg typing", `<div class="md"></div>`);
  who(el, plan ? "Plan" : "Jitto", plan);
  state.streams.set(id, { el, raw: "", timer: 0 });
  add(el);
}

function streamToken(id, text) {
  const s = state.streams.get(id);
  if (!s) return;
  s.raw += text;
  if (!s.timer) s.timer = setTimeout(() => {
    s.timer = 0;
    const stick = nearBottom();
    // Hide raw tool-call JSON that small models write as text.
    const shown = s.raw.replace(/<tool_call>[\s\S]*?(<\/tool_call>|$)/g, "").replace(/<think>[\s\S]*?(<\/think>|$)/g, "");
    $(".md", s.el).innerHTML = md(shown);
    if (stick) scrollDown(true);
  }, 60);
}

function streamEnd(id, content, remove, plan) {
  const s = state.streams.get(id);
  if (!s) return;
  clearTimeout(s.timer);
  state.streams.delete(id);
  if (remove || !content) { s.el.remove(); return; }
  s.el.classList.remove("typing");
  $(".md", s.el).innerHTML = md(content);
}

// ------------------------------------------------------------------ the look: every colour comes from the picture

const plainLook = { Picture: "blossom", MatchPicture: true, Accent: "#cf2f77", Behind: false, Blur: 20, Dark: 30, Panels: 92, Corners: 5, Font: "Trebuchet MS", CodeFont: "Cascadia Mono", TextSize: 15, Chats: "left" };
// These are chosen by eye: the window's tint, then the button.
const known = { blossom: [[62, 140, 168], [207, 47, 119]], eye: [[88, 108, 134], [190, 60, 92]], "eye-night": [[92, 98, 150], [118, 98, 226]] };
const look = () => ({ ...plainLook, ...state.settings.Look });
const night = matchMedia("(prefers-color-scheme: dark)");
function coverOf() {
  const at = state.project?.path.toLowerCase(), all = state.settings.Covers || {};
  return at ? all[Object.keys(all).find(k => k.toLowerCase() === at)] : undefined;
}
const builtIn = ["blossom", "eye", "eye-night"];
const picture = () => coverOf() || look().Picture;
const picUrl = p => p === "none" ? "" : builtIn.includes(p) ? p + ".webp" : "pictures/" + p;

const lum = c => { const [r, g, b] = c.map(v => (v /= 255) <= .03928 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4); return .2126 * r + .7152 * g + .0722 * b; };
const apart = (a, b) => { const x = lum(a), y = lum(b); return (Math.max(x, y) + .05) / (Math.min(x, y) + .05); };
const css = (c, a = 1) => `rgb(${c.map(Math.round).join(" ")} / ${a})`;
const fromHex = h => [1, 3, 5].map(i => parseInt(h.slice(i, i + 2), 16));
function hsl([r, g, b]) {
  r /= 255; g /= 255; b /= 255;
  const max = Math.max(r, g, b), min = Math.min(r, g, b), d = max - min, l = (max + min) / 2;
  const h = !d ? 0 : max === r ? ((g - b) / d + 6) % 6 : max === g ? (b - r) / d + 2 : (r - g) / d + 4;
  return [h * 60, d ? d / (1 - Math.abs(2 * l - 1)) : 0, l];
}
function rgb(h, s, l) {
  const f = n => { const k = (n + h / 30) % 12; return 255 * (l - s * Math.min(l, 1 - l) * Math.max(-1, Math.min(k - 3, 9 - k, 1))); };
  return [f(0), f(8), f(4)];
}
const clamp = (v, a, b) => Math.min(b, Math.max(a, v));

/** The strongest colour in a picture, and its overall tint. */
function readPicture(img) {
  const c = document.createElement("canvas"), n = c.width = c.height = 48, x = c.getContext("2d", { willReadFrequently: true });
  x.drawImage(img, 0, 0, n, n);
  const d = x.getImageData(0, 0, n, n).data, bins = Array.from({ length: 18 }, () => [0, 0, 0, 0]), all = [0, 0, 0];
  for (let i = 0; i < d.length; i += 4) {
    const p = [d[i], d[i + 1], d[i + 2]], [h, s, l] = hsl(p), w = (s * (1 - Math.abs(2 * l - 1))) ** 1.5, b = bins[Math.floor(h / 20) % 18];
    p.forEach((v, k) => { b[k] += v * w; all[k] += v; });
    b[3] += w;
  }
  const top = bins.reduce((a, b) => b[3] > a[3] ? b : a);
  return { tint: all.map(v => v / (n * n)), accent: top[3] > n * n * .004 ? top.slice(0, 3).map(v => v / top[3]) : null };
}

const pictures = new Map();
function loadPicture(name) {
  const url = picUrl(name);
  if (!url) return Promise.resolve(null);
  if (!pictures.has(url)) pictures.set(url, new Promise(done => {
    const img = new Image();
    img.onload = () => done({ img, ...(known[name] ? { tint: known[name][0], accent: known[name][1] } : readPicture(img)) });
    img.onerror = () => { pictures.delete(url); done(null); };
    img.src = url;
  }));
  return pictures.get(url);
}

let painting = 0;
async function paint() {
  const turn = ++painting, l = look(), name = picture(), pic = await loadPicture(name);
  if (turn !== painting) return;
  const p = state.settings.Paper, dark = p === "night" || (p !== "day" && night.matches), root = document.documentElement;
  const own = fromHex(l.Accent), [th, ts] = hsl(pic ? pic.tint : own), s0 = Math.min(ts, .34);
  const tone = (n, d) => rgb(th, dark ? s0 : s0 * .8, dark ? n : d), side = tone(.105, .885), page = tone(.145, .975), raise = tone(.205, .92);
  let [h, s, v] = hsl(l.MatchPicture && pic?.accent || own);
  if (l.MatchPicture && pic?.accent && !known[name]) { s = clamp(s, .45, .8); v = clamp(v, .4, .6); }
  let accent = rgb(h, s, v);
  const white = [255, 255, 255], black = [16, 14, 14], onWhite = apart(accent, white) >= 3;
  while (onWhite && apart(accent, white) < 4.6) accent = rgb(h, s, v -= .01);
  let t = v;
  while (apart(rgb(h, s, t), raise) < 5 && t > 0 && t < 1) t += dark ? .01 : -.01;
  root.dataset.paper = dark ? "night" : "day";
  const set = (k, x) => root.style.setProperty("--" + k, x), show = !!pic && l.Behind;
  set("side", css(side)); set("page-solid", css(page)); set("page", css(page, show ? l.Panels / 100 : 1)); set("raise", css(raise)); set("line", css(tone(.31, .74))); set("pick", css(tone(.205, .8))); set("field", css(tone(.105, .995)));
  set("text", css(rgb(dark ? 46 : th, dark ? .3 : .3, dark ? .94 : .1))); set("soft", css(tone(.79, .3)));
  set("accent", css(accent)); set("link", css(rgb(h, s, t))); set("on-accent", css(onWhite ? white : black));
  set("r", l.Corners + "px"); set("font", JSON.stringify(l.Font)); set("code", JSON.stringify(l.CodeFont)); set("size", l.TextSize + "px");
  document.body.classList.toggle("chats-right", l.Chats === "right");
  $("#wash").hidden = !show;
  if (show) wash(pic.img, side, l, dark);
}
function wash(img, base, l, dark) {
  const c = $("#wash"), wide = l.Blur > 15 ? 480 : innerWidth, tall = Math.max(1, Math.round(wide * innerHeight / Math.max(1, innerWidth)));
  c.width = wide; c.height = tall;
  const x = c.getContext("2d", { willReadFrequently: true });
  x.fillStyle = css(base);
  x.fillRect(0, 0, wide, tall);
  if (!img) return;
  const soft = l.Blur / 100 * wide * .09, k = Math.max((wide + soft * 4) / img.width, (tall + soft * 4) / img.height);
  x.filter = soft ? `blur(${soft}px)` : "none";
  x.drawImage(img, (wide - img.width * k) / 2, (tall - img.height * k) / 2, img.width * k, img.height * k);
  x.filter = "none";
  // Hold the light back (or, by day, the dark) so words typed on it can be read, then fade it as asked.
  const all = x.getImageData(0, 0, wide, tall), d = all.data, fade = l.Dark / 100;
  for (let i = 0; i < d.length; i += 4) {
    const v = (d[i] * .3 + d[i + 1] * .59 + d[i + 2] * .11) / 255, k = dark ? .335 * (1 - Math.exp(-2.2 * v)) / .889 / Math.max(v, .01) : 0;
    for (let c = 0; c < 3; c++) {
      const y = dark ? Math.min(d[i + c] * k, 104) : 255 - (255 - d[i + c]) * .33;
      d[i + c] = y * (1 - fade) + base[c] * fade;
    }
  }
  x.putImageData(all, 0, 0);
}
night.onchange = paint;
let resized = 0;
window.addEventListener("resize", () => { cancelAnimationFrame(resized); resized = requestAnimationFrame(() => { const p = pictures.get(picUrl(picture())); if (p && look().Behind) paint(); }); });

// ------------------------------------------------------------------ from the app

window.jittoRecv = m => {
  switch (m.type) {
    case "init":
      state.settings = m.settings; state.recent = m.recent; state.project = m.project;
      $("#ver").textContent = m.version || "";
      $("#plan").checked = !!m.settings.PlanFirst;
      renderProject(); paint();
      break;
    case "settings": state.settings = m.settings; $("#plan").checked = !!m.settings.PlanFirst; paint(); if (inSettings()) fillSettings(); break;
    case "check-config":
      state.check = m.command; state.checkSource = m.source; state.checkDetected = m.detected;
      $("#checkInfo").textContent = m.command && state.settings.AutoCheck ? "Runs " + m.command + " after" : "";
      if ($(".empty", log)) showEmpty();
      break;
    case "chats": renderChats(m.items, m.current); break;
    case "chat": $("#held").hidden = true; state.title = m.title; titled(); renderChat(m.items, m.changed); break;
    case "title":
      state.title = m.title; titled();
      if (!$("#chats .on")) {
        $("#chats p")?.remove();
        const row = div("chat on", `<span class="t"></span>`);
        $(".t", row).textContent = m.title;
        $("#chats").prepend(row);
      }
      break;
    case "models": renderModels(m); break;
    case "running": setRunning(m.on); break;
    case "status": setStatus(m.text, m.busy); break;
    case "context": if (m.files?.length) add(div("note", "Looked at first: " + m.files.map(esc).join(", "))); break;
    case "userEcho": addUser(m.text); break;
    case "assistantStart": streamStart(m.id, m.plan); break;
    case "token": streamToken(m.id, m.text); break;
    case "assistantEnd": streamEnd(m.id, m.content, m.remove, m.plan); break;
    case "tool": toolCard(m); break;
    case "check": checkCard(m); break;
    case "approval": closeSettings(); approvalCard(m); break;
    case "changed": addChanged(m.files); break;
    case "undone":
      $$(".changed .key", log).forEach(b => b.remove());
      if (m.done.length) addNote("Put back: " + m.done.join(", "));
      if (m.left.length) addNote("Left alone, because you changed them since: " + m.left.join(", "), true);
      break;
    case "notice": addNote(m.text); break;
    case "error": addNote(m.text, true); break;
    case "toast": toast(m.text); break;
    case "stats":
      if (!m.used) break;
      // Only worth a mention once it's filling up.
      const full = Math.min(100, Math.round(m.used / m.of * 100));
      $("#held").hidden = full < 60;
      $("#held").textContent = `Memory ${full}% full`;
      $("#held").title = "A new chat starts with an empty memory";
      break;
    case "window": document.body.classList.toggle("max", m.max); break;
    case "offers": state.offers = m; renderOffers(); break;
    case "getting": getting(m); break;
    case "got": got(m); break;
    case "docs": state.docs = m.items; state.docsBusy.clear(); renderDocs(); break;
    case "docsOffers": state.docsOffers = m.items; renderDocs(); break;
    case "docsError": state.docsBusy.clear(); state.docsError = m.text; renderDocs(); break;
    case "fonts": state.fonts = m.items; fillLook(); break;
    case "notes": $("#notes").value = m.text; break;
  }
};

// ------------------------------------------------------------------ top rail

function titled() { $("#title").textContent = inSettings() ? "" : state.title || ""; $("#title").title = state.title || ""; }
$("#winMin").onclick = () => send("winMin");
$("#winMax").onclick = () => send("winMax");
$("#winClose").onclick = () => send("winClose");
$("#grip").onmousedown = e => { if (!e.button) send("winTop"); };

function shut() { $$(".sheet").forEach(s => { s.hidden = true; s.previousElementSibling.setAttribute("aria-expanded", false); }); }
function menu(btn, box, fill) {
  btn.onclick = e => {
    e.stopPropagation();
    const open = box.hidden;
    shut();
    if (!open) return;
    fill(box);
    btn.setAttribute("aria-expanded", true);
    box.hidden = false;
    $("button", box)?.focus({ focusVisible: false });
  };
  box.onkeydown = e => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    e.preventDefault();
    const all = $$("button", box), i = all.indexOf(document.activeElement);
    all[(i + (e.key === "ArrowDown" ? 1 : all.length - 1)) % all.length].focus();
  };
}
function choice(box, text, small, act, on) {
  const b = document.createElement("button");
  b.textContent = text;
  if (on) b.className = "on";
  if (small) { const s = document.createElement("small"); s.textContent = small; b.appendChild(s); }
  b.onclick = act;
  box.appendChild(b);
}
document.addEventListener("click", () => shut());
window.addEventListener("blur", () => shut());

menu($("#projectBtn"), $("#projMenu"), box => {
  box.innerHTML = "";
  choice(box, "Open a folder", "", () => send("pickProject"));
  if (state.project) choice(box, "Show in Explorer", "", () => send("openFolder"));
  const others = state.recent.filter(r => r.path.toLowerCase() !== state.project?.path.toLowerCase()).slice(0, 8);
  if (others.length) box.appendChild(document.createElement("hr"));
  for (const r of others) choice(box, r.name, r.path, () => send("openProject", { path: r.path }));
});

menu($("#modelBtn"), $("#modelMenu"), box => {
  box.innerHTML = "";
  for (const m of state.models) choice(box, m, "", () => { state.model = m; $("#mname").textContent = m; send("setModel", { model: m }); send("refreshModels"); }, m === state.model);
  if (state.models.length) box.appendChild(document.createElement("hr"));
  choice(box, "Get another model", "", () => openSettings("models"));
  choice(box, "Look again", "", () => send("refreshModels"));
});

function renderProject() {
  const p = state.project;
  $("#pname").textContent = p ? p.name : "Open a project";
  $("#projectBtn").title = p ? p.path : "";
  input.disabled = $("#send").disabled = !p;
  input.placeholder = p ? "What should it do?" : "Open a project first";
}

function renderModels(m) {
  state.models = m.items; state.model = m.current;
  $("#mname").textContent = m.items.length || !m.own ? m.current || "Pick a model" : "No model yet";
  $("#warn").hidden = !m.error;
  $("#warn").textContent = m.error || "";
  // Nothing works without a model, so a new copy starts at the list of them.
  if (m.own && !m.items.length && !state.welcomed) { state.welcomed = true; openSettings("models"); }
}

// ------------------------------------------------------------------ left side

function renderChats(items, current) {
  const box = $("#chats");
  box.innerHTML = !state.project || items.length ? "" : "<p>Chats about this project will be kept here.</p>";
  for (const c of items) {
    const el = div("chat" + (c.id === current ? " on" : ""), `<button class="t"></button><button class="x">Delete</button>`);
    const t = $(".t", el), x = $(".x", el);
    t.textContent = c.title;
    t.title = c.title + "\n" + new Date(c.updated).toLocaleString();
    t.onclick = () => state.running ? toast("Stop the current task first") : send("openChat", { id: c.id });
    x.onclick = () => {
      if (state.running) return toast("Stop the current task first");
      if (x.classList.contains("sure")) return send("deleteChat", { id: c.id });
      x.classList.add("sure"); x.textContent = "Really?";
      setTimeout(() => { x.classList.remove("sure"); x.textContent = "Delete"; }, 2500);
    };
    box.appendChild(el);
  }
}
function newChat() { if (state.running) return toast("Stop the current task first"); send("newChat"); closeSettings(); input.focus(); }
$("#newChat").onclick = newChat;

// ------------------------------------------------------------------ console

let began = 0, ticking = 0;
function setStatus(text, busy) { $("#status").textContent = busy ? text : ""; }
function tick() { const s = Math.floor((Date.now() - began) / 1000); $("#clock").textContent = `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`; }
function setRunning(on) {
  state.running = on;
  const b = $("#send");
  b.textContent = on ? "Stop" : "Send";
  b.classList.toggle("stop", on);
  $("#newChat").disabled = on;
  clearInterval(ticking);
  $("#now").hidden = !on;
  if (on) { began = Date.now(); tick(); ticking = setInterval(tick, 1000); }
  else {
    for (const s of state.streams.values()) s.el.classList.remove("typing");
    // A question nobody can answer any more shouldn't look like one that is waiting.
    $$(".slip:not(.answered)", log).forEach(c => c.remove());
    $$(".step .st", log).forEach(s => { if (s.textContent === "waiting" || s.textContent === "running") mark(s, "stopped"); });
    setStatus();
    if (!inSettings()) input.focus();
  }
}

const input = $("#input");
function autosize() { input.style.height = "auto"; input.style.height = Math.min(input.scrollHeight + 4, 240) + "px"; }
input.addEventListener("input", autosize);
input.addEventListener("keydown", e => { if (e.key === "Enter" && !e.shiftKey && !e.isComposing) { e.preventDefault(); if (!state.running) submit(); } });
document.addEventListener("keydown", e => {
  if (e.key === "Escape") {
    if ($$(".sheet").some(s => !s.hidden)) shut();
    else if (inSettings()) closeSettings();
    else if (state.running) send("stop");
  }
  if (e.ctrlKey && e.key === "n") { e.preventDefault(); newChat(); }
  if (e.ctrlKey && e.key === ",") { e.preventDefault(); inSettings() ? closeSettings() : openSettings(); }
});

function submit() {
  if (state.running) return send("stop");
  const text = input.value.trim();
  if (!text || !state.project) return;
  if (!state.model) return openSettings("models");
  addUser(text);
  send("send", { text, plan: $("#plan").checked });
  input.value = "";
  autosize();
}
$("#send").onclick = submit;
$("#plan").onchange = e => { state.settings.PlanFirst = e.target.checked; send("setPlan", { on: e.target.checked }); };

// ------------------------------------------------------------------ settings: every change is saved as it is made

const fields = ["OllamaUrl", "OpenAiUrl", "ContextTokens", "Temperature", "MaxFixAttempts", "MaxSteps", "CommandTimeoutSeconds", "ClaudeMemoryRoot", "Personality"];
const flips = ["PlanFirst", "AutoCheck", "Review", "Learn", "AutoApproveEdits", "AutoApproveCommands", "UseClaudeMemory"];
const inSettings = () => !$("#settingsView").hidden;

function openSettings(sec) {
  sec = sec || state.sec || "look";
  state.sec = sec;
  $("#chatView").hidden = $("#desk").hidden = $("#chatSide").hidden = true;
  $("#settingsView").hidden = $("#setSide").hidden = false;
  $("#settingsBtn").classList.add("on");
  $$("#sections button").forEach(b => b.classList.toggle("on", b.dataset.sec === sec));
  $$(".form").forEach(f => f.hidden = f.dataset.sec !== sec);
  $("#settingsView").scrollTop = 0;
  titled(); fillSettings();
  if (sec === "look" && !state.fonts) send("getFonts");
  if (sec === "models") askOffers();
  if (sec === "docs") { state.docsError = ""; send("getDocs"); if (!state.docsOffers) send("docsOffers"); }
  if (sec === "notes") send("getNotes");
}
function closeSettings() {
  if (!inSettings()) return;
  $("#settingsView").hidden = $("#setSide").hidden = true;
  $("#chatView").hidden = $("#desk").hidden = $("#chatSide").hidden = false;
  $("#settingsBtn").classList.remove("on");
  if (stuck) scrollDown(true);
  titled(); autosize();
  if ($(".empty", log)) showEmpty();
}
$("#settingsBtn").onclick = () => inSettings() ? closeSettings() : openSettings();
$("#backBtn").onclick = closeSettings;
$$("#sections button").forEach(b => b.onclick = () => openSettings(b.dataset.sec));

function fillSettings() {
  const s = state.settings;
  for (const f of fields) if (document.activeElement !== $("#" + f)) $("#" + f).value = s[f] ?? "";
  for (const c of flips) $("#" + c).checked = !!s[c];
  fillLook();
  $$(".pick[data-k]").forEach(p => $$("button", p).forEach(b => { b.classList.toggle("on", b.dataset.v === s[p.dataset.k]); b.setAttribute("aria-pressed", b.dataset.v === s[p.dataset.k]); }));
  $$("[data-for]").forEach(f => f.hidden = !f.dataset.for.split(" ").includes(s.Backend));
  const cc = $("#checkCmd");
  cc.disabled = $("#notes").disabled = !state.project;
  if (document.activeElement !== cc) cc.value = state.checkSource === "custom" ? state.check : state.checkSource === "off" ? "off" : "";
  cc.placeholder = state.checkDetected || "None found";
  $("#checkHelp").textContent = state.project ? "For this project. Leave it empty to use the one it found, or type off for none." : "Open a project to set this.";
  $("#notesHelp").textContent = state.project ? "It reads these before every request. Change or delete anything that's wrong." : "Open a project to see its notes.";
}
function saveSettings() { send("saveSettings", { settings: state.settings, check: $("#checkCmd").value.trim() }); }
for (const f of fields) $("#" + f).onchange = e => { const el = e.target; if (el.type === "number" && el.value === "") return fillSettings(); state.settings[f] = el.type === "number" ? Number(el.value) : el.value; saveSettings(); };
for (const c of flips) $("#" + c).onchange = e => { state.settings[c] = e.target.checked; saveSettings(); };
$$(".pick[data-k] button").forEach(b => b.onclick = () => { state.settings[b.parentNode.dataset.k] = b.dataset.v; paint(); saveSettings(); });
$("#checkCmd").onchange = saveSettings;
$("#notes").onchange = e => { send("saveNotes", { text: e.target.value }); toast("Saved"); };
$("#pickModels").onclick = () => send("pickModels");
$("#openModels").onclick = () => send("openModels");
$("#openLicences").onclick = () => send("openLicences");
$("#openData").onclick = () => send("openData");

// ---- the look

const swatches = ["#cf2f77", "#c8553d", "#d99a2b", "#4f9d69", "#3f8fb8", "#8b7cf7", "#8a8f98"];
for (const c of swatches) {
  const b = document.createElement("button");
  b.style.setProperty("--c", c); b.dataset.c = c; b.setAttribute("aria-label", "Use " + c);
  b.onclick = () => setLook({ Accent: c }, true);
  $("#swatches").append(b);
}
function setLook(some, save) { state.settings.Look = { ...look(), ...some }; paint(); fillLook(); if (save) saveSettings(); }
function fillLook() {
  const l = look(), mine = coverOf(), now = picture(), only = $("#only");
  for (const el of $$("[data-look]")) {
    const k = el.id || el.dataset.look, v = l[k];
    if (el.type === "checkbox") el.checked = v;
    else if (el.tagName === "SELECT") {
      const all = (state.fonts || []).filter(f => k === "Font" || /mono|code|consol|courier|fixed|typewriter|terminal/i.test(f));
      if (!all.includes(v)) all.unshift(v);
      if (el.options.length !== all.length) el.replaceChildren(...all.map(f => new Option(f, f)));
      el.value = v;
    } else if (el.classList.contains("pick")) $$("button", el).forEach(b => { b.classList.toggle("on", b.dataset.v === v); b.setAttribute("aria-pressed", b.dataset.v === v); });
    else { el.value = v; }
  }
  $$("[data-behind]").forEach(f => f.hidden = !l.Behind || now === "none");
  $("#Behind").disabled = now === "none";
  $("#accentRow").hidden = l.MatchPicture && now !== "none";
  $$("#swatches button").forEach(b => b.classList.toggle("on", b.dataset.c === l.Accent));
  only.checked = !!mine; only.disabled = !state.project;
  $("#onlyHelp").textContent = state.project ? `Gives ${state.project.name} its own picture, so you can tell your projects apart.` : "Open a project to give it its own picture.";
  const box = $("#pics");
  box.innerHTML = "";
  const tile = (name, label, act) => {
    const b = document.createElement("button"), shot = div("shot"), url = name && picUrl(name);
    if (url) { const i = new Image(); i.src = url; i.alt = ""; shot.append(i); shot.classList.add("has"); } else shot.textContent = name ? "None" : "Choose";
    b.append(shot, label); b.classList.toggle("on", name === now); b.setAttribute("aria-pressed", name === now);
    b.onclick = act || (() => send("setPicture", { name, project: only.checked }));
    box.append(b);
  };
  tile("blossom", "Blossom"); tile("eye", "Eye"); tile("eye-night", "Eye at night");
  if (now !== "none" && !builtIn.includes(now)) tile(now, "Yours");
  tile("", "Your own", () => send("pickPicture", { project: only.checked }));
  tile("none", "No picture");
}
for (const el of $$("[data-look]")) {
  if (el.classList.contains("pick")) { $$("button", el).forEach(b => b.onclick = () => setLook({ [el.dataset.look]: b.dataset.v }, true)); continue; }
  const read = () => el.type === "checkbox" ? el.checked : el.type === "range" ? Number(el.value) : el.value;
  if (el.type === "range" || el.type === "color") el.oninput = () => { state.settings.Look = { ...look(), [el.id]: read() }; paint(); };
  el.onchange = () => setLook({ [el.id]: read() }, true);
}
$("#only").onchange = e => e.target.checked ? send("setPicture", { name: picture(), project: true }) : send("clearCover");
$("#resetLook").onclick = () => { state.settings.Look = { ...plainLook }; state.settings.Paper = "auto"; saveSettings(); send("setPicture", { name: "blossom" }); if (coverOf()) send("clearCover"); };

// ---- models to get

const gb = n => n >= 1e9 ? (n / 1e9).toFixed(1) + " GB" : Math.max(1, Math.round(n / 1e6)) + " MB";
function renderOffers() {
  const o = state.offers, pc = o.pc, first = !o.here.length;
  $("#modelsHead").textContent = first ? "Pick a model to start" : "Models";
  $("#pcLine").textContent = `The model is the part that thinks. ${first ? "You need one, and it only has to be downloaded once. " : ""}This PC has ${pc.ram} GB of memory${pc.card ? `. Its graphics card, ${pc.card}, has ${pc.vram} GB more` : ""}.`;
  $("#modelsPath").textContent = first ? "Got models already? Any .gguf file made for llama.cpp works." : `${pc.folder}, ${gb(pc.free)} free`;
  $("#getHead").hidden = first;
  $("#getLine").textContent = `${first ? "" : "You only need these if you want a different one. "}Most are abliterated: their habit of refusing was taken out, so they do what they're asked, even when they shouldn't. The official ones are how their makers released them.`;
  $("#engineGone").innerHTML = o.engine ? "" : `<p class="note err">The engine folder is missing, so models can't run. Unpack Jitto again and keep everything together.</p>`;
  const here = $("#here"), box = $("#offers");
  here.innerHTML = box.innerHTML = "";
  for (const m of [...o.here].sort((a, b) => (b.name === state.model) - (a.name === state.model) || b.bytes - a.bytes)) {
    const el = div("item thin", `<div><h4></h4><p>${gb(m.bytes)}</p></div>`), on = m.name === state.model && state.settings.Backend === "own";
    $("h4", el).textContent = m.name;
    if (on) el.append(div("using", "In use"));
    else {
      const b = document.createElement("button");
      b.className = "key"; b.textContent = "Use this";
      b.onclick = () => { state.model = m.name; $("#mname").textContent = m.name; if (state.settings.Backend !== "own") { state.settings.Backend = "own"; saveSettings(); } send("setModel", { model: m.name }); renderOffers(); toast("Used from the next message on"); };
      el.append(b);
    }
    here.append(el);
  }
  fillSpecs(pc);
  // Someone with models already isn't told to fetch what they have.
  const got = i => o.here.some(m => m.name.toLowerCase().includes(i.name.split(/,| \(/)[0].toLowerCase().replaceAll(" ", "-")));
  // Best first when it fits. What doesn't is put away behind a button, smallest first.
  const ok = i => i.runs && i.room || o.busy === i.id, fit = o.items.filter(ok), rest = o.items.filter(i => !ok(i)).sort((a, b) => a.needs - b.needs);
  fit.sort((a, b) => b.best - a.best || (b.id === o.busy) - (a.id === o.busy));
  if (!fit.length) box.append(div("", rest.some(i => i.runs) ? "There isn't enough free space for any of these. Clear some, or keep models on another drive." : `None of these would run on that. The smallest needs ${rest[0].needs} GB, counting the graphics card.`));
  // Say so when only the free space is in the way of a better one.
  const better = o.items.find(i => i.best || i.runs && !i.room);
  if (fit.length && better && !better.best) box.append(div("", `${better.name} would be better and ${otherPc() ? "that" : "this"} PC could run it, but it takes ${gb(better.bytes + 1e9)} of free space.`));
  for (const i of [...fit, ...(state.allOffers ? rest : [])]) {
    const have = o.have.includes(i.model), el = div("item", `<div><h4>${esc(i.name)}${i.best ? `<span class="best">${otherPc() ? "Best for that PC" : "Best for this PC"}</span>` : ""}</h4><p></p></div><button class="key"></button><div class="bar" hidden><i></i></div><p class="bad" hidden></p>`);
    el.dataset.id = i.id;
    $("p", el).textContent = `${!have && got(i) ? "You have a version of this already. " : ""}${i.about} ${gb(i.bytes)} to download. It needs ${i.needs} GB of memory to run${i.runs ? "" : `, more than ${otherPc() ? "that" : "this"} PC has`}. ${i.room ? "" : "There isn't enough free space for it. "}From ${i.from} on Hugging Face.`;
    const b = $("button", el);
    b.textContent = have ? "Here already" : "Download";
    b.disabled = have || !!o.busy;
    b.onclick = () => {
      if (o.busy === i.id) return send("stopGetting");
      o.busy = i.id; state.pace = null;
      renderOffers(); send("getModel", { id: i.id });
    };
    if (o.busy === i.id) { b.disabled = false; b.textContent = "Stop"; $(".bar", el).hidden = false; }
    box.appendChild(el);
  }
  if (rest.length) {
    const p = document.createElement("p"), b = document.createElement("button");
    p.className = "more"; b.className = "line";
    b.textContent = state.allOffers ? "Hide the ones that don't fit" : `Show ${rest.length} that ${rest.length > 1 ? "don't" : "doesn't"} fit`;
    b.onclick = () => { state.allOffers = !state.allOffers; renderOffers(); };
    p.append(b); box.append(p);
  }
}
// ---- the filter: starts as this PC, and can be set to any other
const spec = {};
const otherPc = () => ["ram", "vram", "free"].some(k => spec[k] != null);
const askOffers = () => send("getOffers", spec);
function fillSpecs(pc) {
  const fill = (id, key, mine, sizes, say) => {
    const el = $(id), list = [...new Set([...sizes, mine])].sort((a, b) => a - b);
    el.innerHTML = list.map(v => `<option value="${v}">${say(v)}${v === mine ? " (this PC)" : ""}</option>`).join("");
    el.value = spec[key] ?? mine;
    el.onchange = () => { if (+el.value === mine) delete spec[key]; else spec[key] = +el.value; askOffers(); };
  };
  fill("#fRam", "ram", pc.ram, [8, 16, 24, 32, 48, 64, 96, 128, 192, 256, 384, 512], v => `${v} GB`);
  fill("#fVram", "vram", pc.vram, [0, 4, 6, 8, 10, 12, 16, 20, 24, 32, 48, 64, 96, 128, 192], v => v ? `${v} GB` : "None");
  fill("#fFree", "free", pc.free, [1e10, 25e9, 5e10, 1e11, 25e10, 5e11, 1e12], v => v >= 1e12 ? "1 TB or more" : `${Math.round(v / 1e9)} GB`);
  $("#fKind").value = spec.kind || "";
  $("#fKind").onchange = e => { spec.kind = e.target.value; askOffers(); };
  const note = $("#fNote");
  note.hidden = !otherPc();
  note.innerHTML = `This is what a PC like that could run. More than one graphics card? Add them together. <button class="line">Go back to this PC</button>`;
  $("button", note).onclick = () => { for (const k of ["ram", "vram", "free"]) delete spec[k]; askOffers(); };
}
function getting(m) {
  const el = $(`.item[data-id="${m.id}"]`), now = Date.now();
  state.pace ??= { t: now, n: m.done };
  if (!el) return;
  $(".bar", el).hidden = false;
  $(".bar i", el).style.width = m.done / m.of * 100 + "%";
  const rate = (m.done - state.pace.n) / Math.max(1, (now - state.pace.t) / 1000), left = (m.of - m.done) / rate / 60;
  $("p", el).textContent = m.step === "check" ? "Checking that it arrived in one piece." : `${gb(m.done)} of ${gb(m.of)}` + (rate > 1e4 && now - state.pace.t > 4000 ? `, about ${left < 1.5 ? "a minute" : left > 90 ? Math.round(left / 60) + " hours" : Math.round(left) + " minutes"} left` : "");
}
function got(m) {
  if (state.offers) state.offers.busy = null;
  if (m.ok) { toast("The model is ready"); if (inSettings() && state.sec === "models") askOffers(); return; }
  if (!state.offers) return;
  renderOffers();
  const el = $(`.item[data-id="${m.id}"] .bad`);
  if (el && m.error) { el.hidden = false; el.textContent = m.error; } else toast("Stopped. What it has so far is kept.");
}

// ---- manuals

function renderDocs() {
  const have = $("#docsHave"), list = $("#docsList"), q = $("#docsFind").value.trim().toLowerCase();
  const row = (d, label, act, busy) => {
    const el = div("item thin", `<div></div><button class="line"></button>`);
    $("div", el).textContent = `${d.name} ${d.version || ""}`.trim() + (d.bytes ? `, ${gb(d.bytes)}` : "");
    $("div", el).title = d.credit || "";
    const b = $("button", el); b.textContent = busy ? "Downloading" : label; b.disabled = busy; b.onclick = act;
    return el;
  };
  have.innerHTML = state.docs.length ? "" : "<p>None here yet.</p>";
  for (const d of state.docs) have.appendChild(row(d, "Remove", () => send("removeDocs", { slug: d.slug })));
  list.innerHTML = state.docsError ? `<p class="note err">${esc(state.docsError)}</p>` : state.docsOffers ? "" : "<p>Getting the list.</p>";
  const mine = new Set(state.docs.map(d => d.slug));
  const usual = ["python~3.13", "javascript", "typescript", "node", "rust", "html", "css", "react", "godot~4.7", "lua~5.4"];
  const all = (state.docsOffers || []).filter(d => !mine.has(d.slug));
  const show = q ? all.filter(d => `${d.name} ${d.version || ""}`.toLowerCase().includes(q)).slice(0, 25) : usual.map(s => all.find(d => d.slug === s)).filter(Boolean);
  for (const d of show) list.appendChild(row(d, "Get", () => { state.docsBusy.add(d.slug); state.docsError = ""; renderDocs(); send("addDocs", { about: d }); }, state.docsBusy.has(d.slug)));
  if (q && state.docsOffers && !show.length) list.innerHTML = "<p>No manual by that name.</p>";
}
$("#docsFind").oninput = renderDocs;

let toastTimer = 0;
function toast(text) {
  const t = $("#toast");
  t.textContent = text; t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => t.hidden = true, 1800);
}

// ------------------------------------------------------------------ start

showEmpty();
autosize();
send("ready");
