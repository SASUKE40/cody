//! Line-oriented terminal and JSON-RPC front ends. Only the agent loop changes
//! the conversation. Steering is consumed at safe boundaries between actions.
use serde_json::{Value, json};
use std::io::{self, BufRead, IsTerminal, Write};
use std::sync::mpsc::{Receiver, channel};

pub struct Ui<'a> {
    approval: Option<&'a mut dyn FnMut(&str) -> bool>,
    interactive: bool,
    stream: bool,
    rpc: bool,
    input: Option<Receiver<String>>,
    active_id: Option<Value>,
    /// Images of the prompts and notes accepted since the agent last took them.
    pub images: Vec<Value>,
    /// False for account clients, which take text only.
    pub vision: bool,
}

fn send(value: Value) {
    println!("{value}");
    let _ = io::stdout().flush();
}

fn error(id: Value, code: i32, message: &str) {
    send(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}));
}

pub fn event(rpc: bool, method: &str, params: Value) {
    if rpc {
        send(json!({"jsonrpc":"2.0","method":method,"params":params}));
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Output {
    Silent,
    Terminal,
    Rpc,
}

impl Output {
    pub fn log(self, args: std::fmt::Arguments<'_>) {
        if self != Self::Silent {
            eprintln!("{args}");
        }
    }

    pub fn delta(self, text: &str) {
        match self {
            Self::Silent => {}
            Self::Rpc => event(true, "delta", json!({"text":text})),
            Self::Terminal => {
                eprint!("{text}");
                let _ = io::stderr().flush();
            }
        }
    }
}

impl<'a> Ui<'a> {
    pub fn embedded(approval: &'a mut dyn FnMut(&str) -> bool) -> Self {
        Self { approval: Some(approval), ..Self::new(false, false, false, false) }
    }

    pub fn output(&self) -> Output {
        if self.approval.is_some() {
            Output::Silent
        } else if self.rpc {
            Output::Rpc
        } else {
            Output::Terminal
        }
    }

    pub fn new(interactive: bool, rpc: bool, ask: bool, stream: bool) -> Self {
        let input = (interactive || ask).then(|| {
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                for line in io::stdin().lock().lines().map_while(Result::ok) {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            });
            rx
        });
        Self { approval: None, interactive, rpc, input, stream, active_id: None, images: Vec::new(), vision: true }
    }

    fn request(line: &str) -> Option<Value> {
        let Ok(req) = serde_json::from_str::<Value>(line) else {
            error(Value::Null, -32700, "Parse error");
            return None;
        };
        let id = req["id"].clone();
        if req["jsonrpc"] != "2.0" || !req["method"].is_string() || !(id.is_null() || id.is_number() || id.is_string()) {
            error(Value::Null, -32600, "Invalid request");
            return None;
        }
        Some(req)
    }

    fn rpc_input(&mut self, req: Value, busy: bool) -> Option<String> {
        let id = req["id"].clone();
        let result = match req["method"].as_str().unwrap() {
            "status" => Ok(json!({"busy":busy})),
            "cancel" if busy => Ok(json!(true)),
            "prompt" if busy => Err((-32001, "Busy, use steer")),
            "steer" | "cancel" if !busy => Err((-32001, "No active prompt")),
            "prompt" | "steer" => {
                let Ok(images) = crate::image::decode(&req["params"]["images"]) else {
                    if req.get("id").is_some() {
                        error(id, -32602, "Expected base64 PNG, JPEG, GIF or WebP images up to 5 MB");
                    }
                    return None;
                };
                if !self.vision && !images.is_empty() {
                    Err((-32602, crate::image::ACCOUNT))
                } else if let Some(text) = req["params"]["text"].as_str().filter(|s| !s.trim().is_empty()) {
                    self.images.extend(images);
                    if !busy {
                        self.active_id = req.get("id").cloned();
                        return Some(text.into());
                    }
                    if req.get("id").is_some() {
                        send(json!({"jsonrpc":"2.0","id":id,"result":true}));
                    }
                    return Some(text.into());
                } else {
                    Err((-32602, "Expected params.text"))
                }
            }
            _ => Err((-32601, "Method not found")),
        };
        if req.get("id").is_some() {
            match result {
                Ok(v) => send(json!({"jsonrpc":"2.0","id":id,"result":v})),
                Err((code, msg)) => error(id, code, msg),
            }
        }
        if busy && req["method"] == "cancel" { Some(String::new()) } else { None }
    }

    pub fn prompt(&mut self) -> Option<String> {
        if !self.interactive {
            return None;
        }
        loop {
            if !self.rpc {
                eprint!("cody> ");
            }
            let line = self.input.as_ref()?.recv().ok()?;
            if self.rpc {
                if let Some(text) = Self::request(&line).and_then(|req| self.rpc_input(req, false)) {
                    return Some(text);
                }
            } else {
                match line.trim() {
                    "/exit" | "/quit" => return None,
                    "" => continue,
                    _ => return Some(line),
                }
            }
        }
    }

    // Err means cancel. Don't start pending tool calls after a change in direction.
    pub fn poll(&mut self) -> Result<Vec<String>, ()> {
        let mut notes = Vec::new();
        if self.interactive {
            while let Ok(line) = self.input.as_ref().unwrap().try_recv() {
                if self.rpc {
                    if let Some(text) = Self::request(&line).and_then(|req| self.rpc_input(req, true)) {
                        if text.is_empty() {
                            return Err(());
                        }
                        notes.push(text);
                    }
                } else if matches!(line.trim(), "/cancel" | "/exit" | "/quit") {
                    return Err(());
                } else if !line.trim().is_empty() {
                    notes.push(line);
                }
            }
        }
        Ok(notes)
    }

    pub fn approve(&mut self, code: &str) -> Result<bool, ()> {
        if let Some(approve) = &mut self.approval {
            return Ok(approve(code));
        }
        if self.rpc {
            // Bind the answer to this exact request, independent of model-supplied IDs.
            let token = crate::atif::uuid4();
            event(true, "approval", json!({"token":token,"code":code}));
            loop {
                let line = self.input.as_ref().unwrap().recv().map_err(|_| ())?;
                let Some(msg) = Self::request(&line) else { continue };
                match msg["method"].as_str() {
                    Some("approve") => {
                        if msg["params"]["token"] != token || !msg["params"]["allow"].is_boolean() {
                            if let Some(id) = msg.get("id") {
                                error(id.clone(), -32602, "Expected current approval token and boolean allow");
                            }
                            continue;
                        }
                        if let Some(id) = msg.get("id") {
                            send(json!({"jsonrpc":"2.0","id":id,"result":true}));
                        }
                        return Ok(msg["params"]["allow"] == true);
                    }
                    Some("steer") => {
                        if let Some(id) = msg.get("id") {
                            error(id.clone(), -32001, "Resolve the pending approval or cancel");
                        }
                    }
                    _ => {
                        if self.rpc_input(msg, true).is_some() {
                            return Err(());
                        }
                    }
                }
            }
        }
        eprintln!("Run this Python code?\n{}", code.escape_debug());
        eprint!("Allow once [y/N] ");
        Ok(self.input.as_ref().and_then(|rx| rx.recv().ok()).is_some_and(|v| matches!(v.trim(), "y" | "yes")))
    }

    #[cfg(feature = "cli")]
    pub fn fail(&mut self, why: &str) {
        if let Some(id) = self.active_id.take() {
            error(id, -32000, why);
        }
    }

    pub fn finish(&mut self, summary: &crate::RunSummary) {
        if self.output() == Output::Silent {
            return;
        }
        if self.rpc {
            if let Some(id) = self.active_id.take() {
                send(json!({"jsonrpc":"2.0","id":id,"result":summary}));
            }
        } else if summary.exit_reason == "done" && !(self.stream && io::stdout().is_terminal() && io::stderr().is_terminal()) {
            println!("{}", summary.final_message);
        }
    }
}
