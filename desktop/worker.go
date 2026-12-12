package main

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"strings"
	"sync/atomic"
	"time"
)

var errBusy = errors.New("Finish or stop the current task first")

type Settings struct {
	Provider string `json:"provider"`
	Model    string `json:"model"`
	BaseURL  string `json:"baseURL"`
	Key      string `json:"key"`
	Session  string `json:"session"`
}

type Summary struct {
	Session string `json:"session_id"`
	Reason  string `json:"exit_reason"`
	Message string `json:"final_message"`
	// Error is what the provider said when the reason is api_error.
	Error string `json:"error"`
	Input   int64  `json:"input_tokens"`
	Output  int64  `json:"output_tokens"`
	Read    int64  `json:"cache_read_input_tokens"`
	Write   int64  `json:"cache_creation_input_tokens"`
}

type worker struct {
	cmd     *exec.Cmd
	in      io.WriteCloser
	replies *bufio.Scanner
	// The engine rejects steering while it waits for an approval.
	approving atomic.Bool
	notes     int
}

// Never take executable names, additional flags, or environment variable names
// from the page. Credentials only enter the agent's environment.
func (d *Desktop) engine(s Settings, args ...string) (*exec.Cmd, provider, error) {
	list, err := d.Providers()
	if err != nil {
		return nil, provider{}, err
	}
	var p provider
	for _, entry := range list {
		if entry.Name == s.Provider {
			p = entry
			break
		}
	}
	if p.Name == "" {
		return nil, p, errors.New("Choose a provider")
	}
	if p.Login != "" && (s.Key != "" || s.BaseURL != "") {
		return nil, p, errors.New("Account providers use their own sign-in")
	}
	if s.Key == "" && !p.Optional && !p.Configured {
		return nil, p, fmt.Errorf("Set %s or enter an API key", p.Key)
	}
	args = append(args, "--provider", p.Name)
	if p.Name == "custom" {
		if s.BaseURL == "" {
			return nil, p, errors.New("Enter a custom API base URL")
		}
		args = append(args, "--base-url", s.BaseURL)
	}
	cmd := command(d.binary, args...)
	cmd.Env = os.Environ()
	if s.Key != "" || p.Name == "custom" {
		// Never send an inherited key to a URL supplied by the page.
		cmd.Env = append(cmd.Env, p.Key+"="+s.Key)
	}
	return cmd, p, nil
}

// Accounts names the account providers whose official client is installed
// and signed in, so they work without a visit to the settings.
func (d *Desktop) Accounts() []string {
	names := []string{}
	if _, err := d.Providers(); err != nil {
		return names
	}
	cmd := command(d.binary, "--accounts-json")
	stop := time.AfterFunc(20*time.Second, func() {
		if cmd.Process != nil {
			cmd.Process.Kill()
		}
	})
	defer stop.Stop()
	if data, err := cmd.Output(); err == nil {
		json.Unmarshal(data, &names)
	}
	return names
}

type Model struct {
	ID      string `json:"id"`
	Created *int64 `json:"created"`
}

// Models lists a provider's chat models, newest first. Accounts list none.
func (d *Desktop) Models(s Settings) ([]Model, error) {
	cmd, p, err := d.engine(s, "--models-json")
	list := []Model{}
	if err == nil {
		var data []byte
		if data, err = cmd.Output(); err == nil {
			err = json.Unmarshal(data, &list)
		}
	}
	if err == nil && (len(list) > 0 || p.Login != "") {
		return list, nil
	}
	// Without a working key, a public catalogue still names the provider's models.
	if p.Name != "" && p.Login == "" {
		if list = d.catalog.list(p.Name); len(list) > 0 {
			return list, nil
		}
	}
	return nil, errors.New("Could not list models. Enter a model ID.")
}

func (d *Desktop) start(s Settings) (*worker, error) {
	args := []string{"--rpc", "--stream", "--ask"}
	if s.Session != "" {
		if !validID(s.Session) {
			return nil, errors.New("Invalid session ID")
		}
		args = append(args, "--session", s.Session)
	}
	cmd, p, err := d.engine(s, args...)
	if err != nil {
		return nil, err
	}
	if s.Model == "" {
		s.Model = p.Model
	}
	if strings.TrimSpace(s.Model) == "" {
		return nil, errors.New("Enter a model ID")
	}
	cmd.Args = append(cmd.Args, "--model", s.Model)
	cmd.Dir = d.folder
	in, err := cmd.StdinPipe()
	if err != nil {
		return nil, err
	}
	out, err := cmd.StdoutPipe()
	if err != nil {
		in.Close()
		return nil, err
	}
	if err = cmd.Start(); err != nil {
		in.Close()
		out.Close()
		return nil, err
	}
	scan := bufio.NewScanner(out)
	scan.Buffer(nil, 32<<20)
	return &worker{cmd: cmd, in: in, replies: scan}, nil
}

// The prompt has ID 1. Steering notes have IDs from 2, so the page can tell
// which notes the engine accepted.
func (w *worker) send(method string, params any) error {
	req := map[string]any{"jsonrpc": "2.0", "method": method, "params": params}
	switch method {
	case "prompt":
		req["id"] = 1
	case "steer":
		w.notes++
		req["id"] = w.notes + 1
	}
	return json.NewEncoder(w.in).Encode(req)
}

func (w *worker) read(events func(string) error) (Summary, error) {
	for w.replies.Scan() {
		var msg struct {
			ID     json.RawMessage `json:"id"`
			Method string          `json:"method"`
			Result json.RawMessage `json:"result"`
			Error  *struct {
				Message string `json:"message"`
			} `json:"error"`
		}
		if err := json.Unmarshal(w.replies.Bytes(), &msg); err != nil {
			return Summary{}, err
		}
		var id int
		_ = json.Unmarshal(msg.ID, &id)
		switch {
		case msg.Method != "":
			if msg.Method == "approval" {
				w.approving.Store(true)
			}
			if err := events(w.replies.Text()); err != nil {
				return Summary{}, err
			}
		case id > 1:
			note, _ := json.Marshal(map[string]any{"method": "steer", "params": map[string]any{"id": id, "accepted": msg.Error == nil}})
			if err := events(string(note)); err != nil {
				return Summary{}, err
			}
		case msg.Error != nil:
			return Summary{}, errors.New(msg.Error.Message)
		case msg.Result != nil:
			var result Summary
			err := json.Unmarshal(msg.Result, &result)
			return result, err
		}
	}
	if err := w.replies.Err(); err != nil {
		return Summary{}, err
	}
	return Summary{}, errors.New("Cody stopped before completing the task")
}

// One reader owns stdout for the whole prompt. Keep the lock free so approvals
// and cancellation can reach the agent while a model or Python call is pending.
func (d *Desktop) prompt(ctx context.Context, s Settings, text string, images []string, events func(string) error) (Summary, error) {
	if strings.TrimSpace(text) == "" {
		return Summary{}, errors.New("Enter a task")
	}
	d.mu.Lock()
	if d.busy {
		d.mu.Unlock()
		return Summary{}, errBusy
	}
	if d.folder == "" {
		d.mu.Unlock()
		return Summary{}, errors.New("Open a project first")
	}
	if d.agent == nil {
		w, err := d.start(s)
		if err != nil {
			d.mu.Unlock()
			return Summary{}, err
		}
		d.agent = w
	}
	w := d.agent
	d.busy = true
	err := w.send("prompt", map[string]any{"text": text, "images": images})
	d.mu.Unlock()
	closed := make(chan struct{})
	stop := context.AfterFunc(ctx, func() {
		defer close(closed)
		d.mu.Lock()
		defer d.mu.Unlock()
		if d.agent == w && d.busy {
			d.closeWorker()
		}
	})
	var result Summary
	if err == nil {
		result, err = w.read(events)
	}
	if !stop() {
		// A late cancellation must not close the next prompt's interpreter.
		<-closed
	}
	d.mu.Lock()
	defer d.mu.Unlock()
	d.busy = false
	if err != nil || result.Reason != "done" {
		d.closeWorker()
	}
	return result, err
}

func (d *Desktop) Approve(token string, allow bool) error {
	d.mu.Lock()
	defer d.mu.Unlock()
	if d.agent == nil || !d.busy {
		return errors.New("No active task")
	}
	d.agent.approving.Store(false)
	return d.agent.send("approve", map[string]any{"token": token, "allow": allow})
}

// Steer adds a note to the active task. The engine reads it at the next action
// boundary. The result is the note's ID, which a later "steer" event confirms.
// Images are base64. The engine checks that each is a real image.
func (d *Desktop) Steer(text string, images []string) (int, error) {
	if strings.TrimSpace(text) == "" {
		return 0, errors.New("Enter a note")
	}
	d.mu.Lock()
	defer d.mu.Unlock()
	if d.agent == nil || !d.busy {
		return 0, errors.New("No active task")
	}
	if d.agent.approving.Load() {
		return 0, errors.New("Allow or deny the Python call first")
	}
	if err := d.agent.send("steer", map[string]any{"text": text, "images": images}); err != nil {
		return 0, err
	}
	return d.agent.notes + 1, nil
}

func (d *Desktop) Cancel() error {
	d.mu.Lock()
	defer d.mu.Unlock()
	if d.agent == nil || !d.busy {
		return nil
	}
	return d.agent.send("cancel", nil)
}

func (d *Desktop) Reset() error {
	d.mu.Lock()
	defer d.mu.Unlock()
	if d.busy {
		return errBusy
	}
	d.closeWorker()
	return nil
}

func (d *Desktop) shutdown() {
	d.mu.Lock()
	defer d.mu.Unlock()
	d.closeWorker()
}

// Caller holds mu. Closing stdin releases the session lock and lets the
// engine reap its interpreter. Bound shutdown even if the API is offline.
func (d *Desktop) closeWorker() {
	if d.agent == nil {
		return
	}
	w := d.agent
	d.agent = nil
	if d.busy {
		_ = w.send("cancel", nil)
	}
	w.in.Close()
	timer := time.AfterFunc(2*time.Second, func() { _ = w.cmd.Process.Kill() })
	_ = w.cmd.Wait()
	timer.Stop()
}
