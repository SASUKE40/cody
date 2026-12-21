//! End-to-end test of the loop against scripted provider APIs.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;

mod common;
use common::{final_reply, serve, tempdir, tool_result_text, tool_use};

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
    for (turn, req) in reqs.iter().enumerate() {
        assert_eq!(req["tools"].as_array().unwrap().len(), 1);
        assert_eq!(req["tools"][0]["name"], "code");
        let last = tool_result_text(req);
        assert_eq!(last.matches("[turn ").count(), usize::from(turn > 0));
        if turn > 0 {
            assert!(last.contains(&format!("[turn {turn} | context 1,160 tokens")), "{last}");
            assert!(last.contains("tokens so far:") && last.contains("cost $") && last.contains("elapsed "));
        }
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
    let history: Value = serde_json::from_slice(&std::fs::read(format!("{state}/context.json")).unwrap()).unwrap();
    assert_eq!(history[0]["content"], "SUMMARY: earlier work set x = 5");
    assert_eq!(history.as_array().unwrap().last().unwrap()["content"][0]["text"], "All done.");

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
    assert_eq!(m.as_array().unwrap().len(), 6);
    assert_eq!(m[5]["role"], "user");
    let status = m[5]["content"].as_str().unwrap();
    assert!(status.starts_with("[turn 1 | context 27 tokens") && status.contains("cost $?"), "{status}");
    assert_eq!(m.to_string().matches("[turn ").count(), 1);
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
    assert!(m[3]["content"].as_str().unwrap().contains("[turn 1 |"));
}

#[test]
fn invalid_responses_do_not_finish_successfully() {
    for (response, reason) in [
        (json!({"error":{"message":"unknown model"}}), "api_error"),
        (chat(json!({"refusal":"blocked"}), "stop"), "refusal"),
        (chat(json!({"tool_calls":[{"id":"id","function":{"name":"code","arguments":"{"}}]}), "tool_calls"), "api_error"),
    ] {
        let (addr, _) = serve(vec![response.clone(), response.clone()]);
        let state = tempdir();
        let out = cody(&state).env("CODY_BASE_URL", &addr).args(["--model", "local", "hello"]).output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        let summary: Value = serde_json::from_str(&std::fs::read_to_string(format!("{state}/summary.json")).unwrap()).unwrap();
        assert_eq!(summary["exit_reason"], reason);
        // What went wrong reaches the apps in the summary, as the terminal shows it.
        if reason == "api_error" {
            let error = summary["error"].as_str().unwrap();
            assert!(String::from_utf8_lossy(&out.stderr).contains(&format!("cody: API error: {error}")));
        } else {
            assert!(summary["error"].is_null());
        }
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

fn agent(state: &str, addr: &str) -> Command {
    let mut cmd = cody(state);
    cmd.env("ANTHROPIC_API_KEY", "test").env("ANTHROPIC_BASE_URL", addr);
    cmd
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
fn astra_uses_responses_for_max_effort_and_replays_code_results() {
    let call = json!({"id":"resp_a","model":"gpt-6.3-astra","status":"completed","output":[
        {"type":"reasoning","id":"rs_1","summary":[],"encrypted_content":"opaque"},
        {"type":"function_call","status":"completed","call_id":"call_1","name":"code","arguments":"{\"code\":\"6*7\"}"}
    ],"usage":{"input_tokens":100,"input_tokens_details":{"cached_tokens":50,"cache_write_tokens":20},"output_tokens":10}});
    let answer = json!({"id":"resp_b","model":"gpt-6.3-astra","status":"completed","output":[
        {"type":"message","content":[{"type":"output_text","text":"42"}]}
    ],"usage":{"input_tokens":10,"output_tokens":1}});
    let stream = format!(
        "data: {{\"type\":\"response.output_text.delta\",\"delta\":\"42\"}}\n\ndata: {}\n\n",
        json!({"type":"response.completed","response":answer})
    );
    let completed = json!({"type":"response.completed", "response":call});
    let pending = json!({"type":"response.function_call_arguments.delta", "delta":"incomplete"});
    let first = format!("data: {pending}\n\ndata: {completed}\n\n");
    let (addr, seen) = serve(vec![Value::String(first), Value::String(stream)]);
    let state = tempdir();
    let out = cody(&state)
        .env("OPENAI_API_KEY", "test")
        .env("OPENAI_BASE_URL", format!("{addr}/v1"))
        .args(["--model", "openai/gpt-6.3-astra", "--effort", "max", "--max-tokens", "600", "--stream", "compute"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "42");
    let requests = seen.lock().unwrap();
    assert_eq!(requests.len(), 2);
    for (headers, body) in requests.iter() {
        assert!(headers.starts_with("post /v1/responses "));
        assert_eq!(body["reasoning"]["effort"], "max");
        assert!(body.get("reasoning_effort").is_none());
        assert_eq!(body["tools"].as_array().unwrap().len(), 1);
        assert_eq!(body["tools"][0]["name"], "code");
        assert_eq!(body["store"], false);
        assert_eq!(body["stream"], true);
        assert_eq!(body["max_output_tokens"], 600);
    }
    let input = &requests[1].1["input"];
    assert_eq!(input[1]["encrypted_content"], "opaque");
    assert_eq!(input[2]["call_id"], "call_1");
    assert_eq!(input[3], json!({"type":"function_call_output", "call_id":"call_1", "output":"42\n"}));
    assert_eq!(input[4]["role"], "user");
    assert!(input[4]["content"].as_str().unwrap().starts_with("[turn 1 | context 110 tokens"));
    let summary: Value = serde_json::from_slice(&std::fs::read(format!("{state}/summary.json")).unwrap()).unwrap();
    assert_eq!(summary["input_tokens"], 40);
    assert_eq!(summary["cache_read_input_tokens"], 50);
    assert_eq!(summary["cache_creation_input_tokens"], 20);
    assert_eq!(summary["output_tokens"], 11);
}

#[test]
fn incomplete_responses_never_execute_partial_tools() {
    let partial = json!({"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[
        {"type":"function_call","call_id":"call_1","name":"code","arguments":"{\"code\":\"1+2\"}"}
    ]});
    let answer =
        json!({"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"ok"}]}]});
    let (addr, seen) = serve(vec![partial, answer]);
    let out = cody(&tempdir())
        .env("OPENAI_API_KEY", "test")
        .env("OPENAI_BASE_URL", &addr)
        .args(["--model", "openai/gpt-6.3-astra", "compute"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!seen.lock().unwrap()[1].1["input"].to_string().contains("function_call"));
}

#[test]
fn rejected_max_uses_advertised_effort_and_handles_tool_restrictions() {
    let rejected = json!({"mock_status":400,"error":{"type":"invalid_request_error","param":"reasoning_effort",
        "code":"unsupported_value","message":"Unsupported value: 'reasoning_effort' does not support 'max' with this model. Supported values are: 'low', 'medium', 'high', and 'xhigh'."}});
    let tools = json!({"mock_status":422,"error":{"message":"Function tools with reasoning_effort are not supported for this model"}});
    let call =
        chat(json!({"tool_calls":[{"id":"one","function":{"name":"code","arguments":{"code":"6*7"}}}]}), "tool_calls");
    let (addr, seen) = serve(vec![rejected, call, tools, done()]);
    let out = cody(&tempdir())
        .args(["--base-url", &addr, "--model", "gemini-4-neon", "--effort", "max", "compute"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let req = seen.lock().unwrap();
    assert_eq!(req.len(), 4);
    assert_eq!(req[0].1["reasoning_effort"], "max");
    assert_eq!(req[1].1["reasoning_effort"], "xhigh");
    assert_eq!(req[2].1["reasoning_effort"], "xhigh");
    assert!(req[3].1.get("reasoning_effort").is_none());
    assert_eq!(req[0].1["messages"], req[1].1["messages"]);
    assert_eq!(req[2].1["messages"], req[3].1["messages"]);
    assert_eq!(req[3].1["messages"][3]["content"], "42\n");
}

#[test]
fn unrelated_bad_request_is_not_an_effort_retry() {
    let (addr, seen) = serve(vec![
        json!({"mock_status":400,"error":{"param":"tools","message":"invalid tools, reasoning_effort accepted"}}),
        done(),
    ]);
    let out = cody(&tempdir()).args(["--base-url", &addr, "--model", "gemini-4-neon", "compute"]).output().unwrap();
    assert!(!out.status.success());
    assert_eq!(seen.lock().unwrap().len(), 1);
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
from pathlib import Path
assert Path("input").read_text() == "ok"
assert not os.getenv("PRIVATE_TEST_VALUE")
assert os.path.isfile(context_path)
assert not os.path.exists("/home/agent")
assert socket.if_nameindex() == [(1,"lo")]
try:
    open("created","w").write("ok")
    print("allowed")
except PermissionError:
    print("protected")
except OSError as error:
    assert error.errno == 30
    print("protected")
"#;
        let edit = r#"
import json
p = Path(context_path)
history = json.loads(p.read_text())
assert history[-1]["content"][-1]["text"].startswith("[turn 1 |")
p.write_text(json.dumps([{"role":"user","content":"saved in sandbox"}]))
"#;
        let (addr, seen) = serve(vec![tool_use("tool", code), tool_use("edit", edit), final_reply()]);
        let out =
            agent(".cody", &addr).current_dir(&dir).env("PRIVATE_TEST_VALUE", "secret").args([mode, "check"]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let requests = seen.lock().unwrap();
        let text = tool_result_text(&requests[1].1);
        assert!(text.contains(if mode == "--readonly" { "protected" } else { "allowed" }), "{text}");
        assert_eq!(requests[2].1["messages"][0]["content"], "saved in sandbox");
        assert_eq!(std::path::Path::new(&dir).join("created").exists(), mode == "--sandbox");
    }
}

#[test]
fn code_starts_without_helpers_and_keeps_model_defined_functions() {
    let dir = tempdir();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(format!("{dir}/input"), "first\nsecond\n").unwrap();
    let define = r#"
assert {"read", "search", "edit", "shell"}.isdisjoint(globals())
from pathlib import Path
path = Path("input")
def replace_once(old, new):
    text = path.read_text()
    assert text.count(old) == 1
    path.write_text(text.replace(old, new))
"#;
    let (addr, seen) = serve(vec![
        tool_use("define", define),
        tool_use("reuse", "replace_once('first', 'fixed')\npath.read_text().splitlines()[0]"),
        final_reply(),
    ]);
    let out = agent(".cody", &addr).current_dir(&dir).arg("fix input").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let req = seen.lock().unwrap();
    for (_, body) in &req[1..] {
        let result = &body["messages"].as_array().unwrap().last().unwrap()["content"][0];
        assert_eq!(result["is_error"], false, "{result}");
    }
    let tools = req[0].1["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "code");
    let description = tools[0]["description"].as_str().unwrap();
    for helper in ["read(", "search(", "edit(", "shell("] {
        assert!(!description.contains(helper), "{description}");
    }
    assert!(tool_result_text(&req[2].1).contains("fixed"));
    assert_eq!(std::fs::read_to_string(format!("{dir}/input")).unwrap().lines().collect::<Vec<_>>(), ["fixed", "second"]);
}

#[test]
fn instructions_and_extensions() {
    let dir = tempdir();
    std::fs::create_dir_all(format!("{dir}/.cody/skills/test")).unwrap();
    std::fs::write(format!("{dir}/AGENTS.md"), "project instructions").unwrap();
    std::fs::write(format!("{dir}/.cody/skills/test/SKILL.md"), "skill instructions").unwrap();
    std::fs::write(format!("{dir}/extension.py"), "def answer(): return 42").unwrap();
    let (addr, seen) = serve(vec![tool_use("one", "answer()"), final_reply()]);
    let out =
        agent(".cody", &addr).current_dir(&dir).args(["--skill", "test", "--extension", "extension.py", "run"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let req = seen.lock().unwrap();
    let system = req[0].1["system"][0]["text"].as_str().unwrap();
    assert!(system.contains("project instructions") && system.contains("skill instructions"));
    let result = tool_result_text(&req[1].1);
    assert!(result.contains("42"), "{result}");
}

#[test]
fn first_answer_finishes_and_records_neon_usage() {
    let state = tempdir();
    let (addr, seen) = serve(vec![done()]);
    let out = cody(&state).args(["--base-url", &addr, "--model", "gemini-4-neon", "task"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Finished.");
    assert_eq!(seen.lock().unwrap().len(), 1);
    let summary: Value = serde_json::from_slice(&std::fs::read(format!("{state}/summary.json")).unwrap()).unwrap();
    assert_eq!(summary["turns"], 1);
    assert!((summary["cost_usd"].as_f64().unwrap() - 0.0001308).abs() < 1e-10);
}

#[test]
fn rejected_context_edit_keeps_the_task_and_latest_results() {
    let state = tempdir();
    let bad_edit = "with open(context_path, 'w') as f: f.write('[]')\nprint('kept')";
    let (addr, seen) = serve(vec![tool_use("first", bad_edit), final_reply()]);
    let out = agent(&state, &addr).arg("original task").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let req = seen.lock().unwrap();
    assert_eq!(req.len(), 2);
    let messages = &req[1].1["messages"];
    assert_eq!(messages[0]["content"][0]["text"], "original task");
    assert_eq!(messages[2]["content"][0]["content"], "kept\n");
    assert!(tool_result_text(&req[1].1).contains("context file rejected"));
    assert!(tool_result_text(&req[1].1).contains("[turn 1 |"));
    let saved: Value = serde_json::from_slice(&std::fs::read(format!("{state}/context.json")).unwrap()).unwrap();
    assert_eq!(saved[0], messages[0]);
    assert_eq!(saved[3]["role"], "assistant");
}

#[test]
fn sessions_resume_without_replaying_commands() {
    let state = tempdir();
    let (addr, seen) = serve(vec![tool_use("first", "print('earlier result')"), final_reply(), final_reply()]);
    let out = agent(&state, &addr).args(["--max-turns", "1", "original task"]).output().unwrap();
    assert_eq!(out.status.code(), Some(3));
    let saved: Value = serde_json::from_slice(&std::fs::read(format!("{state}/context.json")).unwrap()).unwrap();
    assert_eq!(saved[2]["content"][0]["content"], "earlier result\n");
    assert!(saved[2]["content"][1]["text"].as_str().unwrap().starts_with("[turn 1 |"));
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
    let all: Vec<Value> = String::from_utf8(out.stdout).unwrap().lines().map(|s| serde_json::from_str(s).unwrap()).collect();
    // After each reply the worker reports what the chat has used so far.
    let replies: Vec<&Value> = all.iter().filter(|v| v["method"] != "usage").collect();
    let used: Vec<&Value> = all.iter().filter(|v| v["method"] == "usage").collect();
    assert_eq!(used.len(), 2);
    assert!(used[1]["params"]["input_tokens"].as_u64() > used[0]["params"]["input_tokens"].as_u64());
    assert!(used[1]["params"]["context_tokens"].as_u64() > Some(0));
    assert_eq!(replies[0]["result"]["busy"], false);
    assert_eq!(replies[1]["id"], 3);
    assert_eq!(replies[2]["id"], 2);
    assert_eq!(replies[2]["result"]["final_message"], "OK");
    assert!(tool_result_text(&seen.lock().unwrap()[1].1).contains("new direction"));
}

#[test]
fn a_second_chat_in_a_folder_keeps_its_own_run_files() {
    use std::{path::Path, process::Stdio};
    let (addr, _) = serve(vec![final_reply(), final_reply()]);
    let state = tempdir();
    let prompt = json!({"jsonrpc":"2.0","id":1,"method":"prompt","params":{"text":"hello"}});
    let chat = || agent(&state, &addr).arg("--rpc").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    // The first chat has answered and stays open, so the folder is still its own.
    let mut first = chat();
    let mut open = first.stdin.take().unwrap();
    writeln!(open, "{prompt}").unwrap();
    // The usage report comes before the answer.
    let mut lines = BufReader::new(first.stdout.take().unwrap()).lines().map(Result::unwrap);
    let reply = lines.find(|line| !line.contains(r#""method":"usage""#)).unwrap();
    assert!(reply.contains(r#""final_message":"OK""#), "{reply}");
    let mut second = chat();
    writeln!(second.stdin.take().unwrap(), "{prompt}").unwrap();
    let out = second.wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains(r#""final_message":"OK""#));
    let folder = Path::new(&state);
    for summary in ["summary.json", "chat-2/summary.json"] {
        assert!(folder.join(summary).exists(), "{summary}");
    }
    assert!(!folder.join("chat-2/sessions").exists());
    assert_eq!(std::fs::read_dir(folder.join("sessions")).unwrap().count(), 2);
    // A script reads a one-shot run's files from the state directory, so that run waits its turn.
    let once = agent(&state, &addr).arg("hello").output().unwrap();
    assert_eq!(once.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&once.stderr).contains("Another Cody is running in this folder"));
    drop(open);
    first.wait().unwrap();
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
    let state = tempdir();
    let mut child = agent(&state, &addr).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    for prompt in ["remember this", "use it"] {
        writeln!(input, "{prompt}").unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        assert_eq!(line, "OK\n");
        if prompt == "remember this" {
            let path = format!("{state}/context.json");
            let mut history: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(history[3]["role"], "assistant");
            assert_eq!(history[3]["content"][0]["text"], "OK");
            history[0]["content"] = json!("edited while idle");
            std::fs::write(path, history.to_string()).unwrap();
        }
    }
    writeln!(input, "/exit").unwrap();
    assert!(child.wait().unwrap().success());
    let req = seen.lock().unwrap();
    assert_eq!(req.len(), 4);
    assert_eq!(req[2].1["messages"][0]["content"], "edited while idle");
    assert!(tool_result_text(&req[2].1).contains("[turn 2 |"));
    assert!(tool_result_text(&req[3].1).contains("42\\n"));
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
    let all: Vec<Value> = String::from_utf8(out.stdout).unwrap().lines().map(|s| serde_json::from_str(s).unwrap()).collect();
    // After each reply the worker reports what the chat has used so far.
    let replies: Vec<&Value> = all.iter().filter(|v| v["method"] != "usage").collect();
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
    // The usage report after each reply is not part of the approval exchange.
    let mut next = || loop {
        let v = serde_json::from_str::<Value>(&lines.next().unwrap().unwrap()).unwrap();
        if v["method"] != "usage" {
            break v;
        }
    };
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

#[test]
fn images_reach_each_api_in_its_own_format() {
    use std::process::Stdio;
    let png = format!("{}.png", tempdir());
    std::fs::write(&png, b"\x89PNG\r\n\x1a\npixels").unwrap();
    let url = "data:image/png;base64,iVBORw0KGgpwaXhlbHM=";
    let block = json!({"type":"image", "source":{"type":"base64", "media_type":"image/png", "data":&url[22..]}});

    let (addr, seen) = serve(vec![final_reply()]);
    let out = agent(&tempdir(), &addr).args(["--image", &png, "what is this"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let content = seen.lock().unwrap()[0].1["messages"][0]["content"].clone();
    assert_eq!(content, json!([{"type":"text", "text":"what is this"}, block]));

    let (addr, seen) = serve(vec![done()]);
    let out = cody(&tempdir())
        .env("OPENAI_API_KEY", "test")
        .env("OPENAI_BASE_URL", format!("{addr}/v1"))
        .args(["--model", "openai/test-model", "--image", &png, "what is this"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let content = seen.lock().unwrap()[0].1["messages"][1]["content"].clone();
    assert_eq!(content, json!([{"type":"text", "text":"what is this"}, {"type":"image_url", "image_url":{"url":url}}]));

    // RPC clients send base64. Anything that is not an image is refused before the model sees it.
    let (addr, seen) = serve(vec![final_reply()]);
    let mut child = agent(&tempdir(), &addr).arg("--rpc").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    for images in [json!(["PHN2Zz4="]), json!([&url[22..]])] {
        writeln!(input, "{}", json!({"jsonrpc":"2.0","id":1,"method":"prompt","params":{"text":"look","images":images}})).unwrap();
    }
    drop(input);
    let out = child.wait_with_output().unwrap();
    let all: Vec<Value> = String::from_utf8(out.stdout).unwrap().lines().map(|s| serde_json::from_str(s).unwrap()).collect();
    // After each reply the worker reports what the chat has used so far.
    let replies: Vec<&Value> = all.iter().filter(|v| v["method"] != "usage").collect();
    assert_eq!(replies[0]["error"]["code"], -32602);
    assert_eq!(replies[1]["result"]["exit_reason"], "done");
    assert_eq!(seen.lock().unwrap()[0].1["messages"][0]["content"], json!([{"type":"text", "text":"look"}, block]));

    let out = cody(&tempdir()).args(["--image", "Cargo.toml", "x"]).output().unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("expected a PNG"));
    let out = cody(&tempdir()).args(["--subscription", "claude", "--image", &png, "x"]).output().unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("images require an API provider"));
}

#[test]
fn model_listing_uses_the_selected_provider_and_key() {
    let listing = json!({"data":[{"id":"chat-old","created":1}, {"id":"tts-new","created":3}, {"id":"chat-new","created":2}]});
    let (addr, seen) = serve(vec![listing]);
    let out = cody(&tempdir())
        .args(["--models-json", "--provider", "xai"])
        .env("XAI_BASE_URL", format!("{addr}/v1"))
        .env("XAI_API_KEY", "secret")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let models: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(models, json!([{"id":"chat-new","created":2}, {"id":"chat-old","created":1}]));
    let seen = seen.lock().unwrap();
    assert!(seen[0].0.starts_with("get /v1/models ") && seen[0].0.contains("authorization: bearer secret"));
    // An account asks its client, never the API. Copilot's does not say.
    let out = cody(&tempdir()).args(["--models-json", "--provider", "copilot"]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "[]");
    let out = cody(&tempdir()).args(["--models-json", "--provider", "claude"]).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).starts_with(r#"[{"id":"fable","created":null}"#));
    assert_eq!(seen.len(), 1);
}

#[test]
fn full_screen_mode_leaves_pipes_and_rpc_alone() {
    let state = tempdir();
    let out = cody(&state).arg("--tui").output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("requires an interactive terminal"));
    for mode in ["--interactive", "--rpc"] {
        let out = cody(&state).args(["--tui", mode]).output().unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("choose one"));
    }
    let out = cody(&state).output().unwrap();
    assert!(out.status.success());
    assert!(!out.stdout.contains(&0x1b));
}

/// A release host: the latest-release redirect, checksums listing `listed` and the `served` executable.
fn releases(tag: &str, served: &'static [u8], listed: &[u8]) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    let digest = ring::digest::digest(&ring::digest::SHA256, listed);
    let digest: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    let sums: String = ["macos-arm64", "macos-x86_64", "linux-arm64", "linux-x86_64", "windows-x86_64.exe"]
        .iter()
        .map(|name| format!("{digest}  cody-{name}\n"))
        .collect();
    let latest = format!("{addr}/download/{tag}/SHA256SUMS");
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 2 {
                line.clear();
            }
            let path = request.split(' ').nth(1).unwrap_or_default();
            let (status, extra, body) = match path {
                "/latest/download/SHA256SUMS" => ("302 Found", format!("Location: {latest}\r\n"), &b""[..]),
                p if p.ends_with("/SHA256SUMS") => ("200 OK", String::new(), sums.as_bytes()),
                _ => ("200 OK", String::new(), served),
            };
            write!(stream, "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
            stream.write_all(body).unwrap();
        }
    });
    addr
}

#[test]
fn update_installs_only_a_newer_release_that_matches_its_checksum() {
    let dir = tempdir();
    std::fs::create_dir_all(&dir).unwrap();
    let exe = std::path::Path::new(&dir).join(format!("cody{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(env!("CARGO_BIN_EXE_cody"), &exe).unwrap();
    let original = std::fs::read(&exe).unwrap();
    let update = |addr: String| Command::new(&exe).env_clear().env("CODY_UPDATE_URL", addr).arg("--update").output().unwrap();

    let out = update(releases(concat!("v", env!("CARGO_PKG_VERSION")), b"new", b"new"));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("is the latest version"));
    assert!(std::fs::read(&exe).unwrap() == original);

    let out = update(releases("v99.0.0", b"tampered", b"new"));
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("does not match the checksum"));
    assert!(std::fs::read(&exe).unwrap() == original);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);

    let out = update(releases("v99.0.0", b"new", b"new"));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("to 99.0.0"));
    assert_eq!(std::fs::read(&exe).unwrap(), b"new");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&exe).unwrap().permissions().mode() & 0o777, 0o755);
    }
}

#[test]
fn subscriptions_are_explicit_and_never_accept_endpoints_or_flags_as_models() {
    for extra in [
        vec!["--base-url", "https://example.invalid"],
        vec!["--provider", "openai"],
        vec!["--model", "--other-flag"],
        vec!["--model", "test&exit"],
    ] {
        let out = cody(&tempdir()).args(["--subscription", "chatgpt"]).args(extra).arg("test").output().unwrap();
        assert!(!out.status.success());
    }
    let out = cody(&tempdir()).env("OPENAI_API_KEY", "secret").arg("--providers-json").output().unwrap();
    let list = serde_json::from_slice::<Value>(&out.stdout).unwrap();
    let accounts: Vec<_> = list.as_array().unwrap().iter().filter(|p| p["login"].is_string()).collect();
    assert_eq!(accounts.len(), 4);
    assert!(accounts.iter().all(|p| p["optional"] == true && p["key"] == ""));
    assert!(!list.to_string().contains("secret"));
}

#[cfg(unix)]
#[test]
fn account_clients_keep_login_private_and_run_only_the_code_tool() {
    use std::{fs, os::unix::fs::PermissionsExt, path::Path};
    let root = tempdir();
    let bin = Path::new(&root);
    fs::create_dir_all(bin.join(".gemini")).unwrap();
    let path = format!("{root}:{}", std::env::var("PATH").unwrap());
    for (name, command) in [("chatgpt","codex"), ("gemini","gemini"), ("claude","claude"), ("copilot","copilot")] {
        let file = bin.join(command);
        fs::write(&file, r#"#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
assert not any(k in os.environ for k in ['OPENAI_API_KEY','ANTHROPIC_AUTH_TOKEN','GEMINI_API_KEY','GH_TOKEN','COPILOT_PROVIDER_API_KEY'])
a = sys.argv[1:]
name = Path(sys.argv[0]).name
home = Path.home()
if a in (['login'],['auth','login','--claudeai'],[]):
    (home/(name+'.login')).touch()
    if name=='gemini':
        (home/'.gemini/settings.json').write_text('{"security":{"auth":{"selectedType":"oauth-personal"}}}')
    sys.exit(0)
assert (home/(name+'.login')).exists()
if a[:2]==['debug','models']:
    print(json.dumps({'models':[{'slug':'internal','visibility':'hide'},{'slug':'plan-model','visibility':'list'}]}))
    sys.exit(0)
if a==['login','status']:
    print('Logged in using ChatGPT',file=sys.stderr)
    sys.exit(0)
if a==['auth','status','--json']:
    print('{"loggedIn":true,"authMethod":"claude.ai"}')
    sys.exit(0)
assert name!='codex' or ('--ignore-user-config' in a and 'shell_tool' in a and 'read-only' in a)
assert name!='gemini' or 'decision = "deny"' in Path('deny.toml').read_text()
assert name!='claude' or a[a.index('--tools')+1]==''
assert name!='copilot' or a[a.index('--deny-tool')+1]=='*'
assert a[a.index('--model')+1]=='example'
request=json.load(sys.stdin)
assert request['tool']['name']=='code' and 'set variable' in str(request)
data=json.dumps({'answer':'account done'} if 'tool_result' in str(request['messages']) else {'code':'print(41+1)'})
if name=='codex': Path('reply.txt').write_text(data)
elif name=='gemini': print(json.dumps({'response':data}))
elif name=='claude': print(json.dumps({'result':data,'is_error':False}))
else: print(data)
"#).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        let run = |args: &[&str]| Command::new(env!("CARGO_BIN_EXE_cody")).env_clear().env("PATH",&path)
            .env("HOME",&root).env("OPENAI_API_KEY","secret").env("GH_TOKEN","secret")
            .env("GEMINI_API_KEY","secret").env("ANTHROPIC_AUTH_TOKEN","secret").env("COPILOT_PROVIDER_API_KEY","secret")
            .current_dir(bin).args(args).output().unwrap();
        if name != "copilot" {
            let out = run(&["--subscription",name,"test"]);
            assert!(!out.status.success());
            assert!(String::from_utf8_lossy(&out.stderr).contains("--login"));
        }
        // Only Copilot counts as ready before sign-in: it keeps its sign-in to itself.
        let account = json!(if name == "gemini" { "gemini-cli" } else { name });
        let ready = || serde_json::from_slice::<Value>(&run(&["--accounts-json"]).stdout).unwrap().as_array().unwrap().contains(&account);
        assert_eq!(ready(), name == "copilot");
        let login = run(&["--login", name]);
        assert!(login.status.success(), "{name} {}", String::from_utf8_lossy(&login.stderr));
        assert!(ready());
        // Codex names the models of the plan. The picker offers no others.
        if name == "codex" {
            let listed = run(&["--models-json", "--provider", "chatgpt"]);
            assert_eq!(String::from_utf8_lossy(&listed.stdout).trim(), json!([{"id":"plan-model", "created":null}]).to_string());
        }
        let out = run(&["--subscription",name,"--model","example","--max-turns","3","set variable"]);
        assert!(out.status.success(), "{name} {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(),"account done");
        let trace = fs::read_to_string(bin.join(".cody/trajectory.jsonl")).unwrap();
        assert!(trace.contains("42") && !trace.contains("secret"));
    }
}

#[test]
fn output_between_calls_never_replaces_a_result() {
    // The thread prints all along, so some of it lands while no call is running.
    let noise = r#"
import os, threading, time
def chatter():
    for _ in range(3000):
        try:
            print("background")
            os.write(1, b"raw\n")
        except OSError:
            pass  # macOS closes a descriptor for a moment while dup2 replaces it.
        time.sleep(0.001)
threading.Thread(target=chatter, daemon=True).start()
print("result-1")
"#;
    let call = |n: usize| tool_use(&format!("t{n}"), &format!("time.sleep(0.05)\nprint('result-{n}')"));
    let (addr, seen) = serve(vec![tool_use("t1", noise), call(2), call(3), call(4), final_reply()]);
    let out = agent(&tempdir(), &addr).arg("task").output().unwrap();
    assert!(out.status.success());
    let requests = seen.lock().unwrap();
    for n in 1..5 {
        let result = tool_result_text(&requests[n].1);
        assert!(result.contains(&format!("result-{n}")), "call {n}: {result}");
    }
}

#[cfg(unix)]
#[test]
fn a_fork_that_exits_does_not_answer_for_the_worker() {
    let fork = "import os, sys\nif os.fork() == 0:\n    sys.exit()\nos.wait()\nprint('parent')";
    let (addr, seen) = serve(vec![tool_use("t1", fork), tool_use("t2", "print('second')"), final_reply()]);
    assert!(agent(&tempdir(), &addr).arg("task").output().unwrap().status.success());
    let requests = seen.lock().unwrap();
    assert!(tool_result_text(&requests[1].1).contains("parent"));
    assert!(tool_result_text(&requests[2].1).contains("second"));
}

#[cfg(unix)]
#[test]
fn running_code_stops_when_cody_is_killed() {
    use std::{process::Stdio, thread::sleep, time::Duration};
    for signal in ["-TERM", "-KILL"] {
        // Python and a subprocess of its own, both still busy when Cody goes.
        let code = "import os, subprocess\np = subprocess.Popen(['sleep', '60'])\nopen('tmp', 'w').write(f'{os.getpid()} {p.pid}')\nos.rename('tmp', 'pids')\nwhile True: pass";
        let (addr, _) = serve(vec![tool_use("t1", code)]);
        let dir = tempdir();
        std::fs::create_dir_all(&dir).unwrap();
        let mut child =
            agent(".cody", &addr).current_dir(&dir).arg("task").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let wait = |done: &dyn Fn() -> bool| (0..200).any(|_| done() || { sleep(Duration::from_millis(50)); false });
        let file = format!("{dir}/pids");
        assert!(wait(&|| std::path::Path::new(&file).exists()), "the call never started");
        assert!(Command::new("kill").args([signal, &child.id().to_string()]).status().unwrap().success());
        assert!(!child.wait().unwrap().success());
        let pids = std::fs::read_to_string(&file).unwrap();
        let kill = |signal: &str, pid: &str| Command::new("kill").args([signal, pid]).stderr(Stdio::null()).status().unwrap().success();
        let stopped = wait(&|| pids.split(' ').all(|pid| !kill("-0", pid)));
        if !stopped {
            pids.split(' ').for_each(|pid| _ = kill("-KILL", pid));
        }
        assert!(stopped, "Python or its subprocess outlived Cody after {signal}");
    }
}

#[test]
fn compaction_keeps_the_current_request_whole() {
    use std::process::Stdio;
    let request = format!("second {} KEEP THE API {}", "a".repeat(600), "b".repeat(600));
    let big = |id: &str| tool_use(id, "print('x' * 10000)");
    let failed = json!({"mock_status":400,"error":{"message":"bad request"}});
    let (addr, seen) = serve(vec![final_reply(), big("a"), big("b"), big("c"), failed, big("d"), big("e"), final_reply()]);
    let state = tempdir();
    let run = |args: &[&str], input: &str| {
        let mut child =
            agent(&state, &addr).args(["--context-tokens", "2000"]).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        write!(child.stdin.take().unwrap(), "{input}").unwrap();
        child.wait().unwrap()
    };
    assert!(!run(&["--interactive"], &format!("first task\n{request}\n")).success());
    // The error left the request unanswered, so it is still current after a restart.
    assert!(run(&["--continue", "try again"], "").success());
    let requests = seen.lock().unwrap();
    assert_eq!(requests.len(), 8);
    for (i, (_, body)) in requests.iter().enumerate().skip(1) {
        let history = body["messages"].to_string();
        assert_eq!(history.matches(&request).count(), 1, "request {i}: {history}");
        assert_eq!(history.matches("first task").count(), 1, "request {i}");
        assert_eq!(history.matches("try again").count(), usize::from(i > 4), "request {i}");
    }
    assert!(requests[7].1["messages"].to_string().contains("Earlier work (excerpts)"));
}
