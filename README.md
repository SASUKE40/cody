# Cody

A minimal coding-agent harness in Rust. One loop, one tool.

- **Loop:** send the conversation to the model, run the tools it calls, append the results and a status line, repeat. A reply with no tool call ends the task; its text is printed to stdout.
- **Tool `code`:** runs Python in one persistent interpreter (state carries over between calls). Stdout and stderr are captured, including output from subprocesses. Each call has a timeout; on timeout the process group is killed and the interpreter restarts.
- **Compaction is the model's job:** before running a call, the harness writes the history before the current turn to `context.json` (its path is in the Python variable `context_path`). If the model overwrites that file, the harness validates it and uses it from the next turn on. Requests send `prefix_mismatch_behavior: "drop_block"`, so thinking blocks invalidated by an edit are dropped rather than rejected.
- **Status line** after each turn: turn number, context size, tokens so far, cost and elapsed time.

## Usage

```sh
cargo build --release
export ANTHROPIC_API_KEY=...
./target/release/cody "fix the failing test in ./repo"
./target/release/cody --task-file task.md --state-dir /logs/agent
```

Options: `--model` (default `claude-opus-5-5`), `--effort` (default `high`), `--max-tokens`, `--max-turns`, `--code-timeout`, `--state-dir`, `--python`, `--no-fallbacks`. Run `cody --help` for details.

The state directory holds `context.json`, `trajectory.jsonl` (every API response and tool result), `summary.json` (tokens, cost, turns, exit reason) and any clipped long outputs.

## Tests

`cargo test` runs the loop end to end against a scripted fake API: tool calls, persistent state, subprocess capture, model-driven compaction, timeouts and restarts.
