<div align="center">

<img src="docs/assets/logo.svg" width="64" height="64" alt="">

# Cody

A Rust coding agent built around one persistent Python session.

[![Latest release](https://img.shields.io/github/v/release/SASUKE40/cody?color=14171f&label=release)](https://github.com/SASUKE40/cody/releases/latest)
[![GitHub stars](https://img.shields.io/github/stars/SASUKE40/cody?color=14171f&style=flat)](https://github.com/SASUKE40/cody/stargazers)

[Website](https://sasuke40.github.io/cody/) · [Desktop](desktop/README.md) · [Docs](docs/reference.md) · [Benchmarks](docs/reference.md#compare-cody-and-pi) · [TLA+ model](spec/README.md)

</div>

## Install

[Desktop downloads](https://github.com/SASUKE40/cody/releases/latest) · [Windows CLI](https://github.com/SASUKE40/cody/releases/latest/download/cody-windows-x86_64.exe)

Linux or macOS CLI (x86-64 or ARM64) with Python 3 and curl.

```sh
curl -fsSL https://github.com/SASUKE40/cody/releases/latest/download/install.sh | sh
```

Add `~/.local/bin` to your `PATH` if necessary. Cody [updates itself](docs/reference.md#update). You can also [build from source](docs/reference.md#build-from-source).

## Run

> [!WARNING]
> Cody runs code with your permissions. Use an isolated workspace. [`--ask`](docs/reference.md#permissions) prompts before each tool call.

```sh
cody --ask --provider gemini "Fix the failing test"   # GEMINI_API_KEY set
cody --ask --model ollama/qwen3 "Explain this project" # Ollama with qwen3
```

Run `cody` to [chat in the terminal](docs/reference.md#terminal). Type [`/login`](docs/reference.md#accounts) to use ChatGPT, Claude, Gemini or GitHub Copilot. `/help` shows shortcuts.

## Star history

<a href="https://www.star-history.com/?repos=SASUKE40%2Fcody&amp;type=date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=SASUKE40/cody&amp;type=date&amp;theme=dark">
    <img alt="Cody’s GitHub stars over time" src="https://api.star-history.com/svg?repos=SASUKE40/cody&amp;type=date" width="640">
  </picture>
</a>
