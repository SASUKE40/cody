# Cody Desktop

[MyGo](https://github.com/egoist/mygo) window, bundled Rust engine, one persistent Python tool.

## Run

Download your platform's artifact from [Cody Desktop builds](https://github.com/SASUKE40/cody/actions/workflows/desktop.yml). Extract the archive. Keep the executables together. Install Python 3 on your PATH.

| Platform | Open | Requires |
| --- | --- | --- |
| macOS 13+ | `Cody.app` | Apple silicon or Intel |
| Windows 10/11 | `cody-desktop.exe` | x64, [WebView2](https://developer.microsoft.com/microsoft-edge/webview2/) |
| Linux | `./cody-desktop` | x64 or ARM64, GTK 4.14+, WebKitGTK 6.0 (`libwebkitgtk-6.0-4` on Ubuntu 24.04+) |

Preview builds have no publisher certificate or Apple notarization. Your OS may warn or block launch.

1. **Open project** or pass a folder to `cody-desktop`.
2. Choose a [provider and model](../docs/reference.md#choose-a-model). Enter a key or use a preset's environment variable. Keys you type stay in memory. Custom endpoints require an explicit URL and use only the key you enter.
3. Send a task with Enter. Use Shift+Enter for a newline. While Cody works, send a note to change its direction. Press Esc to stop the task.

Enable [**Staged Python**](../docs/reference.md#staged-computation) to generate functions from early inputs and profile later calls. **Inspect, implement, verify** controls the [agent workflow](../docs/reference.md#workflow-phases) separately.

**Review each Python call.** Approved code runs with your permissions. Use an isolated workspace. Stop takes effect at the next action boundary. Reopening a project chat restores messages from `.cody` with a fresh interpreter.

## Build

With stable Rust, Go 1.27.3+ and Python 3, run from the repository root (`python` on Windows).

```sh
python3 desktop/build.py
```

This builds both executables, runs the desktop integration tests and writes a native archive to `target/desktop/`. macOS packaging uses the Xcode command line tools.
