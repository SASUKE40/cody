package main

import (
	"maps"
	"os"
	"testing"
)

func TestMergeShell(t *testing.T) {
	sep := string(os.PathListSeparator)
	current := map[string]string{"PATH": "/usr/bin" + sep + "/bin", "OPENAI_API_KEY": "explicit", "EMPTY": ""}
	lookup := func(name string) (string, bool) {
		value, ok := current[name]
		return value, ok
	}
	out := "motd\n" + shellMark + "PATH=/opt/bin" + sep + "/usr/bin\x00OPENAI_API_KEY=profile\x00XAI_API_KEY=x=y\nz\x00EMPTY=set\x00PWD=/\x00SHLVL=2\x00_=/usr/bin/env\x00broken\x00" + shellMark + "bye"
	want := map[string]string{"PATH": "/opt/bin" + sep + "/usr/bin" + sep + "/bin", "XAI_API_KEY": "x=y\nz"}
	if got := mergeShell([]byte(out), lookup); !maps.Equal(got, want) {
		t.Fatal(got)
	}
	for _, out := range []string{"", "PATH=/evil\x00", shellMark + "PATH=/evil\x00"} {
		if got := mergeShell([]byte(out), lookup); len(got) != 0 {
			t.Fatal(got)
		}
	}
}
