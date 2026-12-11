# Cody

Cody is a small coding agent in Rust. It has one loop and one tool.

## How it works

- Cody sends the conversation to the model. Then it runs the tool calls and adds the results.
- The tool is `code`. It runs Python in one interpreter. The interpreter keeps its state between calls.
- After each turn, Cody adds a status line: turn, context size, tokens, cost and time.
- A reply without a tool call stops the task.
- The model controls its context. To make the history shorter, the model changes `context.json`.

## Quick start

Use a Unix environment with Rust (2024 edition), a C compiler and Python 3. Install from this checkout or build with `cargo build --release --locked` and use `./target/release/cody`.

```sh
cargo install --path . --locked
cody --providers
```

Set one of the listed API keys in your environment, then give Cody a task. For example, with `GEMINI_API_KEY` set, run

```sh
cody "find and fix the failing test"
```

Cody runs model-generated Python and shell commands with your permissions. Use an isolated workspace and a provider you trust. The Python worker omits known provider keys from its environment, but it can still access your files.

## Choose a model

| Goal | Example |
| --- | --- |
| Use a provider's default model | `cody --provider mistral "review this change"` |
| Choose a model | `cody --model gemini/gemini-flash-latest "run the tests"` |
| Use a model ID containing slashes | `cody --provider openrouter --model deepseek/deepseek-v4-flash "explain this repo"` |
| Run locally with Ollama | `cody --model ollama/qwen3 "check the build"` |
| Use a gateway | `cody --base-url http://localhost:4000/v1 --model my-alias "review this change"` |

To reuse a choice, set `CODY_MODEL=provider/model` or set `CODY_PROVIDER` and optionally `CODY_MODEL` separately. With a provider or base URL selected, the entire model ID is passed through, including slashes. A command-line `--provider` or `--base-url` starts a fresh selection. Without a selection, Cody uses Anthropic if its key or auth token is set, then checks for a single other hosted provider key. If several match, choose one with `--provider`.

Run `cody --providers` for all presets and `cody --help` for options. Choose a model that supports function calls.

- **Anthropic** uses the Messages API. Existing `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN` and `ANTHROPIC_BASE_URL` settings still work. Only this API uses `--effort` and server-side fallbacks.
- **Other providers** use OpenAI-compatible Chat Completions. Override a preset with its own base variable, such as `OPENAI_BASE_URL`. The selected provider's key goes to that endpoint. Use HTTPS for remote services.
- **Local servers** need a running Ollama or LM Studio instance with the requested model available. The default ports are 11434 and 1234 respectively. Keys are optional.
- **Other protocols** can connect through a gateway such as LiteLLM. Set `CODY_BASE_URL` to its API base (including any version path), `CODY_MODEL` to the gateway's model ID, and optionally `CODY_API_KEY` for bearer auth. Cody appends `/chat/completions`. Configure upstream credentials at the gateway.

Cody reports token counts when supplied by the provider. For models without built-in pricing, the cost is unknown (`null` in the summary).

## Run files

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

# With GEMINI_API_KEY configured
MODEL=gemini/gemini-flash-latest eval/run.sh
```

- The script sends all its arguments to `harbor run`.
- Use `MODEL=provider/model`. Bare model IDs still select Anthropic. Endpoints must be reachable from the task container.
- If your host reserves provider variable names, the adapter accepts prefixed overrides such as `CODY_ANTHROPIC_API_KEY`.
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

The tests run Cody against local mock Messages and Chat Completions servers. No API keys are needed.

## Formal model

`spec/` holds a TLA+ model of Cody's loop, API retries, persistent Python worker, context compaction and ATIF trajectory.

```sh
TLA2TOOLS_JAR=/path/to/tla2tools.jar spec/check.sh
```

See `spec/README.md` for the checked invariants and liveness properties.
