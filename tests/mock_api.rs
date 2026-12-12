//! End-to-end test of the loop against scripted Messages and Chat Completions APIs.

use serde_json::{Value, json};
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
            let response = responses.next().expect("unexpected extra request");
            let status = if response["mock_status"] == 400 { "400 Bad Request" } else { "200 OK" };
            let (kind, resp) = match response {
                Value::String(data) => ("text/event-stream", data),
                value => ("application/json", value.to_string()),
            };
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp}",
                resp.len()
            )
            .unwrap();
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
    for req in &reqs {
        assert_eq!(req["tools"].as_array().unwrap().len(), 1);
        assert_eq!(req["tools"][0]["name"], "code");
        assert!(!req["messages"].to_string().contains("[turn "));
    }
    assert_eq!(reqs[0]["model"], "claude-opus-5-5");
    assert_eq!(reqs[0]["thinking"]["block_binding"]["prefix_mismatch_behavior"], "drop_block");
    assert!(reqs[0]["system"][0]["text"].as_str().unwrap().starts_with("You are a coding agent."));

    let r1 = tool_result_text(reqs[1]);
    assert!(r1.contains(r#""content":"2\n""#), "{r1}");
    assert_eq!(reqs[0]["output_config"]["effort"], "low");
    assert_eq!(reqs[4]["output_config"]["effort"], "medium");
    assert_eq!(reqs[5]["output_config"]["effort"], "high");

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
    assert!(summary.get("stages").is_none());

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
    assert_eq!(s2["observation"]["results"].as_array().unwrap().len(), 1);
    assert!(s2["extra"]["status"].as_str().unwrap().starts_with("[turn 1 | context 1,160 tokens"));
    assert_eq!(s2["reasoning_effort"], "low");
    assert_eq!(steps[7]["reasoning_effort"], "high");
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
    cmd.env_clear().env("PATH", std::env::var_os("PATH").unwrap()).args(["--state-dir", state, "--max-turns", "8"]);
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
    let call = |id: &str, code: &str| {
        json!({
            "id": id, "type": "function",
            "function": {"name": "code", "arguments": json!({"code": code}).to_string()},
            "extra_content": {"google": {"thought_signature": "signature"}}
        })
    };
    let calls = json!([
        call("first", "import os\nassert not {'ANTHROPIC_API_KEY', 'OPENAI_API_KEY'} & os.environ.keys()\nx = 7"),
        call("second", "x * 6")
    ]);
    let (addr, seen) = serve(vec![
        chat(
            json!({"role": "assistant", "content": null, "tool_calls": calls,
                    "reasoning_content": "plan"}),
            "tool_calls",
        ),
        done(),
    ]);
    let state = tempdir();
    let out = cody(&state)
        .env("ANTHROPIC_API_KEY", "unused")
        .env("OPENAI_API_KEY", "test")
        .env("OPENAI_BASE_URL", format!("{addr}/v1/"))
        .args(["--model", "openai/test-model", "--max-tokens", "200", "compute"])
        .output()
        .unwrap();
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
    for key in ["system", "thinking", "output_config", "reasoning_effort", "cache_control", "fallbacks", "max_tokens"] {
        assert!(body.get(key).is_none(), "{key}");
    }
    for (_, req) in requests.iter() {
        assert_eq!(req["tools"].as_array().unwrap().len(), 1);
        assert_eq!(req["tools"][0]["function"]["name"], "code");
    }
    assert_eq!(body["tools"][0]["function"]["parameters"]["required"], json!(["code"]));
    let m = &requests[1].1["messages"];
    assert_eq!(m[0]["role"], "system");
    assert_eq!(m[1], json!({"role": "user", "content": "compute"}));
    assert_eq!(m[2]["tool_calls"], calls);
    assert_eq!(m[2]["reasoning_content"], "plan");
    assert_eq!(m[3]["tool_call_id"], "first");
    assert_eq!(m[4], json!({"role":"tool", "tool_call_id":"second", "content":"42\n"}));
    assert_eq!(m.as_array().unwrap().len(), 5);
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
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let requests = seen.lock().unwrap();
    let (headers, body) = &requests[0];
    assert!(headers.starts_with("post /api/v1/chat/completions "));
    assert!(!headers.contains("authorization") && !headers.contains("x-api-key"));
    assert_eq!(body["model"], "vendor/id");
    assert!(body.get("reasoning_effort").is_none());
    assert!(body.get("max_tokens").is_none());
}

#[test]
fn auto_selects_single_key_and_preserves_explicit_model_paths() {
    let (addr, seen) = serve(vec![done(), done()]);
    for args in [vec!["hello"], vec!["--model", "openrouter/vendor/model", "hello"]] {
        let out =
            cody(&tempdir()).env("OPENROUTER_API_KEY", "test").env("OPENROUTER_BASE_URL", &addr).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    let requests = seen.lock().unwrap();
    assert_eq!(requests[0].1["model"], "openrouter/auto");
    assert_eq!(requests[1].1["model"], "vendor/model");
}

#[test]
fn cut_off_calls_never_run() {
    let (addr, seen) = serve(vec![chat(json!({"tool_calls": [{"function":{"arguments":"{"}}]}), "length"), done()]);
    let out = cody(&tempdir()).env("CODY_MODEL", "ollama/local").env("OLLAMA_BASE_URL", &addr).arg("hello").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let requests = seen.lock().unwrap();
    let m = &requests[1].1["messages"];
    assert_eq!(m[2]["content"], "[cut off]");
    assert!(m[2].get("tool_calls").is_none());
    assert!(m[3]["content"].as_str().unwrap().contains("no tool call was run"));
    assert!(!m[3]["content"].as_str().unwrap().contains("[turn "));
}

#[test]
fn invalid_responses_do_not_finish_successfully() {
    for (response, reason) in [
        (json!({"error":{"message":"unknown model"}}), "api_error"),
        (chat(json!({"refusal":"blocked"}), "stop"), "refusal"),
        (chat(json!({"tool_calls":[{"id":"id","function":{"name":"code","arguments":"{"}}]}), "tool_calls"), "api_error"),
    ] {
        let (addr, _) = serve(vec![response.clone(), response]);
        let state = tempdir();
        let out = cody(&state).env("CODY_BASE_URL", &addr).args(["--model", "local", "hello"]).output().unwrap();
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
            .args(args)
            .output()
            .unwrap();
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
    let out = cody(&state).env("OPENAI_API_KEY", "a").env("MISTRAL_API_KEY", "b").arg("hello").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--provider"));
    let out =
        cody(&state).args(["--base-url", "https://example.org/v1?key=private", "--model", "abc", "hello"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(!String::from_utf8_lossy(&out.stderr).contains("private"));
    assert!(!std::path::Path::new(&state).exists());
}

fn final_reply() -> Value {
    json!({"id":"end","model":"test","content":[{"type":"text","text":"OK"}],
        "stop_reason":"end_turn","usage":{"input_tokens":20,"output_tokens":4}})
}

fn agent(state: &str, addr: &str) -> Command {
    let mut cmd = cody(state);
    cmd.env("ANTHROPIC_API_KEY", "test").env("ANTHROPIC_BASE_URL", addr);
    cmd
}

fn read_run(state: &str, file: &str) -> Value {
    serde_json::from_slice(&std::fs::read(format!("{state}/{file}.json")).unwrap()).unwrap()
}

fn stage_names(summary: &Value) -> Vec<&str> {
    summary["stages"].as_array().unwrap().iter().map(|s| s["stage"].as_str().unwrap()).collect()
}

#[test]
fn staged_computation_generates_once_and_runs_on_later_data() {
    let generate = r#"
from pathlib import Path
columns = ['id', 'score']
score = stage(quote("int(read(path).split(',')[...])"), columns.index('score'), inputs='path')
columns.clear()
assert not Path('row').exists()
print(score.source)
"#;
    let execute = r#"
Path('row').write_text('a,41')
assert score('row') == 41
Path('row').write_text('b,42')
score(path='row')
"#;
    let dir = tempdir();
    std::fs::create_dir_all(&dir).unwrap();
    let (addr, seen) = serve(vec![tool_use("generate", generate), tool_use("execute", execute), final_reply()]);
    let out = agent(".cody", &addr).current_dir(&dir).args(["--staged", "--stream", "score"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let requests = seen.lock().unwrap();
    assert_eq!(requests.len(), 3);
    for (_, req) in requests.iter() {
        let system = req["system"][0]["text"].as_str().unwrap();
        assert!(system.contains("stage(template") && !system.contains("Inspection stage"));
        assert_eq!(req["stream"], true);
        assert_eq!(req["tools"].as_array().unwrap().len(), 1);
        assert_eq!(req["tools"][0]["name"], "code");
    }
    let source = tool_result_text(&requests[1].1);
    assert!(source.contains("def generated(path)") && source.contains("split(',')[1]"), "{source}");
    assert!(tool_result_text(&requests[2].1).contains("42\\n"));
    let state = format!("{dir}/.cody");
    let summary = read_run(&state, "summary");
    assert!(summary.get("stages").is_none());
    let records = summary["computations"].as_array().unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0]["stage"], "generate");
    assert_eq!(records[0]["generated"], 1);
    assert_eq!(records[0]["executed"], 0);
    assert_eq!(records[1]["stage"], "execute");
    assert_eq!(records[1]["generated"], 0);
    assert_eq!(records[1]["executed"], 2);
    assert!(records[0]["generate_secs"].as_f64().unwrap() > 0.0);
    assert!(records[1]["execute_secs"].as_f64().unwrap() > 0.0);
    let trace = read_run(&state, "trajectory");
    assert_eq!(trace["final_metrics"]["extra"]["computations"], summary["computations"]);
    for (i, record) in records.iter().enumerate() {
        let step = &trace["steps"][i + 2];
        assert_eq!(record, &step["extra"]["computation"]);
        assert_eq!(record["cost_usd"], step["metrics"]["cost_usd"]);
        assert_eq!(record["input_tokens"], 100);
        assert_eq!(record["cache_read_input_tokens"], 1000);
        assert_eq!(record["cache_creation_input_tokens"], 10);
        assert_eq!(record["output_tokens"], 50);
    }
}

#[test]
fn staged_programs_accept_spliced_blocks_and_bind_late_arguments_as_data() {
    let code = r#"
events = []
def specialize(rate):
    body = splice(quote("events.append(label)\namount * ..."), rate * 2)
    return stage(body, inputs=('amount', 'label'))
calculate = specialize(3)
assert events == [] and 'generated' not in globals()
assert calculate(7, label="events.clear()") == 42
assert events == ["events.clear()"] and 'amount' not in globals()
for call in [lambda: calculate(1), lambda: calculate(1, 'a', 'b')]:
    try:
        call()
    except TypeError:
        continue
    raise AssertionError("late input missing or unexpected")
for bad in [lambda: stage('x'), lambda: stage(quote('...')),
            lambda: stage(quote('...'), quote('...')), lambda: stage(quote('')),
            lambda: stage(quote('x'), inputs='x=events.clear()')]:
    try:
        bad()
    except (TypeError, ValueError):
        continue
    raise AssertionError("invalid program accepted")
assert events == ["events.clear()"]
stage(quote("..."), "events.clear()")()
"#;
    let state = tempdir();
    let (addr, seen) = serve(vec![tool_use("compose", code), final_reply()]);
    let out = agent(&state, &addr).arg("specialize").output().unwrap();
    assert!(out.status.success());
    let result = tool_result_text(&seen.lock().unwrap()[1].1);
    assert!(result.contains(r#""content":"'events.clear()'\n""#), "{result}");
    assert!(read_run(&state, "summary").get("computations").is_none());
}

#[test]
fn staged_mixed_turn_is_charged_once_and_does_not_force_handoffs() {
    let mut message = tool_use("build", "f = stage(quote('x + ...'), 1, inputs='x')");
    let call = tool_use("apply", "[f(i) for i in range(3)]");
    message["content"].as_array_mut().unwrap().push(call["content"][1].clone());
    let (addr, seen) = serve(vec![message, final_reply()]);
    let state = tempdir();
    let out = agent(&state, &addr).args(["--staged", "--max-turns", "2", "run"]).output().unwrap();
    assert!(out.status.success());
    assert!(tool_result_text(&seen.lock().unwrap()[1].1).contains("[1, 2, 3]"));
    let summary = read_run(&state, "summary");
    let records = summary["computations"].as_array().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["stage"], "mixed");
    assert_eq!(records[0]["executed"], 3);
    assert_eq!(records[0]["generated"], 1);
    assert_eq!(summary["turns"], 2);
    assert_eq!(summary["input_tokens"], 120);
    assert_eq!(records[0]["input_tokens"], 100);
    let (addr, seen) = serve(vec![final_reply()]);
    let out = agent(&state, &addr).args(["--staged", "simple question"]).output().unwrap();
    assert!(out.status.success());
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert!(read_run(&state, "summary").get("computations").is_none());
}

#[test]
fn phased_handoffs_share_one_worker_and_account_for_every_turn() {
    let reply = |text: &str| {
        let mut r = final_reply();
        r["content"][0]["text"] = json!(text);
        r
    };
    let (addr, seen) = serve(vec![
        tool_use("read", "x = 21"),
        reply("Found the input"),
        tool_use("change", "x *= 2"),
        reply("Doubled the input"),
        tool_use("check", "print(x)"),
        reply("Verified 42"),
    ]);
    let state = tempdir();
    let out = agent(&state, &addr).args(["--phased", "--stream", "double it"]).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Verified 42");
    assert!(!stderr.contains("Found the input") && !stderr.contains("Doubled the input"));
    let requests = seen.lock().unwrap();
    assert_eq!(requests.len(), 6);
    for (i, (_, body)) in requests.iter().enumerate() {
        assert_eq!(body["tools"].as_array().unwrap().len(), 1);
        assert_eq!(body["tools"][0]["name"], "code");
        let instruction = ["Inspection stage", "Implementation stage", "Verification stage"][i / 2];
        assert!(body["system"][0]["text"].as_str().unwrap().contains(instruction));
        assert_eq!(body["stream"] == true, i >= 4);
    }
    assert!(requests[2].1["messages"].to_string().contains("Found the input"));
    assert!(requests[4].1["messages"].to_string().contains("Doubled the input"));
    assert!(tool_result_text(&requests[5].1).contains("42\\n"));
    let summary = read_run(&state, "summary");
    assert_eq!(stage_names(&summary), ["inspect", "implement", "verify"]);
    let records = summary["stages"].as_array().unwrap();
    for (i, record) in records.iter().enumerate() {
        assert_eq!(record["first_turn"], i * 2 + 1);
        assert_eq!(record["turns"], 2);
        assert_eq!(record["input_tokens"], 120);
        assert_eq!(record["cache_read_input_tokens"], 1000);
        assert_eq!(record["cache_creation_input_tokens"], 10);
        assert_eq!(record["output_tokens"], 54);
        assert!(record["elapsed_secs"].as_f64().unwrap() > 0.0);
        assert!((record["cost_usd"].as_f64().unwrap() - 0.00181).abs() < 1e-10);
    }
    for key in ["turns", "input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens", "output_tokens", "cost_usd"] {
        let total: f64 = records.iter().map(|s| s[key].as_f64().unwrap()).sum();
        assert!((summary[key].as_f64().unwrap() - total).abs() < 1e-10, "{key}");
    }
    let trajectory = read_run(&state, "trajectory");
    assert_eq!(trajectory["final_metrics"]["extra"]["stages"], summary["stages"]);
    let stages: Vec<_> = trajectory["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["source"] == "agent")
        .map(|s| s["extra"]["stage"].as_str().unwrap())
        .collect();
    assert_eq!(stages, ["inspect", "inspect", "implement", "implement", "verify", "verify"]);
}

#[test]
fn quoted_checks_can_be_composed_across_phases_and_run_explicitly() {
    let (addr, seen) = serve(vec![
        tool_use("inspect", "events = []\nblock = quote(\"events.append(value)\\nassert value == 42\")"),
        final_reply(),
        tool_use("implement", "check = splice(quote('if True:\\n    ...'), block)\nassert events == []"),
        final_reply(),
        tool_use("verify", "assert events == []\nvalue = 42\nexec(check)\nevents"),
        final_reply(),
    ]);
    let state = tempdir();
    let out = agent(&state, &addr).args(["--phased", "compose a check"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let requests = seen.lock().unwrap();
    let tools = requests[0].1["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "code");
    let description = tools[0]["description"].as_str().unwrap();
    assert!(description.contains("quote(") && description.contains("splice("));
    let result = tool_result_text(&requests[5].1);
    assert!(result.contains("[42]\\n"), "{result}");
    assert_eq!(stage_names(&read_run(&state, "summary")), ["inspect", "implement", "verify"]);
}

#[test]
fn splicing_preserves_syntax_and_treats_unquoted_strings_as_data() {
    let code = r#"
template = quote('... * 2')
term = splice(quote('... + 1'), 20)
assert repr(term) == "quote('20 + 1')"
assert eval(splice(template, term)) == 42
assert eval(splice(template, 3)) == 6
assert eval(splice(quote('... ** 2'), -3)) == 9
assert eval(splice(quote('{...: ..., ...: ...}'), 'a', 1, 'b', 2)) == {'a': 1, 'b': 2}
text = "'); raise AssertionError('oops') # ...\nλ"
assert eval(splice(quote("('...', ...) # ..."), text)) == ('...', text)
for literal in [b'bytes', 0.5, True, None]:
    assert eval(splice(quote('...'), literal)) == literal
partial = splice(quote("... + 1"), quote("... * 2"))
assert eval(splice(partial, 3)) == 7
print('composed')
"#;
    let (addr, seen) = serve(vec![tool_use("compose", code), final_reply()]);
    let out = agent(&tempdir(), &addr).arg("compose").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let result = tool_result_text(&seen.lock().unwrap()[1].1);
    assert!(result.contains(r#""content":"composed\n""#), "{result}");
}

#[test]
fn invalid_quotes_and_splices_fail_without_running_fragments() {
    let (addr, seen) = serve(vec![
        tool_use("syntax", "quote('if:')"),
        tool_use("count", "splice(quote('... + ...'), 1)"),
        tool_use("block", "splice(quote('... + 1'), quote('x = 1'))"),
        tool_use("type", "splice(quote('...'), object())"),
        tool_use("recover", "assert 'x' not in globals()\neval(splice(quote('... + 1'), 41))"),
        final_reply(),
    ]);
    let out = agent(&tempdir(), &addr).arg("compose").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let requests = seen.lock().unwrap();
    for (i, error) in ["SyntaxError", "expected 2 splice arguments", "expected an expression", "TypeError"].iter().enumerate() {
        let result = tool_result_text(&requests[i + 1].1);
        assert!(result.contains(error) && result.contains(r#""is_error":true"#), "{result}");
    }
    assert!(tool_result_text(&requests[5].1).contains("42\\n"));
}

#[test]
fn phased_verification_allows_one_repair_and_skips_intermediate_checks() {
    let (addr, seen) = serve(vec![final_reply(); 5]);
    let dir = tempdir();
    std::fs::create_dir_all(&dir).unwrap();
    let out = agent(".cody", &addr)
        .current_dir(&dir)
        .args(["--phased", "--verify", "echo check >> attempts; exit 1", "run"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(4));
    assert!(out.stdout.is_empty());
    let summary = read_run(&format!("{dir}/.cody"), "summary");
    assert_eq!(stage_names(&summary), ["inspect", "implement", "verify", "implement", "verify"]);
    assert_eq!(std::fs::read_to_string(format!("{dir}/attempts")).unwrap().lines().count(), 2);
    let requests = seen.lock().unwrap();
    assert!(tool_result_text(&requests[3].1).contains("Verification failed"));
    assert_eq!(requests[3].1["output_config"]["effort"], "high");
}

#[test]
fn phased_python_verification_sees_same_size_repairs_with_the_same_timestamp() {
    let dir = tempdir();
    std::fs::create_dir_all(&dir).unwrap();
    let write =
        |value| format!("import os\nwith open('calc.py', 'w') as f: f.write('value = {value}')\nos.utime('calc.py', (100,100))");
    let (addr, _) = serve(vec![
        final_reply(),
        tool_use("wrong", &write(0)),
        final_reply(),
        final_reply(),
        tool_use("repair", &write(1)),
        final_reply(),
        final_reply(),
    ]);
    let out = agent(".cody", &addr)
        .current_dir(&dir)
        .args(["--phased", "--verify", "python3 -c 'import calc; assert calc.value == 1'", "fix"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(
        stage_names(&read_run(&format!("{dir}/.cody"), "summary")),
        ["inspect", "implement", "verify", "implement", "verify"]
    );
}

#[test]
fn phased_resume_picks_up_at_the_next_stage_and_keeps_limits_global() {
    let state = tempdir();
    let (addr, seen) = serve(vec![final_reply(); 3]);
    let first = agent(&state, &addr).args(["--phased", "--max-turns", "1", "task"]).output().unwrap();
    assert_eq!(first.status.code(), Some(3));
    assert!(first.stdout.is_empty());
    assert_eq!(stage_names(&read_run(&state, "summary")), ["inspect"]);
    let second = agent(&state, &addr).arg("--continue").output().unwrap();
    assert!(second.status.success(), "{}", String::from_utf8_lossy(&second.stderr));
    assert_eq!(stage_names(&read_run(&state, "summary")), ["implement", "verify"]);
    assert_eq!(seen.lock().unwrap().len(), 3);

    let (addr, seen) = serve(vec![done(), done()]);
    let out = cody(&state)
        .args(["--base-url", &addr, "--model", "local", "--phased", "--token-budget", "50", "task"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(seen.lock().unwrap().len(), 2);
    let summary = read_run(&state, "summary");
    assert_eq!(summary["exit_reason"], "budget_exhausted");
    assert_eq!(summary["final_message"], "");
    assert_eq!(stage_names(&summary), ["inspect", "implement"]);
    assert!(summary["stages"][0]["cost_usd"].is_null());
}

#[test]
fn phased_chat_reports_neon_cost_and_rpc_progress() {
    use std::process::Stdio;
    let (addr, _) = serve(vec![done(), done(), done()]);
    let mut child = cody(&tempdir())
        .args(["--base-url", &addr, "--model", "gemini-4-neon", "--phased", "--rpc"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let prompt = json!({"jsonrpc":"2.0","id":42,"method":"prompt","params":{"text":"task"}});
    writeln!(child.stdin.take().unwrap(), "{prompt}").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let events: Vec<Value> = String::from_utf8(out.stdout).unwrap().lines().map(|s| serde_json::from_str(s).unwrap()).collect();
    assert_eq!(events.len(), 4);
    for (event, name) in events.iter().zip(["inspect", "implement", "verify"]) {
        assert_eq!(event["method"], "stage");
        assert_eq!(event["params"]["stage"], name);
    }
    assert_eq!(events[3]["id"], 42);
    let summary = &events[3]["result"];
    assert_eq!(stage_names(summary), ["inspect", "implement", "verify"]);
    assert!((summary["stages"][0]["cost_usd"].as_f64().unwrap() - 0.0001308).abs() < 1e-10);
    assert!((summary["cost_usd"].as_f64().unwrap() - 0.0003924).abs() < 1e-10);
}

#[test]
fn large_and_repeated_results_remain_available_to_code() {
    let state = tempdir();
    let (addr, seen) = serve(vec![
        tool_use("one", "shared = 'λ' * 600\nprint(shared)"),
        tool_use("two", "print('before', shared, 'after', sep='\\n')"),
        tool_use("three", "print('頭'*3000 + 'needle' + '尾'*3000)"),
        tool_use(
            "four",
            r#"
import json
history = json.load(open(context_path))
assert history[4]['content'][0]['content'] == 'before\n' + shared + '\nafter\n'
print(history[6]['content'][0]['content'][3000:3006])
json.dump([{'role':'user', 'content':'shortened'}], open(context_path, 'w'))
print(shared)
"#,
        ),
        final_reply(),
    ]);
    let out = agent(&state, &addr).arg("check output").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let req = seen.lock().unwrap();
    assert!(tool_result_text(&req[1].1).contains(&"λ".repeat(600)));
    let repeat = tool_result_text(&req[2].1);
    assert!(repeat.contains("before") && repeat.contains("after") && repeat.contains("repeated") && !repeat.contains('λ'));
    let large = tool_result_text(&req[3].1);
    assert!(large.contains('頭') && large.contains('尾') && !large.contains("needle") && large.contains("context_path"));
    let restored = tool_result_text(&req[4].1);
    assert!(restored.contains("needle") && restored.contains(&"λ".repeat(600)), "{restored}");
    let t: Value = serde_json::from_slice(&std::fs::read(format!("{state}/trajectory.json")).unwrap()).unwrap();
    assert!(t["steps"][4]["observation"]["results"][0]["content"].as_str().unwrap().contains("needle"));
}

#[test]
fn long_outputs_keep_file_references_and_errors_bypass_previews() {
    let state = tempdir();
    let (addr, seen) = serve(vec![
        tool_use("huge", "print('a'*26000 + 'middle' + 'b'*26000)"),
        tool_use("error", "print('x'*3000 + 'diagnostic' + 'y'*3000)\nraise RuntimeError('stop')"),
        final_reply(),
    ]);
    let out = agent(&state, &addr).arg("inspect").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let req = seen.lock().unwrap();
    let preview = tool_result_text(&req[1].1);
    assert!(preview.contains("turn1-0.txt") && preview.len() < 4500);
    assert!(std::fs::read_to_string(format!("{state}/outputs/turn1-0.txt")).unwrap().contains("middle"));
    let error = tool_result_text(&req[2].1);
    assert!(error.contains("diagnostic") && error.contains("RuntimeError"));
}

#[test]
fn effort_adapts_to_task_size_and_respects_overrides() {
    let (addr, seen) = serve(vec![final_reply(), final_reply(), final_reply()]);
    for (size, flag) in [(300, "auto"), (1300, "auto"), (1300, "low")] {
        let out = agent(&tempdir(), &addr).args(["--effort", flag, &"x".repeat(size)]).output().unwrap();
        assert!(out.status.success());
    }
    let requests = seen.lock().unwrap();
    for ((_, req), expected) in requests.iter().zip(["medium", "high", "low"]) {
        assert_eq!(req["output_config"]["effort"], expected);
    }
}

#[test]
fn chat_effort_falls_back_once_for_gateways_rejecting_the_field() {
    let call = chat(json!({"tool_calls":[{"id":"one","function":{"name":"code","arguments":{"code":"6*7"}}}]}), "tool_calls");
    let (addr, seen) = serve(vec![json!({"mock_status":400,"error":"unsupported reasoning_effort"}), call, done(), done()]);
    for flag in ["auto", "high"] {
        let out = cody(&tempdir())
            .args(["--base-url", &addr, "--model", "gemini-4-neon", "--effort", flag, "compute"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    let req = seen.lock().unwrap();
    assert_eq!(req[0].1["reasoning_effort"], "low");
    assert_eq!(req[0].1["messages"], req[1].1["messages"]);
    assert!(req[1].1.get("reasoning_effort").is_none() && req[2].1.get("reasoning_effort").is_none());
    assert_eq!(req[2].1["messages"][3]["content"], "42\n");
    assert_eq!(req[3].1["reasoning_effort"], "high");
}

#[test]
#[ignore = "requires Linux Bubblewrap with user namespaces"]
fn sandbox_isolates_host_and_enforces_readonly() {
    for mode in ["--readonly", "--sandbox"] {
        let dir = tempdir();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(format!("{dir}/input"), "ok").unwrap();
        let code = r#"
import os, socket
assert read("input")=="ok"
assert not os.getenv("PRIVATE_TEST_VALUE")
assert os.path.isfile(context_path)
assert not os.path.exists("/home/agent")
assert socket.if_nameindex() == [(1,"lo")]
try:
    write = stage(quote("open(..., 'w').write(data)"), "created", inputs="data")
    write("ok")
    print("allowed")
except PermissionError:
    print("protected")
except OSError as error:
    assert error.errno == 30
    print("protected")
"#;
        let mut replies = vec![tool_use("tool", code), final_reply(), final_reply()];
        if mode == "--sandbox" {
            replies.push(final_reply());
        }
        let (addr, seen) = serve(replies);
        let out = agent(".cody", &addr)
            .current_dir(&dir)
            .env("PRIVATE_TEST_VALUE", "secret")
            .args([mode, "--phased", "--staged", "check"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let summary = read_run(&format!("{dir}/.cody"), "summary");
        let stages = stage_names(&summary);
        assert_eq!(stages.contains(&"implement"), mode == "--sandbox");
        assert_eq!(stages.last(), Some(&"verify"));
        assert_eq!(summary["computations"][0]["stage"], "mixed");
        let text = tool_result_text(&seen.lock().unwrap()[1].1);
        assert!(text.contains(if mode == "--readonly" { "protected" } else { "allowed" }), "{text}");
        assert_eq!(std::path::Path::new(&dir).join("created").exists(), mode == "--sandbox");
    }
}

#[test]
fn helpers_instructions_and_extensions() {
    let dir = tempdir();
    std::fs::create_dir_all(format!("{dir}/.cody/skills/test")).unwrap();
    std::fs::write(format!("{dir}/AGENTS.md"), "project instructions").unwrap();
    std::fs::write(format!("{dir}/.cody/skills/test/SKILL.md"), "skill instructions").unwrap();
    std::fs::write(format!("{dir}/extension.py"), "def answer(): return 42").unwrap();
    std::fs::write(format!("{dir}/input"), "first\nsecond\n").unwrap();
    let code = r#"
assert read('input',2,2)=='second\n'
assert 'input:2:second' in search('second','input')
with open('many', 'w') as f:
    f.write('match\n' * 25)
assert search('match','many').count('match') == 10
assert search('match','many',limit=25).count('match') == 25
edit('input','first','fixed')
try:
    edit('input','stale','wrong')
except ValueError:
    print('refused')
shell('echo hello')
answer()
"#;
    let (addr, seen) = serve(vec![tool_use("one", code), final_reply()]);
    let out =
        agent(".cody", &addr).current_dir(&dir).args(["--skill", "test", "--extension", "extension.py", "run"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let req = seen.lock().unwrap();
    let system = req[0].1["system"][0]["text"].as_str().unwrap();
    assert!(system.contains("project instructions") && system.contains("skill instructions"));
    let result = tool_result_text(&req[1].1);
    assert!(result.contains("refused") && result.contains("hello") && result.contains("42"), "{result}");
    assert_eq!(std::fs::read_to_string(format!("{dir}/input")).unwrap(), "fixed\nsecond\n");
}

#[test]
fn verification_gets_one_repair_attempt() {
    let dir = tempdir();
    std::fs::create_dir_all(&dir).unwrap();
    let (addr, seen) = serve(vec![final_reply(), tool_use("fix", "open('fixed','w').close()"), final_reply()]);
    let out = agent(".cody", &addr).current_dir(&dir).args(["--verify", "test -f fixed", "run"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(tool_result_text(&seen.lock().unwrap()[1].1).contains("Verification failed"));
    assert_eq!(seen.lock().unwrap()[1].1["output_config"]["effort"], "high");
    let (addr, _) = serve(vec![final_reply(), final_reply()]);
    let out = agent(&tempdir(), &addr).args(["--verify", "exit 7", "run"]).output().unwrap();
    assert_eq!(out.status.code(), Some(4));
    assert!(out.stdout.is_empty());
}

#[test]
fn sessions_resume_without_replaying_commands() {
    let state = tempdir();
    let (addr, seen) = serve(vec![tool_use("first", "print('earlier result')"), final_reply(), final_reply()]);
    let out = agent(&state, &addr).args(["--max-turns", "1", "original task"]).output().unwrap();
    assert_eq!(out.status.code(), Some(3));
    let summary: Value = serde_json::from_str(&std::fs::read_to_string(format!("{state}/summary.json")).unwrap()).unwrap();
    let id = summary["session_id"].as_str().unwrap();
    for args in [vec!["--continue"], vec!["--session", &id[..8], "followup"]] {
        let out = agent(&state, &addr).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    let req = seen.lock().unwrap();
    let history = &req[1].1["messages"];
    assert_eq!(history[0]["content"][0]["text"], "original task");
    assert_eq!(history[2]["content"][0]["content"], "earlier result\n");
    assert!(tool_result_text(&req[1].1).contains("fresh Python"));
    assert!(tool_result_text(&req[2].1).contains("followup"));
}

#[test]
fn budgets_and_denied_calls_stop_side_effects() {
    for args in [vec!["--budget", "0.0001"], vec!["--token-budget", "100"], vec!["--ask"]] {
        let dir = tempdir();
        std::fs::create_dir_all(&dir).unwrap();
        let (addr, seen) = serve(vec![tool_use("one", "open('unexpected','w').close()"), final_reply()]);
        let out = agent(".cody", &addr).current_dir(&dir).args(&args).arg("run").output().unwrap();
        assert!(!std::path::Path::new(&dir).join("unexpected").exists());
        if args[0] == "--ask" {
            assert!(tool_result_text(&seen.lock().unwrap()[1].1).contains("Permission denied"));
            assert_eq!(seen.lock().unwrap()[1].1["output_config"]["effort"], "low");
        } else {
            assert_eq!(out.status.code(), Some(3));
            assert_eq!(seen.lock().unwrap().len(), 1);
        }
    }
}

#[test]
fn compaction_preserves_task_and_tool_pairs() {
    let (addr, seen) = serve(vec![tool_use("first", "print('x'*10000)"), tool_use("second", "print(7)"), final_reply()]);
    let out = agent(&tempdir(), &addr).args(["--context-tokens", "400", "original task"]).output().unwrap();
    assert!(out.status.success());
    let requests = seen.lock().unwrap();
    for (_, r) in &requests[1..] {
        let history = &r["messages"];
        assert_eq!(history[0]["content"][0]["text"], "original task");
        assert!(history.to_string().len() < 3000);
        let a = history.as_array().unwrap();
        let end = a.len() - 1;
        assert_eq!(a[end - 1]["content"][1]["id"], a[end]["content"][0]["tool_use_id"]);
    }
}

#[test]
fn malformed_tool_arguments_get_one_clean_retry() {
    let (addr, seen) =
        serve(vec![chat(json!({"tool_calls":[{"id":"bad","function":{"name":"code","arguments":"{"}}]}), "tool_calls"), done()]);
    let out = cody(&tempdir()).args(["--base-url", &addr, "--model", "local", "task"]).output().unwrap();
    assert!(out.status.success());
    let requests = seen.lock().unwrap();
    assert!(requests[1].1["messages"][1]["content"].as_str().unwrap().contains("No calls ran"));
}

#[test]
fn rpc_status_steering_and_result() {
    use std::process::Stdio;
    let (addr, seen) = serve(vec![tool_use("superseded", "1/0"), final_reply()]);
    let mut child = agent(&tempdir(), &addr).arg("--rpc").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    for req in [
        json!({"jsonrpc":"2.0","id":1,"method":"status"}),
        json!({"jsonrpc":"2.0","id":2,"method":"prompt","params":{"text":"initial"}}),
        json!({"jsonrpc":"2.0","id":3,"method":"steer","params":{"text":"new direction"}}),
    ] {
        writeln!(input, "{req}").unwrap();
    }
    drop(input);
    let out = child.wait_with_output().unwrap();
    let replies: Vec<Value> = String::from_utf8(out.stdout).unwrap().lines().map(|s| serde_json::from_str(s).unwrap()).collect();
    assert_eq!(replies[0]["result"]["busy"], false);
    assert_eq!(replies[1]["id"], 3);
    assert_eq!(replies[2]["id"], 2);
    assert_eq!(replies[2]["result"]["final_message"], "OK");
    assert!(tool_result_text(&seen.lock().unwrap()[1].1).contains("new direction"));
}

fn events(list: Vec<Value>) -> Value {
    Value::String(list.into_iter().map(|event| format!("data: {event}\n\n")).collect())
}

#[test]
fn chat_stream_joins_fragmented_arguments_and_usage() {
    let chunks = events(vec![
        json!({"choices":[{"delta":{"content":"Working","tool_calls":[{"index":0,"id":"x","function":{"name":"code","arguments":"{\"code\":"}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"print(21*2)\"}"}}]},"finish_reason":"tool_calls"}]}),
        json!({"choices":[],"usage":{"prompt_tokens":100,"completion_tokens":10}}),
    ]);
    let (addr, seen) = serve(vec![chunks, done()]);
    let state = tempdir();
    let out = cody(&state).args(["--stream", "--base-url", &addr, "--model", "local", "hello"]).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && stderr.contains("Working"), "{stderr}");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Finished.");
    let req = seen.lock().unwrap();
    assert_eq!(req[0].1["stream"], true);
    assert_eq!(req[1].1["messages"][3]["content"], "42\n");
    let summary: Value = serde_json::from_str(&std::fs::read_to_string(format!("{state}/summary.json")).unwrap()).unwrap();
    assert_eq!(summary["output_tokens"], 17);
}

#[test]
fn messages_stream_waits_for_complete_tool_calls() {
    let stream = events(vec![
        json!({"type":"message_start","message":{"usage":{"input_tokens":12}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","name":"code","id":"one","input":{}}}),
        json!({"type":"content_block_delta","index":0,"delta":{"partial_json":"{\"code\":\"3 * "}}),
        json!({"type":"content_block_delta","index":0,"delta":{"partial_json":"4\"}"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":8}}),
        json!({"type":"message_stop"}),
    ]);
    let end = events(vec![
        json!({"type":"message_start","message":{"usage":{"input_tokens":20}}}),
        json!({"type":"content_block_start","content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","delta":{"text":"All "}}),
        json!({"type":"content_block_delta","delta":{"text":"done"}}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5}}),
        json!({"type":"message_stop"}),
    ]);
    let (addr, seen) = serve(vec![stream, end]);
    let out = agent(&tempdir(), &addr).args(["--stream", "task"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "All done");
    assert!(tool_result_text(&seen.lock().unwrap()[1].1).contains("12\\n"));
}

#[test]
fn incomplete_stream_does_not_execute_partial_call() {
    let dir = tempdir();
    std::fs::create_dir_all(&dir).unwrap();
    let (addr, seen) = serve(vec![
        events(vec![json!({"type":"message_start","message":{}}), tool_start_for_interrupted_stream()]),
        final_reply(),
    ]);
    let out = agent(".cody", &addr).current_dir(&dir).args(["--stream", "task"]).output().unwrap();
    assert!(out.status.success());
    assert!(!std::path::Path::new(&dir).join("unexpected").exists());
    assert!(tool_result_text(&seen.lock().unwrap()[1].1).contains("incomplete"));
}

fn tool_start_for_interrupted_stream() -> Value {
    json!({"type":"content_block_start","index":0,"content_block":{
        "type":"tool_use","name":"code","id":"x","input":{"code":"open('unexpected','w').close()"}
    }})
}
#[test]
fn interactive_followup_retains_python_state() {
    use std::process::Stdio;
    let (addr, seen) = serve(vec![tool_use("one", "x=21"), final_reply(), tool_use("two", "print(2*x)"), final_reply()]);
    let mut child = agent(&tempdir(), &addr).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    for prompt in ["remember this", "use it"] {
        writeln!(input, "{prompt}").unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        assert_eq!(line, "OK\n");
    }
    writeln!(input, "/exit").unwrap();
    assert!(child.wait().unwrap().success());
    assert!(tool_result_text(&seen.lock().unwrap()[3].1).contains("42\\n"));
}

#[test]
fn rpc_reports_errors_and_cancels_before_tool_execution() {
    use std::process::Stdio;
    let (addr, _) = serve(vec![tool_use("one", "open('unexpected','w').close()")]);
    let dir = tempdir();
    std::fs::create_dir_all(&dir).unwrap();
    let mut child = agent(".cody", &addr)
        .current_dir(&dir)
        .arg("--rpc")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "bad JSON").unwrap();
    for req in [
        json!({"jsonrpc":"2.0","id":1,"method":"unknown"}),
        json!({"jsonrpc":"2.0","id":2,"method":"prompt","params":{"text":"test"}}),
        json!({"jsonrpc":"2.0","id":3,"method":"cancel"}),
    ] {
        writeln!(input, "{req}").unwrap();
    }
    drop(input);
    let out = child.wait_with_output().unwrap();
    let replies: Vec<Value> = String::from_utf8(out.stdout).unwrap().lines().map(|s| serde_json::from_str(s).unwrap()).collect();
    assert_eq!(replies[0]["error"]["code"], -32700);
    assert_eq!(replies[1]["error"]["code"], -32601);
    assert_eq!(replies[2]["result"], true);
    assert_eq!(replies[3]["result"]["exit_reason"], "cancelled");
    assert!(!std::path::Path::new(&dir).join("unexpected").exists());
}

#[test]
fn overflow_retries_a_shorter_history_without_replaying_tools() {
    let (addr, seen) = serve(vec![
        tool_use("original", "print('x'*8000)"),
        json!({"mock_status":400,"error":{"message":"prompt is too long"}}),
        final_reply(),
    ]);
    let out = agent(&tempdir(), &addr).arg("keep me").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let req = seen.lock().unwrap();
    assert_eq!(req.len(), 3);
    assert!(req[2].1.to_string().len() < req[1].1.to_string().len());
    assert_eq!(req[2].1["messages"][0]["content"][0]["text"], "keep me");
    assert_eq!(req[2].1["messages"][2]["content"][0]["tool_use_id"], "original");
}

#[test]
fn unknown_price_and_missing_usage_do_not_bypass_budgets() {
    let (addr, seen) = serve(vec![json!({"choices":[{"message":{"content":"done"},"finish_reason":"stop"}]})]);
    let out = cody(&tempdir()).args(["--base-url", &addr, "--model", "unknown", "--budget", "1", "task"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(seen.lock().unwrap().is_empty());
    let out =
        cody(&tempdir()).args(["--base-url", &addr, "--model", "unknown", "--token-budget", "100", "task"]).output().unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&out.stderr).contains("missing_usage"));
}

#[test]
fn short_model_name_and_instruction_opt_out() {
    let dir = tempdir();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(format!("{dir}/AGENTS.md"), "must not leak").unwrap();
    let (addr, seen) = serve(vec![done()]);
    let out = cody(".cody")
        .current_dir(&dir)
        .env("ANTHROPIC_API_KEY", "unused")
        .env("GEMINI_BASE_URL", &addr)
        .env("GEMINI_API_KEY", "test")
        .args(["--no-agents", "--model", "gemini", "test"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let req = seen.lock().unwrap();
    assert_eq!(req[0].1["model"], "gemini-flash-latest");
    assert!(!req[0].1.to_string().contains("must not leak"));
}

#[test]
fn rpc_approval_is_bound_to_one_call_and_fails_closed_on_eof() {
    use std::process::Stdio;
    let (addr, _) = serve(vec![tool_use("t1", "print(1)"), tool_use("t2", "print(2)")]);
    let mut child = agent(&tempdir(), &addr)
        .args(["--rpc", "--ask"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut next = || serde_json::from_str::<Value>(&lines.next().unwrap().unwrap()).unwrap();
    writeln!(input, "{}", json!({"jsonrpc":"2.0","id":1,"method":"prompt","params":{"text":"test"}})).unwrap();
    assert_eq!(next()["method"], "tool");
    let first = next();
    assert_eq!(first["method"], "approval");
    let token = &first["params"]["token"];
    let approve = json!({"jsonrpc":"2.0","id":2,"method":"approve","params":{"token":token,"allow":true}});
    writeln!(input, "{approve}").unwrap();
    assert_eq!(next()["result"], true);
    assert_eq!(next()["params"]["output"].as_str().unwrap().trim(), "1");
    assert_eq!(next()["method"], "tool");
    let second = next();
    assert_ne!(&second["params"]["token"], token);
    writeln!(input, "{approve}").unwrap();
    assert_eq!(next()["error"]["code"], -32602);
    drop(input);
    assert_eq!(next()["params"]["output"], "Cancelled by user.");
    assert_eq!(next()["result"]["exit_reason"], "cancelled");
    child.wait().unwrap();
}
