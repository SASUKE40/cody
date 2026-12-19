//! A full-screen client of the same single-tool engine as the line prompt.
mod menu;
mod view;
mod worker;

use crate::{Args, provider::Provider};
use crossterm::{
    cursor::{Hide, Show},
    event::{self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{self, Write},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};
use worker::Worker;

struct Screen;
impl Drop for Screen {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), DisableBracketedPaste, LeaveAlternateScreen, Show);
        let _ = terminal::disable_raw_mode();
    }
}

/// What the worker has used so far. It reports this after each reply.
#[derive(Default)]
struct Usage {
    input: u64,
    output: u64,
    cost: Option<f64>,
    context: u64,
}

#[derive(Default)]
struct Editor {
    text: Vec<char>,
    cursor: usize,
    history: Vec<String>,
    back: usize,
    draft: String,
}

impl Editor {
    fn insert(&mut self, text: &str) {
        let chars = text.chars().filter(|c| !c.is_control() || *c == '\n' || *c == '\t');
        let old = self.text.len();
        self.text.splice(self.cursor..self.cursor, chars);
        self.cursor += self.text.len() - old;
    }

    fn recall(&mut self, older: bool) {
        if self.back == 0 {
            self.draft = self.text.iter().collect();
        }
        self.back = if older { (self.back + 1).min(self.history.len()) } else { self.back.saturating_sub(1) };
        let line = if self.back == 0 { &self.draft } else { &self.history[self.history.len() - self.back] };
        self.text = line.chars().collect();
        self.cursor = self.text.len();
    }

    fn take(&mut self) -> String {
        self.cursor = 0;
        self.back = 0;
        self.text.drain(..).collect()
    }

    fn set(&mut self, text: &str) {
        self.text = text.chars().collect();
        self.cursor = self.text.len();
        self.back = 0;
    }
}

// The commands and keys, in two aligned columns.
fn help() -> String {
    let keys = [
        ("Enter", "Send, or steer a running task"),
        ("Alt+Enter", "New line"),
        ("↑ ↓", "Earlier and later messages"),
        ("PgUp PgDn", "Scroll"),
        ("Esc", "Cancel at the next action, or clear the draft"),
        ("Ctrl+C", "Quit"),
    ];
    let commands = menu::COMMANDS.iter().map(|(name, argument, about)| (format!("/{name} {argument}"), *about));
    let rows: Vec<(String, &str)> = commands.chain(keys.map(|(key, about)| (key.to_owned(), about))).collect();
    let wide = rows.iter().map(|(name, _)| name.trim_end().chars().count()).max().unwrap_or(0);
    let line = |(name, about): &(String, &str)| format!("{:<wide$}   {about}", name.trim_end());
    let (commands, keys) = rows.split_at(menu::COMMANDS.len());
    let lines: Vec<String> = commands.iter().map(line).chain([String::new()]).chain(keys.iter().map(line)).collect();
    lines.join("\n")
}

// Terminals paste dropped files as shell-escaped paths.
fn dropped(text: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut chars = text.trim().chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '\'' | '"') => quote = Some(c),
            (None, '\\') => word.extend(chars.next()),
            (None, ' ') => paths.extend((!word.is_empty()).then(|| std::mem::take(&mut word))),
            _ => word.push(c),
        }
    }
    paths.extend((!word.is_empty()).then_some(word));
    paths
}

struct App {
    args: Args,
    /// Images that go with the next message.
    images: Vec<Value>,
    worker: Option<Worker>,
    editor: Editor,
    messages: Vec<(&'static str, String)>,
    model: String,
    busy: bool,
    pending: Option<String>,
    status: String,
    scroll: usize,
    /// The working folder, with the home folder written as a tilde.
    folder: String,
    usage: Usage,
    /// Whether the terminal has a light background, when it says.
    light: Option<bool>,
    /// The chosen row of the command menu.
    pick: usize,
    /// The models each provider has named, and the provider being asked.
    listed: HashMap<String, Vec<String>>,
    listing: Option<(String, Receiver<Vec<String>>)>,
    /// The accounts that are signed in, once their clients have answered.
    ready: Vec<&'static str>,
    checking: Option<Receiver<Vec<&'static str>>>,
    checked: bool,
}

impl App {
    fn start(&mut self) -> io::Result<()> {
        let a = &self.args;
        let mut flags = a.worker_args.clone();
        for (flag, value) in [("--provider", &a.provider), ("--model", &a.model), ("--base-url", &a.base_url)] {
            if let Some(v) = value {
                flags.extend([flag.into(), v.clone()]);
            }
        }
        if let Some(id) = &a.resume {
            if id.is_empty() {
                flags.push("--continue".into());
            } else {
                flags.extend(["--session".into(), id.clone()]);
            }
        }
        self.worker = Some(Worker::start(&flags)?);
        self.usage = Usage::default();
        Ok(())
    }

    // The engine reports a failure on stderr and in its reply. Show it once, as the error.
    fn push(&mut self, role: &'static str, text: impl Into<String>) {
        let text = text.into();
        let same = |notice: &str, error: &str| notice.strip_prefix("cody: ").is_some_and(|said| said == error);
        match (self.messages.last(), role) {
            (Some(("Error", error)), "Notice") if same(&text, error) => return,
            (Some(("Notice", notice)), "Error") if same(notice, &text) => {
                self.messages.pop();
            }
            _ => {}
        }
        self.messages.push((role, text));
    }

    /// What the draft can become, while it is a command.
    fn menu(&self) -> Vec<menu::Choice> {
        if self.pending.is_some() {
            return Vec::new();
        }
        menu::choices(&self.editor.text.iter().collect::<String>(), &self.listed, &self.ready)
    }

    // Ask the provider named in `/model provider/` for its models, once. The
    // clients say who is signed in the first time a model is chosen.
    fn list(&mut self) {
        let draft: String = self.editor.text.iter().collect();
        if draft.starts_with("/model") && !self.checked {
            self.checked = true;
            let (tx, checking) = mpsc::channel();
            std::thread::spawn(move || tx.send(crate::account::ready()));
            self.checking = Some(checking);
        }
        let Some((name, _)) = draft.strip_prefix("/model ").and_then(|rest| rest.trim_start().split_once('/')) else {
            return;
        };
        let asked = self.listing.as_ref().is_some_and(|(asking, _)| asking == name);
        if asked || self.listed.contains_key(name) || menu::preset(name).is_none() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let provider = name.to_owned();
        std::thread::spawn(move || {
            let models = crate::models::list(Some(provider), None).unwrap_or_default();
            let ids = models.as_array().into_iter().flatten().filter_map(|m| m["id"].as_str().map(str::to_owned));
            let _ = tx.send(ids.collect());
        });
        self.listing = Some((name.to_owned(), rx));
    }

    fn submit(&mut self, text: String, commands: bool) -> io::Result<bool> {
        let input = text.trim();
        if input.is_empty() {
            return Ok(true);
        }
        self.scroll = 0;
        let input = if commands { input } else { "" };
        match input {
            "/exit" | "/quit" => return Ok(false),
            "/help" => self.push("Help", help()),
            "/image" => self.push("Help", "Drop an image on the terminal or type /image path. It goes with your next message."),
            _ if input.starts_with("/image ") => {
                for path in dropped(&input[7..]) {
                    match crate::image::read(&path) {
                        Ok(image) => self.images.push(image),
                        Err(e) => self.push("Error", e),
                    }
                }
            }
            "/new" if !self.busy => {
                self.worker = None;
                self.args.resume = None;
                self.messages.clear();
                self.status.clear();
            }
            "/login" => self.push("Accounts", "/login chatgpt   ·   claude   ·   gemini   ·   copilot"),
            _ if input.starts_with("/login ") && self.busy => self.push("Help", "Finish the current task before signing in."),
            _ if input.starts_with("/login ") => match crate::account::named(input[7..].trim()) {
                Err(e) => self.push("Error", e),
                Ok(account) => {
                    execute!(io::stdout(), DisableBracketedPaste, LeaveAlternateScreen, Show)?;
                    terminal::disable_raw_mode()?;
                    let login = account.login();
                    terminal::enable_raw_mode()?;
                    execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste, Hide)?;
                    match login {
                        Ok(()) => {
                            self.ready.push(account.name);
                            return self.submit(format!("/model {}", account.name), true);
                        }
                        Err(e) => self.push("Error", e),
                    }
                }
            },
            "/model" => {
                let names = crate::provider::catalog();
                let names: Vec<_> = names.as_array().unwrap().iter().filter_map(|p| p["name"].as_str()).collect();
                self.push("Models", format!("/model provider/model\n{}", names.join("  ")));
            }
            _ if input.starts_with("/model ") && !self.busy => {
                let name = input[7..].trim();
                // `provider/` alone means the provider's default.
                let (provider, model) = name.split_once('/').map_or((name, None), |(p, m)| (p, Some(m.to_owned())));
                let model = model.filter(|m| !m.is_empty());
                match Provider::resolve(Some(provider.into()), model, None, None) {
                    Ok(p) => {
                        self.worker = None;
                        self.args.provider = Some(p.name.into());
                        self.args.model = Some(p.model.clone());
                        self.args.base_url = None;
                        self.args.resume = None;
                        self.model = format!("{} / {}", p.name, p.model);
                        self.messages.clear();
                        self.status.clear();
                    }
                    Err(error) => self.push("Error", error),
                }
            }
            "/cancel" if self.busy => self.cancel()?,
            "/cancel" => {}
            "/new" => self.push("Help", "Cancel the current task with Esc before starting a new conversation."),
            _ if input.starts_with("/model ") => self.push("Help", "Wait for the current reply before changing models."),
            _ => {
                if self.worker.is_none() {
                    self.start()?;
                }
                let method = if self.busy { "steer" } else { "prompt" };
                let images: Vec<&str> = self.images.iter().map(crate::image::data).collect();
                self.worker.as_mut().unwrap().send(method, json!({"text":text, "images":images}))?;
                self.editor.history.push(text.clone());
                let sent = match self.images.drain(..).count() {
                    0 => text,
                    1 => format!("{text}\n[1 image]"),
                    n => format!("{text}\n[{n} images]"),
                };
                self.push("You", sent);
                self.busy = true;
                self.status = "Thinking".into();
            }
        }
        Ok(true)
    }

    fn cancel(&mut self) -> io::Result<()> {
        if let Some(worker) = self.worker.as_mut() {
            worker.send("cancel", Value::Null)?;
            self.pending = None;
            self.status = "Cancelling".into();
        }
        Ok(())
    }

    fn receive(&mut self, msg: Value) {
        let p = &msg["params"];
        if let Some(warning) = msg["warning"].as_str() {
            self.push("Notice", warning);
        } else if let Some(error) = msg["error"]["message"].as_str() {
            self.push("Error", error);
            if msg["id"] == "prompt" {
                self.busy = false;
                self.status.clear();
            }
        } else if msg["id"] == "prompt" {
            let r = &msg["result"];
            let reason = r["exit_reason"].as_str().unwrap_or("stopped");
            if let Some(error) = r["error"].as_str() {
                self.push("Error", error);
            }
            self.busy = false;
            self.pending = None;
            // The bottom line already shows what a finished task used.
            self.status = if reason == "done" { String::new() } else { reason.replace('_', " ") };
        } else {
            match msg["method"].as_str() {
                Some("delta") => {
                    self.status = "Writing".into();
                    let text = p["text"].as_str().unwrap_or("");
                    if let Some(("Cody", last)) = self.messages.last_mut() {
                        last.push_str(text);
                    } else {
                        self.push("Cody", text);
                    }
                }
                Some("usage") => {
                    let n = |k: &str| p[k].as_u64().unwrap_or(0);
                    self.usage = Usage {
                        input: n("input_tokens"),
                        output: n("output_tokens"),
                        cost: p["cost_usd"].as_f64(),
                        context: n("context_tokens"),
                    };
                }
                Some("approval") => {
                    self.pending = p["token"].as_str().map(str::to_owned);
                    self.push("Python", p["code"].as_str().unwrap_or(""));
                    self.scroll = 0;
                    self.status = "Review code".into();
                }
                Some("tool_result") => {
                    let text = p["output"].as_str().unwrap_or("").trim_end();
                    if !text.is_empty() {
                        self.push(if p["is_error"] == true { "Error" } else { "Result" }, text);
                    }
                    self.status = "Thinking".into();
                }
                _ => {}
            }
        }
    }

    fn update(&mut self) -> bool {
        let mut changed = false;
        if let Some(ready) = self.checking.as_ref().and_then(|found| found.try_recv().ok()) {
            self.ready = ready;
            self.checking = None;
            changed = true;
        }
        match self.listing.as_ref().map(|(_, found)| found.try_recv()) {
            Some(Ok(models)) => {
                let (name, _) = self.listing.take().unwrap();
                self.listed.insert(name, models);
                self.pick = 0;
                changed = true;
            }
            Some(Err(TryRecvError::Disconnected)) => self.listing = None,
            _ => {}
        }
        while let Some(worker) = self.worker.as_ref() {
            match worker.events.try_recv() {
                Ok(msg) => {
                    self.receive(msg);
                    changed = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.worker = None;
                    self.pending = None;
                    if self.busy {
                        self.status = "Stopped".into();
                        self.busy = false;
                    }
                    return true;
                }
            }
        }
        changed
    }

    fn input(&mut self, event: Event) -> io::Result<bool> {
        use KeyCode::*;
        if let Event::Paste(s) = &event
            && self.pending.is_none()
        {
            // Text that names only image files attaches them.
            let images: Result<Vec<_>, _> = dropped(s).iter().map(|path| crate::image::read(path)).collect();
            match images {
                Ok(images) if !images.is_empty() => self.images.extend(images),
                _ => self.editor.insert(&s.replace("\r\n", "\n").replace('\r', "\n")),
            }
        }
        let Event::Key(k) = event else { return Ok(true) };
        if k.kind == KeyEventKind::Release {
            return Ok(true);
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let page = terminal::size()?.1.saturating_sub(9).max(1) as usize;
        // An open menu takes the arrows, Tab and Enter.
        let menu = self.menu();
        let before = self.editor.text.clone();
        if !menu.is_empty() && !ctrl {
            let pick = self.pick.min(menu.len() - 1);
            let plain = !k.modifiers.intersects(KeyModifiers::ALT | KeyModifiers::SHIFT);
            match k.code {
                Up => self.pick = (pick + menu.len() - 1) % menu.len(),
                Down => self.pick = (pick + 1) % menu.len(),
                Enter if plain && menu[pick].run => {
                    self.editor.take();
                    self.pick = 0;
                    return self.submit(menu[pick].draft.clone(), true);
                }
                Enter | Tab if plain => {
                    self.editor.set(&menu[pick].draft);
                    self.pick = 0;
                    self.list();
                }
                _ => {}
            }
            if matches!(k.code, Up | Down | Tab) || (k.code == Enter && plain) {
                return Ok(true);
            }
        }
        let outcome = self.key(k, ctrl, page);
        if self.editor.text != before {
            self.pick = 0;
            self.list();
        }
        outcome
    }

    fn key(&mut self, k: event::KeyEvent, ctrl: bool, page: usize) -> io::Result<bool> {
        use KeyCode::*;
        let e = &mut self.editor;
        match k.code {
            PageUp => self.scroll = self.scroll.saturating_add(page),
            PageDown => self.scroll = self.scroll.saturating_sub(page),
            Char('c') if ctrl && (!self.busy || self.status == "Cancelling") => return Ok(false),
            Esc | Char('c') if self.busy && (k.code == Esc || ctrl) => self.cancel()?,
            Char('d') if ctrl && e.text.is_empty() && !self.busy => return Ok(false),
            Char('y' | 'n') if ctrl && self.pending.is_some() && k.kind == KeyEventKind::Press => {
                let allow = k.code == Char('y');
                let token = self.pending.take().unwrap();
                self.worker.as_mut().unwrap().send("approve", json!({"token":token,"allow":allow}))?;
                self.status = if allow { "Running" } else { "Declined" }.into();
                self.scroll = 0;
            }
            _ if self.pending.is_some() => {}
            Enter if k.modifiers.intersects(KeyModifiers::ALT | KeyModifiers::SHIFT) => e.insert("\n"),
            Enter => {
                let text = e.take();
                return self.submit(text, true);
            }
            Char(c) if !ctrl => e.insert(&c.to_string()),
            Char('u') if ctrl => {
                e.take();
            }
            Up => e.recall(true),
            Down => e.recall(false),
            Home => e.cursor = 0,
            End => e.cursor = e.text.len(),
            Left => e.cursor = e.cursor.saturating_sub(1),
            Right => e.cursor = (e.cursor + 1).min(e.text.len()),
            Backspace if e.cursor > 0 => {
                e.cursor -= 1;
                e.text.remove(e.cursor);
            }
            Delete if e.cursor < e.text.len() => {
                e.text.remove(e.cursor);
            }
            Esc => {
                e.take();
                self.images.clear();
                self.scroll = 0;
            }
            _ => {}
        }
        Ok(true)
    }
}

/// Run the chat. A newer release found meanwhile is installed once the screen is restored.
pub fn run(args: Args) -> io::Result<i32> {
    let update = crate::update::background();
    let code = chat(args);
    if let Some(line) = crate::update::finish(update) {
        println!("{line}");
    }
    code
}

/// How bright a color is, from the terminal's reply to a color question: rgb:ffff/ffff/ffff.
fn bright(reply: &str) -> Option<bool> {
    let mut parts = reply.split_once("rgb:")?.1.split('/').map(|part| {
        let hex: String = part.chars().take_while(char::is_ascii_hexdigit).take(4).collect();
        let most = (1u32 << (4 * hex.len() as u32)) - 1;
        Some(u32::from_str_radix(&hex, 16).ok()? as f64 / most as f64)
    });
    let (r, g, b) = (parts.next()??, parts.next()??, parts.next()??);
    Some(0.2126 * r + 0.7152 * g + 0.0722 * b > 0.5)
}

/// Asks the terminal for its background color. A terminal that does not answer
/// may still give its colors in COLORFGBG, as text;background.
fn light() -> Option<bool> {
    let mut out = io::stdout();
    let _ = out.write_all(b"\x1b]11;?\x1b\\").and_then(|_| out.flush());
    let until = Instant::now() + Duration::from_millis(150);
    let mut reply = String::new();
    // The reply arrives as keys: the escapes around it carry Alt or Ctrl, its text does not.
    while event::poll(until.saturating_duration_since(Instant::now())).unwrap_or(false) {
        let Ok(Event::Key(k)) = event::read() else { continue };
        match k.code {
            KeyCode::Char(c) if !k.modifiers.intersects(KeyModifiers::ALT | KeyModifiers::CONTROL) => reply.push(c),
            _ if reply.contains("rgb:") => break,
            _ => {}
        }
    }
    bright(&reply).or_else(|| {
        let back: u8 = std::env::var("COLORFGBG").ok()?.rsplit(';').next()?.parse().ok()?;
        Some(back == 7 || back == 15)
    })
}

fn chat(mut args: Args) -> io::Result<i32> {
    let home = std::env::var("HOME").unwrap_or_default();
    let folder = std::env::current_dir()?.to_string_lossy().into_owned();
    let folder = match folder.strip_prefix(&home) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => format!("~{rest}"),
        _ => folder,
    };
    let model = Provider::resolve(args.provider.clone(), args.model.clone(), args.base_url.clone(), None)
        .map(|p| format!("{} / {}", p.name, p.model))
        .unwrap_or_else(|_| "/model".into());
    let first = std::mem::take(&mut args.task);
    let mut app = App {
        images: std::mem::take(&mut args.images),
        args,
        model,
        worker: None,
        editor: Editor::default(),
        messages: Vec::new(),
        pending: None,
        busy: false,
        status: String::new(),
        scroll: 0,
        folder,
        usage: Usage::default(),
        light: None,
        pick: 0,
        listed: HashMap::new(),
        listing: None,
        ready: Vec::new(),
        checking: None,
        checked: false,
    };
    terminal::enable_raw_mode()?;
    let _screen = Screen;
    app.light = light();
    execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste, Hide)?;
    if !first.is_empty() && !app.submit(first, false)? {
        return Ok(0);
    }
    let mut changed = true;
    loop {
        if app.update() || changed {
            app.draw()?;
            changed = false;
        }
        if event::poll(Duration::from_millis(40))? {
            if !app.input(event::read()?)? {
                return Ok(0);
            }
            changed = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_paste_and_recall_a_draft() {
        let mut editor = Editor::default();
        editor.history.push("previous".into());
        editor.insert("a界");
        editor.cursor = 1;
        editor.insert("β\n\x1b");
        assert_eq!(editor.cursor, 3);
        editor.recall(true);
        assert_eq!(editor.text.iter().collect::<String>(), "previous");
        editor.recall(false);
        assert_eq!(editor.take(), "aβ\n界");
        assert_eq!(editor.cursor, 0);
    }

    #[test]
    fn dropped_files_are_shell_escaped_paths() {
        assert_eq!(dropped(" /tmp/a\\ b.png '/tmp/c d.png' \"e.png\"  f.png\n"), ["/tmp/a b.png", "/tmp/c d.png", "e.png", "f.png"]);
        assert!(dropped("  ").is_empty());
    }
}
