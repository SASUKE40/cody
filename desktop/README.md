# Cody Desktop

Native [MyGo](https://mygo.run/) window, bundled Rust engine, one persistent Python tool. MyGo draws the window on the GPU. There is no web view.

## Run

Download the `cody-desktop` archive for your platform from [Releases](https://github.com/SASUKE40/cody/releases/latest). Extract the archive. Keep the executables together. Install Python 3 on your PATH.

| Platform | Open | Requires |
| --- | --- | --- |
| macOS 13+ | `Cody.app` | Apple silicon or Intel |
| Windows 10/11 | `cody-desktop.exe` | x64 |
| Linux | `./cody-desktop` | x64 or ARM64, GTK 4.14+ |

Desktop builds have no publisher certificate or Apple notarization. Your OS may warn or block launch.

1. Cody works in your home folder. To work in a project, click the folder name under the message box, press ⌘O (Ctrl+O) or pass a folder to `cody-desktop`.
2. Choose a [provider and model](../docs/reference.md#choose-a-model). Search either list. Models come from the provider, newest first, and Cody starts on the newest. Before you enter a key, the list comes from the public [models.dev](https://models.dev) catalogue. Cody reads the API keys your shell profile exports and finds the [accounts](../docs/reference.md#accounts) you already signed in to with their official CLI, so those work at once and lead the provider list. For another account, click **Sign in** and finish in the terminal. For other API access, enter a key. Keys you type stay in memory. Cody Desktop remembers the provider and model you choose and starts on them the next time. Custom endpoints require an explicit URL and use only the key you enter.
3. Send a task with Enter. Use Shift+Enter for a newline. Attach images and files with the plus button, or drop them on the window. Pasting an image works too. Images go to the model and need an API provider. Other files are passed by path for Cody to read. While Cody works, send a note to change its direction. Press Esc to stop the task.

4. Find an earlier chat with the search button or ⌘K (Ctrl+K). Search looks in each chat's title and in what you and Cody wrote, not in code or its output.

Cody Desktop [updates itself](../docs/reference.md#update) when it can write to the folder that holds it. Move `Cody.app` to Applications first.

**Cody Desktop runs Python without asking.** The code runs with your permissions. Use an isolated workspace. Stop takes effect at the next action boundary. Reopening a project chat restores messages from `.cody` with a fresh interpreter.

## Build

With stable Rust, Go 1.27.3+ and Python 3, run from the repository root (`python` on Windows).

```sh
python3 desktop/build.py
```

This builds both executables, runs the desktop integration tests and writes a native archive to `target/desktop/`. macOS packaging uses the Xcode command line tools.
