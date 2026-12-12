package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

// Exercise the real engine and Python interpreter, with only the model mocked.
func TestDesktopConversation(t *testing.T) {
	bin := os.Getenv("CODY_TEST_BIN")
	if bin == "" {
		bin = filepath.Join("..", "target", "debug", "cody")
		if runtime.GOOS == "windows" {
			bin += ".exe"
		}
		if _, err := os.Stat(bin); err != nil {
			t.Skip("build the Rust engine with cargo build first")
		}
	}
	bin, err := filepath.Abs(bin)
	if err != nil {
		t.Fatal(err)
	}
	d := &Desktop{binary: bin, folder: t.TempDir()}
	defer d.shutdown()
	t.Setenv("CODY_API_KEY", "inherited")
	t.Setenv("GEMINI_API_KEY", "private-key")
	presets, err := d.Providers()
	encoded, _ := json.Marshal(presets)
	if err != nil || !strings.Contains(string(encoded), "GEMINI_API_KEY") || strings.Contains(string(encoded), "private-key") {
		t.Fatalf("provider catalog: %v", err)
	}

	var count atomic.Int32
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var body struct {
			Model    string
			Messages json.RawMessage
			Stream   bool
		}
		if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
			t.Error(err)
			w.WriteHeader(400)
			return
		}
		n := count.Add(1)
		// Phased prompts keep the first two handoffs out of the text stream.
		if r.URL.Path != "/v1/chat/completions" || body.Model != "local/test" || body.Stream != (n != 9 && n != 10) {
			t.Error("unexpected model request")
		}
		auth := "Bearer test-key"
		if n >= 7 {
			auth = ""
		}
		if r.Header.Get("Authorization") != auth {
			t.Error("incorrect key used")
		}
		if n == 7 && !strings.Contains(string(body.Messages), "first task") {
			t.Error("saved conversation missing")
		}
		code := map[int32]string{
			1:  "import os\nassert not os.getenv('CODY_API_KEY')\nx = 41\nprint(x)",
			3:  "print(x + 1)",
			5:  "open('denied', 'w')",
			8:  "open('cancelled', 'w')",
			12: "scale = stage(quote('x * ...'), 6, inputs='x')\nprint(scale(7))",
		}[n]
		msg := map[string]any{"role": "assistant", "content": "Finished."}
		reason := "stop"
		if code != "" {
			args, _ := json.Marshal(map[string]string{"code": code})
			reason = "tool_calls"
			msg["content"] = nil
			msg["tool_calls"] = []any{map[string]any{"id": fmt.Sprint("call", n), "type": "function",
				"function": map[string]string{"name": "code", "arguments": string(args)}}}
		}
		w.Header().Set("Content-Type", "application/json")
		json.NewEncoder(w).Encode(map[string]any{
			"choices": []any{map[string]any{"message": msg, "finish_reason": reason}},
			"usage":   map[string]int{"prompt_tokens": 10, "completion_tokens": 3},
		})
	}))
	defer server.Close()
	settings := Settings{Provider: "custom", BaseURL: server.URL + "/v1", Model: "local/test", Key: "test-key"}
	ctx, cancel := context.WithTimeout(t.Context(), 30*time.Second)
	defer cancel()
	run := func(task, expected string) {
		t.Helper()
		var output, delta string
		var profiled bool
		result, err := d.prompt(ctx, settings, task, func(line string) error {
			var event struct {
				Method string
				Params struct{ Token, Code, Output, Text string }
			}
			if err := json.Unmarshal([]byte(line), &event); err != nil {
				return err
			}
			switch event.Method {
			case "approval":
				if event.Params.Token == "" || event.Params.Code == "" || !errors.Is(d.Reset(), errBusy) {
					return errors.New("invalid approval state")
				}
				if task == "cancel" {
					return d.Cancel()
				}
				return d.Approve(event.Params.Token, task != "deny")
			case "tool_result":
				output = strings.TrimSpace(event.Params.Output)
			case "delta":
				delta += event.Params.Text
			case "computation":
				profiled = true
			}
			return nil
		})
		if err != nil {
			t.Fatal(err)
		}
		if settings.Staged != profiled {
			t.Fatalf("%s: expected profiling %t, got %t", task, settings.Staged, profiled)
		}
		if !validID(result.Session) || (settings.Session != "" && settings.Session != result.Session) || output != expected {
			t.Fatalf("%s: result %+v, output %q", task, result, output)
		}
		settings.Session = result.Session
		if task == "cancel" {
			if result.Reason != "cancelled" {
				t.Fatal(result)
			}
		} else if result.Reason != "done" || delta != "Finished." || result.Message != delta || result.Input == 0 {
			t.Fatalf("%s: result %+v, deltas %q", task, result, delta)
		}
	}
	run("first task", "41")
	run("follow up", "42")
	run("deny", "Permission denied by user.")
	if err := d.Reset(); err != nil {
		t.Fatal(err)
	}
	sessions, err := d.Sessions()
	if err != nil || len(sessions) != 1 || sessions[0].ID != settings.Session || sessions[0].Task != "first task" {
		t.Fatalf("sessions %v, %v", sessions, err)
	}
	history, err := d.History(settings.Session)
	if err != nil || !strings.Contains(history, "follow up") || strings.Contains(history, settings.Key) {
		t.Fatalf("invalid history: %v", err)
	}
	settings.Key = ""
	run("resume", "")
	run("cancel", "Cancelled by user.")
	settings.Phased = true
	var stages []string
	result, err := d.prompt(ctx, settings, "phased task", func(line string) error {
		var event struct {
			Method string
			Params struct{ Stage string }
		}
		if err := json.Unmarshal([]byte(line), &event); err != nil {
			return err
		}
		if event.Method == "stage" {
			stages = append(stages, event.Params.Stage)
		}
		return nil
	})
	if err != nil || strings.Join(stages, ",") != "inspect,implement,verify" || len(result.Stages) != 3 {
		t.Fatalf("phased results: %v %v %v", err, stages, result)
	}
	for i, usage := range result.Stages {
		if usage.Stage != stages[i] || usage.Input != 10 || usage.Output != 3 || usage.Elapsed <= 0 || usage.Cost != nil {
			t.Fatalf("stage usage: %+v", usage)
		}
	}
	if err := d.Reset(); err != nil {
		t.Fatal(err)
	}
	settings.Phased = false
	settings.Staged = true
	run("stage a function", "42")
	for _, name := range []string{"denied", "cancelled"} {
		if _, err := os.Stat(filepath.Join(d.folder, name)); !os.IsNotExist(err) {
			t.Fatal("unexpected file", name)
		}
	}
}

func TestSessionPolicy(t *testing.T) {
	d := &Desktop{folder: t.TempDir()}
	dir := filepath.Join(d.folder, ".cody", "sessions")
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	id := "9918f8c7-ad39-42ea-8b5d-c1d73a9d51a0"
	path := filepath.Join(dir, id+".json")
	for _, data := range []string{
		"invalid", `{"ask":false,"mode":"host","messages":[]}`,
		`{"ask":true,"mode":"workspace","messages":[]}`,
		`{"ask":true,"mode":"host","verify":"test","messages":[]}`,
	} {
		if err := os.WriteFile(path, []byte(data), 0600); err != nil {
			t.Fatal(err)
		}
		if list, err := d.Sessions(); err != nil || len(list) != 0 {
			t.Fatal("incompatible session listed", err)
		}
		if _, err := d.History(id); err == nil {
			t.Fatal("incompatible session opened")
		}
	}
	if _, err := d.History("../" + id); err == nil {
		t.Fatal("accepted path")
	}
}

// Steering notes reach the engine between actions, never during an approval.
func TestDesktopSteer(t *testing.T) {
	bin := os.Getenv("CODY_TEST_BIN")
	if bin == "" {
		bin = filepath.Join("..", "target", "debug", "cody")
		if runtime.GOOS == "windows" {
			bin += ".exe"
		}
		if _, err := os.Stat(bin); err != nil {
			t.Skip("build the Rust engine with cargo build first")
		}
	}
	bin, err := filepath.Abs(bin)
	if err != nil {
		t.Fatal(err)
	}
	d := &Desktop{binary: bin, folder: t.TempDir()}
	defer d.shutdown()
	var count atomic.Int32
	var noteID atomic.Int32
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var body struct{ Messages json.RawMessage }
		if err := json.NewDecoder(r.Body).Decode(&body); err != nil {
			t.Error(err)
		}
		n := count.Add(1)
		msg := map[string]any{"role": "assistant", "content": "Finished."}
		reason := "stop"
		switch n {
		case 1:
			args, _ := json.Marshal(map[string]string{"code": "print(1)"})
			reason = "tool_calls"
			msg["content"] = nil
			msg["tool_calls"] = []any{map[string]any{"id": "call1", "type": "function",
				"function": map[string]string{"name": "code", "arguments": string(args)}}}
		case 2:
			id, err := d.Steer("use tabs")
			if err != nil || id < 2 {
				t.Errorf("steer: %d, %v", id, err)
			}
			noteID.Store(int32(id))
		case 3:
			if !strings.Contains(string(body.Messages), "use tabs") {
				t.Error("steering note missing")
			}
		}
		w.Header().Set("Content-Type", "application/json")
		json.NewEncoder(w).Encode(map[string]any{
			"choices": []any{map[string]any{"message": msg, "finish_reason": reason}},
			"usage":   map[string]int{"prompt_tokens": 10, "completion_tokens": 3},
		})
	}))
	defer server.Close()
	settings := Settings{Provider: "custom", BaseURL: server.URL + "/v1", Model: "local/test", Key: "test-key"}
	ctx, cancel := context.WithTimeout(t.Context(), 30*time.Second)
	defer cancel()
	accepted := 0
	result, err := d.prompt(ctx, settings, "task", func(line string) error {
		var event struct {
			Method string
			Params struct {
				Token    string
				ID       any
				Accepted bool
			}
		}
		if err := json.Unmarshal([]byte(line), &event); err != nil {
			return err
		}
		switch event.Method {
		case "approval":
			if _, err := d.Steer("too early"); err == nil {
				return errors.New("steer accepted during approval")
			}
			return d.Approve(event.Params.Token, true)
		case "steer":
			if event.Params.Accepted && event.Params.ID == float64(noteID.Load()) {
				accepted++
			}
		}
		return nil
	})
	if err != nil || result.Reason != "done" || accepted != 1 || count.Load() != 3 {
		t.Fatalf("result %+v, %v, accepted %d, requests %d", result, err, accepted, count.Load())
	}
	if _, err := d.Steer("late"); err == nil {
		t.Fatal("steer accepted without a task")
	}
}
