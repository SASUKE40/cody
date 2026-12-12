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

    pub fn run(&mut self, code: &str) -> Outcome {
        if self.proc.is_none() {
            match self.spawn() {
                Ok(p) => self.proc = Some(p),
                Err(e) => return Outcome { output: format!("failed to start {}: {e}", self.execution.python), is_error: true },
            }
            if !self.execution.extensions.is_empty() {
                let init = self.request(serde_json::json!({"init":self.execution.extensions}));
                if init.is_error {
                    self.kill();
                    return init;
                }
            }
        }
        self.request(serde_json::json!({ "code": code }))
    }

    // Verification never shares mutable globals, cwd or extensions with model code.
    pub fn verify(&self, command: &str, staged: bool) -> Outcome {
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
        if !staged {
            return worker.run(&check);
        }
        // A same-size edit within one second can leave a timestamp-based
        // .pyc valid. Give each check its own cache without touching the project.
        worker.run(&format!(
            "import os, tempfile\nwith tempfile.TemporaryDirectory() as cache:\n    os.environ.setdefault('PYTHONPYCACHEPREFIX', cache)\n    {check}"
        ))
    }

    fn request(&mut self, body: serde_json::Value) -> Outcome {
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
