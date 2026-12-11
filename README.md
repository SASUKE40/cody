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

The state directory holds `context.json`, `trajectory.json` (the run in [ATIF](https://docs.harborframework.com/agents/atif), Harbor's trajectory format), `trajectory.jsonl` (every raw API response and tool result), `summary.json` (tokens, cost, turns, exit reason) and any clipped long outputs.

`trajectory.json` is ATIF-v1.8 and is rewritten after every step, so a run that is killed still leaves a valid trajectory. It starts with the system prompt and the task, then has one agent step per API call: the reply text, thinking (when the API returns it), the `code` calls, their results plus the status line as the observation, and per-call tokens and cost. `final_metrics` holds the running totals.

## Evaluating with Harbor

`eval/cody_harbor.py` is a Harbor agent: it uploads a static Linux build of Cody into the task container, installs `python3` if missing, and runs Cody with the task instruction. Cody's state directory is Harbor's agent log directory, so each trial keeps its trajectory. The adapter declares ATIF support, so Harbor and the hub read `agent/trajectory.json`, and Harbor takes tokens and cost from its `final_metrics`.

```sh
export ANTHROPIC_API_KEY=...
eval/run.sh                                  # fix-git from Terminal-Bench 2.1, 5 attempts
ATTEMPTS=10 eval/run.sh --ak effort=xhigh    # extra args go to `harbor run`
```

`eval/run.sh` builds the binary for `x86_64-unknown-linux-musl` (on Linux with `gcc`, elsewhere with `cargo zigbuild`) and runs `harbor run -d terminal-bench/terminal-bench-2-1 -i fix-git --agent-import-path cody_harbor:Cody`. Agent options (`--ak key=value`): `effort`, `max_tokens`, `max_turns`, `code_timeout`. Set `CODY_BINARY` to use a binary built elsewhere. Where the host reserves `ANTHROPIC_*` names (as Claude Code cloud environments do), set `CODY_ANTHROPIC_API_KEY` instead; the adapter passes it to Cody as `ANTHROPIC_API_KEY`. `CODY_ANTHROPIC_AUTH_TOKEN` and `CODY_ANTHROPIC_BASE_URL` work the same way.

To run on [Runta](https://runta.com/docs/integrations/harbor) instead of local Docker: `uv tool install "harbor[runta]"`, set `RUNTA_TOKEN`, and pass `-e runta --override-storage-mb 32768` (Runta needs at least 32 GiB of disk).

## Comparing with other agents

`eval/compare/fix-git-opus-5-5.yaml` is one Harbor job. It runs Cody, claude-code, pi, opencode-v2, openhands-sdk and grok-build on fix-git. All agents use Claude Opus 5.5.

```sh
export RUNTA_TOKEN=... ANTHROPIC_API_KEY=...
eval/compare/run.sh
```

Notes:

- grok-build needs the `anthropic-version` header for the Anthropic API. The config adds it.
- Use openhands-sdk, not openhands. The openhands agent sends `temperature`, and Opus 5.5 rejects it.
- codex cannot use Claude. It needs `OPENAI_API_KEY`.
- `eval/compare/dsh_harbor.py` runs DeepSeek Harness. It cannot use Claude. It needs `DEEPSEEK_API_KEY`. Use `--agent-import-path dsh_harbor:DeepSeekHarnessAgent -m deepseek/deepseek-v4-pro`. The adapter stops the upload of session logs to DeepSeek.

## Tests

`cargo test` runs the loop end to end against a scripted fake API: tool calls, persistent state, subprocess capture, model-driven compaction, timeouts and restarts.
