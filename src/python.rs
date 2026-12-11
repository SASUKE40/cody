//! The `code` tool: a persistent Python process that runs whatever the model sends.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

const RUNNER: &str = include_str!("runner.py");

pub struct Python {
    python: String,
    runner_path: PathBuf,
    context_path: PathBuf,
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

impl Python {
    pub fn new(python: String, state_dir: &Path, context_path: PathBuf, timeout: Duration) -> std::io::Result<Self> {
        let runner_path = state_dir.join("runner.py");
        std::fs::write(&runner_path, RUNNER)?;
        Ok(Self { python, runner_path, context_path, timeout, proc: None })
    }

    fn spawn(&self) -> std::io::Result<Proc> {
        use std::os::unix::process::CommandExt;
        let mut cmd = Command::new(&self.python);
        crate::provider::remove_keys(&mut cmd);
        let mut child = cmd
            .process_group(0)
            .arg("-u")
            .arg(&self.runner_path)
            .env("CODY_CONTEXT", &self.context_path)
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
            let _ = Command::new("kill").arg("-9").arg(format!("-{}", p.child.id())).status();
            let _ = p.child.kill();
            let _ = p.child.wait();
        }
    }

    pub fn run(&mut self, code: &str) -> Outcome {
        if self.proc.is_none() {
            match self.spawn() {
                Ok(p) => self.proc = Some(p),
                Err(e) => return Outcome { output: format!("failed to start {}: {e}", self.python), is_error: true },
            }
        }
        let p = self.proc.as_mut().unwrap();
        let req = serde_json::json!({ "code": code }).to_string();
        if writeln!(p.stdin, "{req}").and_then(|_| p.stdin.flush()).is_err() {
            self.kill();
            return Outcome { output: "Python process died; it will be restarted on the next call (state lost).".into(), is_error: true };
        }
        match p.lines.recv_timeout(self.timeout) {
            Ok(line) => match serde_json::from_str::<serde_json::Value>(&line) {
                Ok(v) => Outcome {
                    output: v["output"].as_str().unwrap_or_default().to_string(),
                    is_error: !v["ok"].as_bool().unwrap_or(false),
                },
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
                Outcome { output: "Python process exited; it will be restarted on the next call (state lost).".into(), is_error: true }
            }
        }
    }
}

impl Drop for Python {
    fn drop(&mut self) {
        self.kill();
    }
}
