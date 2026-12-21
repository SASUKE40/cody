#![doc = include_str!("../docs/rust.md")]

mod sdk;
pub use execution::Mode as ExecutionMode;
pub use sdk::{Agent, Error, RunSummary};
mod account;
mod api;
mod atif;
mod chat;
mod cli;
mod context;
mod execution;
mod image;
#[cfg(feature = "cli")]
mod models;
mod preview;
mod provider;
mod python;
mod responses;
mod session;
mod stream;
#[cfg(feature = "cli")]
mod tui;
mod ui;
#[cfg(feature = "cli")]
mod update;

use cli::Args;
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};

const SYSTEM_PROMPT: &str = "You are a coding agent. You run inside a minimal framework with one loop and one tool, `code`, a persistent Python interpreter.

You decide how to approach the task and manage your context. Complete the task as accurately and efficiently as possible.
Avoid repeating work. Once the task is complete and verified, finish.

Your editable conversation history is stored in `context_path`. You may shorten or reorganize it to stay focused.

Check your work. When finished, reply without calling a tool. State what you produced and where.";

const OUTPUT_LIMIT: usize = 50_000;
const OUTPUT_KEEP: usize = 20_000;

/// $ per million tokens: (input, output, cache write, cache read).
type Price = (f64, f64, f64, f64);

fn pricing(provider: &str, model: &str) -> Option<Price> {
    if matches!(provider, "gemini" | "custom") && model == "gemini-4-neon" {
        return Some((3.0, 15.0, 3.0, 0.15));
    }
    if provider != "anthropic" {
        return None;
    }
    Some(match model {
        "claude-opus-5-5" => (4.0, 20.0, 5.0, 0.20),
        "claude-sonnet-5-5" => (2.0, 10.0, 2.5, 0.10),
        "claude-haiku-5-5" => (0.10, 0.50, 0.125, 0.01),
        "claude-fable-5-2" => (8.0, 40.0, 10.0, 0.20),
        _ => return None,
    })
}

#[derive(Default)]
struct Totals {
    input: u64,
    output: u64,
    cache_write: u64,
    cache_read: u64,
    cost: f64,
    context: u64,
}

impl Totals {
    /// Add one call's usage; returns that call's cost when the model is priced.
    fn add(&mut self, usage: &Value, price: Option<Price>) -> Option<f64> {
        let n = |k: &str| usage[k].as_u64().unwrap_or(0);
        let (i, o, w, r) =
            (n("input_tokens"), n("output_tokens"), n("cache_creation_input_tokens"), n("cache_read_input_tokens"));
        self.input += i;
        self.output += o;
        self.cache_write += w;
        self.cache_read += r;
        self.context = i + w + r + o;
        let (pi, po, pw, pr) = price?;
        let cost = (i as f64 * pi + o as f64 * po + w as f64 * pw + r as f64 * pr) / 1e6;
        self.cost += cost;
        Some(cost)
    }

    /// The running use a chat shows: everything sent, everything written, the cost and the last call's size.
    fn report(&self, priced: bool) -> Value {
        json!({
            "input_tokens": self.input + self.cache_read + self.cache_write,
            "output_tokens": self.output,
            "cost_usd": priced.then_some(self.cost),
            "context_tokens": self.context,
        })
    }

    fn atif(&self, priced: bool) -> atif::Totals {
        atif::Totals {
            input: self.input,
            output: self.output,
            cache_write: self.cache_write,
            cache_read: self.cache_read,
            cost: priced.then_some(self.cost),
        }
    }
}

// Start small for short instructions. Increase effort when the work proves
// more involved, without spending a separate model call to classify the task.
#[derive(Default)]
struct Workload {
    task_chars: usize,
    rounds: usize,
    failures: usize,
}

impl Workload {
    fn new(task: &str) -> Self {
        Self { task_chars: task.trim().chars().count(), ..Self::default() }
    }

    fn effort(&self) -> &'static str {
        if self.failures >= 2 || self.rounds >= 10 || self.task_chars > 1200 {
            "high"
        } else if self.failures > 0 || self.rounds >= 5 || self.task_chars > 240 {
            "medium"
        } else {
            "low"
        }
    }
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn elapsed(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 { format!("{}h{:02}m{:02}s", s / 3600, s / 60 % 60, s % 60) } else { format!("{}m{:02}s", s / 60, s % 60) }
}

fn status_line(turn: u64, t: &Totals, priced: bool, start: Instant) -> String {
    let cost = if priced { format!("${:.3}", t.cost) } else { "$?".into() };
    format!(
        "[turn {turn} | context {} tokens | tokens so far: {} in ({} cache read, {} cache write), {} out | cost {cost} | elapsed {}]",
        thousands(t.context),
        thousands(t.input + t.cache_read + t.cache_write),
        thousands(t.cache_read),
        thousands(t.cache_write),
        thousands(t.output),
        elapsed(start.elapsed()),
    )
}

fn tool_def(timeout: u64) -> Value {
    json!({
        "name": "code",
        "description": format!(
    "Run Python 3 in a persistent interpreter. Import modules as needed. \
    Captures stdout, stderr and the last expression's repr. Timeout ({timeout}s) resets Python.

Large or repeated results are abbreviated. Use context_path to inspect omitted text. This JSON file holds prior user and assistant messages \
    as content blocks. Outputs over {OUTPUT_LIMIT} characters include a file reference when saved. \
    To compact history, overwrite it with an array starting and ending with user, preserving tool_use/result pairs. The current turn is appended afterward."),
        "input_schema": {
            "type": "object",
            "properties": {"code": {"type": "string", "description": "Python source to execute."}},
            "required": ["code"],
            "additionalProperties": false
        },
        "strict": true
    })
}

/// Between chat prompts the last message can be a completed assistant reply.
fn validate_history(v: &Value, after_reply: bool) -> Result<Vec<Value>, String> {
    let msgs = v.as_array().ok_or("not a JSON array")?;
    if msgs.is_empty() {
        return Err("empty array".into());
    }
    let mut pending: Vec<String> = Vec::new();
    for (i, m) in msgs.iter().enumerate() {
        let role = m["role"].as_str().ok_or(format!("message {i} has no role"))?;
        if role != "user" && role != "assistant" {
            return Err(format!("message {i} has role {role:?}"));
        }
        if m.get("content").is_none() {
            return Err(format!("message {i} has no content"));
        }
        let blocks = m["content"].as_array().cloned().unwrap_or_default();
        if role == "user" {
            for b in &blocks {
                if b["type"] == "tool_result" {
                    let id = b["tool_use_id"].as_str().unwrap_or("");
                    pending.retain(|p| p != id);
                }
            }
            if !pending.is_empty() {
                return Err(format!("message {i}: tool_use {} has no tool_result", pending.join(", ")));
            }
        } else {
            if !pending.is_empty() {
                return Err(format!("message {i}: tool_use {} has no tool_result", pending.join(", ")));
            }
            pending =
                blocks.iter().filter(|b| b["type"] == "tool_use").filter_map(|b| b["id"].as_str().map(String::from)).collect();
        }
    }
    if !pending.is_empty() {
        return Err(format!("tool_use {} has no tool_result", pending.join(", ")));
    }
    if msgs[0]["role"] != "user" {
        return Err("must start with a user message".into());
    }
    if !after_reply && msgs[msgs.len() - 1]["role"] != "user" {
        return Err("must end with a user message".into());
    }
    Ok(msgs.clone())
}

fn clip_output(out: String, state_dir: &Path, name: &str) -> String {
    if out.chars().count() <= OUTPUT_LIMIT {
        return out;
    }
    let path = state_dir.join("outputs").join(name);
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    let saved = std::fs::write(&path, &out).is_ok();
    let chars: Vec<char> = out.chars().collect();
    let head: String = chars[..OUTPUT_KEEP].iter().collect();
    let tail: String = chars[chars.len() - OUTPUT_KEEP..].iter().collect();
    let note = if saved { format!("full output saved to {}", path.display()) } else { "full output could not be saved".into() };
    // Keep the file reference visible in the shorter preview sent to the model.
    format!("[{note}]\n{head}\n\n[... {} characters cut ...]\n\n{tail}", chars.len() - 2 * OUTPUT_KEEP)
}

fn append_jsonl(path: &Path, v: &Value) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{v}");
    }
}

#[doc(hidden)]
#[cfg(feature = "cli")]
pub fn cli_main() -> i32 {
    use cli::{USAGE, parse_args};
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("cody: {e}\n\n{USAGE}");
            return 2;
        }
    };
    run(args).unwrap_or_else(|error| {
        eprintln!("cody: {error}");
        2
    })
}

#[cfg(feature = "cli")]
fn run(mut args: Args) -> Result<i32, String> {
    if args.models {
        println!("{}", models::list(args.provider, args.base_url)?);
        return Ok(0);
    }
    if args.tui {
        return tui::run(args).map_err(|e| e.to_string());
    }
    let mut ui = ui::Ui::new(args.interactive, args.rpc, args.ask, args.stream);
    if args.interactive && !args.rpc {
        eprintln!("Cody  •  Type a task or steer during a run. /cancel stops at the next action. /exit quits.");
    }
    if args.task.is_empty() && (args.resume.is_none() || args.rpc) {
        let Some(task) = ui.prompt() else {
            return Ok(0);
        };
        args.task = task;
    }
    match agent(args, &mut ui) {
        Ok(run) => Ok(match run.exit_reason {
            "done" => 0,
            "cancelled" => 130,
            "max_turns" | "missing_usage" | "budget_exhausted" => 3,
            _ => 1,
        }),
        Err(e) => {
            ui.fail(&e);
            Err(e)
        }
    }
}

fn agent(mut args: Args, ui: &mut ui::Ui<'_>) -> Result<RunSummary, String> {
    let output = ui.output();
    args.cwd = if args.cwd == Path::new(".") {
        std::env::current_dir().map_err(|e| e.to_string())?
    } else {
        args.cwd.canonicalize().map_err(|e| format!("{}: {e}", args.cwd.display()))?
    };
    if !args.cwd.is_dir() {
        return Err("working directory must be a directory".into());
    }
    args.state_dir = args.cwd.join(&args.state_dir);
    let mut system = context::instructions(&args.cwd, !args.no_agents, &args.skills, &args.extensions)?;
    if args.mode != execution::Mode::Host {
        system.push_str("\nSandbox active. No network. The project is mounted at /work.");
        if args.mode == execution::Mode::ReadOnly {
            system.push_str(" Read-only. Report findings without attempting changes.");
        }
    }
    let extensions = args
        .extensions
        .iter()
        .map(|p| std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    let (mut session, provider) = session::Session::open(&mut args)?;
    let mut images = std::mem::take(&mut args.images);
    images.append(&mut ui.images);
    ui.vision = account::find(provider.name).is_none();
    if !ui.vision && !images.is_empty() {
        return Err(image::ACCOUNT.into());
    }
    context::attach(&mut session.history, images);
    let client = api::Client::new(provider, args.fallbacks, args.stream, output);
    let model = &client.provider.model;
    let anthropic = client.provider.anthropic();
    let mut effort_mode = client.provider.supports_effort().then_some(args.effort.as_str());
    let price = pricing(client.provider.name, model);
    if args.budget.is_some() && price.is_none() {
        return Err("no known pricing for this model, use --token-budget".into());
    }
    let state_dir = std::fs::canonicalize(&args.state_dir).map_err(|e| e.to_string())?;
    let (run_dir, _lock) = session::lock(&state_dir, args.interactive || args.rpc)?;
    let context_path = run_dir.join("context.json");
    let trajectory = run_dir.join("trajectory.jsonl");
    let mut snapshot = context::write(&context_path, &session.history)?;
    let execution =
        execution::Execution { cwd: args.cwd, mode: args.mode, python: args.python, state: state_dir, context: context_path.clone(), extensions };
    execution.check()?;
    let mut py = python::Python::new(execution, Duration::from_secs(args.code_timeout));
    let tools = json!([tool_def(args.code_timeout)]);
    let start = Instant::now();
    let mut totals = Totals::default();
    let id = session.id.clone();
    if args.task.is_empty() {
        args.task = session.task.clone();
    }
    output.log(format_args!("[cody] session {id}  {}/{model}  {}", client.provider.name, args.mode.name()));
    append_jsonl(
        &trajectory,
        &json!({"type": "task", "session_id":id, "resumed":session.resumed, "task": args.task, "provider": client.provider.name, "model": model, "effort": effort_mode}),
    );
    let priced = price.is_some();
    let mut atif = atif::Trajectory::new(run_dir.join("trajectory.json"), model, effort_mode, &tools);
    atif.push("system", json!({"message": system}));
    atif.push("user", json!({"message": args.task}));
    atif.save();

    // `text` is the final message, or what went wrong with the provider.
    let finish = |ui: &mut ui::Ui<'_>, atif: &mut atif::Trajectory, reason: &'static str, turn: u64, totals: &Totals, text: &str| {
        let (final_text, error) = if reason == "api_error" { ("", Some(text)) } else { (text, None) };
        let elapsed_secs = start.elapsed().as_secs_f64();
        atif.set_totals(&totals.atif(priced), json!({"turns": turn, "exit_reason": reason, "elapsed_secs": elapsed_secs}));
        atif.save();
        let summary = RunSummary {
            session_id: id.clone(),
            exit_reason: reason,
            turns: turn,
            input_tokens: totals.input,
            cache_read_input_tokens: totals.cache_read,
            cache_creation_input_tokens: totals.cache_write,
            output_tokens: totals.output,
            cost_usd: priced.then_some(totals.cost),
            elapsed_secs,
            final_message: final_text.to_owned(),
            error: error.map(str::to_owned),
        };
        let _ = std::fs::write(run_dir.join("summary.json"), serde_json::to_string_pretty(&summary).unwrap());
        ui.finish(&summary);
        output.log(format_args!("[cody] {reason}: {}", status_line(turn, totals, priced, start)));
        summary
    };

    let mut turn = 0u64;
    let mut workload = Workload::new(&args.task);
    let mut recoveries = 0;
    let mut truncations = 0;
    let threshold = args.context_tokens * 3;
    let mut actions = Vec::new();
    loop {
        let compacted = session.compact(threshold, false);
        if compacted {
            append_jsonl(&trajectory, &json!({"type":"auto_compact","turn":turn}));
        }
        // Publish the completed turn before the next request, even at the turn limit.
        if turn > 0 || compacted {
            snapshot = context::write(&context_path, &session.history)?;
        }
        session.save().map_err(|e| format!("checkpoint: {e}"))?;
        if args.max_turns.is_some_and(|m| turn >= m) {
            return Ok(finish(ui, &mut atif, "max_turns", turn, &totals, ""));
        }
        turn += 1;
        let mut effort = match effort_mode {
            Some("auto") => Some(workload.effort()),
            fixed => fixed,
        };
        let request = |level| client.create(&system, &session.history, &tools, args.max_tokens, level);
        let response = loop {
            let result = request(effort);
            let Err(error) = &result else { break result };
            let Some(level) = effort else { break result };
            if anthropic || client.provider.responses() || !chat::effort_rejected(error) {
                break result;
            }
            // Each retry strictly lowers the request. Keep the accepted setting on later turns.
            effort = if level == "max" && error.contains("xhigh") { Some("xhigh") } else { None };
            output.log(format_args!("[cody] provider rejected effort {level}, retrying with {}", effort.unwrap_or("the provider default")));
            effort_mode = effort;
        };
        let resp = match response {
            Ok(r) => r,
            Err(e) => {
                let error = e.to_lowercase();
                let overflow = [
                    "context_length_exceeded",
                    "context window",
                    "prompt is too long",
                    "maximum context length",
                    "too many input tokens",
                ]
                .iter()
                .any(|s| error.contains(s));
                let malformed =
                    e.starts_with("invalid tool arguments") || e.starts_with("bad JSON") || e.starts_with("incomplete stream");
                // An invalid response may still have been billed. Without usage
                // data, never automatically spend more under a configured budget.
                let retry_invalid = malformed && args.tokens.is_none() && args.budget.is_none();
                if recoveries == 0
                    && ((overflow && session.compact(threshold, true)) || retry_invalid)
                {
                    recoveries += 1;
                    if malformed {
                        context::note(
                            &mut session.history,
                            "The last response was malformed or incomplete. No calls ran. Retry with complete JSON tool arguments.",
                        );
                    }
                    append_jsonl(
                        &trajectory,
                        &json!({"type":"retry","turn":turn,"reason":if overflow{"overflow"}else{"malformed"}}),
                    );
                    output.log(format_args!("[cody] retrying after {}", if overflow { "context reduction" } else { "invalid response" }));
                    continue;
                }
                output.log(format_args!("cody: API error: {}", api::plain(&e)));
                append_jsonl(&trajectory, &json!({"type": "error", "turn": turn, "error": e}));
                atif.push("system", json!({"message": format!("API error: {e}")}));
                return Ok(finish(ui, &mut atif, "api_error", turn, &totals, &api::plain(&e)));
            }
        };
        recoveries = 0;
        let call_cost = totals.add(&resp["usage"], price);
        ui::event(args.rpc, "usage", totals.report(priced));
        append_jsonl(&trajectory, &json!({"type": "response", "turn": turn, "effort": effort, "response": resp}));
        let content = resp["content"].as_array().cloned().unwrap_or_default();
        let stop = resp["stop_reason"].as_str().unwrap_or("");
        let text: String =
            content.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n");
        if args.stream && !text.is_empty() && resp["streamed"] != true {
            output.delta(&text);
            if !args.rpc {
                eprintln!();
            }
        }
        if !text.is_empty() && !args.stream && !args.rpc && content.iter().any(|b| b["type"] == "tool_use") {
            output.log(format_args!("[cody] turn {turn}: {text}"));
        }
        let status = status_line(turn, &totals, priced, start);
        let thinking: Vec<&str> = content
            .iter()
            .filter(|b| b["type"] == "thinking")
            .filter_map(|b| b["thinking"].as_str())
            .filter(|t| !t.is_empty())
            .collect();
        let mut step = json!({
            "model_name": resp["model"],
            "reasoning_effort": effort,
            "message": text,
            "reasoning_content": if thinking.is_empty() { Value::Null } else { json!(thinking.join("\n")) },
            "metrics": atif::step_metrics(&resp["usage"], call_cost),
            "llm_call_count": 1,
            "extra": {"turn": turn, "message_id": resp["id"], "stop_reason": stop, "status": status},
        });

        let total_tokens = totals.input + totals.output + totals.cache_read + totals.cache_write;
        let missing = (args.tokens.is_some() || args.budget.is_some())
            && (!resp["usage"]["input_tokens"].is_u64() || !resp["usage"]["output_tokens"].is_u64());
        if missing
            || args.budget.is_some_and(|limit| totals.cost >= limit)
            || args.tokens.is_some_and(|limit| total_tokens >= limit)
        {
            atif.push("agent", step);
            let reason = if missing { "missing_usage" } else { "budget_exhausted" };
            return Ok(finish(ui, &mut atif, reason, turn, &totals, &text));
        }
        if stop == "refusal" {
            output.log(format_args!("cody: model refused: {}", resp["stop_details"]));
            step["extra"]["stop_details"] = resp["stop_details"].clone();
            atif.push("agent", step);
            return Ok(finish(ui, &mut atif, "refusal", turn, &totals, &text));
        }
        let calls: Vec<Value> = content.iter().filter(|b| b["type"] == "tool_use").cloned().collect();

        if stop == "max_tokens" {
            truncations += 1;
            if truncations >= 3 {
                atif.push("agent", step);
                return Ok(finish(ui, &mut atif, "repeated_truncation", turn, &totals, ""));
            }
            // A cut-off tool call can't be run; keep the rest and tell the model.
            let mut kept: Vec<Value> = content.into_iter().filter(|b| b["type"] != "tool_use").collect();
            if !kept.iter().any(|b| b["type"] == "text") {
                kept.push(json!({"type": "text", "text": "[cut off]"}));
            }
            let note = "Your last reply hit the output token limit and was cut off; no tool call was run.";
            session.history.push(json!({"role": "assistant", "content": kept}));
            context::note(&mut session.history, note);
            context::note(&mut session.history, &status);
            step["observation"] = json!({"results": [{"content": note}]});
            atif.push("agent", step);
            atif.set_totals(&totals.atif(priced), json!({"turns": turn}));
            atif.save();
            continue;
        }
        truncations = 0;
        if let Ok(notes) = ui.poll() {
            actions.extend(notes);
        } else {
            return Ok(finish(ui, &mut atif, "cancelled", turn, &totals, ""));
        }
        if !actions.is_empty() {
            append_jsonl(&trajectory, &json!({"type":"steered","turn":turn,"notes":actions}));
            context::note(&mut session.history, &status);
            for note in actions.drain(..) {
                context::note(&mut session.history, &note);
                session.current.push(note.clone());
                atif.push("user", json!({"message":note}));
            }
            context::attach(&mut session.history, std::mem::take(&mut ui.images));
            continue;
        }
        if calls.is_empty() {
            if text.trim().is_empty() || stop == "tool_use" {
                return Ok(finish(ui, &mut atif, "invalid_response", turn, &totals, ""));
            }
            session.history.push(json!({"role":"assistant","content":content}));
            snapshot = context::write(&context_path, &session.history)?;
            session.save().map_err(|e| e.to_string())?;
            atif.push("agent", step);
            let summary = finish(ui, &mut atif, "done", turn, &totals, &text);
            if args.max_turns.is_some_and(|m| turn >= m) {
                return Ok(summary);
            }
            let Some(next) = ui.prompt() else {
                return Ok(summary);
            };
            match context::edited(&context_path, &snapshot, true) {
                Ok(Some(history)) => session.history = history,
                Ok(None) => {}
                Err(e) => output.log(format_args!("[cody] context file rejected, history unchanged: {e}")),
            }
            context::note(&mut session.history, &status);
            context::note(&mut session.history, &next);
            session.current = vec![next.clone()];
            atif.push("user", json!({"message":next}));
            context::attach(&mut session.history, std::mem::take(&mut ui.images));
            workload = Workload::new(&next);
            continue;
        }

        // A killed process cannot know how far a command got. Mark the
        // previous checkpoint as uncertain before executing side effects.
        session.pending(&calls).map_err(|e| format!("checkpoint: {e}"))?;
        let mut results = Vec::new();
        let mut cancelled = false;
        for (i, call) in calls.iter().enumerate() {
            match ui.poll() {
                Ok(notes) => actions.extend(notes),
                Err(()) => cancelled = true,
            }
            ui::event(args.rpc, "tool", json!({"turn":turn,"name":call["name"],"id":call["id"]}));
            let id = call["id"].as_str().unwrap_or_default();
            let (output, is_error) = match call["input"]["code"].as_str() {
                _ if cancelled || !actions.is_empty() => ("Skipped because the user changed direction.".into(), true),
                Some(code) if call["name"] == "code" => match if args.ask { ui.approve(code) } else { Ok(true) } {
                    Ok(true) => {
                        let o = py.run(code);
                        (o.output, o.is_error)
                    }
                    Ok(false) => ("Permission denied by user.".into(), true),
                    Err(()) => {
                        cancelled = true;
                        ("Cancelled by user.".into(), true)
                    }
                },
                Some(_) => (format!("unknown tool {}; the only tool is code", call["name"]), true),
                None => ("missing string field `code`".to_string(), true),
            };
            let output = clip_output(output, &run_dir, &format!("turn{turn}-{i}.txt"));
            let output = if output.is_empty() { "(no output)".to_string() } else { output };
            if args.rpc && args.ask {
                ui::event(true, "tool_result", json!({"id":id,"output":output,"is_error":is_error}));
            }
            results.push(json!({"type": "tool_result", "tool_use_id": id, "content": output, "is_error": is_error}));
        }

        match ui.poll() {
            Ok(notes) => actions.extend(notes),
            Err(()) => cancelled = true,
        }
        let mut notes = std::mem::take(&mut actions);
        session.current.extend_from_slice(&notes);
        if !notes.is_empty() {
            append_jsonl(&trajectory, &json!({"type":"steered","turn":turn,"notes":notes}));
        }
        match context::edited(&context_path, &snapshot, false) {
            Ok(Some(history)) => {
                let before = session.history.len();
                let after = history.len();
                append_jsonl(&trajectory, &json!({"type":"context_replaced","turn":turn,"messages_before":before,"messages_after":after}));
                step["extra"]["context_replaced"] = json!({"messages_before":before,"messages_after":after});
                session.history = history;
                notes.push(format!("[context replaced from {}]", context_path.display()));
            }
            Ok(None) => {}
            Err(e) => notes.push(format!("[context file rejected, history unchanged: {e}]")),
        }

        workload.rounds += 1;
        if results.iter().any(|r| r["is_error"] == true && r["content"] != "Permission denied by user.") {
            workload.failures += 1;
        }
        append_jsonl(&trajectory, &json!({"type": "tool_results", "turn": turn, "results": results}));
        step["tool_calls"] = calls
            .iter()
            .map(|c| {
                let arguments = if c["input"].is_object() { c["input"].clone() } else { json!({"input": c["input"]}) };
                json!({"tool_call_id": c["id"], "function_name": c["name"], "arguments": arguments})
            })
            .collect();
        // Retain the original results in the trajectory and the editable conversation.
        let mut observed: Vec<Value> = results
            .iter()
            .map(|r| json!({"source_call_id": r["tool_use_id"], "content": r["content"], "extra": {"is_error": r["is_error"]}}))
            .collect();
        observed.extend(notes.iter().map(|n| json!({"content": n})));
        // Include time spent running the entire batch of calls.
        let status = status_line(turn, &totals, priced, start);
        step["extra"]["status"] = json!(status);
        step["observation"] = json!({"results": observed});
        atif.push("agent", step);
        atif.set_totals(&totals.atif(priced), json!({"turns": turn}));
        atif.save();

        session.history.push(json!({"role": "assistant", "content": content}));
        let mut user_content = results;
        for n in notes {
            user_content.push(json!({"type": "text", "text": n}));
        }
        session.history.push(json!({"role": "user", "content": user_content}));
        context::attach(&mut session.history, std::mem::take(&mut ui.images));
        context::note(&mut session.history, &status);
        if cancelled {
            context::write(&context_path, &session.history)?;
            session.save().map_err(|e| e.to_string())?;
            return Ok(finish(ui, &mut atif, "cancelled", turn, &totals, ""));
        }
    }
}
