//go:build !windows

package main

import "os/exec"

func command(exe string, args ...string) *exec.Cmd { return exec.Command(exe, args...) }
