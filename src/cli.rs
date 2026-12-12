use crate::{execution, provider, session};
use std::io::IsTerminal;
use std::path::PathBuf;

#[derive(Default)]
pub struct Args {
    pub interactive: bool,
    pub rpc: bool,
    pub stream: bool,
    pub ask: bool,
    pub mode: execution::Mode,
    pub resume: Option<String>,
    pub staged: bool,
    pub phased: bool,
    pub verify: Option<String>,
    pub budget: Option<f64>,
    pub tokens: Option<u64>,
    pub context_tokens: usize,
    pub no_agents: bool,
    pub skills: Vec<String>,
    pub extensions: Vec<String>,

    pub task: String,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub effort: String,
    pub max_tokens: Option<u64>,
    pub max_turns: Option<u64>,
    pub code_timeout: u64,
    pub state_dir: PathBuf,
    pub python: String,
    pub fallbacks: bool,
}

pub const USAGE: &str = "usage: cody [options] [task] | cody [options] --task-file <path>

sessions:
  --interactive         prompt for tasks and steer between actions (default without a task)
  --continue            resume the most recent conversation
  --resume              choose a saved conversation
  --session <id>        resume by session ID or unique prefix
  --stream              stream model text to stderr (or RPC delta notifications)
  --rpc                 newline-delimited JSON-RPC over stdin/stdout

execution:
  --sandbox             Linux Bubblewrap, writable project, no network
  --readonly            Linux Bubblewrap, read-only project, no network
  --ask                 ask before each Python call
  --staged              specialize Python on early inputs and profile generated functions
  --phased              inspect, implement and verify with per-phase usage
  --verify <command>    check completion, allow one repair after a failure
  --budget <usd>        stop at a reported dollar threshold (priced models only)
  --token-budget <n>    stop at a total token threshold, including cache
  --context-tokens <n>  approximate history size before compaction (default 64000)
  --no-agents           ignore repository AGENTS.md instructions
  --skill <name|path>   load SKILL.md (repeatable)
  --extension <path>    load trusted Python helpers at worker startup (repeatable)

options:
  --providers           list providers, key names and default models
  --providers-json      machine-readable presets and credential availability
  --provider <name>     select a provider (or set CODY_PROVIDER)
  --model <id>          provider/model, bare ID or hosted preset (CODY_MODEL)
  --base-url <url>      custom Chat Completions API base including version (CODY_BASE_URL)
  --effort <level>      auto (default), low|medium|high|xhigh|max on supported models
  --max-tokens <n>      output limit per turn (Anthropic 32000, others use provider default)
  --max-turns <n>       stop after n turns (default: no limit)
  --code-timeout <s>    per-call timeout for the code tool (default 1800)
  --state-dir <dir>     where context.json, trajectory.json (ATIF), trajectory.jsonl and summary.json go (default .cody)
  --python <bin>        Python interpreter (python on Windows, python3 elsewhere)
  --no-fallbacks        disable Anthropic server-side refusal fallbacks

examples:
  cody --provider gemini 'explain this project'
  cody --model ollama/qwen3 'run the tests'
  cody --base-url http://localhost:4000/v1 --model my-model 'review my changes'";

pub fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        effort: "auto".into(),
        code_timeout: 1800,
        state_dir: PathBuf::from(".cody"),
        python: if cfg!(windows) { "python" } else { "python3" }.into(),
        fallbacks: true,
        context_tokens: 64000,
        ..Args::default()
    };
    let mut it = std::env::args().skip(1);
    let mut select = false;
    let mut task_parts = Vec::new();
    while let Some(arg) = it.next() {
        let mut val = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "--providers-json" => {
                println!("{}", provider::catalog());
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
            "--interactive" => a.interactive = true,
            "--rpc" => {
                a.rpc = true;
                a.interactive = true;
            }
            "--stream" => a.stream = true,
            "--ask" => a.ask = true,
            "--staged" => a.staged = true,
            "--phased" => a.phased = true,
            "--sandbox" | "--readonly" => {
                if a.mode != execution::Mode::Host {
                    return Err("choose one sandbox mode".into());
                }
                a.mode = if arg == "--readonly" { execution::Mode::ReadOnly } else { execution::Mode::Workspace };
            }
            "--continue" | "--resume" | "--session" => {
                if a.resume.is_some() {
                    return Err("choose one resume option".into());
                }
                select = arg == "--resume";
                a.resume = Some(if arg == "--session" { val(&arg)? } else { String::new() });
            }
            "--verify" => a.verify = Some(val(&arg)?),
            "--budget" => a.budget = Some(val(&arg)?.parse().map_err(|_| "invalid budget")?),
            "--token-budget" => a.tokens = Some(val(&arg)?.parse().map_err(|_| "invalid token budget")?),
            "--context-tokens" => a.context_tokens = val(&arg)?.parse().map_err(|_| "invalid context threshold")?,
            "--no-agents" => a.no_agents = true,
            "--skill" => a.skills.push(val(&arg)?),
            "--extension" => a.extensions.push(val(&arg)?),
            "--provider" => a.provider = Some(val(&arg)?),
            "--model" => a.model = Some(val(&arg)?),
            "--base-url" => a.base_url = Some(val(&arg)?),
            "--effort" => {
                a.effort = val(&arg)?;
                if !matches!(a.effort.as_str(), "auto" | "low" | "medium" | "high" | "xhigh" | "max") {
                    return Err("expected --effort auto, low, medium, high, xhigh or max".into());
                }
            }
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
    if a.budget.is_some_and(|v| !v.is_finite() || v <= 0.0)
        || a.tokens == Some(0)
        || a.max_tokens == Some(0)
        || a.code_timeout == 0
        || !(128..=100_000_000).contains(&a.context_tokens)
        || a.verify.as_ref().is_some_and(|v| v.trim().is_empty())
    {
        return Err(
            "expected positive budgets and limits, context threshold 128..100000000 and a nonempty verification command".into()
        );
    }
    if a.rpc && (select || !a.task.is_empty()) {
        return Err("RPC requires prompt requests and cannot prompt for session selection".into());
    }
    if select {
        a.resume = Some(session::choose(&a.state_dir)?);
    }
    if a.task.trim().is_empty() {
        a.task.clear();
    }
    if a.task.is_empty() && a.resume.is_none() {
        a.interactive = true;
    }
    if a.interactive && !a.rpc && std::io::stdin().is_terminal() {
        a.stream = true;
    }
    Ok(a)
}
