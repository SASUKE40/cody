//! Keep one engine for the lifetime of the conversation, just like Desktop.
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
};

pub struct Worker {
    process: Child,
    pub events: Receiver<Value>,
}

impl Worker {
    pub fn start(args: &[String]) -> io::Result<Self> {
        let mut process = Command::new(std::env::current_exe()?)
            .args(args)
            .args(["--rpc", "--stream", "--ask"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let (tx, events) = mpsc::channel();
        let out = process.stdout.take().unwrap();
        let err = process.stderr.take().unwrap();
        let warnings = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                // A failed request comes back with the prompt's result.
                let notice = line.starts_with("cody:") && !line.starts_with("cody: API error:");
                if notice || line.starts_with("[cody] retry") || line.starts_with("[cody] provider") {
                    let _ = warnings.send(json!({"warning":line}));
                }
            }
        });
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if let Ok(event) = serde_json::from_str(&line)
                    && tx.send(event).is_err()
                {
                    break;
                }
            }
        });
        Ok(Self { process, events })
    }

    pub fn send(&mut self, method: &str, params: Value) -> io::Result<()> {
        let request = json!({"jsonrpc":"2.0", "id":method, "method":method, "params":params});
        writeln!(self.process.stdin.as_mut().unwrap(), "{request}")
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        drop(self.process.stdin.take());
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}
