"use strict";

const $ = selector => document.querySelector(selector);
const call = (method, ...args) => window.mygo.call("Desktop." + method, ...args);
const promptBox = $("#prompt");
const messages = $("#messages");
const dialog = $("dialog");
const profiles = new Map();
let project = {}, sessions = [], providers = [], session = "", busy = false, active = false;
let settings = { provider: "", model: "", key: "", baseURL: "", staged: false };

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

function theme(dark) {
  document.documentElement.classList.toggle("dark", dark);
  $("#theme use").setAttribute("href", dark ? "#sun" : "#moon");
  $("#theme").setAttribute("aria-pressed", String(dark));
}
theme(matchMedia("(prefers-color-scheme: dark)").matches);
$("#theme").onclick = () => theme(!document.documentElement.classList.contains("dark"));
$("#toggle").onclick = () => {
  $("aside").hidden = !$("aside").hidden;
  $("#toggle").setAttribute("aria-expanded", String(!$("aside").hidden));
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
  $("#staged").checked = !!settings.staged;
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
  const next = { provider: $("#provider").value, model: $("#modelID").value.trim(), staged: $("#staged").checked,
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
  promptBox.value = "";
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
  b.onclick = () => { promptBox.value = b.dataset.task; promptBox.focus(); };
}

function bottom() { $("#scroll").scrollTop = $("#scroll").scrollHeight; }

// Never insert model or checkpoint text as HTML in a privileged webview.
function answer(node, text) {
  node.replaceChildren();
  text.split(/\x60{3}[^\n]*\n|\x60{3}/).forEach((part, i) => {
    if (i % 2) {
      node.append(element("pre", "", part.trimEnd()));
    } else {
      for (const token of part.split(/(\x60[^\n\x60]+\x60|\*\*[^*\n]+\*\*)/g)) {
        if (token.startsWith("\x60") && token.endsWith("\x60")) node.append(element("code", "", token.slice(1,-1)));
        else if (token.startsWith("**") && token.endsWith("**")) node.append(element("strong", "", token.slice(2,-2)));
        else node.append(token);
      }
    }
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

function stageUsage(stages) {
  const panel = element("details", "stage-usage");
  panel.append(element("summary", "", "Stage usage"));
  for (const s of stages) {
    const tokens = s.input_tokens + s.cache_read_input_tokens + s.cache_creation_input_tokens + s.output_tokens;
    const cost = s.cost_usd == null ? "" : " · $" + s.cost_usd.toFixed(6);
    const row = element("div", "row");
    row.append(element("span", "", label(s.stage)),
      element("span", "", s.elapsed_secs.toFixed(2) + "s · " + tokens.toLocaleString() + " tokens" + cost));
    panel.append(row);
  }
  messages.append(panel);
}

async function openChat(item) {
  if (busy || item.id === session) return;
  const history = JSON.parse(await call("History", item.id));
  await call("Reset");
  clearChat();
  promptBox.value = "";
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
        // The CLI interleaves accounting and restart notes with user messages.
        if (msg.role === "user" && (/^\[turn \d+ \| context [\d,]+ tokens \| tokens so far:/.test(b.text) ||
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
  for (const el of document.querySelectorAll("#new,#project,#model,#settings,#history button")) el.disabled = busy;
  $("#send").hidden = busy;
  $("#stopTask").hidden = !busy;
  $("#stopTask").disabled = false;
  promptBox.readOnly = busy;
  promptBox.placeholder = busy ? "Working…" : "Ask Cody anything…";
}

$("#stopTask").onclick = async () => {
  $("#stopTask").disabled = true;
  promptBox.placeholder = "Stopping after the current action…";
  await call("Cancel");
};

async function send() {
  const text = promptBox.value.trim();
  if (!text || busy) return;
  if (!project.path) await openProject();
  if (!project.path || busy) return;
  const p = providers.find(x => x.name === settings.provider);
  if (!p || !settings.model || (!p.optional && !settings.key && !p.configured) ||
      (p.name === "custom" && !settings.baseURL)) return preferences();

  running(true);
  report();
  $("main").classList.remove("empty");
  promptBox.value = "";
  const status = element("div", "status", "Thinking…");
  messages.append(element("div", "user", text), status);
  bottom();
  let reply, panel, stageCount = 0, progress = "Thinking…";
  const channel = window.mygo.channel(line => {
    const {method,params} = JSON.parse(line);
    const scroll = $("#scroll");
    const nearEnd = scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight < 80;
    if (method === "stage") {
      stageCount++;
      progress = label(params.stage) + "…";
      status.textContent = progress;
    } else if (method === "delta") {
      if (!reply) {
        reply = element("div", "answer");
        messages.insertBefore(reply, status);
      }
      status.textContent = "";
      reply.append(params.text);
    } else if (method === "approval") {
      if (reply) answer(reply, reply.textContent);
      reply = null;
      panel = tool(params.code, true);
      const row = element("div", "row");
      for (const allow of [false, true]) {
        const button = element("button", allow ? "primary" : "", allow ? "Allow once" : "Deny");
        button.onclick = async () => {
          row.remove();
          status.textContent = allow ? "Running Python…" : "Denied";
          await call("Approve", params.token, allow);
        };
        row.append(button);
      }
      status.textContent = "Run with your permissions?";
      panel.append(row);
      messages.append(status);
    } else if (method === "tool_result") {
      output(panel, params.output, params.is_error);
      panel = null;
      status.textContent = progress;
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
    if (stageCount && result.stages?.length) stageUsage(result.stages.slice(-stageCount));
    if (active) {
      const tokens = result.input_tokens + (result.cache_read_input_tokens || 0) + (result.cache_creation_input_tokens || 0) + result.output_tokens;
      $("#usage").textContent = tokens.toLocaleString() + " tokens";
    } else if (result.exit_reason === "cancelled") messages.append(element("div","status","Stopped"));
    else report(result.exit_reason === "api_error" ? "Provider request failed. Check the model, key and connection." :
      result.exit_reason.replaceAll("_"," "));
  } catch (err) {
    active = false;
    if (status.previousElementSibling?.matches(".user")) {
      status.previousElementSibling.remove();
      promptBox.value = text;
    }
    report(err);
  } finally {
    panel?.querySelector(".row")?.remove();
    status.remove();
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
