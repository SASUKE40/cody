# Cody reference

[Quick start](../README.md#quick-start)

## Build from source

On Linux or macOS, install Rust 1.89 or newer, a C compiler and Python 3. From the repository root, run `cargo install --path . --locked`.

The [binary installer](../scripts/install.sh) checks the SHA-256 digest before installing. Set `CODY_INSTALL_DIR` to change the default directory, `~/.local/bin`.

## Update

The terminal chat looks for a newer [release](https://github.com/SASUKE40/cody/releases/latest) while you work and installs it when you leave. `cody --update` installs the latest release at once. Cody Desktop downloads a newer release in the background, then installs it when you click **Restart to update** or quit. Every download must match the release’s `SHA256SUMS`. One-shot runs, `--rpc` and builds under a `target` directory never update on their own. Set `CODY_NO_UPDATE=1` to turn automatic updates off.

## How it works

- Cody sends the conversation to the model. Then it runs the tool calls and adds the results.
- The only tool is `code`. The model writes Python directly. Imports, variables and functions persist between calls.
- The next request includes one status line with the turn number, context size, cumulative tokens, estimated cost when available, and elapsed time. Context size uses the last model call’s input and output tokens, including cached tokens.
- A reply without a tool call finishes the task.
- Cody writes `context.json` after each turn. The model can edit it through `context_path` in Python. Cody checks the edits, appends the current calls and results, and uses the updated history on the next turn. Long conversations also compact automatically.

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
- **OpenAI** uses the Responses API for `openai/gpt-6.3-astra` so you can combine `--effort max` with the `code` tool. Use `--base-url` with the custom provider for a Chat Completions gateway.
- **Other models and providers** use OpenAI-compatible Chat Completions. Override a preset with its own base variable, such as `OPENAI_BASE_URL`. The selected provider's key goes to that endpoint. Use HTTPS for remote services.
- **Local servers** need a running Ollama or LM Studio instance with the requested model available. The default ports are 11434 and 1234 respectively. Keys are optional.
- **Other protocols** can connect through a gateway such as LiteLLM. Set `CODY_BASE_URL` to its API base (including any version path), `CODY_MODEL` to the gateway's model ID, and optionally `CODY_API_KEY` for bearer auth. Cody appends `/chat/completions`. Configure upstream credentials at the gateway.

Cody reports token counts when supplied by the provider. For models without built-in pricing, the cost is unknown (`null` in the summary).

### Providers and keys

| Provider | Key | Default model |
| --- | --- | --- |
| `anthropic` | `ANTHROPIC_API_KEY` | `claude-opus-5-5` |
| `openai` | `OPENAI_API_KEY` | `gpt-6.3-astra` |
| `gemini` | `GEMINI_API_KEY` | `gemini-flash-latest` |
| `deepseek` | `DEEPSEEK_API_KEY` | `deepseek-v4-flash` |
| `mistral` | `MISTRAL_API_KEY` | `mistral-small-latest` |
| `groq` | `GROQ_API_KEY` | `openai/gpt-oss-120b` |
| `xai` | `XAI_API_KEY` | `grok-4.7` |
| `openrouter` | `OPENROUTER_API_KEY` | `openrouter/auto` |
| `together` | `TOGETHER_API_KEY` | `meta-llama/Llama-3.3-70B-Instruct-Turbo` |
| `fireworks` | `FIREWORKS_API_KEY` | `accounts/fireworks/models/deepseek-v4-flash` |
| `cerebras` | `CEREBRAS_API_KEY` | `qwen-3-32b` |
| `moonshot` | `MOONSHOT_API_KEY` | `kimi-k2.5` |
| `zai` | `ZAI_API_KEY` | `glm-4.7` |
| `ollama` | `OLLAMA_API_KEY` (optional) | Set the model with `--model`. |
| `lmstudio` | `LMSTUDIO_API_KEY` (optional) | Set the model with `--model`. |
| `custom` | `CODY_API_KEY` (optional) | Set the model with `--model`. |

### Accounts

Install your provider’s official CLI on `PATH`. In the TUI, type `/login chatgpt` to sign in and select that account. In Desktop, choose an account in model settings and click **Sign in**. Closing the settings saves them. If already signed in, select the account directly.

| Account | Required client | Sign in from the shell | Select in Cody |
| --- | --- | --- | --- |
| ChatGPT | [Codex CLI](https://developers.openai.com/codex/cli/) | `cody --login chatgpt` | `/model chatgpt` |
| Claude | [Claude Code](https://code.claude.com/docs/en/quickstart) | `cody --login claude` | `/model claude` |
| Gemini | [Gemini CLI](https://geminicli.com/docs/get-started/) | `cody --login gemini` | `/model gemini-cli` |
| GitHub Copilot | [Copilot CLI](https://docs.github.com/en/copilot/how-tos/copilot-cli) | `cody --login copilot` | `/model copilot` |

For Gemini choose **Sign in with Google**, then `/quit`. The `gemini` API provider still uses `GEMINI_API_KEY`. Each account uses the client’s default model unless you specify a model ID.

```sh
cody --subscription claude --ask "Review the latest diff"
cody --subscription gemini
```

Set `CODY_PROVIDER` to the name following `/model` to reuse it. Account access requires a plan that permits the official client’s non-interactive mode. The provider manages authentication, usage limits, billing and logout. Check its extra usage and billing settings before running long tasks.

Cody sends conversation history to a fresh client process each turn. The client returns one complete reply or a Python request for Cody’s `code` tool. Cody omits API key environment variables, rejects custom endpoints for accounts and never switches to an API provider on sign-in failure. The client may keep its own history. Account replies appear when complete. Token reporting depends on the client. API pricing, `--budget`, `--max-tokens` and effort controls are unavailable in account mode.

### Reasoning effort

`--effort auto` starts low for short tasks. Longer prompts, more rounds and failed calls raise effort. Use `--effort low`, `medium` or `high` to pin a level. Some models also accept `xhigh` or `max`.

Cody sets effort for Anthropic and selected Gemini and OpenAI models, including Gemini 4 Neon through a custom gateway. Other models keep their provider defaults. If a Chat Completions endpoint rejects `max` and lists `xhigh`, Cody retries with `xhigh`. Other effort rejections fall back to the provider default. Cody reports the change and keeps it for the rest of the run.

## Terminal

Run `cody` to open a full-screen chat, or start with `cody --tui "review this change"`. Follow-ups share the conversation and Python interpreter. Cody asks before running each Python call. Replies render Markdown headings, lists, code blocks, `code` and **bold**. Long code and output fold to a few lines once they have run. Code waiting for your review always shows in full.

| Key | Action |
| --- | --- |
| Enter | Send a message or steer a running task |
| Alt+Enter | Insert a newline |
| ↑ / ↓ | Move between lines of the draft, then recall prompts |
| Ctrl+A / Ctrl+E | Go to the start or end of the line |
| Alt+← / Alt+→ | Move by word |
| Ctrl+W / Ctrl+K | Delete the word before the cursor or the rest of the line |
| Ctrl+O | Show or fold long code and output |
| PgUp / PgDn | Scroll through replies and code |
| Ctrl+Y / Ctrl+N | Run once or deny |
| Esc | Cancel at the next action or clear the draft |
| Ctrl+C | Cancel while working or quit when idle |

Type `/` to list the commands. The arrows choose one, and Enter or Tab accepts it. `/model` then lists the providers, with the ones that have a key or a sign-in first, and after a provider its models, newest first. `/model ollama/qwen3` typed in full starts fresh on that model. `/new` resets the conversation and Python. After an error or a cancel, your next message continues the conversation with a fresh Python interpreter. `/help` shows the commands and keys. Use `/quit` to leave. To resume a saved TUI session, use `cody --tui --continue` and send your next message.

Attach images with `/image path`, or drop or paste image files into the terminal. `cody --image shot.png "what is wrong here"` does the same for one run. Cody accepts PNG, JPEG, GIF and WebP up to 5 MB each. Images need an API provider. Accounts do not take them.

`cody "task"` runs once. `--interactive` keeps the line prompt. Piped input, dumb terminals and `--rpc` skip the full-screen interface.

## Sessions and steering

Run `cody` for an interactive prompt. Use `--interactive` with an initial task to stay in the session after the answer. Each follow-up shares the same Python interpreter.

```sh
cody --interactive "Find the failing test"
cody --continue "Fix it and run the suite"
cody --resume
cody --session 0a13 "Show the diff"
```

- During a run, type an instruction to steer the next action. Cody skips pending calls from the superseded reply. `/cancel` stops the run, and `/exit` closes the prompt. Input takes effect between actions. It cannot interrupt an HTTP request or a shell command in progress. Ctrl+C in a one-shot run or the line prompt does: Cody exits, and the running Python call stops with the subprocesses it started.
- Interactive terminals stream by default. For a single task, use `--stream` to see text on stderr while keeping the accepted answer on stdout. Streamed text is provisional until the run finishes. Tool arguments must arrive in full before execution.
- `--continue` loads the newest checkpoint, `--resume` opens a numbered list, and `--session` accepts an ID or unique prefix. The ID appears on stderr and in `summary.json`. Use the same working directory and state directory. A second chat in the same folder works alongside the first. A second one-shot run waits its turn: it stops with an error while another Cody is using the state directory.
- Resuming restores messages and model selection. Python starts fresh. Cody never replays the saved commands. If a batch was interrupted, inspect the files for partial changes. Checkpoints do not snapshot or roll back files.
- Supply credentials and any custom endpoint again. Use the original sandbox and approval flags. Reapply skills, extensions and budget flags on each launch. A new process starts fresh usage counters.

## Permissions

By default, Python runs as your user. Use a disposable workspace. Only use trusted project instructions, extensions and model endpoints.

| Option | Behavior |
| --- | --- |
| `--ask` | Require `y` or `yes` for each model-generated Python call. Closing stdin denies the call. |
| `--sandbox` | Allow the worker to edit the current project, with a private temporary directory and no external network. |
| `--readonly` | Use the same sandbox with a read-only project mount. Cody still writes its own logs and checkpoints. |

Sandbox modes require Linux, Bubblewrap (`bwrap`), available user namespaces and system Python. They stop before model execution if isolation cannot start. The worker sees the project at `/work`, system binaries and libraries, and a writable context file. It cannot rely on your home directory or user-installed tools. The parent still contacts the model. Any files in the project, including secrets, may be read and sent to the provider. Keep secrets outside the project. To keep run files outside the project too, use `--state-dir` with a separate trusted directory.

## Limits

```sh
cody --max-turns 12 "Fix the parser"
cody --model gemini --token-budget 50000 "Review the changes"
cody --provider anthropic --budget 2 "Explain the test failures"
```

- `--budget` uses built-in prices for selected Anthropic models and `gemini-4-neon`. For Neon via Gemini or a custom gateway, Cody estimates [Google standard rates](https://ai.google.dev/gemini-api/docs/pricing#gemini-4-neon) of $3 per million input tokens, $0.15 per million cached tokens and $15 per million output tokens. Gateway charges may differ.
- `--token-budget` works across providers and counts input, output and cache tokens. Both budgets check reported usage after each reply, before executing more tools. The last request may exceed the threshold. Missing usage or a reached limit exits with code 3. Use `--max-tokens` to limit a single response.
- `--context-tokens` defaults to 64,000 estimated history tokens (three serialized bytes per token). Cody keeps the original task, your current request with any steering since, recent call/result pairs, and excerpts of older work, errors and edits. The model can also shorten `context.json` itself. This heuristic excludes system instructions and cannot guarantee a fit for every model.
- For successful calls, Cody previews the start and end of outputs above 4,096 characters and folds repeated blocks of at least 512 bytes. The preview points to the original result in `context_path`. Errors bypass this filter. The existing 50,000-character log limit and automatic compaction still apply.
- On context overflow, Cody retries once if it can shorten the history. Malformed arguments and incomplete responses get one retry without executing partial calls. Usage limits disable retries of malformed replies with unknown charges. Three consecutive output truncations stop the run.

## Instructions and extensions

Cody reads `AGENTS.md` from the nearest Git root down to the working directory at startup. Outside a repository it checks the current directory. Use `--no-agents` to opt out.

- `--skill review` adds `.cody/skills/review/SKILL.md` or `.agents/skills/review/SKILL.md` to the instructions. You can also pass a file or a directory containing `SKILL.md`.
- `--extension helpers.py` loads trusted Python definitions into the worker before the first call and after a worker restart. Extension startup runs without an approval prompt. Repeat either flag to load more files.

## JSON-RPC

Run `cody --rpc --stream` with provider settings in the environment. Send one JSON-RPC 2.0 request per line on stdin. Stdout contains JSON only. A prompt returns the run summary with the matching ID. Wait for the result before starting another prompt in the same conversation.

```json
{"jsonrpc":"2.0","id":1,"method":"prompt","params":{"text":"Run the tests"}}
```

`prompt` and `steer` accept `params.images`, an array of base64 PNG, JPEG, GIF or WebP images up to 5 MB each.

While busy, use `steer` with `params.text` or `cancel` with no parameters. Use `status` for the busy flag. Requests are processed at action boundaries. Notifications include `delta` (streamed text) and `tool`. Closing stdin ends the session after the active prompt. Use `--session` or `--continue` for saved state. The interactive session picker is terminal-only.

[Cody Desktop](../desktop/README.md) uses `--providers-json` for presets and credential availability, `--accounts-json` for the accounts that are signed in, `--models-json` for the selected provider’s chat models (newest first), then `--rpc --stream --ask` for chat. With `--ask`, the engine sends an `approval` notification containing `params.code` and a unique `params.token`. Review the code and return that token with a boolean decision.

```json
{"jsonrpc":"2.0","method":"approve","params":{"token":"<token from approval>","allow":true}}
```

Set `allow` to `false` to deny one call. While waiting, `cancel` or EOF stops the run. A `tool_result` notification reports the call ID, output and error flag.

After each model reply, a `usage` notification reports the tokens sent and received so far, the cost when the model has a price, and the size of the last call.

## Run files

Cody writes these files to the state directory (default `.cody`):

| File | Contents |
| --- | --- |
| `trajectory.json` | The run in [ATIF](https://docs.harborframework.com/agents/atif) format, for Harbor |
| `trajectory.jsonl` | All API responses and tool results |
| `summary.json` | Tokens, cost, turns and stop reason |
| `context.json` | The history that the model can change |
| `sessions/<id>.json` | Atomic conversation checkpoint, including task and pending action information |

A chat that starts while another Cody is using the state directory keeps the first four files in `chat-2` (then `chat-3`, up to `chat-9`) inside it. Its checkpoint still goes in `sessions`, so `--continue` and `--resume` find every chat.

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
