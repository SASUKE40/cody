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
let settings = { provider: "", model: "", key: "", baseURL: "" };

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
// Keep the window buttons and dialogs in the page's appearance.
const native = source => call("SetTheme", source).catch(() => {});
native(stored("theme") || "system");
$("#theme").onclick = () => {
  const dark = !document.documentElement.classList.contains("dark");
  theme(dark);
  store("theme", dark ? "dark" : "light");
  native(dark ? "dark" : "light");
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
  chatgpt: "ChatGPT", claude: "Claude", "gemini-cli": "Gemini account", copilot: "GitHub Copilot",
  anthropic: "Anthropic", openai: "OpenAI", openrouter: "OpenRouter", gemini: "Gemini",
  deepseek: "DeepSeek", xai: "xAI", lmstudio: "LM Studio", zai: "Z.ai", custom: "Custom"
};

function label(name) {
  return names[name] || name.charAt(0).toUpperCase() + name.slice(1);
}

// Providers that share a mark. One without a mark shows its initial.
const marks = { chatgpt: "openai", "gemini-cli": "gemini" };

function mark(name) {
  const id = "logo-" + (marks[name] || name);
  return document.getElementById(id) ? icon(id, "logo") : element("b", "", label(name).charAt(0).toUpperCase());
}

// A symbol of the page's sprite.
function icon(id, className = "small") {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("class", className);
  svg.append(document.createElementNS(svg.namespaceURI, "use"));
  svg.firstChild.setAttribute("href", "#" + id);
  return svg;
}

// Words of a model ID that are not written as plain capitalized words.
const spelled = { gpt: "GPT", glm: "GLM", oss: "OSS", mai: "MAI", ai: "AI", deepseek: "DeepSeek" };

// A model ID as a name: gpt-6.3-astra reads GPT 6.3 Astra. The folder of an ID
// such as openai/gpt-oss-120b is left out, and a :variant goes in brackets.
function pretty(id) {
  const [name, variant] = id.slice(id.lastIndexOf("/") + 1).split(":");
  const words = [];
  for (const part of name.split(/[-_]/).filter(Boolean)) {
    const last = words.at(-1);
    // claude-opus-5-5 is version 5.5.
    if (/^\d{1,2}$/.test(part) && /^\d{1,2}$/.test(last)) words[words.length - 1] = last + "." + part;
    else if (spelled[part.toLowerCase()]) words.push(spelled[part.toLowerCase()]);
    // Sizes and short version tags: 120b, v4, k3.1, a3b.
    else if (/^\d/.test(part) || (part.length <= 4 && /\d/.test(part))) words.push(part.toUpperCase());
    else words.push(part.charAt(0).toUpperCase() + part.slice(1));
  }
  return words.join(" ") + (variant ? " (" + variant + ")" : "") || id;
}

// What the provider said, under its name. An account's client names itself.
function failure(error) {
  if (!error) return "Provider request failed. Check the model, key and connection.";
  const p = providers.find(p => p.name === settings.provider);
  return (p?.login ? "" : label(settings.provider) + ": ") + error.slice(0, 300);
}

function modelLabel() {
  $("#model i").replaceChildren(mark(settings.provider));
  $("#model span").textContent = label(settings.provider) + (settings.model ? "  ·  " + pretty(settings.model) : "");
  $("#model").title = label(settings.provider) + (settings.model ? "  ·  " + settings.model : "");
}

// The provider and model shown in the settings dialog.
let chosen = "", model = "";
// An untouched default follows the newest model once the list arrives.
let auto = false;

function setModel(id) {
  model = id;
  $("#modelPick span").textContent = id ? pretty(id) : "Choose a model";
  $("#modelPick").title = id;
}

function fillProvider() {
  const p = providers.find(p => p.name === chosen);
  const profile = p.name === settings.provider ? settings : profiles.get(p.name);
  $("#pick i").replaceChildren(mark(p.name));
  $("#pick span").textContent = label(p.name);
  setModel(profile?.model || newest(p));
  auto = !profile?.model;
  $("#endpoint").hidden = p.name !== "custom";
  $("#baseURL").disabled = $("#endpoint").hidden;
  $("#baseURL").required = !$("#endpoint").hidden;
  $("#baseURL").setCustomValidity("");
  $("#baseURL").value = profile?.baseURL || "";
  $("#key").closest("label").hidden = !!p.login;
  $("#key").disabled = !!p.login;
  $("#login").hidden = !p.login;
  $("#status").textContent = signedIn(p);
  $("#notice").textContent = "";
  $("#keyLabel").textContent = p.key;
  $("#key").value = profile?.key || "";
  $("#key").required = !p.optional && !p.configured;
  $("#key").placeholder = p.configured && p.name !== "custom" ? "Using environment key" :
    p.optional ? "Optional" : "API key";
}

// What an account's official client reports. Copilot keeps its sign-in to itself.
const signedIn = p => !p.signedIn ? "" : p.name === "copilot" ? "Installed" : "Signed in";

// A provider that works as it is: a key in the environment or typed here, a
// signed-in account, or a local server that answered.
const usable = p => p.configured || p.signedIn || !!(profiles.get(p.name)?.key || profiles.get(p.name)?.baseURL) ||
  !!(p.optional && !p.login && listed(p)?.length);

// Accounts signed in through their official client work without a key.
async function accounts() {
  const names = await call("Accounts").catch(() => []);
  for (const p of providers) if (p.login) p.signedIn = names.includes(p.name);
  const p = providers.find(p => p.name === chosen);
  if (dialog.open && p) $("#status").textContent = signedIn(p);
}
// Signing in happens in a terminal. Look again when the window is back in front.
addEventListener("focus", () => { if (dialog.open && providers.find(p => p.name === chosen)?.login) accounts(); });

// Models each provider lists, newest first, by provider and credentials.
const catalog = new Map();
let models = [];

// The newest listed model. Undated lists only fill in for a missing preset.
const listed = p => catalog.get(JSON.stringify({provider: p.name, key: "", baseURL: ""}));
function newest(p) {
  const first = !p.login && listed(p)?.[0];
  return first && (first.created || !p.model) ? first.id : p.model;
}

async function loadModels() {
  const p = providers.find(p => p.name === chosen);
  const request = { provider: p.name, key: $("#key").disabled ? "" : $("#key").value.trim(),
    baseURL: $("#endpoint").hidden ? "" : $("#baseURL").value.trim() };
  const id = JSON.stringify(request);
  models = [];
  if (!catalog.has(id)) {
    if (p.name === "custom" && !request.baseURL) return;
    try {
      catalog.set(id, await call("Models", request));
    } catch (e) {
      if (chosen === p.name && !$("#notice").textContent) $("#notice").textContent = e.message || String(e);
      return;
    }
    if (chosen !== p.name || !dialog.open) return;
  }
  models = catalog.get(id);
  // An account starts on its own default: its plan may not include the newest model.
  if (auto && !p.login && models[0] && (models[0].created || !model)) setModel(models[0].id);
  if (!$("#modelMenu").hidden) modelList.fill();
}
$("#key").onchange = loadModels;

// Arrow keys move through a list. Enter takes the highlighted option.
function choose(e, box) {
  const list = [...box.querySelectorAll("button")];
  const at = list.findIndex(o => o.getAttribute("aria-selected") === "true");
  if (e.key === "Enter") {
    e.preventDefault();
    list[at]?.click();
  } else if (list.length && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
    e.preventDefault();
    const next = list[e.key === "ArrowDown" ? (at + 1) % list.length : (at <= 0 ? list.length : at) - 1];
    list[at]?.setAttribute("aria-selected", "false");
    next.setAttribute("aria-selected", "true");
    next.scrollIntoView({block: "nearest"});
  }
}

function closeMenus(except) {
  for (const combo of dialog.querySelectorAll(".combo")) {
    if (combo === except) continue;
    combo.querySelector(".menu").hidden = true;
    combo.querySelector("button").setAttribute("aria-expanded", "false");
  }
}

// A button that opens a searchable list. `rows` gives the options for a
// query as {nodes, current, pick}. `hint` explains a short list.
function picker(combo, rows, hint) {
  const [button, menu, find, box] = ["button", ".menu", "input", ".list"].map(q => combo.querySelector(q));
  const fill = () => {
    box.replaceChildren();
    for (const row of rows(find.value.trim())) {
      const option = element("button");
      option.type = "button";
      option.setAttribute("role", "option");
      option.className = row.className || "";
      option.title = row.title || "";
      option.setAttribute("aria-selected", String(!!row.current));
      option.append(...row.nodes);
      option.onclick = () => {
        row.pick();
        closeMenus();
        button.focus();
      };
      box.append(option);
    }
    if (box.firstChild) (box.querySelector("[aria-selected=true]") || box.firstChild).setAttribute("aria-selected", "true");
    const note = hint?.() || (box.firstChild ? "" : "No matches");
    if (note) box.append(element("p", "", note));
  };
  button.onclick = () => {
    const open = menu.hidden;
    closeMenus();
    if (!open) return;
    menu.hidden = false;
    button.setAttribute("aria-expanded", "true");
    find.value = "";
    fill();
    find.focus();
    box.querySelector("[aria-selected=true]")?.scrollIntoView({block: "nearest"});
  };
  find.oninput = fill;
  find.onkeydown = e => choose(e, box);
  return {fill};
}

// Search providers by name or model. Those that work as they are come first.
picker($("#picker"), query => providers
  .filter(p => [p.name, label(p.name), newest(p), pretty(newest(p))].some(s => s.toLowerCase().includes(query.toLowerCase())))
  .sort((a, b) => usable(b) - usable(a))
  .map(p => {
    const logo = element("i");
    logo.append(mark(p.name));
    const note = p.login ? signedIn(p) || "Sign in" : pretty(newest(p));
    return { nodes: [logo, element("span", "", label(p.name)), element("small", "", note)], current: p.name === chosen,
      className: usable(p) ? "" : "off",
      pick() {
        chosen = p.name;
        fillProvider();
        loadModels();
      } };
  }));

// The provider's models, then the chosen one and the preset. An account's
// default leads its list. Any other ID can be typed.
const modelList = picker($("#modelPicker"), query => {
  const p = providers.find(p => p.name === chosen);
  const known = [...models];
  for (const id of [p.model, model]) if (id && !known.some(m => m.id === id)) p.login ? known.unshift({id}) : known.push({id});
  const use = id => () => {
    setModel(id);
    auto = false;
  };
  const rows = known.filter(m => [m.id, pretty(m.id)].some(s => s.toLowerCase().includes(query.toLowerCase()))).map(m => {
    const date = m.created ? new Date(m.created * 1000).toLocaleDateString(undefined, {year: "numeric", month: "short"}) : "";
    return { nodes: [element("span", "", pretty(m.id)), element("small", "", date)], title: m.id, current: m.id === model, pick: use(m.id) };
  });
  if (query && !known.some(m => m.id === query)) rows.push({ nodes: [element("span", "", "Use “" + query + "”")], pick: use(query) });
  return rows;
}, () => {
  const p = providers.find(p => p.name === chosen);
  return models.length ? "" : p.login ? "Type a model your plan includes, or keep the default." : p.optional || p.configured || $("#key").value.trim() ? "Type a model ID to use it." :
    "Enter a key to list this provider’s models, or type a model ID.";
});

// Escape and a click elsewhere close a list before the dialog.
dialog.oncancel = e => {
  const open = dialog.querySelector(".menu:not([hidden])");
  if (!open) return;
  e.preventDefault();
  open.closest(".combo").querySelector("button").focus();
  closeMenus();
};
// A press on the backdrop lands on the dialog itself, outside its box.
const outside = e => {
  const box = dialog.getBoundingClientRect();
  return e.target === dialog && (e.clientX < box.left || e.clientX > box.right || e.clientY < box.top || e.clientY > box.bottom);
};
// A drag that starts in a field and ends outside is not a click on the backdrop.
let pressed = false;
dialog.onmousedown = e => { pressed = outside(e); };
dialog.onclick = e => {
  const open = dialog.querySelector(".menu:not([hidden])");
  closeMenus(e.target.closest(".combo"));
  if (!open && pressed && outside(e)) dialog.close();
};

function preferences() {
  if (busy || !providers.length) return;
  chosen = providers.some(p => p.name === settings.provider) ? settings.provider : providers[0].name;
  fillProvider();
  loadModels();
  closeMenus();
  dialog.showModal();
}
$("#settings").onclick = $("#model").onclick = preferences;
$("#login").onclick = async () => {
  const name = chosen;
  $("#login").disabled = true;
  try {
    await call("Login", name);
    if (chosen === name) $("#notice").textContent = "Finish in the terminal.";
  } catch (e) {
    if (chosen === name) $("#notice").textContent = e.message || String(e);
  } finally {
    $("#login").disabled = false;
  }
};
$("#baseURL").oninput = () => {
  // A saved key belongs to the endpoint the user entered it for.
  $("#key").value = "";
  $("#baseURL").setCustomValidity("");
};
$("#baseURL").onchange = loadModels;
$("#close").onclick = () => dialog.close();
// Closing the dialog saves it. A choice that cannot work yet, such as one
// without a model or with a bad base URL, leaves the settings as they were.
dialog.onclose = async () => {
  const next = { provider: chosen, model,
    key: $("#key").disabled ? "" : $("#key").value.trim(), baseURL: $("#endpoint").hidden ? "" : $("#baseURL").value.trim() };
  $("#key").value = "";
  closeMenus();
  if (!next.model || Object.keys(next).every(k => next[k] === settings[k])) return;
  if (next.provider === "custom") {
    try {
      const url = new URL(next.baseURL);
      if (!["https:", "http:"].includes(url.protocol) || url.username || url.password || url.search || url.hash) return;
    } catch {
      return;
    }
  }
  try {
    await call("Reset");
  } catch (e) {
    return report(e);
  }
  active = false;
  settings = next;
  profiles.set(next.provider, next);
  modelLabel();
  report();
  promptBox.focus();
};
// Enter in a field finishes the dialog.
$("#preferences").onsubmit = e => e.preventDefault();

// The web view's own menu offers Reload. It stays where text can be copied or edited.
document.addEventListener("contextmenu", e => {
  if (!e.target.closest("input, textarea, #messages, #error")) e.preventDefault();
});
$("#key").onkeydown = $("#baseURL").onkeydown = e => {
  if (e.key === "Enter") {
    e.preventDefault();
    dialog.close();
  }
};

function renderSessions() {
  const history = $("#history");
  history.replaceChildren();
  const today = new Date().setHours(0, 0, 0, 0);
  let group;
  for (const item of sessions) {
    const date = item.updated >= today ? "Today" : "Earlier";
    if (group !== date) history.append(element("p", "", group = date));
    const button = element("button");
    button.append(element("span", "", item.task));
    button.title = item.task;
    button.disabled = busy;
    if (item.id === session) button.setAttribute("aria-current", "true");
    button.onclick = () => openChat(item);
    history.append(button);
  }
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
  attached = [];
  showAttached();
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
  await refresh();
  promptBox.focus();
}

$("#new").onclick = newChat;
// Search opens over the window. It looks in each chat's title and in what was said in it.
const finder = $("#finder");
const mac = navigator.platform.includes("Mac");
let found = [], picked = 0, texts = {};

// Writes text into a node with the searched words set apart.
function marked(node, text, query) {
  const at = query ? text.toLowerCase().indexOf(query) : -1;
  if (at < 0) return node.append(text);
  node.append(text.slice(0, at), element("mark", "", text.slice(at, at + query.length)), text.slice(at + query.length));
}

function pick(row) {
  const rows = $("#found").querySelectorAll("button");
  if (!rows.length) return $("#query").removeAttribute("aria-activedescendant");
  picked = (row + rows.length) % rows.length;
  rows.forEach((node, i) => node.setAttribute("aria-selected", String(i === picked)));
  rows[picked].scrollIntoView({block: "nearest"});
  $("#query").setAttribute("aria-activedescendant", rows[picked].id);
}

function go(item) {
  if (busy) return;
  finder.close();
  openChat(item);
}

function search() {
  const query = $("#query").value.trim().toLowerCase();
  const list = $("#found"), today = new Date().setHours(0, 0, 0, 0);
  found = [];
  list.replaceChildren();
  for (const item of sessions) {
    const named = item.task.toLowerCase().includes(query);
    const text = named ? "" : texts[item.id] || "";
    const at = text.toLowerCase().indexOf(query);
    if (!named && at < 0) continue;
    const row = element("button"), what = element("span", "what"), title = element("b");
    row.type = "button";
    row.id = "found" + found.length;
    row.setAttribute("role", "option");
    row.disabled = busy;
    marked(title, item.task, query);
    what.append(title);
    if (!named) {
      // The words around the match, on one line.
      const from = Math.max(0, at - 40), line = element("small");
      marked(line, (from ? "…" : "") + text.slice(from, at + query.length + 160).replace(/\s+/g, " ").trim(), query);
      what.append(line);
    }
    const date = new Date(item.updated);
    row.append(icon("chat", ""), what, element("time", "", date >= today ? "Today" : date.toLocaleDateString(undefined, {month:"short", day:"numeric"})));
    const place = found.length;
    if (place < 9) row.append(element("kbd", "", (mac ? "⌃" : "Ctrl+") + (place + 1)));
    row.onmousemove = () => { if (picked !== place) pick(place); };
    row.onclick = () => go(item);
    if (!place) list.append(element("p", "", "Chats"));
    list.append(row);
    found.push(item);
  }
  if (!found.length) list.append(element("p", "", sessions.length ? "No matching chats" : "No chats yet"));
  pick(Math.min(picked, Math.max(found.length - 1, 0)));
}

async function find() {
  if (dialog.open) return;
  if (finder.open) return finder.close();
  $("#query").value = "";
  picked = 0;
  finder.showModal();
  search();
  // Titles are ready at once. What was said is read from the chats' files.
  texts = await call("Transcripts");
  if (finder.open) search();
}
$("#find").onclick = find;
$("#query").oninput = () => { picked = 0; search(); };
finder.onkeydown = e => {
  if (e.key === "Escape") {
    e.preventDefault();
    return finder.close();
  }
  const arrow = {ArrowDown: 1, ArrowUp: -1}[e.key];
  const row = e.ctrlKey && /^[1-9]$/.test(e.key) ? Number(e.key) - 1 : e.key === "Enter" && !e.isComposing ? picked : -1;
  if (!arrow && !found[row]) return;
  e.preventDefault();
  if (arrow) pick(picked + arrow);
  else go(found[row]);
};
// A press on the backdrop lands on the dialog itself: its rows and field fill its box.
let backdrop = false;
finder.onmousedown = e => { backdrop = e.target === finder; };
finder.onclick = e => { if (backdrop && e.target === finder) finder.close(); };

function bottom() { $("#scroll").scrollTop = $("#scroll").scrollHeight; }

function grow() {
  promptBox.style.height = "auto";
  promptBox.style.height = promptBox.scrollHeight + "px";
}
promptBox.oninput = grow;

// What goes with the next message: images as {blob, data} with base64 data,
// other files as {path, name} for Cody to read.
let attached = [];
const kinds = ["image/png", "image/jpeg", "image/gif", "image/webp"];

// Draw on a canvas: the content policy limits <img> to bundled files.
function picture(blob) {
  const canvas = element("canvas");
  canvas.width = canvas.height = 0;
  createImageBitmap(blob).then(bitmap => {
    const scale = Math.min(1, 480 / Math.max(bitmap.width, bitmap.height));
    canvas.width = Math.round(bitmap.width * scale);
    canvas.height = Math.round(bitmap.height * scale);
    canvas.getContext("2d").drawImage(bitmap, 0, 0, canvas.width, canvas.height);
  }).catch(() => {});
  return canvas;
}

// Providers reject large images. Shrink to 1568px and re-encode when needed.
async function shrink(file) {
  const bitmap = await createImageBitmap(file);
  const scale = Math.min(1, 1568 / Math.max(bitmap.width, bitmap.height));
  if (scale === 1 && file.size <= 3 << 20) return file;
  const canvas = element("canvas");
  canvas.width = Math.round(bitmap.width * scale);
  canvas.height = Math.round(bitmap.height * scale);
  const draw = type => {
    const context = canvas.getContext("2d");
    context.fillStyle = "#fff";
    // JPEG has no transparency.
    if (type === "image/jpeg") context.fillRect(0, 0, canvas.width, canvas.height);
    context.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
    return new Promise(done => canvas.toBlob(done, type, 0.9));
  };
  const blob = await draw(file.type === "image/jpeg" ? "image/jpeg" : "image/png");
  return blob.size <= 3 << 20 ? blob : draw("image/jpeg");
}

const base64 = blob => new Promise((done, fail) => {
  const reader = new FileReader();
  reader.onload = () => done(reader.result.slice(reader.result.indexOf(",") + 1));
  reader.onerror = () => fail(reader.error);
  reader.readAsDataURL(blob);
});

function showAttached() {
  const box = $("#attachments");
  box.replaceChildren();
  for (const item of attached) {
    const tile = element("div", item.path ? "file" : ""), remove = element("button");
    if (item.path) tile.append(icon("file"), element("span", "", item.name));
    else tile.append(picture(item.blob));
    tile.title = item.path || "";
    remove.type = "button";
    remove.title = "Remove";
    remove.setAttribute("aria-label", "Remove " + (item.name || "image"));
    remove.append(icon("cross", ""));
    remove.onclick = () => {
      attached = attached.filter(other => other !== item);
      showAttached();
    };
    tile.append(remove);
    box.append(tile);
  }
  box.hidden = !attached.length;
}

async function attach(files) {
  report();
  for (const file of files) {
    try {
      if (!kinds.includes(file.type)) throw 0;
      const blob = await shrink(file);
      attached.push({blob, data: await base64(blob)});
    } catch {
      report("Attach PNG, JPEG, GIF or WebP images.");
    }
  }
  showAttached();
}

// Picked and dropped files come from Go with their paths. Images carry bytes.
async function take(files) {
  const images = [];
  for (const file of files) {
    if (!file.data) attached.push({path: file.path, name: file.name});
    else images.push(new File([Uint8Array.from(atob(file.data), c => c.charCodeAt(0))], file.name, {type: file.type}));
  }
  await attach(images);
  promptBox.focus();
}
$("#attach").onclick = () => call("PickFiles").then(take, report);
window.mygo.on("mygo:file-drop", ({paths}) => call("Files", paths).then(take, report));
promptBox.onpaste = e => {
  const files = [...e.clipboardData.files];
  if (!files.length) return;
  e.preventDefault();
  attach(files);
};

// The message as Cody reads it: attached files are named by path.
function withFiles(text, items) {
  const paths = items.filter(item => item.path).map(item => item.path);
  return paths.length ? text + "\n\nAttached files:\n" + paths.join("\n") : text;
}
const datas = items => items.filter(item => item.data).map(item => item.data);

function bubble(text, items) {
  const node = element("div", "user", withFiles(text, items));
  for (const item of items) if (item.blob) node.append(picture(item.blob));
  return node;
}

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
    let said = null;
    for (const b of blocks) {
      if (!b) continue;
      if (b.type === "text" && typeof b.text === "string") {
        // The CLI interleaves accounting, context and restart notes with user messages.
        if (msg.role === "user" && (/^\[turn \d+ \| context [\d,]+ tokens \| tokens so far:/.test(b.text) ||
            /^\[context (replaced from|file rejected|file unreadable)/.test(b.text) ||
            b.text.startsWith("Session resumed with a fresh Python interpreter. Files persist,"))) continue;
        if (msg.role === "user") messages.append(said = element("div", "user", b.text));
        else {
          const node = element("div", "answer");
          answer(node, b.text);
          messages.append(node);
        }
      } else if (b.type === "image" && msg.role === "user" && kinds.includes(b.source?.media_type)) {
        // A checkpoint is untrusted: only decode it as one of the image types.
        try {
          const bytes = Uint8Array.from(atob(b.source.data), c => c.charCodeAt(0));
          if (!said) messages.append(said = element("div", "user"));
          said.append(picture(new Blob([bytes], {type: b.source.media_type})));
        } catch {}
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
  for (const el of document.querySelectorAll("#new,#model,#settings,#history button")) el.disabled = busy;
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
  attached = [...note.images, ...attached];
  showAttached();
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
  const images = attached;
  attached = [];
  showAttached();
  const said = bubble(text, images);
  messages.insertBefore(said, status);
  bottom();
  try {
    const id = await call("Steer", withFiles(text, images), datas(images));
    notes.set(id, {text, bubble: said, images});
    if (answered.has(id)) {
      settle(id, answered.get(id));
      answered.delete(id);
    }
  } catch (err) {
    restore({text, bubble: said, images});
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
  const images = attached;
  if (p.login && datas(images).length) return report("Images need a provider with an API key.");

  running(true);
  report();
  $("main").classList.remove("empty");
  compose("");
  attached = [];
  showAttached();
  notes.clear();
  answered.clear();
  status = element("div", "status", "Thinking…");
  const asked = bubble(text, images);
  messages.append(asked, status);
  bottom();
  reply = null;
  let panel;
  const channel = window.mygo.channel(line => {
    const {method,params} = JSON.parse(line);
    const scroll = $("#scroll");
    const nearEnd = scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight < 80;
    if (method === "delta") {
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
      status.textContent = "Thinking…";
    } else if (method === "steer") {
      settle(params.id, params.accepted);
    }
    if (nearEnd || method === "approval") bottom();
  });
  try {
    const result = await call("Prompt", {...settings, session}, withFiles(text, images), datas(images), channel);
    session = result.session_id;
    active = result.exit_reason === "done";
    if (result.final_message) {
      if (!reply) messages.append(reply = element("div", "answer"));
      answer(reply, result.final_message);
    }
    if (active) {
      const tokens = result.input_tokens + (result.cache_read_input_tokens || 0) + (result.cache_creation_input_tokens || 0) + result.output_tokens;
      $("#usage").textContent = tokens.toLocaleString() + " tokens";
    } else if (result.exit_reason === "cancelled") messages.append(element("div","status","Stopped"));
    else report(result.exit_reason === "api_error" ? failure(result.error) : result.exit_reason.replaceAll("_"," "));
  } catch (err) {
    active = false;
    if (status.previousElementSibling === asked) {
      asked.remove();
      compose(text);
      attached = [...images, ...attached];
      showAttached();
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
  if (e.key === "Escape" && busy && !dialog.open && !finder.open) {
    e.preventDefault();
    if (!$("#stopTask").disabled) $("#stopTask").click();
    return;
  }
  if (dialog.open || !(e.metaKey || e.ctrlKey)) return;
  const key = e.key.toLowerCase();
  if (!["n","o","k",","].includes(key)) return;
  e.preventDefault();
  if (key === "k") find();
  if (finder.open) return;
  if (key === "n") newChat();
  if (key === "o") openProject();
  if (key === ",") preferences();
};

// A newer release downloads in the background. Restarting installs it, and so does quitting.
function update() {
  call("Update").then(version => {
    $("#update").title = "Cody " + version + " is ready";
    $("#update").hidden = !version;
  }, () => {});
}
$("#update").onclick = () => call("Restart").catch(report);

async function init() {
  update();
  $("#new").title = mac ? "New chat (⌘N)" : "New chat (Ctrl+N)";
  $("#find").title = mac ? "Search chats (⌘K)" : "Search chats (Ctrl+K)";
  $("#settings").title = mac ? "Settings (⌘,)" : "Settings (Ctrl+,)";
  project = await call("Workspace");
  providers = await call("Providers");
  const p = providers.find(p => p.configured && !p.optional) || providers[0];
  settings = {...settings, provider:p.name, model:p.model};
  modelLabel();
  await refresh();
  const untouched = () => settings.provider === p.name && !profiles.has(p.name) && !session && !busy;
  const signed = accounts();
  // Learn the newest model of each provider that can list them, and start on it
  // unless a choice was made meanwhile.
  await Promise.all(providers.filter(q => !q.login && q.name !== "custom").map(async q => {
    const request = {provider: q.name, key: "", baseURL: ""};
    const list = await call("Models", request).catch(() => null);
    if (list) catalog.set(JSON.stringify(request), list);
  }));
  if (untouched() && settings.model === p.model) {
    settings.model = newest(p);
    modelLabel();
  }
  // Without an API key, start on an account that is already signed in.
  await signed;
  const account = providers.find(q => q.signedIn);
  if (!p.configured && account && untouched()) {
    settings = {...settings, provider: account.name, model: account.model};
    modelLabel();
  }
}
init();
