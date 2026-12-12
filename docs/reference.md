# Cody reference

[Quick start](../README.md#quick-start)

## Build from source

On Linux or macOS, install Rust 1.89 or newer, a C compiler and Python 3. From the repository root, run `cargo install --path . --locked`.

The [binary installer](../scripts/install.sh) checks the SHA-256 digest before installing. Set `CODY_INSTALL_DIR` to change the default directory, `~/.local/bin`.

## How it works

- Cody sends the conversation to the model. Then it runs the tool calls and adds the results.
- The tool is `code`. It runs Python in one interpreter. The interpreter keeps its state between calls.
- Cody keeps token counts, cost and timing in the run logs. The model sees results and actionable feedback.
- A reply without a tool call proposes a final answer. Optional verification runs before Cody accepts it.
- The model can edit `context.json`. Cody also compacts long conversations automatically.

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

- **Anthropic** uses the Messages API and supports server-side fallbacks. Existing `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN` and `ANTHROPIC_BASE_URL` settings still work.
- **Other providers** use OpenAI-compatible Chat Completions. Override a preset with its own base variable, such as `OPENAI_BASE_URL`. The selected provider's key goes to that endpoint. Use HTTPS for remote services.
- **Local servers** need a running Ollama or LM Studio instance with the requested model available. The default ports are 11434 and 1234 respectively. Keys are optional.
- **Other protocols** can connect through a gateway such as LiteLLM. Set `CODY_BASE_URL` to its API base (including any version path), `CODY_MODEL` to the gateway's model ID, and optionally `CODY_API_KEY` for bearer auth. Cody appends `/chat/completions`. Configure upstream credentials at the gateway.

Cody reports token counts when supplied by the provider. For models without built-in pricing, the cost is unknown (`null` in the summary).

### Reasoning effort

`--effort auto` starts low for short tasks. Longer prompts, more rounds and failed calls raise effort. A failed `--verify` check triggers high effort for the repair. Use `--effort low`, `medium` or `high` to pin a level. Some models also accept `xhigh` or `max`.

Cody sets effort for Anthropic and selected Gemini and OpenAI models, including Gemini 4 Neon through a custom gateway. Other models keep their provider defaults. If a Chat Completions endpoint rejects automatic effort, Cody retries without the field and omits it for the rest of the run.

## Sessions and steering

Run `cody` for an interactive prompt. Use `--interactive` with an initial task to stay in the session after the answer. Each follow-up shares the same Python interpreter.

```sh
cody --interactive "Find the failing test"
cody --continue "Fix it and run the suite"
cody --resume
cody --session 0a13 "Show the diff"
```

- During a run, type an instruction to steer the next action. Cody skips pending calls from the superseded reply. `/cancel` stops the run, and `/exit` closes the prompt. Input takes effect between actions. It cannot interrupt an HTTP request or a shell command in progress.
- Interactive terminals stream by default. For a single task, use `--stream` to see text on stderr while keeping the accepted answer on stdout. Streamed text is provisional until the run finishes. Tool arguments must arrive in full before execution.
- `--continue` loads the newest checkpoint, `--resume` opens a numbered list, and `--session` accepts an ID or unique prefix. The ID appears on stderr and in `summary.json`. Use the same working directory and state directory. Only one live run can use a state directory.
- Resuming restores messages and model selection. Python starts fresh. Cody never replays the saved commands. If a batch was interrupted, inspect the files for partial changes. Checkpoints do not snapshot or roll back files.
- Supply credentials and any custom endpoint again. Use the original permission and verification flags. Reapply skills, extensions and budget flags on each launch. A new process starts fresh usage counters.

## Permissions

By default, Python runs as your user. Use a disposable workspace. Only use trusted project instructions, extensions and model endpoints.

| Option | Behavior |
| --- | --- |
| `--ask` | Require `y` or `yes` for each model-generated Python call. Closing stdin denies the call. |
| `--sandbox` | Allow the worker to edit the current project, with a private temporary directory and no external network. |
| `--readonly` | Use the same sandbox with a read-only project mount. Cody still writes its own logs and checkpoints. |

Sandbox modes require Linux, Bubblewrap (`bwrap`), available user namespaces and system Python. They stop before model execution if isolation cannot start. The worker sees the project at `/work`, system binaries and libraries, and a writable context file. It cannot rely on your home directory or user-installed tools. The parent still contacts the model. Any files in the project, including secrets, may be read and sent to the provider. Keep secrets outside the project. To keep run files outside the project too, use `--state-dir` with a separate trusted directory.

## Checks and limits

### Staged computation

Inside `code`, use `stage` to generate a Python function from the values you know now. Call it later with the remaining data. The function compiles once and stays in the current Python interpreter.

```python
# The CSV header is known first.
header = ["id", "score"]
score = stage(quote("int(row[...])"), header.index("score"), inputs="row")
print(score.source)
# def generated(row):
#     return int(row[1])
```

```python
# Rows arrive in a later call.
score(["a", "41"])  # 41
score(["b", "42"])  # 42
```

`stage(template, *early, inputs=())` fills `...` using the same rules as `splice`. Pass one input name or a tuple of names. The body runs only when called and returns its last expression. Other names resolve in the live Python session. Use `print(score.source)` to review the generated code. A worker restart clears generated functions.

`stage` works by default on Python 3.9+. Use `--staged` or **Staged Python** in Desktop to encourage specialization and measure it. A simple task can still finish in one turn.

**Stage usage** shows Python generation and execution time. Tokens and estimated cost cover the whole model turn. A turn that does both gets one `mixed` record. Unrelated turns count only toward run totals. See `summary.json` under `computations` and Harbor under `final_metrics.extra.computations`.

### Quote and splice

Inside `code`, use `quote` to keep Python for later and `splice` to fill each `...` in order. Both return source without running it. They work with or without `--staged`.

```python
actual = quote("read('version.txt').strip()")
check = splice(quote("assert ... == ..."), actual, "1.0")
print(check)  # assert read('version.txt').strip() == '1.0'
exec(check)
```

Use `eval` for an expression. Only quote trusted code. Plain strings, bytes, integers, finite floats, booleans and `None` become literals. A standalone `...` can take a whole block of statements. Each splice fills only the original template, so an inserted quote can supply placeholders for the next splice.

`splice` uses Python 3.9+ syntax trees. It preserves expression grouping and can change formatting or drop comments. Quotes live in the current interpreter and share its permissions.

### Workflow phases

Use `--phased` or **Inspect, implement, verify** in Desktop for the three-phase agent workflow previously selected by `--staged`. These settings are independent.

```sh
cody --phased --verify "cargo test --locked" "Fix the parser"
```

Each phase shares the conversation, Python worker and limits. A reply without a tool call advances to the next phase. Only verification returns the final answer. A failed check allows one repair. Inspection relies on instructions. Use `--readonly` to enforce a read-only workspace and skip implementation.

**Phase usage** includes model calls, approvals and execution. Each phase appears in `summary.json` under `stages` and Harbor under `final_metrics.extra.stages`. Resuming restores the current phase with a fresh interpreter and counters. With either flag, `--verify` uses a fresh Python bytecode cache unless you set `PYTHONPYCACHEPREFIX`.

### Limits

```sh
cody --verify "cargo test --locked" --max-turns 12 "Fix the parser"
cody --model gemini --token-budget 50000 "Review the changes"
cody --provider anthropic --budget 2 "Explain the test failures"
```

- `--verify` runs your shell command in a fresh worker under the same isolation policy when the model proposes a final answer. A failure goes back to the model for one repair attempt. A second failure exits with code 4. Verification and trusted extension startup are user-configured and run without an approval prompt.
- `--budget` uses built-in prices for selected Anthropic models and `gemini-4-neon`. For Neon via Gemini or a custom gateway, Cody estimates [Google standard rates](https://ai.google.dev/gemini-api/docs/pricing#gemini-4-neon) of $3 per million input tokens, $0.15 per million cached tokens and $15 per million output tokens. Gateway charges may differ.
- `--token-budget` works across providers and counts input, output and cache tokens. Both budgets check reported usage after each reply, before executing more tools. The last request may exceed the threshold. Missing usage or a reached limit exits with code 3. Use `--max-tokens` to limit a single response.
- `--context-tokens` defaults to 64,000 estimated history tokens (three serialized bytes per token). Cody keeps the original task, recent call/result pairs, and excerpts of older work, errors and edits. The model can also shorten `context.json` itself. This heuristic excludes system instructions and cannot guarantee a fit for every model.
- For successful calls, Cody previews the start and end of outputs above 4,096 characters and folds repeated blocks of at least 512 bytes. The preview points to the original result in `context_path`. Errors bypass this filter. The existing 50,000-character log limit and automatic compaction still apply.
- On context overflow, Cody retries once if it can shorten the history. Malformed arguments and incomplete responses get one retry without executing partial calls. Usage limits disable retries of malformed replies with unknown charges. Three consecutive output truncations stop the run.

## Instructions and extensions

Cody reads `AGENTS.md` from the nearest Git root down to the working directory at startup. Outside a repository it checks the current directory. Use `--no-agents` to opt out.

- `--skill review` adds `.cody/skills/review/SKILL.md` or `.agents/skills/review/SKILL.md` to the instructions. You can also pass a file or a directory containing `SKILL.md`.
- `--extension helpers.py` loads trusted Python definitions into the worker before the first call and after a worker restart. Repeat either flag to load more files.

The model still has one tool. It can use these functions inside Python.

```python
read("src/main.rs", 1, 40)        # One-based line range, inclusive
search(r"fn main", "src")         # Regex, up to 10 matches by default
edit("config.txt", "old", "new")  # Requires exactly one match
shell("cargo test")               # Prints output and raises on failure
```

## JSON-RPC

Run `cody --rpc --stream` with provider settings in the environment. Send one JSON-RPC 2.0 request per line on stdin. Stdout contains JSON only. A prompt returns the run summary with the matching ID. Wait for the result before starting another prompt in the same conversation.

```json
{"jsonrpc":"2.0","id":1,"method":"prompt","params":{"text":"Run the tests"}}
```

While busy, use `steer` with `params.text` or `cancel` with no parameters. Use `status` for the busy flag. Requests are processed at action boundaries. Notifications include `delta` (streamed text), `tool` and `verify`. With `--staged`, a `computation` notification reports the turn, generated and executed counts, times, tokens and cost. With `--phased`, `stage` notifications carry `params.stage` and `params.turn`. Only the verification phase streams text in that workflow. Closing stdin ends the session after the active prompt. Use `--session` or `--continue` for saved state. The interactive session picker is terminal-only.

[Cody Desktop](../desktop/README.md) uses `--providers-json` for presets and credential availability, then `--rpc --stream --ask` for chat. With `--ask`, the engine sends an `approval` notification containing `params.code` and a unique `params.token`. Review the code and return that token with a boolean decision.

```json
{"jsonrpc":"2.0","method":"approve","params":{"token":"<token from approval>","allow":true}}
```

Set `allow` to `false` to deny one call. While waiting, `cancel` or EOF stops the run. A `tool_result` notification reports the call ID, output and error flag.

## Run files

Cody writes these files to the state directory (default `.cody`):

| File | Contents |
| --- | --- |
| `trajectory.json` | The run in [ATIF](https://docs.harborframework.com/agents/atif) format, for Harbor |
| `trajectory.jsonl` | All API responses and tool results |
| `summary.json` | Tokens, cost, turns and stop reason |
| `context.json` | The history that the model can change |
| `sessions/<id>.json` | Atomic conversation checkpoint, including task and pending action information |

## Evaluate

Cody runs Terminal-Bench 2.1 tasks with Harbor. The script `eval/run.sh` builds Cody and runs the `fix-git` task 5 times.

```sh
export ANTHROPIC_API_KEY=...
eval/run.sh
ATTEMPTS=10 eval/run.sh --ak effort=xhigh
ATTEMPTS=1 eval/run.sh --ak staged=true
ATTEMPTS=1 eval/run.sh --ak phased=true

# With GEMINI_API_KEY configured
MODEL=gemini/gemini-flash-latest eval/run.sh
```

- The script sends all its arguments to `harbor run`.
- Use `MODEL=provider/model`. Bare model IDs still select Anthropic. Endpoints must be reachable from the task container.
- If your host reserves provider variable names, the adapter accepts prefixed overrides such as `CODY_ANTHROPIC_API_KEY`.
- To use [Runta](https://runta.com/docs/integrations/harbor), install `harbor[runta]` and set `RUNTA_TOKEN`. Then add `-e runta --override-storage-mb 32768`.

## Compare Cody and Pi

[The paired Harbor job](../eval/compare/cody-pi.yaml) selects the first 30 Terminal-Bench 2.1 tasks and runs each three times per agent. Both agents use the same model, high effort, task time limits and Runta storage. Costs and tokens are measured outcomes. Keep the Harbor lockfile and agent versions with your results.

**This starts 180 paid trials.** Configure Harbor with Runta support, `RUNTA_TOKEN` and `ANTHROPIC_API_KEY` before running it.

```sh
eval/compare/run.sh eval/compare/cody-pi.yaml
python3 eval/compare/report.py jobs/cody-pi
```

The report requires matching task names, checksums and sample counts. It shows pass rate, agent execution time, tokens, total cost per success including failures, and the share of trials with recorded tool errors that eventually passed. It reports missing metric coverage separately. Run the synthetic report test offline with `python3 -m unittest discover eval/compare`.

## Other comparisons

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
