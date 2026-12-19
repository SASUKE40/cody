# Cody for Rust

Run Cody in a Rust app. The app decides which Python calls to run. Cody uses one Python 3 interpreter for the duration of a task.

## Install

Use Rust 1.89 or later and Python 3. Add the library without the terminal interface.

```sh
cargo add cody-agent --git https://github.com/SASUKE40/cody --no-default-features
```

## Run a task

Set `GEMINI_API_KEY` or choose another [provider](https://github.com/SASUKE40/cody/blob/main/docs/reference.md#providers-and-keys). This example asks before each Python call.

```rust,no_run
use cody_agent::Agent;

fn main() -> Result<(), cody_agent::Error> {
    let agent = Agent::new().provider("gemini").max_turns(12);
    let result = agent.run("Run the tests and explain any failures", |code| {
        eprintln!("{}\nRun this Python code? [y/N]", code.escape_debug());
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer).is_ok() && answer.trim() == "y"
    })?;
    println!("{}", result.final_message);
    Ok(())
}
```

Approved code runs with the app’s permissions. A working directory does not isolate code. On Linux with Bubblewrap, use `.execution_mode(cody_agent::ExecutionMode::ReadOnly)` for a read-only project with no network access from Python.

## Integration

- `run` blocks the calling thread. In an async app, run it on a blocking worker.
- Use `.provider("gemini").api_key(key)` to set a key for one agent. For a compatible endpoint, use `.base_url(url).model(id)`.
- Set `.token_budget(50_000)` for any model or `.budget_usd(1.0)` for priced models. Cody checks usage after each response, so the last response can exceed the limit.
- Read `turns`, token counts, and `cost_usd` from the returned summary. Cost is `None` for models without known prices.
- Cody writes conversation history and tool output to `.cody` under the project. Choose a private `.state_dir(path)` per concurrent run.
- Use `agent.resume(result.session_id)` to continue the conversation with a fresh Python interpreter.
- Match `Error::Stopped(summary)` to inspect usage and the reason the run ended early.
