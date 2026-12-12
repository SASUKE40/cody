<div align="center">

<img src="docs/assets/logo.svg" width="96" height="96" alt="Cody logo">

# Cody

**One loop. One tool.**

A coding agent with only one code tool.

[![Latest release](https://img.shields.io/github/v/release/SASUKE40/cody?color=14171f&label=release)](https://github.com/SASUKE40/cody/releases/latest)
[![GitHub stars](https://img.shields.io/github/stars/SASUKE40/cody?color=14171f&style=flat)](https://github.com/SASUKE40/cody/stargazers)

[Website](https://sasuke40.github.io/cody/) · [Desktop](desktop/README.md) · [Docs](docs/reference.md) · [Benchmarks](docs/reference.md#compare-cody-and-pi) · [TLA+ model](spec/README.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/desktop-dark.png">
  <img src="docs/assets/desktop-light.png" width="760" alt="Cody Desktop with a chat open. Cody runs Python to repair a test.">
</picture>

</div>

Cody gives the model one tool: `code`. The model writes Python. Cody runs the Python and keeps the session for the next call. The model uses Python to read files, change files and run commands.

- **One engine.** The terminal chat, the [desktop app](desktop/README.md) and one-shot runs use the same binary.
- **Your model.** Use a provider key, a local model, or your ChatGPT, Claude, Gemini or GitHub Copilot plan.
- **Your control.** Cody can ask before each Python call. You can steer, cancel, limit and resume a task.
- **Small.** Cody is one binary. It needs only Python 3, and it [updates itself](docs/reference.md#update).

## Install

```sh
curl -fsSL https://github.com/SASUKE40/cody/releases/latest/download/install.sh | sh
```

This command installs the CLI on Linux and macOS. Python 3 is necessary. If the shell does not find `cody`, add `~/.local/bin` to your `PATH`.

- **Windows:** download the [CLI](https://github.com/SASUKE40/cody/releases/latest/download/cody-windows-x86_64.exe).
- **Desktop app:** download it for macOS, Windows or Linux from the [latest release](https://github.com/SASUKE40/cody/releases/latest).
- **Source:** refer to [Build from source](docs/reference.md#build-from-source).

## Use

Set a provider key. Then start the chat in your project.

```sh
export GEMINI_API_KEY=...
cody
```

> [!WARNING]
> Cody runs code with your permissions. Use an isolated workspace. The chat asks before each Python call.

In the chat:

- Type `/` to see the commands. `/model` changes the model, and `/login` signs in to a plan.
- Send a message while Cody works to change its direction.
- Press Esc to cancel the task.

The [terminal reference](docs/reference.md#terminal) lists all the keys.

### One-shot runs

Give a task as an argument. Cody does the task one time and prints the answer. Use this in scripts and in CI.

```sh
cody --ask "Fix the failing test"
cody --image shot.png "What is wrong in this screenshot?"
cody --continue "Now run all the tests"
```

| To | Use |
| --- | --- |
| Ask before each Python call | `--ask` |
| Run in a Linux sandbox without a network | [`--sandbox`](docs/reference.md#permissions) or `--readonly` |
| Limit the cost | [`--budget 2`](docs/reference.md#limits), `--token-budget 50000` or `--max-turns 12` |
| Continue a saved conversation | [`--continue`](docs/reference.md#sessions-and-steering), `--resume` or `--session <id>` |
| Control Cody from a different program | [`--rpc --stream`](docs/reference.md#json-rpc) |

## Models

Cody uses the provider whose key is in your environment. To use a different one, use `--provider`, `--model provider/model`, or `/model` in the chat. Use a model that supports function calls.

<details>
<summary>Providers and keys</summary>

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
| `ollama`, `lmstudio` | Optional | Name one with `--model` |
| `custom` | `CODY_API_KEY`, optional | Any OpenAI-compatible API through `--base-url` |

</details>

You can also use a plan that you pay for. Install the official CLI of the plan. Then type `/login` in the chat or run `cody --login claude`.

| Plan | Client | Select with |
| --- | --- | --- |
| ChatGPT | [Codex CLI](https://developers.openai.com/codex/cli/) | `/model chatgpt` |
| Claude | [Claude Code](https://code.claude.com/docs/en/quickstart) | `/model claude` |
| Gemini | [Gemini CLI](https://geminicli.com/docs/get-started/) | `/model gemini-cli` |
| GitHub Copilot | [Copilot CLI](https://docs.github.com/en/copilot/how-tos/copilot-cli) | `/model copilot` |

The client keeps the sign-in. Cody does not read its tokens. A plan does not accept images, budgets or effort settings. Refer to [Choose a model](docs/reference.md#choose-a-model) and [Accounts](docs/reference.md#accounts) for the details.

## How it works

1. Cody sends the conversation to the model.
2. The model replies with Python for the `code` tool. Cody runs the Python and returns the output.
3. A reply without a tool call ends the task.

Cody shortens a long conversation automatically. Each run writes its messages, token counts and cost to `.cody` in the project. The loop has a [TLA+ specification](spec/README.md).

## More

| Topic | Where |
| --- | --- |
| Project instructions, skills and Python extensions | [Instructions and extensions](docs/reference.md#instructions-and-extensions) |
| Sandbox and approvals | [Permissions](docs/reference.md#permissions) |
| Budgets, context size and retries | [Limits](docs/reference.md#limits) |
| Run files and the loop in detail | [How it works](docs/reference.md#how-it-works), [Run files](docs/reference.md#run-files) |
| Benchmarks | [Compare Cody and Pi](docs/reference.md#compare-cody-and-pi) |
| Build the desktop app | [Cody Desktop](desktop/README.md#build) |

## Star history

<a href="https://www.star-history.com/?repos=SASUKE40%2Fcody&amp;type=date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=SASUKE40/cody&amp;type=date&amp;theme=dark">
    <img alt="Cody’s GitHub stars over time" src="https://api.star-history.com/svg?repos=SASUKE40/cody&amp;type=date" width="640">
  </picture>
</a>
