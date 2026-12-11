# Cody

Cody is a small coding agent in Rust. It has one loop and one tool.

## How it works

- Cody sends the conversation to the model. Then it runs the tool calls and adds the results.
- The tool is `code`. It runs Python in one interpreter. The interpreter keeps its state between calls.
- After each turn, Cody adds a status line: turn, context size, tokens, cost and time.
- A reply without a tool call stops the task.
- The model controls its context. To make the history shorter, the model changes `context.json`.

## Build

```sh
cargo build --release
```

## Run

```sh
export ANTHROPIC_API_KEY=...
./target/release/cody "fix the failing test in ./repo"
```

To see all options, run `cody --help`.

Cody writes these files to the state directory (default `.cody`):

| File | Contents |
| --- | --- |
| `trajectory.json` | The run in [ATIF](https://docs.harborframework.com/agents/atif) format, for Harbor |
| `trajectory.jsonl` | All API responses and tool results |
| `summary.json` | Tokens, cost, turns and stop reason |
| `context.json` | The history that the model can change |

## Evaluate

Cody runs Terminal-Bench 2.1 tasks with Harbor. The script `eval/run.sh` builds Cody and runs the `fix-git` task 5 times.

```sh
export ANTHROPIC_API_KEY=...
eval/run.sh
ATTEMPTS=10 eval/run.sh --ak effort=xhigh
```

- The script sends all its arguments to `harbor run`.
- If your host reserves the `ANTHROPIC_*` names, set `CODY_ANTHROPIC_API_KEY`.
- To use [Runta](https://runta.com/docs/integrations/harbor), install `harbor[runta]` and set `RUNTA_TOKEN`. Then add `-e runta --override-storage-mb 32768`.

## Compare

The job `eval/compare/fix-git-opus-5-5.yaml` runs 8 agents on `fix-git`: Cody, claude-code, pi, opencode-v2, openhands-sdk, grok-build, codex and DeepSeek Harness. All agents use Claude Opus 5.5.

```sh
export RUNTA_TOKEN=... ANTHROPIC_API_KEY=...
eval/compare/run.sh
```

The job `eval/compare/shadow-relay-opus-5-5.yaml` runs the same 8 agents on `shadow-relay` from Terminal-Bench 4.1 (`terminal-bench/terminal-bench@4.1.0`).

```sh
eval/compare/run.sh eval/compare/shadow-relay-opus-5-5.yaml
```

- Use openhands-sdk. The openhands agent sends `temperature`, and Opus 5.5 rejects it.
- codex uses only the OpenAI Responses API. `eval/compare/codex_claude.py` starts a LiteLLM proxy in the task container. The proxy sends the requests to Claude.
- `eval/compare/dsh_harbor.py` runs DeepSeek Harness. It uses Claude through the pi-ai plugin of the harness.

## Test

```sh
cargo test
```

The tests run Cody against a fake API.

## Formal model

`spec/` holds a TLA+ model of Cody's loop, API retries, persistent Python worker, context compaction and ATIF trajectory.

```sh
TLA2TOOLS_JAR=/path/to/tla2tools.jar spec/check.sh
```

See `spec/README.md` for the checked invariants and liveness properties.
