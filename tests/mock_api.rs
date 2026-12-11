//! End-to-end test of the loop against a scripted fake Messages API.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::{Arc, Mutex};

fn tool_use(id: &str, code: &str) -> Value {
    json!({
        "id": format!("msg_{id}"), "type": "message", "role": "assistant", "model": "claude-opus-5-5",
        "stop_reason": "tool_use",
        "content": [
            {"type": "thinking", "thinking": "", "signature": "sig"},
            {"type": "tool_use", "id": id, "name": "code", "input": {"code": code}}
        ],
        "usage": {"input_tokens": 100, "output_tokens": 50, "cache_read_input_tokens": 1000, "cache_creation_input_tokens": 10}
    })
}

fn serve(responses: Vec<Value>) -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen2 = seen.clone();
    std::thread::spawn(move || {
        let mut responses = responses.into_iter();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 {
                    break;
                }
                let l = line.to_ascii_lowercase();
                if let Some(v) = l.strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
            }
            if len == 0 {
                continue;
            }
            let mut body = vec![0; len];
            reader.read_exact(&mut body).unwrap();
            seen2.lock().unwrap().push(serde_json::from_slice(&body).unwrap());
            let resp = responses.next().expect("unexpected extra request").to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp}", resp.len()).unwrap();
        }
    });
    (addr, seen)
}

fn tool_result_text(req: &Value) -> String {
    let last = req["messages"].as_array().unwrap().last().unwrap();
    last["content"].as_array().unwrap().iter().map(|b| b.to_string()).collect::<Vec<_>>().join("\n")
}

#[test]
fn loop_code_tool_and_compaction() {
    let compact = r#"
import json
msgs = json.load(open(context_path))
json.dump([{"role": "user", "content": "SUMMARY: earlier work set x = 5"}], open(context_path, "w"))
print("had", len(msgs), "messages")
"#;
    let (addr, seen) = serve(vec![
        tool_use("t1", "print(1 + 1)\nx = 5"),
        tool_use("t2", compact),
        tool_use("t3", "import subprocess\nsubprocess.run(['echo', 'from-subprocess'])\nx"),
        tool_use("t4", "while True: pass"),
        tool_use("t5", "x"),
        json!({
            "id": "msg_end", "type": "message", "role": "assistant", "model": "claude-opus-5-5", "stop_reason": "end_turn",
            "content": [{"type": "text", "text": "All done."}],
            "usage": {"input_tokens": 10, "output_tokens": 5}
        }),
    ]);
    let state = tempdir();
    let out = Command::new(env!("CARGO_BIN_EXE_cody"))
        .args(["--state-dir", &state, "--code-timeout", "3", "do the thing"])
        .env("ANTHROPIC_BASE_URL", &addr)
        .env("ANTHROPIC_API_KEY", "test")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stderr: {stderr}");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "All done.");

    let reqs = seen.lock().unwrap().clone();
    assert_eq!(reqs.len(), 6);
    assert_eq!(reqs[0]["model"], "claude-opus-5-5");
    assert_eq!(reqs[0]["thinking"]["block_binding"]["prefix_mismatch_behavior"], "drop_block");
    assert!(reqs[0]["system"][0]["text"].as_str().unwrap().starts_with("You are a coding agent."));

    let r1 = tool_result_text(&reqs[1]);
    assert!(r1.contains(r#""content":"2\n""#), "{r1}");
    assert!(r1.contains("[turn 1 | context 1,160 tokens"), "{r1}");

    // After compaction: summary + assistant(t2) + user(result) only.
    let m2 = reqs[2]["messages"].as_array().unwrap();
    assert_eq!(m2.len(), 3, "{m2:?}");
    assert_eq!(m2[0]["content"], "SUMMARY: earlier work set x = 5");
    let r2 = tool_result_text(&reqs[2]);
    assert!(r2.contains("had 3 messages"), "{r2}");
    assert!(r2.contains("context replaced"), "{r2}");

    let r3 = tool_result_text(&reqs[3]);
    assert!(r3.contains("from-subprocess") && r3.contains("5"), "{r3}");

    let r4 = tool_result_text(&reqs[4]);
    assert!(r4.contains("Timed out after 3s") && r4.contains(r#""is_error":true"#), "{r4}");

    // Interpreter restarted: state is gone.
    let r5 = tool_result_text(&reqs[5]);
    assert!(r5.contains("NameError"), "{r5}");

    let summary: Value = serde_json::from_str(&std::fs::read_to_string(format!("{state}/summary.json")).unwrap()).unwrap();
    assert_eq!(summary["exit_reason"], "done");
    assert_eq!(summary["turns"], 6);
}

fn tempdir() -> String {
    let p = std::env::temp_dir().join(format!("cody-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    p.to_string_lossy().into_owned()
}
