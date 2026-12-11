# Cody

Cody is a small coding agent written in Rust. It uses one persistent Python session to inspect files, edit code, and run tests.

## Quick start

You’ll need Linux or macOS, Rust with 2024 edition support, a C compiler, and Python 3.

Install Cody from the repository root and list available providers.

```sh
cargo install --path . --locked
cody --providers
```

**Use an isolated workspace.** Cody runs code with your permissions.

Set your provider’s API key in the environment. This example uses `GEMINI_API_KEY`.

```sh
cody --provider gemini "Find and fix the failing test"
```

Prefer a local model? Start Ollama with `qwen3` installed.

```sh
cody --model ollama/qwen3 "Explain this project"
```

Run `cody --help` for options or `cargo test --locked` for offline tests.

[Model settings](docs/reference.md#choose-a-model) · [Run files](docs/reference.md#run-files) · [Benchmarks](docs/reference.md#evaluate) · [TLA+ model](spec/README.md)
