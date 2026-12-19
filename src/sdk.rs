use crate::{Args, ExecutionMode, agent, ui::Ui};
use std::{fmt, path::PathBuf};

/// Reusable configuration for blocking Cody runs. Each run has its own Python process.
#[derive(Clone)]
#[must_use]
pub struct Agent {
    args: Args,
}

impl Default for Agent {
    fn default() -> Self {
        Self::new()
    }
}

impl Agent {
    /// Use the CLI's provider defaults and read credentials from the environment.
    pub fn new() -> Self {
        Self { args: Args { ask: true, ..Args::new() } }
    }

    /// Set the project root for Python, AGENTS.md and relative state paths.
    /// The host process keeps its current directory.
    pub fn working_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.args.cwd = dir.into();
        self
    }

    /// Set the directory for session history, transcripts and usage. Defaults to `.cody`.
    pub fn state_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.args.state_dir = dir.into();
        self
    }

    /// Select a provider or signed-in account, such as `gemini` or `claude`.
    pub fn provider(mut self, name: impl Into<String>) -> Self {
        self.args.provider = Some(name.into());
        self
    }

    /// Select a model. With an explicit provider, the entire string is the model ID.
    pub fn model(mut self, id: impl Into<String>) -> Self {
        self.args.model = Some(id.into());
        self
    }

    /// Set the API base, including its version path. Defaults to Chat Completions for custom endpoints.
    pub fn base_url(mut self, url: impl Into<String>) -> Self {
        self.args.base_url = Some(url.into());
        self
    }

    /// Supply this agent's key without modifying the process environment.
    /// Set the provider or base URL explicitly when using this method.
    pub fn api_key(mut self, key: impl Into<String>) -> Self {
        self.args.api_key = Some(key.into());
        self
    }

    /// Choose the Python 3 executable. Defaults to `python3` on Unix and `python` on Windows.
    pub fn python(mut self, executable: impl Into<String>) -> Self {
        self.args.python = executable.into();
        self
    }

    /// Limit each Python call in seconds. A timeout resets the interpreter.
    pub fn code_timeout_secs(mut self, seconds: u64) -> Self {
        self.args.code_timeout = seconds;
        self
    }

    /// Select how Python accesses the project. Defaults to [`ExecutionMode::Host`].
    pub fn execution_mode(mut self, mode: ExecutionMode) -> Self {
        self.args.mode = mode;
        self
    }

    /// Set reasoning effort on models that support it. The default is `auto`.
    pub fn effort(mut self, effort: impl Into<String>) -> Self {
        self.args.effort = effort.into();
        self
    }

    /// Cap the number of turns in this run.
    pub fn max_turns(mut self, turns: u64) -> Self {
        self.args.max_turns = Some(turns);
        self
    }

    /// Stop after a response reaches the token budget, before executing its code.
    pub fn token_budget(mut self, tokens: u64) -> Self {
        self.args.tokens = Some(tokens);
        self
    }

    /// Stop after a response reaches the estimated spend in US dollars.
    /// Requires known model prices. The last response can exceed the threshold.
    pub fn budget_usd(mut self, dollars: f64) -> Self {
        self.args.budget = Some(dollars);
        self
    }

    /// Resume a saved conversation with a fresh interpreter. Use the original project and state directory.
    pub fn resume(mut self, session_id: impl Into<String>) -> Self {
        self.args.resume = Some(session_id.into());
        self
    }

    /// Run one task synchronously. Cody passes each proposed Python program to
    /// `approve` before execution. Returning false sends a denial back to the model.
    ///
    /// Approved code runs with your application's permissions in host mode.
    /// Use a sandbox for untrusted work. A working directory alone provides no isolation.
    ///
    /// # Errors
    ///
    /// Setup and filesystem failures return [`Error::Setup`]. When a provider error,
    /// refusal or limit ends the loop, [`Error::Stopped`] retains the run summary.
    pub fn run(&self, task: &str, mut approve: impl FnMut(&str) -> bool) -> Result<RunSummary, Error> {
        if task.trim().is_empty() {
            return Err(Error::Setup("a task is required".into()));
        }
        if self.args.api_key.is_some() && self.args.provider.is_none() && self.args.base_url.is_none() {
            return Err(Error::Setup("set a provider or base URL for the API key".into()));
        }
        if self.args.api_key.as_ref().is_some_and(|s| s.trim().is_empty()) {
            return Err(Error::Setup("empty API key".into()));
        }
        if self.args.resume.as_ref().is_some_and(|s| s.trim().is_empty()) {
            return Err(Error::Setup("empty session ID".into()));
        }
        self.args.validate().map_err(Error::Setup)?;
        let args = Args { task: task.to_owned(), ..self.args.clone() };
        let summary = agent(args, &mut Ui::embedded(&mut approve)).map_err(Error::Setup)?;
        if summary.exit_reason == "done" { Ok(summary) } else { Err(Error::Stopped(Box::new(summary))) }
    }
}

/// A run's response and metered usage. The same fields appear in `summary.json`.
#[derive(Debug, serde::Serialize)]
#[non_exhaustive]
pub struct RunSummary {
    /// Identifier for [`Agent::resume`].
    pub session_id: String,
    /// `done` on success. Other values include `max_turns`, `budget_exhausted` and `api_error`.
    pub exit_reason: &'static str,
    /// Number of model turns.
    pub turns: u64,
    /// Uncached input tokens.
    pub input_tokens: u64,
    /// Input tokens served from cache.
    pub cache_read_input_tokens: u64,
    /// Input tokens written to cache.
    pub cache_creation_input_tokens: u64,
    /// Generated tokens.
    pub output_tokens: u64,
    /// Estimated cost when Cody knows the model's rates.
    pub cost_usd: Option<f64>,
    /// Wall-clock duration of the agent loop in seconds.
    pub elapsed_secs: f64,
    /// The model's final answer.
    pub final_message: String,
    /// Provider error message, if any.
    pub error: Option<String>,
}

/// An error starting or completing a task.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// Configuration, setup or local I/O failed.
    Setup(String),
    /// The agent stopped before completing the task.
    Stopped(Box<RunSummary>),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Setup(message) => f.write_str(message),
            Self::Stopped(run) => f.write_str(run.error.as_deref().unwrap_or(run.exit_reason)),
        }
    }
}

impl std::error::Error for Error {}
