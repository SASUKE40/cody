//! End-to-end test of the loop against scripted Messages and Chat Completions APIs.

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

type Requests = Arc<Mutex<Vec<(String, Value)>>>;
fn serve(responses: Vec<Value>) -> (String, Requests) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen2 = seen.clone();
    std::thread::spawn(move || {
        let mut responses = responses.into_iter();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut headers = String::new();
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 {
                    break;
                }
                let l = line.to_ascii_lowercase();
                headers.push_str(&l);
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
            seen2.lock().unwrap().push((headers, serde_json::from_slice(&body).unwrap()));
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
    let out = cody(&state)
        .args(["--code-timeout", "3", "do the thing"])
        .env("ANTHROPIC_BASE_URL", &addr)
        .env("ANTHROPIC_API_KEY", "test")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stderr: {stderr}");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "All done.");

    let requests = seen.lock().unwrap();
    let headers = &requests[0].0;
    assert!(headers.starts_with("post /v1/messages "));
    assert!(headers.contains("x-api-key: test"));
    assert!(headers.contains("anthropic-beta:"));
    let reqs: Vec<_> = requests.iter().map(|(_, body)| body).collect();
    assert_eq!(reqs.len(), 6);
    assert_eq!(reqs[0]["model"], "claude-opus-5-5");
    assert_eq!(reqs[0]["thinking"]["block_binding"]["prefix_mismatch_behavior"], "drop_block");
    assert!(reqs[0]["system"][0]["text"].as_str().unwrap().starts_with("You are a coding agent."));

    let r1 = tool_result_text(reqs[1]);
    assert!(r1.contains(r#""content":"2\n""#), "{r1}");
    assert!(r1.contains("[turn 1 | context 1,160 tokens"), "{r1}");

    // After compaction: summary + assistant(t2) + user(result) only.
    let m2 = reqs[2]["messages"].as_array().unwrap();
    assert_eq!(m2.len(), 3, "{m2:?}");
    assert_eq!(m2[0]["content"], "SUMMARY: earlier work set x = 5");
    let r2 = tool_result_text(reqs[2]);
    assert!(r2.contains("had 3 messages"), "{r2}");
    assert!(r2.contains("context replaced"), "{r2}");

    let r3 = tool_result_text(reqs[3]);
    assert!(r3.contains("from-subprocess") && r3.contains("5"), "{r3}");

    let r4 = tool_result_text(reqs[4]);
    assert!(r4.contains("Timed out after 3s") && r4.contains(r#""is_error":true"#), "{r4}");

    // Interpreter restarted: state is gone.
    let r5 = tool_result_text(reqs[5]);
    assert!(r5.contains("NameError"), "{r5}");

    let summary: Value = serde_json::from_str(&std::fs::read_to_string(format!("{state}/summary.json")).unwrap()).unwrap();
    assert_eq!(summary["exit_reason"], "done");
    assert_eq!(summary["turns"], 6);

    // ATIF trajectory: system prompt, task, then one agent step per API call.
    let t: Value = serde_json::from_str(&std::fs::read_to_string(format!("{state}/trajectory.json")).unwrap()).unwrap();
    assert_eq!(t["schema_version"], "ATIF-v1.8");
    assert_eq!(t["agent"]["name"], "cody");
    assert_eq!(t["agent"]["tool_definitions"][0]["function"]["name"], "code");
    let steps = t["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 8);
    for (i, s) in steps.iter().enumerate() {
        assert_eq!(s["step_id"], i + 1);
    }
    assert_eq!(steps[0]["source"], "system");
    assert_eq!(steps[1]["source"], "user");
    assert_eq!(steps[1]["message"], "do the thing");
    let s2 = &steps[2];
    assert_eq!(s2["source"], "agent");
    assert_eq!(s2["tool_calls"][0]["tool_call_id"], "t1");
    assert_eq!(s2["tool_calls"][0]["arguments"]["code"], "print(1 + 1)\nx = 5");
    assert_eq!(s2["observation"]["results"][0]["source_call_id"], "t1");
    assert_eq!(s2["observation"]["results"][0]["content"], "2\n");
    assert!(s2["observation"]["results"][1]["content"].as_str().unwrap().starts_with("[turn 1 |"));
    assert_eq!(s2["metrics"]["prompt_tokens"], 1110);
    assert_eq!(s2["metrics"]["cached_tokens"], 1000);
    assert_eq!(steps[3]["extra"]["context_replaced"]["messages_after"], 1);
    assert_eq!(steps[5]["observation"]["results"][0]["extra"]["is_error"], true);
    assert_eq!(steps[7]["message"], "All done.");
    assert!(steps[7].get("observation").is_none());
    let fm = &t["final_metrics"];
    assert_eq!(fm["total_steps"], 8);
    assert_eq!(fm["total_completion_tokens"], 5 * 50 + 5);
    assert_eq!(fm["extra"]["exit_reason"], "done");
}

fn tempdir() -> String {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let p = std::env::temp_dir().join(format!("cody-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&p);
    p.to_string_lossy().into_owned()
}

fn cody(state: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cody"));
    cmd.env_clear().env("PATH", std::env::var_os("PATH").unwrap())
        .args(["--state-dir", state, "--max-turns", "8"]);
    cmd
}

fn chat(message: Value, finish: &str) -> Value {
    json!({
        "id": "completion", "model": "test-model",
        "choices": [{"message": message, "finish_reason": finish}],
        "usage": {"prompt_tokens": 20, "completion_tokens": 7, "prompt_tokens_details": {"cached_tokens": 12}}
    })
}

fn done() -> Value {
    chat(json!({"role": "assistant", "content": "Finished."}), "stop")
}

#[test]
fn chat_completions_tool_round_trip() {
    let call = |id: &str, code: &str| json!({
        "id": id, "type": "function",
        "function": {"name": "code", "arguments": json!({"code": code}).to_string()},
        "extra_content": {"google": {"thought_signature": "signature"}}
    });
    let calls = json!([call("first", "import os\nassert not {'ANTHROPIC_API_KEY', 'OPENAI_API_KEY'} & os.environ.keys()\nx = 7"), call("second", "x * 6")]);
    let (addr, seen) = serve(vec![
        chat(json!({"role": "assistant", "content": null, "tool_calls": calls,
                    "reasoning_content": "plan"}), "tool_calls"),
        done(),
    ]);
    let state = tempdir();
    let out = cody(&state)
        .env("ANTHROPIC_API_KEY", "unused")
        .env("OPENAI_API_KEY", "test")
        .env("OPENAI_BASE_URL", format!("{addr}/v1/"))
        .args(["--model", "openai/test-model", "--max-tokens", "200", "compute"])
        .output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Finished.");

    let requests = seen.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let (headers, body) = &requests[0];
    assert!(headers.starts_with("post /v1/chat/completions "));
    assert!(headers.contains("authorization: bearer test"));
    assert!(!headers.contains("anthropic") && !headers.contains("x-api-key"));
    assert_eq!(body["model"], "test-model");
    assert_eq!(body["max_completion_tokens"], 200);
    for key in ["system", "thinking", "output_config", "cache_control", "fallbacks", "max_tokens"] {
        assert!(body.get(key).is_none(), "{key}");
    }
    assert_eq!(body["tools"][0]["function"]["name"], "code");
    assert_eq!(body["tools"][0]["function"]["parameters"]["required"], json!(["code"]));
    let m = &requests[1].1["messages"];
    assert_eq!(m[0]["role"], "system");
    assert_eq!(m[1], json!({"role": "user", "content": "compute"}));
    assert_eq!(m[2]["tool_calls"], calls);
    assert_eq!(m[2]["reasoning_content"], "plan");
    assert_eq!(m[3]["tool_call_id"], "first");
    assert_eq!(m[4], json!({"role":"tool", "tool_call_id":"second", "content":"42\n"}));
    assert_eq!(m[5]["role"], "user");
    assert!(m[5]["content"].as_str().unwrap().starts_with("[turn 1 | context 27 tokens"));
    let summary: Value = serde_json::from_str(&std::fs::read_to_string(format!("{state}/summary.json")).unwrap()).unwrap();
    assert_eq!(summary["input_tokens"], 16);
    assert_eq!(summary["cache_read_input_tokens"], 24);
    assert_eq!(summary["output_tokens"], 14);
    assert!(summary["cost_usd"].is_null());
}

#[test]
fn custom_endpoint_keeps_namespaces_and_does_not_borrow_keys() {
    let (addr, seen) = serve(vec![done()]);
    let out = cody(&tempdir())
        .env("OPENAI_API_KEY", "unused")
        .env("ANTHROPIC_API_KEY", "unused")
        .args(["--base-url", &format!("{addr}/api/v1"), "--model", "vendor/id", "hello"])
        .output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let requests = seen.lock().unwrap();
    let (headers, body) = &requests[0];
    assert!(headers.starts_with("post /api/v1/chat/completions "));
    assert!(!headers.contains("authorization") && !headers.contains("x-api-key"));
    assert_eq!(body["model"], "vendor/id");
    assert!(body.get("max_tokens").is_none());
}

#[test]
fn auto_selects_single_key_and_preserves_explicit_model_paths() {
    let (addr, seen) = serve(vec![done(), done()]);
    for args in [vec!["hello"], vec!["--model", "openrouter/vendor/model", "hello"]] {
        let out = cody(&tempdir())
            .env("OPENROUTER_API_KEY", "test")
            .env("OPENROUTER_BASE_URL", &addr)
            .args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    let requests = seen.lock().unwrap();
    assert_eq!(requests[0].1["model"], "openrouter/auto");
    assert_eq!(requests[1].1["model"], "vendor/model");
}

#[test]
fn cut_off_calls_never_run() {
    let (addr, seen) = serve(vec![
        chat(json!({"tool_calls": [{"function":{"arguments":"{"}}]}), "length"),
        done(),
    ]);
    let out = cody(&tempdir())
        .env("CODY_MODEL", "ollama/local")
        .env("OLLAMA_BASE_URL", &addr)
        .arg("hello").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let requests = seen.lock().unwrap();
    let m = &requests[1].1["messages"];
    assert_eq!(m[2]["content"], "[cut off]");
    assert!(m[2].get("tool_calls").is_none());
    assert!(m[3]["content"].as_str().unwrap().contains("no tool call was run"));
}

#[test]
fn invalid_responses_do_not_finish_successfully() {
    for (response, reason) in [
        (json!({"error":{"message":"unknown model"}}), "api_error"),
        (chat(json!({"refusal":"blocked"}), "stop"), "refusal"),
        (chat(json!({"tool_calls":[{"id":"id","function":{"name":"code","arguments":"{"}}]}), "tool_calls"), "api_error"),
    ] {
        let (addr, _) = serve(vec![response]);
        let state = tempdir();
        let out = cody(&state).env("CODY_BASE_URL", &addr)
            .args(["--model", "local", "hello"]).output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        let summary: Value = serde_json::from_str(&std::fs::read_to_string(format!("{state}/summary.json")).unwrap()).unwrap();
        assert_eq!(summary["exit_reason"], reason);
    }
}

#[test]
fn help_and_provider_errors_are_actionable_offline() {
    let state = tempdir();
    for flag in ["--help", "--providers"] {
        let out = cody(&state).arg(flag).output().unwrap();
        assert!(out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).contains("gemini"));
    }
    for (provider, hint) in [("unknown", "--providers"), ("gemini", "GEMINI_API_KEY"), ("ollama", "--model")] {
        let out = cody(&state).args(["--provider", provider, "hello"]).output().unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&out.stderr).contains(hint));
    }
    assert!(!std::path::Path::new(&state).exists());
}

#[test]
fn saved_gateway_settings_and_cli_override() {
    let (addr, seen) = serve(vec![done(), done()]);
    for args in [vec!["hello"], vec!["--provider", "gemini", "hello"]] {
        let out = cody(&tempdir())
            .env("CODY_BASE_URL", &addr)
            .env("CODY_API_KEY", "gateway")
            .env("CODY_MODEL", "vendor/model")
            .env("GEMINI_BASE_URL", &addr)
            .env("GEMINI_API_KEY", "provider")
            .args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    let requests = seen.lock().unwrap();
    assert_eq!(requests[0].1["model"], "vendor/model");
    assert!(requests[0].0.contains("authorization: bearer gateway"));
    assert_eq!(requests[1].1["model"], "gemini-flash-latest");
    assert!(requests[1].0.contains("authorization: bearer provider"));
}

#[test]
fn ambiguous_keys_and_invalid_urls_fail_before_startup() {
    let state = tempdir();
    let out = cody(&state).env("OPENAI_API_KEY", "a").env("MISTRAL_API_KEY", "b")
        .arg("hello").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--provider"));
    let out = cody(&state)
        .args(["--base-url", "https://example.org/v1?key=private", "--model", "abc", "hello"])
        .output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(!String::from_utf8_lossy(&out.stderr).contains("private"));
    assert!(!std::path::Path::new(&state).exists());
}
