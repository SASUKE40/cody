//! A full-screen client of the same single-tool engine as the line prompt.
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
use std::{io, sync::mpsc::TryRecvError, time::Duration};
use worker::Worker;

struct Screen;
impl Drop for Screen {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), DisableBracketedPaste, LeaveAlternateScreen, Show);
        let _ = terminal::disable_raw_mode();
    }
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
    directory: String,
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
        Ok(())
    }

    fn push(&mut self, role: &'static str, text: impl Into<String>) {
        self.messages.push((role, text.into()));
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
            "/help" => self.push("Cody", "/login   ·   /model provider/model   ·   /image path   ·   /new   ·   /quit\nAlt+Enter  New line     ↑ ↓  History     PgUp PgDn  Scroll\nEnter  Send or steer   Esc  Cancel at the next action"),
            "/image" => self.push("Cody", "Drop an image on the terminal or type /image path. It goes with your next message."),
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
            _ if input.starts_with("/login ") && self.busy => self.push("Cody", "Finish the current task before signing in."),
            _ if input.starts_with("/login ") => match crate::account::named(input[7..].trim()) {
                Err(e) => self.push("Error", e),
                Ok(account) => {
                    execute!(io::stdout(), DisableBracketedPaste, LeaveAlternateScreen, Show)?;
                    terminal::disable_raw_mode()?;
                    let login = account.login();
                    terminal::enable_raw_mode()?;
                    execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste, Hide)?;
                    match login {
                        Ok(()) => return self.submit(format!("/model {}", account.name), true),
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
                let (provider, model) = name.split_once('/').map_or((name, None), |(p, m)| (p, Some(m.to_owned())));
                match Provider::resolve(Some(provider.into()), model, None) {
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
            "/new" => self.push("Cody", "Cancel the current task with Esc before starting a new conversation."),
            _ if input.starts_with("/model ") => self.push("Cody", "Wait for the current reply before changing models."),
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
            self.status = if reason == "done" {
                let n: u64 = ["input_tokens", "output_tokens", "cache_read_input_tokens", "cache_creation_input_tokens"]
                    .iter()
                    .filter_map(|k| r[k].as_u64())
                    .sum();
                let cost = r["cost_usd"].as_f64().map(|c| format!(" · ${c:.3}")).unwrap_or_default();
                format!("{} tokens{cost}", crate::thousands(n))
            } else {
                reason.replace('_', " ")
            };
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

fn chat(mut args: Args) -> io::Result<i32> {
    let directory = std::env::current_dir()?.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let model = Provider::resolve(args.provider.clone(), args.model.clone(), args.base_url.clone())
        .map(|p| format!("{} / {}", p.name, p.model))
        .unwrap_or_else(|_| "/model".into());
    let first = std::mem::take(&mut args.task);
    let mut app = App {
        images: std::mem::take(&mut args.images),
        args,
        directory,
        model,
        worker: None,
        editor: Editor::default(),
        messages: Vec::new(),
        pending: None,
        busy: false,
        status: String::new(),
        scroll: 0,
    };
    terminal::enable_raw_mode()?;
    let _screen = Screen;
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
