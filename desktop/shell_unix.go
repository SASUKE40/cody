//go:build !windows

package main

import (
	"context"
	"os"
	"os/exec"
	"runtime"
	"syscall"
	"time"
)

// shellEnvironment runs the user's login shell as a terminal would start it.
func shellEnvironment() []byte {
	shell := os.Getenv("SHELL")
	if shell == "" && runtime.GOOS == "darwin" {
		shell = "/bin/zsh"
	}
	if shell == "" {
		return nil
	}
	// A profile may wait for input or be slow. Cody starts without it then.
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, shell, "-l", "-i", "-c", shellScript)
	// Without a terminal of its own an interactive shell would stop to take ours.
	cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true}
	cmd.WaitDelay = time.Second
	out, _ := cmd.Output()
	return out
}
