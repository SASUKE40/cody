//go:build !windows

package main

import (
	"os/exec"
	"runtime"
)

func command(exe string, args ...string) *exec.Cmd { return exec.Command(exe, args...) }

func signInTerminal(exe, name string) error {
	if runtime.GOOS == "darwin" {
		const script = `on run argv
          set commandText to (quoted form of (item 1 of argv)) & " --login " & (quoted form of (item 2 of argv))
          tell application "Terminal"
            activate
            do script commandText
          end tell
        end run`
		return exec.Command("/usr/bin/osascript", "-e", script, exe, name).Run()
	}
	for _, terminal := range []string{"xdg-terminal-exec", "x-terminal-emulator", "gnome-terminal", "konsole", "xterm"} {
		args := []string{exe, "--login", name}
		switch terminal {
		case "xdg-terminal-exec", "gnome-terminal":
			args = append([]string{"--"}, args...)
		default:
			args = append([]string{"-e"}, args...)
		}
		cmd := exec.Command(terminal, args...)
		if err := cmd.Start(); err == nil {
			go cmd.Wait()
			return nil
		}
	}
	return exec.ErrNotFound
}
