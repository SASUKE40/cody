# <img src="docs/assets/logo.svg" width="40" height="40" alt="" align="top"> Cody

[![Latest release](https://img.shields.io/github/v/release/SASUKE40/cody?color=3155ed)](https://github.com/SASUKE40/cody/releases/latest)
[![Rust](https://img.shields.io/badge/Rust-edition_2024-995231?logo=rust)](Cargo.toml)
[![One tool](https://img.shields.io/badge/one_tool-code-3155ed)](docs/reference.md#how-it-works)
[![GitHub stars](https://img.shields.io/github/stars/SASUKE40/cody?style=flat)](https://github.com/SASUKE40/cody/stargazers)

A Rust coding agent built around one persistent Python session.

[Website](https://sasuke40.github.io/cody/) · [Desktop](desktop/README.md) · [Docs](docs/reference.md) · [Build from source](docs/reference.md#build-from-source) · [Benchmarks](docs/reference.md#compare-cody-and-pi) · [TLA+ model](spec/README.md)

## Quick start

Linux or macOS (x86-64 or ARM64) with Python 3 and curl.

```sh
curl -fsSL https://github.com/SASUKE40/cody/releases/latest/download/install.sh | sh
```

Add `~/.local/bin` to your `PATH` if needed. [View providers](docs/reference.md#choose-a-model) with `cody --providers`.

**Use an isolated workspace.** Cody runs code with your permissions. [`--ask`](docs/reference.md#permissions) prompts before each tool call.

```sh
# With GEMINI_API_KEY set
cody --ask --provider gemini "Fix the failing test"

# With Ollama running and qwen3 installed
cody --ask --model ollama/qwen3 "Explain this project"
```

Run `cody` to chat or [`cody --continue`](docs/reference.md#sessions-and-steering) to resume.

## Star history

<a href="https://www.star-history.com/?repos=SASUKE40%2Fcody&amp;type=date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=SASUKE40/cody&amp;type=date&amp;theme=dark">
    <img alt="Cody’s GitHub stars over time" src="https://api.star-history.com/svg?repos=SASUKE40/cody&amp;type=date" width="640">
  </picture>
</a>
