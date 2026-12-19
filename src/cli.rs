use crate::execution;
#[cfg(feature = "cli")]
use crate::{provider, session};
#[cfg(feature = "cli")]
use std::io::IsTerminal;
use std::path::PathBuf;

#[derive(Clone, Default)]
pub struct Args {
    pub interactive: bool,
    #[cfg(feature = "cli")]
    pub tui: bool,
    #[cfg(feature = "cli")]
    pub models: bool,
    #[cfg(feature = "cli")]
    pub worker_args: Vec<String>,
    pub rpc: bool,
    pub stream: bool,
    pub ask: bool,
    pub mode: execution::Mode,
    pub resume: Option<String>,
    pub budget: Option<f64>,
    pub tokens: Option<u64>,
    pub context_tokens: usize,
    pub no_agents: bool,
    pub skills: Vec<String>,
    pub extensions: Vec<String>,

    pub cwd: PathBuf,
    pub api_key: Option<String>,
    pub task: String,
    pub images: Vec<serde_json::Value>,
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

#[cfg(feature = "cli")]
pub const USAGE: &str = "usage: cody [options] [task] | cody [options] --task-file <path>

sessions:
  --tui                 full-screen conversation with approvals (default in a terminal)
  --interactive         use the line prompt and steer between actions
  --continue            resume the most recent conversation
  --resume              choose a saved conversation
  --session <id>        resume by session ID or unique prefix
  --image <path>        attach a PNG, JPEG, GIF or WebP to the task (repeatable)
  --stream              stream model text to stderr (or RPC delta notifications)
  --rpc                 newline-delimited JSON-RPC over stdin/stdout

execution:
  --sandbox             Linux Bubblewrap, writable project, no network
  --readonly            Linux Bubblewrap, read-only project, no network
  --ask                 ask before each Python call
  --budget <usd>        stop at a reported dollar threshold (priced models only)
  --token-budget <n>    stop at a total token threshold, including cache
  --context-tokens <n>  approximate history size before compaction (default 64000)
  --no-agents           ignore repository AGENTS.md instructions
  --skill <name|path>   load SKILL.md (repeatable)
  --extension <path>    load trusted Python helpers at worker startup (repeatable)

options:
  --update              install the latest release of Cody
  --login <account>     sign in through chatgpt, claude, gemini or copilot
  --subscription <name> use a signed-in account instead of an API key
  --providers           list providers, key names and default models
  --providers-json      machine-readable presets and credential availability
  --accounts-json       accounts that are signed in and ready to use
  --models-json         the selected provider's chat models, newest first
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

impl Args {
    pub fn new() -> Self {
        Self {
            effort: "auto".into(),
            code_timeout: 1800,
            state_dir: PathBuf::from(".cody"),
            python: if cfg!(windows) { "python" } else { "python3" }.into(),
            fallbacks: true,
            context_tokens: 64000,
            cwd: ".".into(),
            ..Self::default()
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if !matches!(self.effort.as_str(), "auto" | "low" | "medium" | "high" | "xhigh" | "max") {
            return Err("expected --effort auto, low, medium, high, xhigh or max".into());
        }
        if self.budget.is_some_and(|v| !v.is_finite() || v <= 0.0)
            || self.tokens == Some(0)
            || self.max_tokens == Some(0)
            || self.code_timeout == 0
            || !(128..=100_000_000).contains(&self.context_tokens)
        {
            return Err("expected positive budgets and limits and a context threshold of 128..100000000".into());
        }
        Ok(())
    }
}

#[cfg(feature = "cli")]
pub fn parse_args() -> Result<Args, String> {
    let mut a = Args::new();
    let argv: Vec<_> = std::env::args().skip(1).collect();
    let mut it = argv.iter().cloned();
    let mut select = false;
    let mut task_parts = Vec::new();
    while let Some(arg) = it.next() {
        let start = argv.len() - it.len() - 1;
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
            "--accounts-json" => {
                println!("{}", serde_json::json!(crate::account::ready()));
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
            "--update" => {
                if argv.len() != 1 {
                    return Err("run --update by itself".into());
                }
                println!("{}", crate::update::run()?);
                std::process::exit(0);
            }
            "--login" => {
                if argv.len() != 2 {
                    return Err("run --login by itself with an account name".into());
                }
                let account = crate::account::named(&val(&arg)?)?;
                account.login()?;
                println!("Run cody --provider {}", account.name);
                std::process::exit(0);
            }
            "--subscription" => {
                if a.provider.is_some() {
                    return Err("choose one provider or subscription".into());
                }
                a.provider = Some(crate::account::named(&val(&arg)?)?.name.into());
            }
            "--models-json" => a.models = true,
            "--tui" => a.tui = true,
            "--interactive" => a.interactive = true,
            "--rpc" => {
                a.rpc = true;
                a.interactive = true;
            }
            "--stream" => a.stream = true,
            "--ask" => a.ask = true,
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
            "--budget" => a.budget = Some(val(&arg)?.parse().map_err(|_| "invalid budget")?),
            "--token-budget" => a.tokens = Some(val(&arg)?.parse().map_err(|_| "invalid token budget")?),
            "--context-tokens" => a.context_tokens = val(&arg)?.parse().map_err(|_| "invalid context threshold")?,
            "--no-agents" => a.no_agents = true,
            "--skill" => a.skills.push(val(&arg)?),
            "--extension" => a.extensions.push(val(&arg)?),
            "--provider" if a.provider.is_some() => return Err("choose one provider or subscription".into()),
            "--provider" => a.provider = Some(val(&arg)?),
            "--model" => a.model = Some(val(&arg)?),
            "--base-url" => a.base_url = Some(val(&arg)?),
            "--effort" => a.effort = val(&arg)?,
            "--max-tokens" => a.max_tokens = Some(val(&arg)?.parse().map_err(|e| format!("--max-tokens: {e}"))?),
            "--max-turns" => a.max_turns = Some(val(&arg)?.parse().map_err(|e| format!("--max-turns: {e}"))?),
            "--code-timeout" => a.code_timeout = val(&arg)?.parse().map_err(|e| format!("--code-timeout: {e}"))?,
            "--state-dir" => a.state_dir = val(&arg)?.into(),
            "--python" => a.python = val(&arg)?,
            "--image" => a.images.push(crate::image::read(&val(&arg)?)?),
            "--task-file" => {
                let p = val(&arg)?;
                a.task = std::fs::read_to_string(&p).map_err(|e| format!("{p}: {e}"))?;
            }
            "--no-fallbacks" => a.fallbacks = false,
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            _ => {
                task_parts.push(arg);
                continue;
            }
        }
        // Forward only parsed engine options. Prompts travel as RPC data, even
        // when a task file contains text that looks like command-line flags.
        if !matches!(
            arg.as_str(),
            "--tui" | "--resume" | "--session" | "--continue" | "--task-file" | "--image" | "--subscription" | "--provider" | "--model" | "--base-url"
        ) {
            a.worker_args.extend_from_slice(&argv[start..argv.len() - it.len()]);
        }
    }
    if !task_parts.is_empty() {
        a.task = task_parts.join(" ");
    }
    a.validate()?;
    if a.rpc && (select || !a.task.is_empty() || !a.images.is_empty()) {
        return Err("RPC requires prompt requests and cannot prompt for session selection".into());
    }
    if a.tui && a.interactive {
        return Err("choose one of --tui, --interactive or --rpc".into());
    }
    if select {
        a.resume = Some(session::choose(&a.state_dir)?);
    }
    if a.task.trim().is_empty() {
        a.task.clear();
    }
    let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if a.tui && !terminal {
        return Err("--tui requires an interactive terminal".into());
    }
    if a.task.is_empty() && a.resume.is_none() {
        if !a.interactive && terminal && std::env::var("TERM").as_deref() != Ok("dumb") {
            a.tui = true;
        }
        a.interactive = true;
    }
    if a.interactive && !a.rpc && std::io::stdin().is_terminal() {
        a.stream = true;
    }
    Ok(a)
}
