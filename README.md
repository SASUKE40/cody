<div align="center">

<img src="docs/assets/logo.svg" width="64" height="64" alt="">

# Cody

A Rust coding agent built around one persistent Python session.

[![Latest release](https://img.shields.io/github/v/release/SASUKE40/cody?color=14171f&label=release)](https://github.com/SASUKE40/cody/releases/latest)
[![GitHub stars](https://img.shields.io/github/stars/SASUKE40/cody?color=14171f&style=flat)](https://github.com/SASUKE40/cody/stargazers)

[Website](https://sasuke40.github.io/cody/) · [Desktop](desktop/README.md) · [Docs](docs/reference.md) · [Benchmarks](docs/reference.md#compare-cody-and-pi) · [TLA+ model](spec/README.md)

</div>

Cody gives the model one tool, `code`. The model writes Python, Cody runs it, and the imports, variables and functions stay for the next call. There is no separate tool for reading files, editing them or running commands. The model does all of that in Python and builds its own helpers as it goes.

- **One engine, three ways to use it.** A terminal chat, a [desktop app](desktop/README.md) and one-shot runs for scripts all drive the same Rust binary.
- **Your model.** Thirteen hosted providers, local Ollama and LM Studio, any OpenAI-compatible endpoint, and your ChatGPT, Claude, Gemini or GitHub Copilot plan.
- **You stay in control.** Cody can ask before each Python call. You can steer a running task, cancel it, cap its spending and resume it later.
- **Images.** Attach screenshots from the command line, the chat or the desktop app.
- **Small.** Cody is one binary that needs only Python 3, and it [updates itself](docs/reference.md#update).

## Quick start

Install the CLI on Linux or macOS (x86-64 or ARM64). You need Python 3 and curl.

```sh
curl -fsSL https://github.com/SASUKE40/cody/releases/latest/download/install.sh | sh
```

Add `~/.local/bin` to your `PATH` if necessary. On Windows, download the [CLI](https://github.com/SASUKE40/cody/releases/latest/download/cody-windows-x86_64.exe). The [desktop app](https://github.com/SASUKE40/cody/releases/latest) runs on macOS, Windows and Linux. You can also [build from source](docs/reference.md#build-from-source).

Set a provider key, then open the chat in your project.

```sh
export GEMINI_API_KEY=...
cody
```

> [!WARNING]
> Cody runs code with your permissions. Use an isolated workspace. The chat asks before each Python call, and [`--ask`](docs/reference.md#permissions) does the same for one-shot runs.

## Terminal chat

Run `cody` for a full-screen chat. Follow-ups share the conversation and the Python session. Replies render Markdown.

Type `/` to see the commands. The arrows choose one, and Enter accepts it.

```text
❯ /
────────────────────────────────────────────────────────────────────────
→ model provider/model  Choose the provider and model
  login account         Sign in with a ChatGPT, Claude, Gemini or Copilot plan
  image path            Attach an image to your next message
  new                   Start a new conversation
  cancel                Stop the running task
  help                  Show commands and keys
  quit                  Leave Cody
```

`/model` lists the providers you can use now, then each provider's models, newest first. While Cody works, send a message to steer it, or press Esc to cancel. The [terminal reference](docs/reference.md#terminal) lists every key.

## One-shot runs

Pass a task to run it once and print the answer. This is the form for scripts and CI.

```sh
cody --ask --provider gemini "Fix the failing test"
cody --ask --model ollama/qwen3 "Explain this project"
cody --image shot.png "What is wrong in this screenshot?"
cody --continue "Now run the whole suite"
```

| To | Use |
| --- | --- |
| Ask before each Python call | `--ask` |
| Run in a Linux sandbox with no network | [`--sandbox`](docs/reference.md#permissions), or `--readonly` |
| Cap the cost | [`--budget 2`](docs/reference.md#limits), `--token-budget 50000` or `--max-turns 12` |
| Pick up a saved conversation | [`--continue`](docs/reference.md#sessions-and-steering), `--resume` or `--session <id>` |
| Drive Cody from another program | [`--rpc --stream`](docs/reference.md#json-rpc) |

## Desktop

[Cody Desktop](desktop/README.md) is a window on the same engine. It reads the API keys your shell exports and finds the accounts you are signed in to, so the providers you can use are ready when it opens. Attach images and files, review each Python call, and change direction while it works.

## Models

With one provider key in your environment, Cody uses that provider. Choose another with `--provider`, `--model provider/model` or `/model` in the chat. `cody --providers` prints this list.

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

Choose a model that supports function calls. [Choose a model](docs/reference.md#choose-a-model) covers gateways, base URLs and reasoning effort.

### Use a plan instead of a key

Cody can work through the official CLI of a plan you already pay for. Install that CLI, then type `/login` in the chat or run `cody --login claude`.

| Plan | Client | Select with |
| --- | --- | --- |
| ChatGPT | [Codex CLI](https://developers.openai.com/codex/cli/) | `/model chatgpt` |
| Claude | [Claude Code](https://code.claude.com/docs/en/quickstart) | `/model claude` |
| Gemini | [Gemini CLI](https://geminicli.com/docs/get-started/) | `/model gemini-cli` |
| GitHub Copilot | [Copilot CLI](https://docs.github.com/en/copilot/how-tos/copilot-cli) | `/model copilot` |

The client keeps the sign-in. Cody never reads its tokens. Plans do not take images, budgets or effort settings. [Accounts](docs/reference.md#accounts) has the details.

## How it works

1. Cody sends the conversation to the model.
2. The model replies with Python for the `code` tool. Cody runs it in the session and returns the output.
3. A reply without a tool call ends the task.

Long conversations are compacted automatically, and the model can shorten its own history. Every run writes its messages, token counts and cost to `.cody` in the project. [How it works](docs/reference.md#how-it-works) and [Run files](docs/reference.md#run-files) say more. The loop is also specified in [TLA+](spec/README.md).

## More

| Topic | Where |
| --- | --- |
| Project instructions, skills and Python extensions | [Instructions and extensions](docs/reference.md#instructions-and-extensions) |
| Sandboxing and approvals | [Permissions](docs/reference.md#permissions) |
| Budgets, context size and retries | [Limits](docs/reference.md#limits) |
| Benchmarks against other agents | [Compare Cody and Pi](docs/reference.md#compare-cody-and-pi) |
| Building the desktop app | [Cody Desktop](desktop/README.md#build) |

## Star history

<a href="https://www.star-history.com/?repos=SASUKE40%2Fcody&amp;type=date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=SASUKE40/cody&amp;type=date&amp;theme=dark">
    <img alt="Cody’s GitHub stars over time" src="https://api.star-history.com/svg?repos=SASUKE40/cody&amp;type=date" width="640">
  </picture>
</a>
