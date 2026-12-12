//! The `code` tool: a persistent Python process that runs whatever the model sends.

use crate::execution::{Execution, Mode};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

const RUNNER: &str = include_str!("runner.py");

pub struct Python {
    execution: Execution,
    timeout: Duration,
    proc: Option<Proc>,
}

struct Proc {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
}

pub struct Outcome {
    pub output: String,
    pub is_error: bool,
}

/// Worker activity aggregated over all approved calls in one model turn.
#[derive(Default)]
pub struct Computation {
    generated: u64,
    executed: u64,
    generate_secs: f64,
    execute_secs: f64,
}

impl Computation {
    fn add(&mut self, data: &serde_json::Value) {
        self.generated += data["generated"].as_u64().unwrap_or_default();
        self.executed += data["executed"].as_u64().unwrap_or_default();
        self.generate_secs += data["generate_secs"].as_f64().unwrap_or_default();
        self.execute_secs += data["execute_secs"].as_f64().unwrap_or_default();
    }

    pub fn report(&self, turn: u64, metrics: &serde_json::Value) -> Option<serde_json::Value> {
        let stage = match (self.generated, self.executed) {
            (0, 0) => return None,
            (_, 0) => "generate",
            (0, _) => "execute",
            _ => "mixed",
        };
        let cost = metrics["cost_usd"].as_f64().map(|c| format!(" · ${c:.6}")).unwrap_or_default();
        eprintln!(
            "[cody] turn {turn} · generated {} in {:.6}s · ran {} in {:.6}s · {} in · {} out{cost}",
            self.generated,
            self.generate_secs,
            self.executed,
            self.execute_secs,
            metrics["prompt_tokens"],
            metrics["completion_tokens"]
        );
        // The provider reports usage per turn. Never charge twice for a turn
        // that both generates and calls a program, or that calls it in a loop.
        Some(serde_json::json!({
            "turn":turn, "stage":stage, "generated":self.generated, "executed":self.executed,
            "generate_secs":self.generate_secs, "execute_secs":self.execute_secs,
            "input_tokens":metrics["extra"]["input_tokens"], "output_tokens":metrics["completion_tokens"],
            "cache_read_input_tokens":metrics["cached_tokens"],
            "cache_creation_input_tokens":metrics["extra"]["cache_creation_input_tokens"],
            "cost_usd":metrics["cost_usd"],
        }))
    }
}

impl Python {
    pub fn new(execution: Execution, timeout: Duration) -> Self {
        Self { execution, timeout, proc: None }
    }

    fn spawn(&self) -> std::io::Result<Proc> {
        let mut cmd = self.execution.command()?;
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000).args(["-X", "utf8"]); // CREATE_NO_WINDOW
        }
        let context = if self.execution.mode == Mode::Host {
            self.execution.state.join("context.json")
        } else {
            "/tmp/context.json".into()
        };
        let mut child = cmd
            .args(["-I", "-u", "-c", RUNNER])
            .env("CODY_CONTEXT", context)
            .env("PYTHONUNBUFFERED", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Proc { child, stdin, lines })
    }

    fn kill(&mut self) {
        if let Some(mut p) = self.proc.take() {
            // Kill the whole process group so subprocesses started by user code die too.
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                if let Some(root) = std::env::var_os("SystemRoot") {
                    let _ = Command::new(std::path::Path::new(&root).join("System32/taskkill.exe"))
                        .creation_flags(0x08000000)
                        .args(["/F", "/T", "/PID", &p.child.id().to_string()])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
            }
            #[cfg(unix)]
            let _ = Command::new("kill").args(["-9", "--"]).arg(format!("-{}", p.child.id())).status();
            let _ = p.child.kill();
            let _ = p.child.wait();
        }
    }

    pub fn run(&mut self, code: &str, profile: Option<&mut Computation>) -> Outcome {
        if self.proc.is_none() {
            match self.spawn() {
                Ok(p) => self.proc = Some(p),
                Err(e) => return Outcome { output: format!("failed to start {}: {e}", self.execution.python), is_error: true },
            }
            if !self.execution.extensions.is_empty() {
                let init =
                    self.request(serde_json::json!({"init":self.execution.extensions, "staged":profile.is_some()}), None);
                if init.is_error {
                    self.kill();
                    return init;
                }
            }
        }
        self.request(serde_json::json!({ "code": code, "staged":profile.is_some() }), profile)
    }

    // Verification never shares mutable globals, cwd or extensions with model code.
    pub fn verify(&self, command: &str, fresh_cache: bool) -> Outcome {
        let mut worker = Python::new(
            Execution {
                mode: self.execution.mode,
                python: self.execution.python.clone(),
                state: self.execution.state.clone(),
                extensions: vec![],
            },
            self.timeout,
        );
        let check = format!("shell({})", serde_json::json!(command));
        if !fresh_cache {
            return worker.run(&check, None);
        }
        // A same-size edit within one second can leave a timestamp-based
        // .pyc valid. Give each check its own cache without touching the project.
        worker.run(
            &format!(
                "import os, tempfile\nwith tempfile.TemporaryDirectory() as cache:\n    os.environ.setdefault('PYTHONPYCACHEPREFIX', cache)\n    {check}"
            ),
            None,
        )
    }

    fn request(&mut self, body: serde_json::Value, profile: Option<&mut Computation>) -> Outcome {
        let p = self.proc.as_mut().unwrap();
        let req = body.to_string();
        if writeln!(p.stdin, "{req}").and_then(|_| p.stdin.flush()).is_err() {
            self.kill();
            return Outcome {
                output: "Python process died; it will be restarted on the next call (state lost).".into(),
                is_error: true,
            };
        }
        match p.lines.recv_timeout(self.timeout) {
            Ok(line) => match serde_json::from_str::<serde_json::Value>(&line) {
                Ok(v) => {
                    if let Some(profile) = profile
                        && let Some(data) = v.get("computation")
                    {
                        profile.add(data);
                    }
                    Outcome {
                        output: v["output"].as_str().unwrap_or_default().to_string(),
                        is_error: !v["ok"].as_bool().unwrap_or(false),
                    }
                }
                Err(e) => Outcome { output: format!("bad response from Python worker: {e}: {line}"), is_error: true },
            },
            Err(RecvTimeoutError::Timeout) => {
                self.kill();
                Outcome {
                    output: format!(
                        "Timed out after {}s. The Python process was killed and will be restarted on the next call; all Python state is lost.",
                        self.timeout.as_secs()
                    ),
                    is_error: true,
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                self.kill();
                Outcome {
                    output: "Python process exited; it will be restarted on the next call (state lost).".into(),
                    is_error: true,
                }
            }
        }
    }
}

impl Drop for Python {
    fn drop(&mut self) {
        self.kill();
    }
}
