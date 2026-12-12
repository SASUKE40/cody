"use strict";

const $ = selector => document.querySelector(selector);
const call = (method, ...args) => window.mygo.call("Desktop." + method, ...args);
const promptBox = $("#prompt");
const messages = $("#messages");
const dialog = $("dialog");
const profiles = new Map();
let project = {}, sessions = [], providers = [], session = "", busy = false, active = false, approving = false;
let status = null, reply = null;
// Steering notes the engine has not accepted yet, by request ID.
const notes = new Map(), answered = new Map();
let settings = { provider: "", model: "", key: "", baseURL: "", staged: false, phased: false };

function element(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text != null) node.textContent = text;
  return node;
}

function report(error) {
  $("#error").textContent = error?.message || String(error || "");
  $("#error").hidden = !error;
}

window.addEventListener("unhandledrejection", e => report(e.reason));

function stored(key) {
  try { return localStorage.getItem(key); } catch { return null; }
}

function store(key, value) {
  try { localStorage.setItem(key, value); } catch {}
}

function theme(dark) {
  document.documentElement.classList.toggle("dark", dark);
  $("#theme use").setAttribute("href", dark ? "#sun" : "#moon");
  $("#theme").setAttribute("aria-pressed", String(dark));
}
const system = matchMedia("(prefers-color-scheme: dark)");
theme(stored("theme") ? stored("theme") === "dark" : system.matches);
system.onchange = () => { if (!stored("theme")) theme(system.matches); };
$("#theme").onclick = () => {
  const dark = !document.documentElement.classList.contains("dark");
  theme(dark);
  store("theme", dark ? "dark" : "light");
};

function sidebar(open) {
  $("aside").hidden = !open;
  $("#toggle").setAttribute("aria-expanded", String(open));
}
sidebar(stored("sidebar") !== "closed");
$("#toggle").onclick = () => {
  sidebar($("aside").hidden);
  store("sidebar", $("aside").hidden ? "closed" : "open");
};

const names = {
  anthropic: "Anthropic", openai: "OpenAI", openrouter: "OpenRouter", gemini: "Gemini",
  deepseek: "DeepSeek", xai: "xAI", lmstudio: "LM Studio", zai: "Z.ai", custom: "Custom"
};

function label(name) {
  return names[name] || name.charAt(0).toUpperCase() + name.slice(1);
}

function modelLabel() {
  $("#model span").textContent = label(settings.provider) + (settings.model ? "  ·  " + settings.model : "");
  $("#model").title = $("#model span").textContent;
}

function fillProvider() {
  const p = providers.find(p => p.name === $("#provider").value);
  const profile = p.name === settings.provider ? settings : profiles.get(p.name);
  $("#modelID").value = profile?.model || p.model;
  $("#endpoint").hidden = p.name !== "custom";
  $("#baseURL").disabled = $("#endpoint").hidden;
  $("#baseURL").required = !$("#endpoint").hidden;
  $("#baseURL").setCustomValidity("");
  $("#baseURL").value = profile?.baseURL || "";
  $("#keyLabel").textContent = p.key;
  $("#key").value = profile?.key || "";
  $("#key").required = !p.optional && !p.configured;
  $("#key").placeholder = p.configured && p.name !== "custom" ? "Using environment key" :
    p.optional ? "Optional" : "API key";
}

function preferences() {
  if (busy || !providers.length) return;
  $("#provider").value = settings.provider;
  if (!$("#provider").value) $("#provider").value = providers[0].name;
  $("#staged").checked = !!settings.staged;
  $("#phased").checked = !!settings.phased;
  fillProvider();
  $("#notice").textContent = active ? "Saving restarts Python." : "Keys stay in memory.";
  dialog.showModal();
}
$("#settings").onclick = $("#model").onclick = preferences;
$("#provider").onchange = fillProvider;
$("#baseURL").oninput = () => {
  // A saved key belongs to the endpoint the user entered it for.
  $("#key").value = "";
  $("#baseURL").setCustomValidity("");
};
$("#close").onclick = () => dialog.close();
dialog.onclose = () => { $("#key").value = ""; };
$("#preferences").onsubmit = async e => {
  e.preventDefault();
  const next = { provider: $("#provider").value, model: $("#modelID").value.trim(),
    staged: $("#staged").checked, phased: $("#phased").checked,
    key: $("#key").value.trim(), baseURL: $("#endpoint").hidden ? "" : $("#baseURL").value.trim() };
  if (!next.model) return $("#modelID").focus();
  if (next.provider === "custom") {
    const url = new URL(next.baseURL);
    if (!["https:", "http:"].includes(url.protocol) || url.username || url.password || url.search || url.hash) {
      $("#baseURL").setCustomValidity("Use an HTTP(S) base URL without credentials, query or fragment.");
      return $("#baseURL").reportValidity();
    }
  }
  if (Object.keys(next).every(k => next[k] === settings[k])) return dialog.close();
  await call("Reset");
  active = false;
  settings = next;
  profiles.set(next.provider, next);
  modelLabel();
  dialog.close();
  report();
  promptBox.focus();
};

function renderSessions() {
  const history = $("#history");
  history.replaceChildren();
  const query = $("#filter").value.trim().toLowerCase();
  const today = new Date().setHours(0, 0, 0, 0);
  let group;
  for (const item of sessions) {
    if (!item.task.toLowerCase().includes(query)) continue;
    const date = item.updated >= today ? "Today" : "Earlier";
    if (group !== date) history.append(element("p", "", group = date));
    const button = element("button");
    button.innerHTML = '<svg><use href="#chat"/></svg>';
    button.append(element("span", "", item.task));
    button.title = item.task;
    button.disabled = busy;
    if (item.id === session) button.setAttribute("aria-current", "true");
    button.onclick = () => openChat(item);
    history.append(button);
  }
  if (query && !group) history.append(element("p", "", "No matching chats"));
}

async function refresh() {
  sessions = await call("Sessions");
  renderSessions();
}

function clearChat() {
  active = false;
  session = "";
  messages.replaceChildren();
  $("main").classList.add("empty");
  $("#usage").textContent = "";
  $("#filter").value = "";
  report();
}

async function newChat() {
  if (busy) return;
  await call("Reset");
  clearChat();
  compose("");
  renderSessions();
  promptBox.focus();
}

async function openProject() {
  if (busy) return;
  const selected = await call("PickFolder");
  if (!selected.path) return;
  clearChat();
  project = selected;
  $("#project span").textContent = project.name;
  $("#project").title = project.path;
  await refresh();
  promptBox.focus();
}

$("#new").onclick = newChat;
$("#project").onclick = openProject;
$("#filter").oninput = renderSessions;
for (const b of document.querySelectorAll("[data-task]")) {
  b.onclick = () => { compose(b.dataset.task); promptBox.focus(); };
}

function bottom() { $("#scroll").scrollTop = $("#scroll").scrollHeight; }

function grow() {
  promptBox.style.height = "auto";
  promptBox.style.height = promptBox.scrollHeight + "px";
}
promptBox.oninput = grow;

function compose(text) {
  promptBox.value = text;
  grow();
}

// Never insert model or checkpoint text as HTML in a privileged webview.
function inline(node, text) {
  for (const token of text.split(/(\x60[^\n\x60]+\x60|\*\*[^*\n]+\*\*)/g)) {
    if (token.length > 1 && token.startsWith("\x60") && token.endsWith("\x60")) node.append(element("code", "", token.slice(1,-1)));
    else if (token.length > 4 && token.startsWith("**") && token.endsWith("**")) node.append(element("strong", "", token.slice(2,-2)));
    else node.append(token);
  }
}

// A small Markdown subset: code fences, headings, lists and paragraphs.
function answer(node, text) {
  node.dataset.text = text;
  node.replaceChildren();
  const lines = text.split("\n");
  let list = null, para = null;
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (/^\s*\x60{3}/.test(line)) {
      const body = [];
      while (++i < lines.length && !/^\s*\x60{3}/.test(lines[i])) body.push(lines[i]);
      node.append(element("pre", "", body.join("\n")));
      list = para = null;
      continue;
    }
    const heading = line.match(/^#{1,6}\s+(.*)/);
    const item = line.match(/^\s*(?:[-*+]|(\d+)[.)])\s+(.*)/);
    if (!line.trim()) {
      list = para = null;
    } else if (heading) {
      const h = element("h3");
      inline(h, heading[1]);
      node.append(h);
      list = para = null;
    } else if (item) {
      const tag = item[1] ? "OL" : "UL";
      if (list?.tagName !== tag) {
        node.append(list = element(tag.toLowerCase()));
        if (item[1] && item[1] !== "1") list.start = Number(item[1]);
      }
      const li = element("li");
      inline(li, item[2]);
      list.append(li);
      para = null;
    } else if (list && /^\s/.test(line)) {
      list.lastChild.append("\n");
      inline(list.lastChild, line.trim());
    } else {
      if (para) para.append("\n");
      else node.append(para = element("p"));
      inline(para, line);
      list = null;
    }
  }
}

// Render streamed text at most once per frame.
function stream(node, text) {
  node.dataset.text = text;
  if (node.dataset.queued) return;
  node.dataset.queued = "1";
  requestAnimationFrame(() => {
    delete node.dataset.queued;
    answer(node, node.dataset.text);
  });
}

function tool(code, open) {
  const panel = element("details");
  panel.open = open;
  // Make control and bidirectional override characters visible during review.
  const source = String(code).replace(/[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u061c\u200b-\u200f\u202a-\u202e\u2066-\u2069\ufeff]/g,
    c => "\\u" + c.charCodeAt(0).toString(16).padStart(4, "0"));
  panel.append(element("summary", "", "Python"), element("pre", "", source));
  messages.append(panel);
  return panel;
}

function output(panel, text, failed) {
  if (!panel) return;
  panel.querySelector(".row")?.remove();
  panel.querySelector("summary").textContent = failed ? "Python · Error" : "Python · Done";
  panel.append(element("pre", "output", text));
  panel.open = failed;
}

function stageUsage(title, stages) {
  const panel = element("details", "stage-usage");
  panel.append(element("summary", "", title));
  for (const s of stages) {
    const tokens = s.input_tokens + s.cache_read_input_tokens + s.cache_creation_input_tokens + s.output_tokens;
    const cost = s.cost_usd == null ? "" : " · $" + s.cost_usd.toFixed(6);
    const row = element("div", "row");
    const timing = s.elapsed_secs != null ? label(s.stage) + " · " + s.elapsed_secs.toFixed(2) + "s" : [
      s.generated && "Generate ×" + s.generated + " · " + (1000 * s.generate_secs).toFixed(3) + "ms",
      s.executed && "Run ×" + s.executed + " · " + (1000 * s.execute_secs).toFixed(3) + "ms",
    ].filter(Boolean).join(" / ");
    row.append(element("span", "", timing),
      element("span", "", tokens.toLocaleString() + " tokens" + cost));
    panel.append(row);
  }
  messages.append(panel);
}

async function openChat(item) {
  if (busy || item.id === session) return;
  const history = JSON.parse(await call("History", item.id));
  await call("Reset");
  clearChat();
  compose("");
  session = item.id;
  settings = {key:"", baseURL:"", ...profiles.get(item.provider), provider:item.provider, model:item.model};
  modelLabel();
  $("main").classList.remove("empty");
  const tools = new Map();
  for (const msg of history) {
    if (!msg || !["user","assistant"].includes(msg.role)) continue;
    const blocks = Array.isArray(msg.content) ? msg.content : [{type:"text", text:msg.content}];
    for (const b of blocks) {
      if (!b) continue;
      if (b.type === "text" && typeof b.text === "string") {
        // The CLI interleaves accounting, context and restart notes with user messages.
        if (msg.role === "user" && (/^\[turn \d+ \| context [\d,]+ tokens \| tokens so far:/.test(b.text) ||
            /^\[context (replaced from|file rejected|file unreadable)/.test(b.text) ||
            b.text.startsWith("Session resumed with a fresh Python interpreter. Files persist,") ||
            /^\[Cody\] Begin (implementation|verification)\.$/.test(b.text))) continue;
        if (msg.role === "user") messages.append(element("div", "user", b.text));
        else {
          const node = element("div", "answer");
          answer(node, b.text);
          messages.append(node);
        }
      } else if (b.type === "tool_use") tools.set(b.id, tool(b.input?.code || "", false));
      else if (b.type === "tool_result") output(tools.get(b.tool_use_id), b.content, b.is_error);
    }
  }
  renderSessions();
  bottom();
  promptBox.focus();
}

function running(value) {
  busy = value;
  approving = false;
  for (const el of document.querySelectorAll("#new,#project,#model,#settings,#history button")) el.disabled = busy;
  $("#send").hidden = busy;
  $("#stopTask").hidden = !busy;
  $("#stopTask").disabled = false;
  promptBox.readOnly = false;
  promptBox.placeholder = busy ? "Steer Cody…" : "Ask Cody anything…";
}

// The engine cannot take a note while it waits for an approval.
function waiting(value) {
  approving = value;
  promptBox.readOnly = value || $("#stopTask").disabled;
}

$("#stopTask").onclick = async () => {
  $("#stopTask").disabled = true;
  promptBox.readOnly = true;
  promptBox.placeholder = "Stopping after the current action…";
  await call("Cancel");
};

// Give a note that the engine did not take back to the composer.
function restore(note) {
  note.bubble.remove();
  const text = promptBox.value.trim();
  compose(text ? note.text + "\n\n" + text : note.text);
}

function settle(id, accepted) {
  const note = notes.get(id);
  if (!note) return answered.set(id, accepted);
  notes.delete(id);
  if (!accepted) return restore(note);
  // The model starts a new reply after it reads the note.
  if (reply) answer(reply, reply.dataset.text || "");
  reply = null;
}

async function steer() {
  const text = promptBox.value.trim();
  if (!text || approving || $("#stopTask").disabled) return;
  compose("");
  const bubble = element("div", "user", text);
  messages.insertBefore(bubble, status);
  bottom();
  try {
    const id = await call("Steer", text);
    notes.set(id, {text, bubble});
    if (answered.has(id)) {
      settle(id, answered.get(id));
      answered.delete(id);
    }
  } catch (err) {
    restore({text, bubble});
    report(err);
  }
}

async function send() {
  if (busy) return steer();
  const text = promptBox.value.trim();
  if (!text) return;
  if (!project.path) await openProject();
  if (!project.path || busy) return;
  const p = providers.find(x => x.name === settings.provider);
  if (!p || !settings.model || (!p.optional && !settings.key && !p.configured) ||
      (p.name === "custom" && !settings.baseURL)) return preferences();

  running(true);
  report();
  $("main").classList.remove("empty");
  compose("");
  notes.clear();
  answered.clear();
  status = element("div", "status", "Thinking…");
  const asked = element("div", "user", text);
  messages.append(asked, status);
  bottom();
  reply = null;
  let panel, stageCount = 0, progress = "Thinking…";
  const computations = [];
  const channel = window.mygo.channel(line => {
    const {method,params} = JSON.parse(line);
    const scroll = $("#scroll");
    const nearEnd = scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight < 80;
    if (method === "stage") {
      stageCount++;
      progress = label(params.stage) + "…";
      status.textContent = progress;
    } else if (method === "computation") {
      computations.push(params);
    } else if (method === "delta") {
      if (!reply) {
        reply = element("div", "answer");
        messages.insertBefore(reply, status);
      }
      status.textContent = "";
      stream(reply, (reply.dataset.text || "") + params.text);
    } else if (method === "approval") {
      if (reply) answer(reply, reply.dataset.text || "");
      reply = null;
      panel = tool(params.code, true);
      const row = element("div", "row");
      for (const allow of [false, true]) {
        const button = element("button", allow ? "primary" : "", allow ? "Allow once" : "Deny");
        button.onclick = async () => {
          row.remove();
          waiting(false);
          status.textContent = allow ? "Running Python…" : "Denied";
          await call("Approve", params.token, allow);
        };
        row.append(button);
      }
      status.textContent = "Run with your permissions?";
      panel.append(row);
      messages.append(status);
      waiting(true);
    } else if (method === "tool_result") {
      output(panel, params.output, params.is_error);
      panel = null;
      status.textContent = progress;
    } else if (method === "steer") {
      settle(params.id, params.accepted);
    }
    if (nearEnd || method === "approval") bottom();
  });
  try {
    const result = await call("Prompt", {...settings, session}, text, channel);
    session = result.session_id;
    active = result.exit_reason === "done";
    if (result.final_message) {
      if (!reply) messages.append(reply = element("div", "answer"));
      answer(reply, result.final_message);
    }
    if (computations.length) stageUsage("Stage usage", computations);
    if (stageCount && result.stages?.length) stageUsage("Phase usage", result.stages.slice(-stageCount));
    if (active) {
      const tokens = result.input_tokens + (result.cache_read_input_tokens || 0) + (result.cache_creation_input_tokens || 0) + result.output_tokens;
      $("#usage").textContent = tokens.toLocaleString() + " tokens";
    } else if (result.exit_reason === "cancelled") messages.append(element("div","status","Stopped"));
    else report(result.exit_reason === "api_error" ? "Provider request failed. Check the model, key and connection." :
      result.exit_reason.replaceAll("_"," "));
  } catch (err) {
    active = false;
    if (status.previousElementSibling === asked) {
      asked.remove();
      compose(text);
    }
    report(err);
  } finally {
    // Notes that arrive after the last action never reach the model.
    for (const note of [...notes.values()].reverse()) restore(note);
    notes.clear();
    answered.clear();
    panel?.querySelector(".row")?.remove();
    status.remove();
    status = reply = null;
    if (!messages.childElementCount) $("main").classList.add("empty");
    running(false);
    bottom();
    promptBox.focus();
    await refresh();
  }
}

$("#composer").onsubmit = e => { e.preventDefault(); send(); };
promptBox.onkeydown = e => {
  if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {e.preventDefault(); send();}
};
document.onkeydown = e => {
  if (e.key === "Escape" && busy && !dialog.open) {
    e.preventDefault();
    if (!$("#stopTask").disabled) $("#stopTask").click();
    return;
  }
  if (dialog.open || !(e.metaKey || e.ctrlKey)) return;
  const key = e.key.toLowerCase();
  if (!["n","o","k",","].includes(key)) return;
  e.preventDefault();
  if (key === "n") newChat();
  if (key === "o") openProject();
  if (key === ",") preferences();
  if (key === "k") {
    if ($("aside").hidden) $("#toggle").click();
    $("#filter").focus();
  }
};

async function init() {
  $("kbd").textContent = navigator.platform.includes("Mac") ? "⌘ N" : "Ctrl N";
  project = await call("Workspace");
  if (project.path) {
    $("#project span").textContent = project.name;
    $("#project").title = project.path;
  }
  providers = await call("Providers");
  for (const p of providers) $("#provider").add(new Option(label(p.name), p.name));
  const p = providers.find(p => p.configured && !p.optional) || providers[0];
  settings = {...settings, provider:p.name, model:p.model};
  modelLabel();
  await refresh();
}
init();
