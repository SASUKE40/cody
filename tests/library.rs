//! Exercise Cody as an ordinary dependency, including without the CLI feature.
mod common;
use cody_agent::{Agent, Error};
use common::{final_reply, serve, tempdir, tool_result_text, tool_use};
use serde_json::{Value, json};
use std::{fs, path::PathBuf};

fn project() -> PathBuf {
    let dir = PathBuf::from(tempdir());
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn client(dir: &std::path::Path, url: &str) -> Agent {
    Agent::new()
        .working_dir(dir)
        .state_dir("state")
        .provider("anthropic")
        .api_key("mock-credential")
        .base_url(url)
        .model("claude-opus-5-5")
        .max_turns(5)
}

#[test]
fn persistent_python_and_per_call_approval_in_the_selected_project() {
    let dir = project();
    let cwd = std::env::current_dir().unwrap();
    fs::write(dir.join("AGENTS.md"), "Use the fixture project.").unwrap();
    let setup = "from pathlib import Path\ndef answer(): return '42'";
    let denied = "Path('forbidden').touch()";
    let allowed = "Path('answer').write_text(answer())\nprint(answer())";
    let (url, seen) = serve(vec![
        tool_use("first", setup),
        tool_use("second", denied),
        tool_use("third", allowed),
        final_reply(),
        final_reply(),
    ]);
    let agent = client(&dir, &url);
    let mut proposed = Vec::new();
    let result = agent
        .run("Compute the answer", |code| {
            assert_eq!(std::env::current_dir().unwrap(), cwd);
            proposed.push(code.to_owned());
            code == setup || code == allowed
        })
        .unwrap();

    assert_eq!(proposed, [setup, denied, allowed]);
    assert_eq!(result.final_message, "OK");
    assert_eq!(result.turns, 4);
    assert_eq!(result.input_tokens, 320);
    assert_eq!(result.output_tokens, 154);
    assert!(result.cost_usd.unwrap() > 0.0);
    assert_eq!(fs::read_to_string(dir.join("answer")).unwrap(), "42");
    assert!(!dir.join("forbidden").exists());
    let summary = fs::read_to_string(dir.join("state/summary.json")).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&summary).unwrap()["session_id"], result.session_id);
    assert!(!summary.contains("mock-credential"));
    let next = agent.resume(&result.session_id).run("Continue", |_| false).unwrap();
    assert_eq!(next.session_id, result.session_id);
    assert_eq!(std::env::current_dir().unwrap(), cwd);

    let requests = seen.lock().unwrap();
    assert!(requests[0].0.to_ascii_lowercase().contains("x-api-key: mock-credential"));
    assert!(requests[0].1["system"].to_string().contains("Use the fixture project."));
    assert_eq!(requests[0].1["tools"].as_array().unwrap().len(), 1);
    assert_eq!(requests[0].1["tools"][0]["name"], "code");
    assert!(tool_result_text(&requests[2].1).contains("Permission denied"));
    assert!(tool_result_text(&requests[3].1).contains("42"));
    assert!(requests[4].1["messages"].to_string().contains("Compute the answer"));
    assert!(requests[4].1["messages"].to_string().contains("Continue"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn limits_stop_before_execution_and_preserve_usage() {
    let dir = project();
    let (url, _) = serve(vec![tool_use("first", "raise AssertionError")]);
    let err = client(&dir, &url).token_budget(1).run("Test limits", |_| panic!("over budget")).unwrap_err();
    let Error::Stopped(summary) = err else { panic!("{err}") };
    assert_eq!(summary.exit_reason, "budget_exhausted");
    assert_eq!(summary.turns, 1);
    assert_eq!(summary.input_tokens, 100);
    let (url, _) = serve(vec![tool_use("second", "raise AssertionError")]);
    let err = client(&dir, &url).budget_usd(0.0001).run("Test cost", |_| panic!("over budget")).unwrap_err();
    let Error::Stopped(summary) = err else { panic!("{err}") };
    assert_eq!(summary.exit_reason, "budget_exhausted");
    assert!(summary.cost_usd.unwrap() >= 0.0001);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn provider_and_configuration_errors_return_to_the_caller() {
    let dir = project();
    let (url, _) = serve(vec![json!({"mock_status":400,"error":{"message":"bad model"}})]);
    let agent = client(&dir, &url);
    assert!(matches!(agent.run(" ", |_| false), Err(Error::Setup(_))));
    assert!(matches!(agent.clone().effort("unknown").run("task", |_| false), Err(Error::Setup(_))));
    assert!(matches!(agent.clone().code_timeout_secs(0).run("task", |_| false), Err(Error::Setup(_))));
    assert!(matches!(agent.clone().budget_usd(f64::NAN).run("task", |_| false), Err(Error::Setup(_))));
    assert!(!dir.join("state").exists());
    let err = agent.run("task", |_| false).unwrap_err();
    assert!(err.to_string().contains("bad model"));
    let Error::Stopped(summary) = err else { panic!("{err}") };
    assert_eq!(summary.exit_reason, "api_error");
    fs::remove_dir_all(dir).unwrap();
}
