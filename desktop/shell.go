package main

// Started from the Dock or a launcher, Cody gets a bare environment: no API
// keys from the shell profile and no PATH to Python or the account clients.
// Read what a terminal would have, as editors do.

import (
	"bytes"
	"os"
	"slices"
	"strings"
)

const shellMark = "__CODY_ENVIRONMENT__"

// shellScript prints the environment between two marks, past anything a profile prints.
const shellScript = "printf %s " + shellMark + "; /usr/bin/env -0; printf %s " + shellMark

// mergeShell returns what the login shell's environment adds to the current
// one. A variable that is already set stays, and PATH gains the shell's folders in front.
func mergeShell(out []byte, current func(string) (string, bool)) map[string]string {
	add := map[string]string{}
	parts := bytes.Split(out, []byte(shellMark))
	if len(parts) != 3 {
		return add
	}
	for _, entry := range strings.Split(string(parts[1]), "\x00") {
		name, value, ok := strings.Cut(entry, "=")
		old, set := current(name)
		switch {
		case !ok || name == "" || slices.Contains([]string{"_", "PWD", "OLDPWD", "SHLVL"}, name):
		case name == "PATH":
			folders := strings.Split(value, string(os.PathListSeparator))
			for _, folder := range strings.Split(old, string(os.PathListSeparator)) {
				if !slices.Contains(folders, folder) {
					folders = append(folders, folder)
				}
			}
			if path := strings.Join(folders, string(os.PathListSeparator)); path != old {
				add[name] = path
			}
		case !set:
			add[name] = value
		}
	}
	return add
}

func importShell() {
	for name, value := range mergeShell(shellEnvironment(), os.LookupEnv) {
		os.Setenv(name, value)
	}
}
