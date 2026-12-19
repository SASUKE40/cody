<div align="center">

<img src="docs/assets/logo.svg" width="96" height="96" alt="Cody logo">

# Cody

Cody is a coding agent for terminals, desktops and Rust apps.<br>
It uses one Python tool, [`code`](docs/reference.md#how-it-works), to edit files and run tests.

[![Latest release](https://img.shields.io/github/v/release/SASUKE40/cody?color=14171f&label=release)](https://github.com/SASUKE40/cody/releases/latest)
[![GitHub stars](https://img.shields.io/github/stars/SASUKE40/cody?color=14171f&style=flat)](https://github.com/SASUKE40/cody/stargazers)

[Website](https://sasuke40.github.io/cody/) · [Reference](docs/reference.md) · [Rust library](docs/rust.md) · [Benchmarks](docs/reference.md#compare-cody-and-pi) · [TLA+ model](spec/README.md)

</div>

## Install

Install [Python 3](https://www.python.org/downloads/).

On Linux or macOS, run this command in a terminal.

```sh
curl -fsSL https://github.com/SASUKE40/cody/releases/latest/download/install.sh | sh
```

[Windows CLI](https://github.com/SASUKE40/cody/releases/latest/download/cody-windows-x86_64.exe) · [Desktop downloads](https://github.com/SASUKE40/cody/releases/latest) · [Build from source](docs/reference.md#build-from-source)

## Quick start

1. Open a terminal in your project folder.
2. Set your [API key](docs/reference.md#providers-and-keys). This example uses Gemini and Bash.

   ```sh
   export GEMINI_API_KEY="your-api-key"
   ```

3. Run `cody` to start a chat.
4. Enter a task such as `Fix the failing test in cart.py`.

To use an [existing account](docs/reference.md#accounts), skip step 2. Type `/login` before you enter a task.

### Run one task

```sh
cody --ask "Run the tests"
```

## [Cody Desktop](desktop/README.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/desktop-dark.png">
  <img src="docs/assets/desktop-light.png" width="760" alt="Cody corrects a discount calculation in cart.py. All 14 tests pass.">
</picture>

## Star history

<a href="https://www.star-history.com/?repos=SASUKE40%2Fcody&amp;type=date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=SASUKE40/cody&amp;type=date&amp;theme=dark">
    <img alt="Cody’s GitHub stars over time" src="https://api.star-history.com/svg?repos=SASUKE40/cody&amp;type=date" width="640">
  </picture>
</a>
