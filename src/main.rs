//! Cody: a minimal coding-agent harness. One loop, one tool (`code`, persistent Python).

mod api;
mod atif;
mod chat;
mod provider;
mod python;

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SYSTEM_PROMPT: &str = "You are a coding agent. You run inside a minimal framework: one loop that sends this conversation to you, executes the tools you call, and appends their results. Nothing else is decided for you. How you approach the task, how you use your context, and so on are all yours to manage. We do not restrict how you complete the task; your goal is to complete it as efficiently and accurately as possible, giving it your best effort.

Tool: code.

After each turn the framework appends one line with the turn number, the current context size, tokens and cost so far, and elapsed time. When the task is done, reply without calling a tool: that reply ends the task, so say what was produced and where.";

const OUTPUT_LIMIT: usize = 50_000;
const OUTPUT_KEEP: usize = 20_000;

struct Args {
    task: String,
    provider: Option<String>,
    model: Option<String>,
    base_url: Option<String>,
    effort: String,
    max_tokens: Option<u64>,
    max_turns: Option<u64>,
    code_timeout: u64,
    state_dir: PathBuf,
    python: String,
    fallbacks: bool,
}

const USAGE: &str = "usage: cody [options] <task> | cody [options] --task-file <path>

options:
  --providers           list providers, key names and default models
  --provider <name>     select a provider (or set CODY_PROVIDER)
  --model <id>          model ID or provider/model (or set CODY_MODEL)
  --base-url <url>      custom Chat Completions API base including version (CODY_BASE_URL)
  --effort <level>      Anthropic only, low|medium|high|xhigh|max (default high)
  --max-tokens <n>      output limit per turn (Anthropic 32000, others use provider default)
  --max-turns <n>       stop after n turns (default: no limit)
  --code-timeout <s>    per-call timeout for the code tool (default 1800)
  --state-dir <dir>     where context.json, trajectory.json (ATIF), trajectory.jsonl and summary.json go (default .cody)
  --python <bin>        Python interpreter (default python3)
  --no-fallbacks        disable Anthropic server-side refusal fallbacks

examples:
  cody --provider gemini 'explain this project'
  cody --model ollama/qwen3 'run the tests'
  cody --base-url http://localhost:4000/v1 --model my-model 'review my changes'";

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        task: String::new(),
        provider: None,
        model: None,
        base_url: None,
        effort: "high".into(),
        max_tokens: None,
        max_turns: None,
        code_timeout: 1800,
        state_dir: PathBuf::from(".cody"),
        python: "python3".into(),
        fallbacks: true,
    };
    let mut it = std::env::args().skip(1);
    let mut task_parts = Vec::new();
    while let Some(arg) = it.next() {
        let mut val = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "--providers" => {
                provider::list();
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("cody {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "--provider" => a.provider = Some(val(&arg)?),
            "--model" => a.model = Some(val(&arg)?),
            "--base-url" => a.base_url = Some(val(&arg)?),
            "--effort" => a.effort = val(&arg)?,
            "--max-tokens" => a.max_tokens = Some(val(&arg)?.parse().map_err(|e| format!("--max-tokens: {e}"))?),
            "--max-turns" => a.max_turns = Some(val(&arg)?.parse().map_err(|e| format!("--max-turns: {e}"))?),
            "--code-timeout" => a.code_timeout = val(&arg)?.parse().map_err(|e| format!("--code-timeout: {e}"))?,
            "--state-dir" => a.state_dir = val(&arg)?.into(),
            "--python" => a.python = val(&arg)?,
            "--task-file" => {
                let p = val(&arg)?;
                a.task = std::fs::read_to_string(&p).map_err(|e| format!("{p}: {e}"))?;
            }
            "--no-fallbacks" => a.fallbacks = false,
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            _ => task_parts.push(arg),
        }
    }
    if !task_parts.is_empty() {
        a.task = task_parts.join(" ");
    }
    if a.task.trim().is_empty() {
        return Err("no task given".into());
    }
    Ok(a)
}

/// $ per million tokens: (input, output, cache write, cache read).
fn pricing(model: &str) -> Option<(f64, f64, f64, f64)> {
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
    fn add(&mut self, usage: &Value, price: Option<(f64, f64, f64, f64)>) -> Option<f64> {
        let n = |k: &str| usage[k].as_u64().unwrap_or(0);
        let (i, o, w, r) = (n("input_tokens"), n("output_tokens"), n("cache_creation_input_tokens"), n("cache_read_input_tokens"));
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

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn elapsed(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}h{:02}m{:02}s", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}m{:02}s", s / 60, s % 60)
    }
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
"Run Python 3 code in a persistent interpreter: variables, imports and the working directory carry over between calls. \
Everything written to stdout/stderr, including by subprocesses, is returned; if the last statement is an expression, its repr is printed. \
Use it for everything: shell commands (via subprocess), reading and writing files, and managing your own context.

Context: the variable `context_path` names a JSON file holding the conversation as user and assistant messages in Cody's content-block format, \
up to but not including your current turn. Overwrite that file with a new array to replace what you will see from the next turn on, \
for example to summarize old turns and free context. The array must start and end with a user message, and every tool_use must keep its tool_result. \
Your current turn and the results of this call are appended after it.

Each call times out after {timeout}s; on timeout the interpreter is restarted and its state is lost. \
Output longer than {OUTPUT_LIMIT} characters is cut to its head and tail, and the full text is saved to a file whose path is given."),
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
            pending = blocks
                .iter()
                .filter(|b| b["type"] == "tool_use")
                .filter_map(|b| b["id"].as_str().map(String::from))
                .collect();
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
    format!("{head}\n\n[... {} characters cut; {note} ...]\n\n{tail}", chars.len() - 2 * OUTPUT_KEEP)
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
    std::process::exit(run(args));
}

fn run(args: Args) -> i32 {
    let start = Instant::now();
    let provider = match provider::Provider::resolve(args.provider, args.model, args.base_url) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("cody: {e}");
            return 2;
        }
    };
    let client = api::Client::new(provider, args.fallbacks);
    let model = &client.provider.model;
    let anthropic = client.provider.anthropic();
    let effort = anthropic.then_some(args.effort.as_str());
    if let Err(e) = std::fs::create_dir_all(&args.state_dir) {
        eprintln!("cody: {}: {e}", args.state_dir.display());
        return 1;
    }
    let state_dir = std::fs::canonicalize(&args.state_dir).unwrap_or(args.state_dir.clone());
    let context_path = state_dir.join("context.json");
    let trajectory = state_dir.join("trajectory.jsonl");
    let mut py = match python::Python::new(args.python.clone(), &state_dir, context_path.clone(), Duration::from_secs(args.code_timeout)) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("cody: {e}");
            return 1;
        }
    };
    let price = if anthropic { pricing(model) } else { None };
    let tools = json!([tool_def(args.code_timeout)]);
    let mut totals = Totals::default();
    let mut messages: Vec<Value> = vec![json!({"role": "user", "content": [{"type": "text", "text": args.task}]})];
    append_jsonl(&trajectory, &json!({"type": "task", "task": args.task, "provider": client.provider.name, "model": model, "effort": effort}));
    let priced = price.is_some();
    let mut atif = atif::Trajectory::new(state_dir.join("trajectory.json"), model, effort, &tools);
    atif.push("system", json!({"message": SYSTEM_PROMPT}));
    atif.push("user", json!({"message": args.task}));
    atif.save();

    let finish = |atif: &mut atif::Trajectory, reason: &str, turn: u64, totals: &Totals, final_text: &str| {
        let elapsed_secs = start.elapsed().as_secs_f64();
        atif.set_totals(&totals.atif(priced), json!({"turns": turn, "exit_reason": reason, "elapsed_secs": elapsed_secs}));
        atif.save();
        let summary = json!({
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
        let _ = std::fs::write(state_dir.join("summary.json"), serde_json::to_string_pretty(&summary).unwrap());
        eprintln!("[cody] {reason}: {}", status_line(turn, totals, price.is_some(), start));
    };

    let mut turn = 0u64;
    loop {
        if args.max_turns.is_some_and(|m| turn >= m) {
            finish(&mut atif, "max_turns", turn, &totals, "");
            return 3;
        }
        turn += 1;
        let resp = match client.create(SYSTEM_PROMPT, &messages, &tools, args.max_tokens, effort) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("cody: API error: {e}");
                append_jsonl(&trajectory, &json!({"type": "error", "turn": turn, "error": e}));
                atif.push("system", json!({"message": format!("API error: {e}")}));
                finish(&mut atif, "api_error", turn, &totals, "");
                return 1;
            }
        };
        let call_cost = totals.add(&resp["usage"], price);
        append_jsonl(&trajectory, &json!({"type": "response", "turn": turn, "response": resp}));
        let content = resp["content"].as_array().cloned().unwrap_or_default();
        let stop = resp["stop_reason"].as_str().unwrap_or("");
        let text: String = content.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n");
        if !text.is_empty() {
            eprintln!("[cody] turn {turn}: {text}");
        }
        let status = status_line(turn, &totals, price.is_some(), start);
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
            "extra": {"turn": turn, "message_id": resp["id"], "stop_reason": stop},
        });

        if stop == "refusal" {
            eprintln!("cody: model refused: {}", resp["stop_details"]);
            step["extra"]["stop_details"] = resp["stop_details"].clone();
            atif.push("agent", step);
            finish(&mut atif, "refusal", turn, &totals, &text);
            return 1;
        }
        let calls: Vec<Value> = content.iter().filter(|b| b["type"] == "tool_use").cloned().collect();

        if stop == "max_tokens" {
            // A cut-off tool call can't be run; keep the rest and tell the model.
            let mut kept: Vec<Value> = content.into_iter().filter(|b| b["type"] != "tool_use").collect();
            if !kept.iter().any(|b| b["type"] == "text") {
                kept.push(json!({"type": "text", "text": "[cut off]"}));
            }
            let note = "Your last reply hit the output token limit and was cut off; no tool call was run.";
            messages.push(json!({"role": "assistant", "content": kept}));
            messages.push(json!({"role": "user", "content": [
                {"type": "text", "text": note},
                {"type": "text", "text": status},
            ]}));
            step["observation"] = json!({"results": [{"content": note}, {"content": status}]});
            atif.push("agent", step);
            atif.set_totals(&totals.atif(priced), json!({"turns": turn}));
            atif.save();
            continue;
        }
        if calls.is_empty() {
            println!("{text}");
            atif.push("agent", step);
            finish(&mut atif, "done", turn, &totals, &text);
            return 0;
        }

        // Expose the history before this turn to Python so the model can rewrite (compact) it.
        let snapshot = serde_json::to_string(&messages).unwrap();
        let _ = std::fs::write(&context_path, &snapshot);

        let mut results = Vec::new();
        for (i, call) in calls.iter().enumerate() {
            let id = call["id"].as_str().unwrap_or_default();
            let (output, is_error) = match call["input"]["code"].as_str() {
                Some(code) if call["name"] == "code" => {
                    let o = py.run(code);
                    (o.output, o.is_error)
                }
                Some(_) => (format!("unknown tool {}; the only tool is code", call["name"]), true),
                None => ("missing string field `code`".to_string(), true),
            };
            let output = clip_output(output, &state_dir, &format!("turn{turn}-{i}.txt"));
            let output = if output.is_empty() { "(no output)".to_string() } else { output };
            results.push(json!({"type": "tool_result", "tool_use_id": id, "content": output, "is_error": is_error}));
        }

        let mut notes = Vec::new();
        match std::fs::read_to_string(&context_path) {
            Ok(after) if after != snapshot => match serde_json::from_str::<Value>(&after).map_err(|e| e.to_string()).and_then(|v| validate_history(&v)) {
                Ok(new_history) => {
                    append_jsonl(&trajectory, &json!({"type": "context_replaced", "turn": turn, "messages_before": messages.len(), "messages_after": new_history.len()}));
                    step["extra"]["context_replaced"] = json!({"messages_before": messages.len(), "messages_after": new_history.len()});
                    messages = new_history;
                    notes.push(format!("[context replaced from {}]", context_path.display()));
                }
                Err(e) => notes.push(format!("[context file rejected, history unchanged: {e}]")),
            },
            Ok(_) => {}
            Err(e) => notes.push(format!("[context file unreadable, history unchanged: {e}]")),
        }

        append_jsonl(&trajectory, &json!({"type": "tool_results", "turn": turn, "results": results}));
        step["tool_calls"] = calls
            .iter()
            .map(|c| {
                let arguments = if c["input"].is_object() { c["input"].clone() } else { json!({"input": c["input"]}) };
                json!({"tool_call_id": c["id"], "function_name": c["name"], "arguments": arguments})
            })
            .collect();
        // What the model sees next: each tool result, then the framework's notes and status line.
        let mut observed: Vec<Value> = results
            .iter()
            .map(|r| json!({"source_call_id": r["tool_use_id"], "content": r["content"], "extra": {"is_error": r["is_error"]}}))
            .collect();
        observed.extend(notes.iter().chain([&status]).map(|n| json!({"content": n})));
        step["observation"] = json!({"results": observed});
        atif.push("agent", step);
        atif.set_totals(&totals.atif(priced), json!({"turns": turn}));
        atif.save();

        messages.push(json!({"role": "assistant", "content": content}));
        let mut user_content = results;
        for n in notes {
            user_content.push(json!({"type": "text", "text": n}));
        }
        user_content.push(json!({"type": "text", "text": status}));
        messages.push(json!({"role": "user", "content": user_content}));
    }
}
