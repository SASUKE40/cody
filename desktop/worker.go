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
	Staged   bool   `json:"staged"`
	Phased   bool   `json:"phased"`
}

type StageUsage struct {
	Stage   string   `json:"stage"`
	Elapsed float64  `json:"elapsed_secs"`
	Input   int64    `json:"input_tokens"`
	Read    int64    `json:"cache_read_input_tokens"`
	Write   int64    `json:"cache_creation_input_tokens"`
	Output  int64    `json:"output_tokens"`
	Cost    *float64 `json:"cost_usd"`
}

type Summary struct {
	Session string       `json:"session_id"`
	Reason  string       `json:"exit_reason"`
	Message string       `json:"final_message"`
	Input   int64        `json:"input_tokens"`
	Output  int64        `json:"output_tokens"`
	Read    int64        `json:"cache_read_input_tokens"`
	Write   int64        `json:"cache_creation_input_tokens"`
	Stages  []StageUsage `json:"stages,omitempty"`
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
func (d *Desktop) start(s Settings) (*worker, error) {
	list, err := d.Providers()
	if err != nil {
		return nil, err
	}
	var p provider
	for _, entry := range list {
		if entry.Name == s.Provider {
			p = entry
			break
		}
	}
	if p.Name == "" {
		return nil, errors.New("Choose a provider")
	}
	if s.Key == "" && !p.Optional && !p.Configured {
		return nil, fmt.Errorf("Set %s or enter an API key", p.Key)
	}
	if s.Model == "" {
		s.Model = p.Model
	}
	if strings.TrimSpace(s.Model) == "" {
		return nil, errors.New("Enter a model ID")
	}
	args := []string{"--rpc", "--stream", "--ask", "--provider", p.Name, "--model", s.Model}
	if s.Staged {
		args = append(args, "--staged")
	}
	if s.Phased {
		args = append(args, "--phased")
	}
	if p.Name == "custom" {
		if s.BaseURL == "" {
			return nil, errors.New("Enter a custom API base URL")
		}
		args = append(args, "--base-url", s.BaseURL)
	}
	if s.Session != "" {
		if !validID(s.Session) {
			return nil, errors.New("Invalid session ID")
		}
		args = append(args, "--session", s.Session)
	}
	cmd := command(d.binary, args...)
	cmd.Dir = d.folder
	cmd.Env = os.Environ()
	if s.Key != "" || p.Name == "custom" {
		// Never send an inherited key to a URL supplied by the page.
		cmd.Env = append(cmd.Env, p.Key+"="+s.Key)
	}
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
func (d *Desktop) prompt(ctx context.Context, s Settings, text string, events func(string) error) (Summary, error) {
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
	err := w.send("prompt", map[string]string{"text": text})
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
func (d *Desktop) Steer(text string) (int, error) {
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
	if err := d.agent.send("steer", map[string]string{"text": text}); err != nil {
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
