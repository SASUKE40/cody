//! Cody: a minimal coding-agent harness. One loop, one tool (`code`, persistent Python).

mod api;
mod atif;
mod chat;
mod cli;
mod context;
mod execution;
mod preview;
mod provider;
mod python;
mod session;
mod stages;
mod stream;
mod ui;

use cli::{Args, USAGE, parse_args};
use serde_json::{Value, json};
use stages::{Run, Stage};
use std::path::Path;
use std::time::{Duration, Instant};

const SYSTEM_PROMPT: &str = "You are a coding agent. Follow the project instructions. Use code to inspect only what you need. \
Start with a focused search, diff or short line range. Expand when needed. Reuse Python variables and print only relevant findings. \
Check your changes. Finish with a concise reply describing the result and any remaining issues.";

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
    "Run persistent Python 3. Captures stdout, stderr and the last expression's repr. Timeout ({timeout}s) resets Python. \
    Use search(pattern, path='.', limit=10) for up to limit regex matches, read(path, start=1, end=None) for inclusive lines, \
    edit(path, old, new) for one exact replacement and shell(command, *, check=True, timeout=None) to print output and raise on failure. \
    quote(source) holds Python without running it. splice(quote('assert ... == ...'), quote('x + 1'), 42) fills ... with code or scalar literals. \
    Use standalone ... for statements. f = stage(quote('x * ...'), 3, inputs='x') compiles once. Inspect f.source and call f(4) for 12.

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

/// Check a model-edited history before adopting it.
fn validate_history(v: &Value) -> Result<Vec<Value>, String> {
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
    if msgs[0]["role"] != "user" || msgs[msgs.len() - 1]["role"] != "user" {
        return Err("must start and end with a user message".into());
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

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("cody: {e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    let result = run(args).unwrap_or_else(|error| {
        eprintln!("cody: {error}");
        2
    });
    std::process::exit(result);
}

fn run(args: Args) -> Result<i32, String> {
    let mut ui = ui::Ui::new(args.interactive, args.rpc, args.ask, args.stream);
    let result = agent(args, &mut ui);
    if let Err(e) = &result {
        ui.fail(e);
    }
    result
}

fn agent(mut args: Args, ui: &mut ui::Ui) -> Result<i32, String> {
    if args.interactive && !args.rpc {
        eprintln!("Cody  •  Type a task or steer during a run. /cancel stops at the next action. /exit quits.");
    }
    if args.task.is_empty() && (args.resume.is_none() || args.rpc) {
        let Some(task) = ui.prompt() else {
            return Ok(0);
        };
        args.task = task;
    }
    let mut system = context::instructions(!args.no_agents, &args.skills, &args.extensions)?;
    if args.mode != execution::Mode::Host {
        system.push_str("\nSandbox active. No network. The project is mounted at /work.");
        if args.mode == execution::Mode::ReadOnly {
            system.push_str(" Read-only. Report findings without attempting changes.");
        }
    }
    if args.staged {
        system.push_str(
            "\nUse staged computation when inputs arrive at different times. Compute known values early, \
            specialize a quoted Python body with stage(template, *early, inputs=('x', 'y')), then call the generated \
            function with the remaining data. Reuse it across calls. Its last expression is returned. \
            Keep ordinary one-off work direct.",
        );
    }
    if args.verify.is_some() {
        system.push_str("\nA separate verification command runs after your proposed final reply. Repair any check failures reported back to you.");
    }
    let extensions = args
        .extensions
        .iter()
        .map(|p| std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    let (mut session, provider) = session::Session::open(&mut args)?;
    let mut client = api::Client::new(provider, args.fallbacks, args.stream, args.rpc);
    let model = &client.provider.model;
    let anthropic = client.provider.anthropic();
    let mut effort_mode = client.provider.supports_effort().then_some(args.effort.as_str());
    let price = pricing(client.provider.name, model);
    if args.budget.is_some() && price.is_none() {
        return Err("no known pricing for this model, use --token-budget".into());
    }
    let state_dir = std::fs::canonicalize(&args.state_dir).map_err(|e| e.to_string())?;
    let _lock = session::lock(&state_dir)?;
    let context_path = state_dir.join("context.json");
    let trajectory = state_dir.join("trajectory.jsonl");
    std::fs::write(&context_path, serde_json::to_vec(&session.history).unwrap()).map_err(|e| e.to_string())?;
    let execution = execution::Execution { mode: args.mode, python: args.python, state: state_dir.clone(), extensions };
    execution.check()?;
    let mut py = python::Python::new(execution, Duration::from_secs(args.code_timeout));
    let tools = json!([tool_def(args.code_timeout)]);
    let start = Instant::now();
    let mut run = Run::default();
    let id = session.id.clone();
    if args.task.is_empty() {
        args.task = session.task.clone();
    }
    eprintln!("[cody] session {id}  {}/{model}  {}", client.provider.name, args.mode.name());
    append_jsonl(
        &trajectory,
        &json!({"type": "task", "session_id":id, "resumed":session.resumed, "task": args.task, "provider": client.provider.name, "model": model, "effort": effort_mode}),
    );
    let priced = price.is_some();
    let mut atif = atif::Trajectory::new(state_dir.join("trajectory.json"), model, effort_mode, &tools);
    atif.push("system", json!({"message": system}));
    atif.push("user", json!({"message": args.task}));
    atif.save();

    let finish = |ui: &mut ui::Ui, atif: &mut atif::Trajectory, reason: &str, turn: u64, run: &mut Run, final_text: &str| {
        run.end_stage(priced);
        let totals = &run.total;
        let elapsed_secs = start.elapsed().as_secs_f64();
        let mut extra = json!({"turns": turn, "exit_reason": reason, "elapsed_secs": elapsed_secs});
        run.include_stages(&mut extra, priced);
        atif.set_totals(&totals.atif(priced), extra);
        atif.save();
        let mut summary = json!({
            "session_id": id,
            "exit_reason": reason,
            "turns": turn,
            "input_tokens": totals.input,
            "cache_read_input_tokens": totals.cache_read,
            "cache_creation_input_tokens": totals.cache_write,
            "output_tokens": totals.output,
            "cost_usd": if price.is_some() { json!(totals.cost) } else { Value::Null },
            "elapsed_secs": elapsed_secs,
            "final_message": final_text,
        });
        run.include_stages(&mut summary, priced);
        let _ = std::fs::write(state_dir.join("summary.json"), serde_json::to_string_pretty(&summary).unwrap());
        ui.finish(reason, final_text, &summary);
        eprintln!("[cody] {reason}: {}", status_line(turn, totals, price.is_some(), start));
    };

    let mut turn = 0u64;
    let mut workload = Workload::new(&args.task);
    let system_len = system.len();
    let readonly = args.mode == execution::Mode::ReadOnly;
    let mut recoveries = 0;
    let mut truncations = 0;
    let threshold = args.context_tokens * 3;
    let mut actions = Vec::new();
    loop {
        if context::compact(&mut session.history, &session.task, threshold, false) {
            append_jsonl(&trajectory, &json!({"type":"auto_compact","turn":turn}));
        }
        session.save().map_err(|e| format!("checkpoint: {e}"))?;
        if args.max_turns.is_some_and(|m| turn >= m) {
            finish(ui, &mut atif, "max_turns", turn, &mut run, "");
            return Ok(3);
        }
        turn += 1;
        if let Some(stage) = session.stage
            && run.begin_turn(stage, turn)
        {
            system.truncate(system_len);
            system.push('\n');
            system.push_str(stage.instruction());
            client.stream = args.stream && stage == Stage::Verify;
            let name = stage.name();
            ui::event(args.rpc, "stage", json!({"turn":turn,"stage":name}));
            append_jsonl(&trajectory, &json!({"type":"stage","turn":turn,"stage":name}));
            atif.push("system", json!({"message":stage.instruction(),"extra":{"stage":name}}));
        }
        let mut effort = match effort_mode {
            Some("auto") if session.verification_failed => Some("high"),
            Some("auto") => Some(workload.effort()),
            fixed => fixed,
        };
        let request = |level| client.create(&system, &session.history, &tools, args.max_tokens, level);
        let mut response = request(effort);
        if let Err(error) = &response
            && !anthropic
            && effort_mode == Some("auto")
            && (error.starts_with("HTTP 400:") || error.starts_with("HTTP 422:"))
            && error.contains("reasoning_effort")
        {
            // A gateway rejected the optional field. Retry without it once
            // and use the server default for the rest of this session.
            effort_mode = None;
            effort = None;
            response = request(None);
        }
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
                    && ((overflow && context::compact(&mut session.history, &session.task, threshold, true)) || retry_invalid)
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
                    eprintln!("[cody] retrying after {}", if overflow { "context reduction" } else { "invalid response" });
                    continue;
                }
                eprintln!("cody: API error: {e}");
                append_jsonl(&trajectory, &json!({"type": "error", "turn": turn, "error": e}));
                atif.push("system", json!({"message": format!("API error: {e}")}));
                finish(ui, &mut atif, "api_error", turn, &mut run, "");
                return Ok(1);
            }
        };
        recoveries = 0;
        let call_cost = run.add(&resp["usage"], price);
        let totals = &run.total;
        append_jsonl(&trajectory, &json!({"type": "response", "turn": turn, "effort": effort, "response": resp}));
        let content = resp["content"].as_array().cloned().unwrap_or_default();
        let stop = resp["stop_reason"].as_str().unwrap_or("");
        let text: String =
            content.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n");
        if client.stream && !text.is_empty() && resp["streamed"] != true {
            ui::delta(args.rpc, &text);
            if !args.rpc {
                eprintln!();
            }
        }
        if !text.is_empty() && !args.stream && !args.rpc && content.iter().any(|b| b["type"] == "tool_use") {
            eprintln!("[cody] turn {turn}: {text}");
        }
        let status = status_line(turn, totals, price.is_some(), start);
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
        if let Some(stage) = session.stage {
            step["extra"]["stage"] = json!(stage.name());
        }

        let total_tokens = totals.input + totals.output + totals.cache_read + totals.cache_write;
        let missing = (args.tokens.is_some() || args.budget.is_some())
            && (!resp["usage"]["input_tokens"].is_u64() || !resp["usage"]["output_tokens"].is_u64());
        if missing
            || args.budget.is_some_and(|limit| totals.cost >= limit)
            || args.tokens.is_some_and(|limit| total_tokens >= limit)
        {
            atif.push("agent", step);
            let reason = if missing { "missing_usage" } else { "budget_exhausted" };
            let answer = if matches!(session.stage, Some(Stage::Inspect | Stage::Implement)) { "" } else { &text };
            finish(ui, &mut atif, reason, turn, &mut run, answer);
            return Ok(3);
        }
        if stop == "refusal" {
            eprintln!("cody: model refused: {}", resp["stop_details"]);
            step["extra"]["stop_details"] = resp["stop_details"].clone();
            atif.push("agent", step);
            finish(ui, &mut atif, "refusal", turn, &mut run, &text);
            return Ok(1);
        }
        let calls: Vec<Value> = content.iter().filter(|b| b["type"] == "tool_use").cloned().collect();

        if stop == "max_tokens" {
            truncations += 1;
            if truncations >= 3 {
                atif.push("agent", step);
                finish(ui, &mut atif, "repeated_truncation", turn, &mut run, "");
                return Ok(1);
            }
            // A cut-off tool call can't be run; keep the rest and tell the model.
            let mut kept: Vec<Value> = content.into_iter().filter(|b| b["type"] != "tool_use").collect();
            if !kept.iter().any(|b| b["type"] == "text") {
                kept.push(json!({"type": "text", "text": "[cut off]"}));
            }
            let note = "Your last reply hit the output token limit and was cut off; no tool call was run.";
            session.history.push(json!({"role": "assistant", "content": kept}));
            context::note(&mut session.history, note);
            step["observation"] = json!({"results": [{"content": note}]});
            atif.push("agent", step);
            run.checkpoint(&mut atif, priced, turn);
            continue;
        }
        truncations = 0;
        if let Ok(notes) = ui.poll() {
            actions.extend(notes);
        } else {
            finish(ui, &mut atif, "cancelled", turn, &mut run, "");
            return Ok(130);
        }
        if !actions.is_empty() {
            append_jsonl(&trajectory, &json!({"type":"steered","turn":turn,"notes":actions}));
            for note in actions.drain(..) {
                context::note(&mut session.history, &note);
                atif.push("user", json!({"message":note}));
            }
            continue;
        }
        if calls.is_empty() {
            if text.trim().is_empty() || stop == "tool_use" {
                finish(ui, &mut atif, "invalid_response", turn, &mut run, "");
                return Ok(1);
            }
            session.history.push(json!({"role":"assistant","content":content}));
            if let Some(next) = session.stage.and_then(|stage| stage.next(readonly)) {
                // A tool-free reply is a handoff until verification. Keep it in
                // history without treating it as the answer or running --verify.
                let note = if next == Stage::Implement { "[Cody] Begin implementation." } else { "[Cody] Begin verification." };
                context::note(&mut session.history, note);
                session.stage = Some(next);
                atif.push("agent", step);
                atif.push("user", json!({"message":note}));
                run.end_stage(priced);
                run.checkpoint(&mut atif, priced, turn);
                continue;
            }
            if let Some(command) = &args.verify {
                ui::event(args.rpc, "verify", json!({"turn":turn}));
                let check = py.verify(command, args.phased || args.staged);
                let output = clip_output(check.output, &state_dir, &format!("verify-{turn}.txt"));
                append_jsonl(&trajectory, &json!({"type":"verification","turn":turn,"passed":!check.is_error,"output":output}));
                step["extra"]["verified"] = json!(!check.is_error);
                if check.is_error {
                    eprintln!("[cody] verification failed: {output}");
                    let note = format!("Verification failed. Correct the cause before finishing. Output:\n{output}");
                    context::note(&mut session.history, &note);
                    atif.push("agent", step);
                    atif.push("user", json!({"message":note}));
                    if session.verification_failed {
                        session.save().map_err(|e| e.to_string())?;
                        finish(ui, &mut atif, "verification_failed", turn, &mut run, "");
                        return Ok(4);
                    }
                    session.verification_failed = true;
                    if args.phased && !readonly {
                        session.stage = Some(Stage::Implement);
                    }
                    run.end_stage(priced);
                    run.checkpoint(&mut atif, priced, turn);
                    continue;
                }
            }
            session.stage = None;
            session.save().map_err(|e| e.to_string())?;
            atif.push("agent", step);
            finish(ui, &mut atif, "done", turn, &mut run, &text);
            if args.max_turns.is_some_and(|m| turn >= m) {
                return Ok(0);
            }
            let Some(next) = ui.prompt() else {
                return Ok(0);
            };
            context::note(&mut session.history, &next);
            atif.push("user", json!({"message":next}));
            workload = Workload::new(&next);
            session.stage = args.phased.then_some(Stage::Inspect);
            session.verification_failed = false;
            continue;
        }

        // Expose the history before this turn to Python so the model can rewrite (compact) it.
        let snapshot = serde_json::to_string(&session.history).unwrap();
        std::fs::write(&context_path, &snapshot).map_err(|e| e.to_string())?;

        // A killed process cannot know how far a command got. Mark the
        // previous checkpoint as uncertain before executing side effects.
        session.pending(&calls).map_err(|e| format!("checkpoint: {e}"))?;
        let mut results = Vec::new();
        let mut computation = python::Computation::default();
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
                        let o = py.run(code, args.staged.then_some(&mut computation));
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
            let output = clip_output(output, &state_dir, &format!("turn{turn}-{i}.txt"));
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
        if !notes.is_empty() {
            append_jsonl(&trajectory, &json!({"type":"steered","turn":turn,"notes":notes}));
        }
        match std::fs::read_to_string(&context_path) {
            Ok(after) if after != snapshot => {
                match serde_json::from_str::<Value>(&after).map_err(|e| e.to_string()).and_then(|v| validate_history(&v)) {
                    Ok(new_history) => {
                        append_jsonl(
                            &trajectory,
                            &json!({"type": "context_replaced", "turn": turn, "messages_before": session.history.len(), "messages_after": new_history.len()}),
                        );
                        step["extra"]["context_replaced"] =
                            json!({"messages_before": session.history.len(), "messages_after": new_history.len()});
                        session.history = new_history;
                        notes.push(format!("[context replaced from {}]", context_path.display()));
                    }
                    Err(e) => notes.push(format!("[context file rejected, history unchanged: {e}]")),
                }
            }
            Ok(_) => {}
            Err(e) => notes.push(format!("[context file unreadable, history unchanged: {e}]")),
        }

        if let Some(record) = computation.report(turn, &step["metrics"]) {
            ui::event(args.rpc, "computation", record.clone());
            append_jsonl(&trajectory, &json!({"type":"computation","turn":turn,"computation":record}));
            step["extra"]["computation"] = record.clone();
            run.computations.push(record);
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
        step["observation"] = json!({"results": observed});
        atif.push("agent", step);
        run.checkpoint(&mut atif, priced, turn);

        session.history.push(json!({"role": "assistant", "content": content}));
        let mut user_content = results;
        for n in notes {
            user_content.push(json!({"type": "text", "text": n}));
        }
        session.history.push(json!({"role": "user", "content": user_content}));
        if cancelled {
            session.save().map_err(|e| e.to_string())?;
            finish(ui, &mut atif, "cancelled", turn, &mut run, "");
            return Ok(130);
        }
    }
}
