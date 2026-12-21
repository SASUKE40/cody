package main

import (
	"bytes"
	"encoding/json"
	"image"
	"image/png"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/egoist/mygo/ui"
)

// shot writes what the tester shows to the file CODY_SHOT names, with name before its extension.
func shot(t *testing.T, tt *ui.Tester, name string) {
	path := os.Getenv("CODY_SHOT")
	if path == "" {
		return
	}
	f, err := os.Create(path + name + ".png")
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	if err = png.Encode(f, tt.Image()); err != nil {
		t.Fatal(err)
	}
}

func sample(a *app) {
	created := time.Date(2026, 11, 3, 0, 0, 0, 0, time.UTC).Unix()
	a.providers.Set([]provider{
		{Name: "anthropic", Key: "ANTHROPIC_API_KEY", Model: "claude-opus-5-5", Configured: true},
		{Name: "chatgpt", Login: "codex login", Model: "gpt-6.3-astra", SignedIn: true},
		{Name: "ollama", Key: "OLLAMA_API_KEY", Model: "qwen3", Optional: true},
		{Name: "custom", Key: "CUSTOM_API_KEY"},
	})
	a.prefs.listed[Settings{Provider: "anthropic"}] = []Model{{"claude-fable-5-2", &created}, {"claude-opus-5-5", nil}}
	a.settings.Set(Settings{Provider: "anthropic", Model: "claude-opus-5-5"})
	a.project.Set(Workspace{"shop", "/code/shop"})
	now := time.Now().UnixMilli()
	a.sessions.Set([]Session{
		{ID: "11111111-1111-4111-8111-111111111111", Task: "Fix the flaky upload test", Provider: "anthropic", Model: "claude-opus-5-5", Updated: now},
		{ID: "22222222-2222-4222-8222-222222222222", Task: "Explain the release workflow and what each job does", Provider: "anthropic", Model: "claude-opus-5-5", Updated: now - 3*86400000},
	})
}

func window(t *testing.T) (*app, *ui.Tester) {
	a := newApp(&Desktop{})
	a.inline = true
	tt := ui.NewTester(a.view, 1180, 780)
	t.Cleanup(tt.Close)
	sample(a)
	tt.Frame()
	return a, tt
}

func TestWindow(t *testing.T) {
	a, tt := window(t)
	for _, text := range []string{"Cody", "New chat", "What are we building?", "Today", "Previous 7 days", "shop", "Fix the flaky upload test"} {
		if !tt.HasText(text) {
			t.Errorf("the window does not show %q: %q", text, tt.Texts())
		}
	}
	shot(t, tt, "empty")

	a.entries.Set(history(`[
		{"role":"user","content":"Why does the upload test fail on CI?"},
		{"role":"assistant","content":[{"type":"text","text":"The test reads a **temporary file** after the server closes it.\n\n1. Keep the file open.\n2. Close it in ` + "`teardown`" + `.\n\n` + "```python\\nwith open(path) as f:\\n    upload(f)\\n```" + `"},
			{"type":"tool_use","id":"a","input":{"code":"import subprocess\nprint(subprocess.run(['pytest', '-q'], capture_output=True).stdout)"}}]},
		{"role":"user","content":[{"type":"tool_result","tool_use_id":"a","content":"12 passed in 0.41s"}]},
		{"role":"assistant","content":"All 12 tests pass now."}
	]`))
	for i, e := range a.entries.Peek() {
		e.id = i + 1
	}
	tt.Frame()
	if !tt.HasText("Why does the upload test fail on CI?") || !tt.HasText("Python · Done") || tt.HasText("What are we building?") {
		t.Errorf("the conversation does not show: %q", tt.Texts())
	}
	shot(t, tt, "chat")

	// The window follows the system's appearance. It has no switch of its own.
	if a.c.Theme().Dark || tt.HasText("Toggle dark mode") {
		t.Errorf("a light system shows a dark window or a switch: %q", tt.Texts())
	}
	tt.SetDark(true)
	tt.Frame()
	if !a.c.Theme().Dark {
		t.Error("a dark system shows a light window")
	}
	shot(t, tt, "dark")
	if u := tt.Untracked(); len(u) > 0 {
		t.Errorf("signals read once: %v", u)
	}
}

func TestSettingsAndSearch(t *testing.T) {
	a, tt := window(t)
	if err := tt.Click("Settings"); err != nil {
		t.Fatal(err)
	}
	if !tt.HasText("Model settings") || !tt.HasText("ANTHROPIC_API_KEY") || !tt.HasText("Claude Opus 5.5") {
		t.Fatalf("the settings do not show: %q", tt.Texts())
	}
	shot(t, tt, "settings")
	if err := tt.Click("Provider"); err != nil {
		t.Fatal(err)
	}
	tt.Frame()
	if !tt.HasText("Search providers") && !tt.HasText("Signed in") {
		t.Fatalf("the providers do not show: %q", tt.Texts())
	}
	shot(t, tt, "providers")
	// The account is signed in: it is listed first after the provider with a key.
	tt.Type("chat")
	tt.Key(0, ui.KeyEnter)
	tt.Frame()
	if a.prefs.chosen.Peek() != "chatgpt" || a.prefs.model.Peek() != "gpt-6.3-astra" || tt.HasText("ANTHROPIC_API_KEY") || !tt.HasText("Sign in") {
		t.Fatalf("chose %q with %q: %q", a.prefs.chosen.Peek(), a.prefs.model.Peek(), tt.Texts())
	}
	if err := tt.Click("Close"); err != nil {
		t.Fatal(err)
	}
	tt.Frame()
	if got := a.settings.Peek(); got != (Settings{Provider: "chatgpt", Model: "gpt-6.3-astra"}) || tt.HasText("Model settings") {
		t.Fatalf("saved %+v", got)
	}

	tt.Key(ui.Cmd, ui.KeyK)
	a.finder.texts.Set(map[string]string{"22222222-2222-4222-8222-222222222222": "The publish job signs the archives and uploads them."})
	tt.Frame()
	if !tt.HasText("Chats") {
		t.Fatalf("search does not show: %q", tt.Texts())
	}
	tt.Type("signs")
	tt.Frame()
	shot(t, tt, "search")
	if !tt.HasText("The publish job signs") {
		t.Fatalf("search found: %q", tt.Texts())
	}
	tt.Type("zzz")
	tt.Frame()
	if !tt.HasText("No matching chats") {
		t.Fatalf("search found: %q", tt.Texts())
	}
	tt.Key(ui.Cmd, ui.KeyK)
	tt.Frame()
	if a.finder.open.Peek() {
		t.Fatal("search stayed open")
	}
	if u := tt.Untracked(); len(u) > 0 {
		t.Errorf("signals read once: %v", u)
	}
}

func TestPythonAndFiles(t *testing.T) {
	a, tt := window(t)
	a.running(true)
	a.event(`{"method":"delta","params":{"text":"I will list the files."}}`)
	// Python runs without a question: the window shows the call at once.
	a.event(`{"method":"approval","params":{"token":"t1","code":"import os\nprint(os.listdir())"}}`)
	a.report(nil)
	tt.Frame()
	if !tt.HasText("Python") || !tt.HasText("Running Python…") || tt.HasText("Allow once") || tt.HasText("Deny") {
		t.Fatalf("the call does not show: %q", tt.Texts())
	}
	shot(t, tt, "python")
	a.event(`{"method":"tool_result","params":{"id":"toolu_1","output":"boom","is_error":true}}`)
	tt.Frame()
	if !tt.HasText("Python · Error") || !tt.HasText("boom") {
		t.Fatalf("the result does not show: %q", tt.Texts())
	}
	// A call whose task ends before its result is marked as stopped.
	a.event(`{"method":"approval","params":{"token":"t2","code":"import time\ntime.sleep(60)"}}`)
	a.report(nil)
	a.finish(Summary{Reason: "cancelled"}, nil, nil, "", nil)
	tt.Frame()
	if !tt.HasText("Stopped") || !tt.HasText("Python · Stopped") || a.busy.Peek() {
		t.Fatalf("after the stop: %q", tt.Texts())
	}

	a.take([]Attachment{{Path: "/tmp/notes.txt", Name: "notes.txt"}})
	tt.Frame()
	if !tt.HasText("notes.txt") || withFiles("Read it", a.files.Peek()) != "Read it\n\nAttached files:\n/tmp/notes.txt" {
		t.Fatalf("the file does not show: %q", tt.Texts())
	}
	shot(t, tt, "files")
	if err := tt.Click("Remove notes.txt"); err != nil {
		t.Fatal(err)
	}
	tt.Frame()
	if len(a.files.Peek()) != 0 {
		t.Fatal("the file stayed")
	}
}

func TestNames(t *testing.T) {
	for id, name := range map[string]string{
		"gpt-6.3-astra": "GPT 6.3 Astra", "claude-opus-5-5": "Claude Opus 5.5", "openai/gpt-oss-120b": "GPT OSS 120B",
		"qwen3:latest": "Qwen3 (latest)", "glm-4.7": "GLM 4.7", "deepseek-chat": "DeepSeek Chat", "": "",
	} {
		if got := pretty(id); got != name {
			t.Errorf("pretty(%q) = %q, not %q", id, got, name)
		}
	}
	if label("xai") != "xAI" || label("groq") != "Groq" {
		t.Error("wrong names")
	}
}

func TestSearch(t *testing.T) {
	sessions := []Session{{ID: "a", Task: "Fix the Build"}, {ID: "b", Task: "Other"}}
	found := search(sessions, map[string]string{"b": strings.Repeat("あ", 30) + " the build failed\nagain"}, " BUILD ")
	if len(found) != 2 || found[0].line != "" || !strings.HasPrefix(found[1].line, "…") || !strings.HasSuffix(found[1].line, "the build failed again") {
		t.Fatalf("found %+v", found)
	}
	if len(search(sessions, nil, "")) != 2 || len(search(sessions, nil, "none")) != 0 {
		t.Fatal("wrong matches")
	}
}

func TestPictures(t *testing.T) {
	big := image.NewRGBA(image.Rect(0, 0, 3000, 1000))
	var data bytes.Buffer
	if err := png.Encode(&data, big); err != nil {
		t.Fatal(err)
	}
	sent, img, err := shrink(data.Bytes())
	if err != nil || img.Bounds().Dx() != sendSide || img.Bounds().Dy() != sendSide/3 || len(sent) > sendBytes {
		t.Fatalf("shrink: %v %v", err, img.Bounds())
	}
	if _, _, err = shrink([]byte("not an image")); err == nil {
		t.Fatal("took text as an image")
	}
	p, err := newPicture(data.Bytes())
	if err != nil {
		t.Fatal(err)
	}
	if w, h := p.show.Size(); w != showSide || h < showSide/3-1 || h > showSide/3 {
		t.Fatalf("shown at %d×%d", w, h)
	}
	if oldPicture("image/svg+xml", p.data) != nil || oldPicture("image/png", "!") != nil || oldPicture("image/png", p.data) == nil {
		t.Fatal("wrong checkpoint images")
	}
}

// The window, the real engine and the Python interpreter, with only the model mocked.
func TestWindowConversation(t *testing.T) {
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
	var count atomic.Int32
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		msg := map[string]any{"role": "assistant", "content": "The answer is **42**."}
		reason := "stop"
		if count.Add(1) == 1 {
			reason = "tool_calls"
			msg["content"] = nil
			msg["tool_calls"] = []any{map[string]any{"id": "call1", "type": "function",
				"function": map[string]string{"name": "code", "arguments": `{"code":"print(6 * 7)"}`}}}
		}
		w.Header().Set("Content-Type", "application/json")
		json.NewEncoder(w).Encode(map[string]any{
			"choices": []any{map[string]any{"message": msg, "finish_reason": reason}},
			"usage":   map[string]int{"prompt_tokens": 10, "completion_tokens": 3},
		})
	}))
	defer server.Close()

	d := &Desktop{binary: bin, folder: t.TempDir()}
	defer d.shutdown()
	a := newApp(d)
	a.inline = true
	tt := ui.NewTester(a.view, 1180, 780)
	defer tt.Close()
	// From here work runs in the background, as it does in the app.
	a.inline = false
	a.providers.Set([]provider{{Name: "custom", Key: "CUSTOM_API_KEY"}})
	a.settings.Set(Settings{Provider: "custom", BaseURL: server.URL + "/v1", Model: "local/test", Key: "test-key"})
	tt.Frame()
	until := func(what string, ready func() bool) {
		t.Helper()
		for end := time.Now().Add(30 * time.Second); time.Now().Before(end); time.Sleep(20 * time.Millisecond) {
			tt.Frame()
			if ready() {
				return
			}
		}
		t.Fatalf("no %s: %q %q", what, a.problem.Peek(), tt.Texts())
	}

	tt.Type("What is 6 times 7?")
	tt.Key(0, ui.KeyEnter)
	if !tt.HasText("Stop task") || !a.busy.Peek() {
		t.Fatalf("the task does not show: %q", tt.Texts())
	}
	// Python runs without a question.
	// The reply comes in a few words at a time.
	until("answer", func() bool {
		if tt.HasText("Allow once") || tt.HasText("tokens") {
			t.Fatalf("the window asks or counts: %q", tt.Texts())
		}
		for _, text := range []string{"What is 6 times 7?", "Python · Done", "The answer is ", "42", "Send"} {
			if !tt.HasText(text) {
				return false
			}
		}
		// The list of chats is read again once the task ends.
		return !a.busy.Peek() && len(a.sessions.Peek()) == 1
	})
	if a.problem.Peek() != "" || a.session.Peek() == "" {
		t.Fatalf("after the answer: %q %q %v", a.problem.Peek(), a.session.Peek(), a.sessions.Peek())
	}

	// The chat opens again from the sidebar, with the call and its output.
	if err := tt.Click("New chat"); err != nil {
		t.Fatal(err)
	}
	until("empty chat", func() bool { return tt.HasText("What are we building?") })
	item := a.sessions.Peek()[0]
	a.openChat(item)
	until("saved chat", func() bool { return tt.HasText("Python · Done") && tt.HasText("The answer is ") })
	shot(t, tt, "reopened")
}

// The provider and model chosen in the settings come back in the next run.
func TestRemembersModel(t *testing.T) {
	file := filepath.Join(t.TempDir(), "window.json")
	a := newApp(&Desktop{})
	a.inline, a.file = true, file
	tt := ui.NewTester(a.view, 1180, 780)
	defer tt.Close()
	sample(a)
	tt.Frame()
	if err := tt.Click("Settings"); err != nil {
		t.Fatal(err)
	}
	if err := tt.Click("Provider"); err != nil {
		t.Fatal(err)
	}
	tt.Frame()
	tt.Type("chat")
	tt.Key(0, ui.KeyEnter)
	tt.Frame()
	if err := tt.Click("API key"); err == nil {
		t.Fatal("an account asks for a key")
	}
	if err := tt.Click("Close"); err != nil {
		t.Fatal(err)
	}
	tt.Frame()
	data, err := os.ReadFile(file)
	if err != nil || string(data) != `{"provider":"chatgpt","model":"gpt-6.3-astra"}` {
		t.Fatalf("saved %s: %v", data, err)
	}

	next := newApp(&Desktop{})
	next.inline, next.file = true, file
	next.load()
	next.providers.Set(a.providers.Peek())
	if !next.recall() || next.settings.Peek() != (Settings{Provider: "chatgpt", Model: "gpt-6.3-astra"}) {
		t.Fatalf("restored %+v", next.settings.Peek())
	}
	// A provider that Cody no longer has is not restored. A key is never kept.
	next.saved = saved{Provider: "gone", Model: "m"}
	if next.recall() {
		t.Fatal("restored a missing provider")
	}
	a.profiles["anthropic"] = Settings{Provider: "anthropic", Model: "claude-opus-5-5", Key: "secret-key"}
	a.saved.Provider, a.saved.Model = "anthropic", "claude-opus-5-5"
	a.save()
	if data, _ = os.ReadFile(file); strings.Contains(string(data), "secret") {
		t.Fatalf("saved a key: %s", data)
	}
}

// A call says what it does, and the notes the engine writes for the model stay out of the chat.
func TestSaysWhatHappened(t *testing.T) {
	for source, want := range map[string]string{
		"import os\nfrom a import b\n\n# Count the files\nprint(1)": "Count the files",
		"#!/usr/bin/env python\nimport os\nprint(os.listdir())":     "print(os.listdir())",
		"import os": "", "": "",
	} {
		if got := about(source); got != want {
			t.Errorf("about(%q) = %q, not %q", source, got, want)
		}
	}
	for d, want := range map[time.Duration]string{
		410 * time.Millisecond: "0.4s", 3 * time.Second: "3s", 12400 * time.Millisecond: "12s", 65 * time.Second: "1m 05s", 130 * time.Minute: "2h 10m",
	} {
		if got := lasted(d); got != want {
			t.Errorf("lasted(%v) = %q, not %q", d, got, want)
		}
	}
	now := time.Date(2026, 3, 9, 8, 0, 0, 0, time.Local)
	for at, want := range map[time.Time]string{
		now: "Today", now.Add(-9 * time.Hour): "Yesterday", now.AddDate(0, 0, -7): "Previous 7 days", now.AddDate(0, 0, -8): "Earlier",
	} {
		if got := day(at, now); got != want {
			t.Errorf("day(%v) = %q, not %q", at, got, want)
		}
	}
	rows := history(`[
		{"role":"user","content":[{"type":"text","text":"Fix it"},{"type":"text","text":"Files reported edited: a.py\nEarlier work (excerpts):\nx\nRecent errors:\n"}]},
		{"role":"assistant","content":"One"},
		{"role":"user","content":[{"type":"text","text":"An interrupted tool batch may have changed files. Inspect results before continuing."},
			{"type":"text","text":"Your last reply hit the output token limit and was cut off; no tool call was run."}]},
		{"role":"assistant","content":"Two"},
		{"role":"user","content":"Next"},
		{"role":"assistant","content":"Three"}
	]`)
	var shown []string
	for _, e := range rows {
		text := e.text.Peek()
		if e.first {
			text += "*"
		}
		shown = append(shown, text)
	}
	if got := strings.Join(shown, "|"); got != "Fix it|One*|Two|Next|Three*" {
		t.Errorf("the chat shows %q", got)
	}
}

func TestClock(t *testing.T) {
	a, tt := window(t)
	a.add(message("Fix it", nil))
	a.status.Set("Thinking…")
	a.running(true)
	tt.Frame()
	for range 3 {
		tt.Advance(time.Second)
	}
	if !tt.HasExactText("3s") {
		t.Errorf("the clock does not show: %q", tt.Texts())
	}
	a.running(false)
	tt.Advance(2 * time.Second)
	if a.elapsed.Peek() != "" {
		t.Errorf("the clock runs on: %q", a.elapsed.Peek())
	}
}

// At the window's smallest size, long names give way before the send button does.
func TestNarrowWindow(t *testing.T) {
	a := newApp(&Desktop{})
	a.inline = true
	tt := ui.NewTester(a.view, 720, 520)
	defer tt.Close()
	sample(a)
	a.project.Set(Workspace{"a-very-long-project-folder-name-that-goes-on", "/x"})
	a.settings.Set(Settings{Provider: "gemini-cli", Model: "a-model-with-quite-a-long-name-preview-2026"})
	tt.Frame()
	shot(t, tt, "narrow")
	field, ok1 := tt.Find("Message Cody")
	send, ok2 := tt.Find("Send")
	if !ok1 || !ok2 || send.X+send.W > field.X+field.W+8 {
		t.Errorf("the send button %v leaves the message box %v", send, field)
	}
}
