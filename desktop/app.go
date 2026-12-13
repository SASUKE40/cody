package main

// The window's state and what its controls do. The view in view.go shows it.

import (
	"context"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"sync"

	"github.com/egoist/mygo"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/markdown"
)

// The kinds of rows in a conversation.
const (
	asked = iota
	answered
	python
	remark
	// The live row says what Cody does now. It is last while a task runs.
	live
)

// The states of a Python call.
const (
	waiting = iota
	runningCode
	finished
	failed
	denied
)

// An entry is a row of the conversation. What changes of it is in signals.
type entry struct {
	id   int
	kind int
	// text is the message, the reply's Markdown, the code or the remark.
	text *ui.Signal[string]
	// done is false while a reply is still written.
	done     *ui.Signal[bool]
	pictures []*ui.Bitmap
	// A Python call's result, its state and whether its panel is open.
	output *ui.Signal[string]
	state  *ui.Signal[int]
	open   *ui.Signal[bool]
	token  string
}

// An attached item goes with the next message: an image with its bytes, or
// any other file by its path, for Cody to read.
type attached struct {
	id         int
	path, name string
	*picture
}

// A steering note the engine has not accepted yet.
type steered struct {
	text  string
	said  *entry
	files []*attached
}

// saved is what the window keeps between runs.
type saved struct {
	// Theme is "light", "dark" or empty to follow the system.
	Theme string `json:"theme,omitempty"`
	// Closed says the sidebar is closed.
	Closed bool `json:"closed,omitempty"`
}

type app struct {
	d   *Desktop
	win *mygo.Window
	c   *ui.Context
	// inline runs background work at once, for tests.
	inline bool
	md     markdown.Options
	saved  saved
	next   int

	project   *ui.Signal[Workspace]
	sessions  *ui.Signal[[]Session]
	providers *ui.Signal[[]provider]
	settings  *ui.Signal[Settings]
	// profiles keeps what was entered for each provider, in memory only.
	profiles map[string]Settings
	session  *ui.Signal[string]
	entries  *ui.Signal[[]*entry]
	status   *ui.Signal[string]
	problem  *ui.Signal[string]
	usage    *ui.Signal[string]
	draft    *ui.Signal[string]
	files    *ui.Signal[[]*attached]
	side     *ui.Signal[bool]
	update   *ui.Signal[string]
	// busy while a task runs, approving while a Python call waits for an
	// answer, stopping once Stop was pressed.
	busy, approving, stopping *ui.Signal[bool]

	// The reply and the Python call the engine is writing now.
	reply, call *entry
	notes       map[int]steered
	answers     map[int]bool
	list        *ui.ListElement[*entry, int]
	prompt      ui.Element

	prefs  prefs
	finder finder
}

func newApp(d *Desktop) *app {
	a := &app{
		d:         d,
		project:   ui.NewSignal(d.Workspace()),
		sessions:  ui.NewSignalFunc[[]Session](nil, nil),
		providers: ui.NewSignalFunc[[]provider](nil, nil),
		settings:  ui.NewSignal(Settings{}),
		profiles:  map[string]Settings{},
		session:   ui.NewSignal(""),
		entries:   ui.NewSignalFunc[[]*entry](nil, nil),
		status:    ui.NewSignal(""),
		problem:   ui.NewSignal(""),
		usage:     ui.NewSignal(""),
		draft:     ui.NewSignal(""),
		files:     ui.NewSignalFunc[[]*attached](nil, nil),
		side:      ui.NewSignal(true),
		update:    ui.NewSignal(""),
		busy:      ui.NewSignal(false),
		approving: ui.NewSignal(false),
		stopping:  ui.NewSignal(false),
		notes:     map[int]steered{},
		answers:   map[int]bool{},
	}
	a.md = markdown.Options{PreserveLineBreaks: true, Theme: &markdown.Theme{
		FontSize: 14.5, LineHeight: 1.65, Link: blue, CodeFont: mono,
	}}
	a.prefs.init()
	a.finder.init()
	return a
}

// later runs work off the main thread, then done on it.
func (a *app) later(work, done func()) {
	if a.inline {
		work()
		done()
		return
	}
	c := a.c
	go func() {
		work()
		c.Post(done)
	}()
}

func (a *app) report(err any) {
	switch err := err.(type) {
	case nil:
		a.problem.Set("")
	case error:
		a.problem.Set(err.Error())
	default:
		a.problem.Set(fmt.Sprint(err))
	}
}

func (a *app) provider(name string) (provider, bool) {
	for _, p := range a.providers.Peek() {
		if p.Name == name {
			return p, true
		}
	}
	return provider{}, false
}

func savedPath() string {
	dir, err := mygo.App.Path(mygo.PathUserData)
	if err != nil {
		return ""
	}
	return filepath.Join(dir, "window.json")
}

func (a *app) load() {
	if data, err := os.ReadFile(savedPath()); err == nil {
		_ = json.Unmarshal(data, &a.saved)
	}
	a.side.Set(!a.saved.Closed)
}

func (a *app) save() {
	if a.inline {
		return
	}
	if data, err := json.Marshal(a.saved); err == nil {
		_ = os.WriteFile(savedPath(), data, 0o600)
	}
}

// look gives the window the saved theme, or the system's.
func (a *app) look() {
	switch a.saved.Theme {
	case "light":
		a.c.SetTheme(lightTheme)
	case "dark":
		a.c.SetTheme(darkTheme)
	default:
		a.c.SetTheme(nil)
		a.c.SetThemes(lightTheme, darkTheme)
	}
	if !a.inline {
		// Keep the window buttons and the system's dialogs in the same appearance.
		a.d.SetTheme(a.saved.Theme)
	}
}

func (a *app) toggleTheme() {
	a.saved.Theme = "dark"
	if a.c.Theme().Dark {
		a.saved.Theme = "light"
	}
	a.look()
	a.save()
}

func (a *app) toggleSide() {
	a.side.Set(!a.side.Peek())
	a.saved.Closed = !a.side.Peek()
	a.save()
}

func (a *app) add(e *entry) *entry {
	a.next++
	e.id = a.next
	a.entries.Update(func(list []*entry) []*entry { return append(slices.Clone(list), e) })
	return e
}

func (a *app) remove(e *entry) {
	a.entries.Update(func(list []*entry) []*entry {
		return slices.DeleteFunc(slices.Clone(list), func(other *entry) bool { return other == e })
	})
}

// bottom shows the end of the conversation.
func (a *app) bottom() {
	if a.list != nil && a.list.Valid() {
		a.list.ScrollToEnd()
	}
}

func (a *app) focus() {
	if a.prompt.Valid() {
		a.prompt.Focus()
	}
}

// The message as Cody reads it: attached files are named by path.
func withFiles(text string, files []*attached) string {
	var paths []string
	for _, f := range files {
		if f.path != "" {
			paths = append(paths, f.path)
		}
	}
	if len(paths) == 0 {
		return text
	}
	return text + "\n\nAttached files:\n" + strings.Join(paths, "\n")
}

func images(files []*attached) []string {
	list := []string{}
	for _, f := range files {
		if f.picture != nil {
			list = append(list, f.data)
		}
	}
	return list
}

func message(text string, files []*attached) *entry {
	e := &entry{kind: asked, text: ui.NewSignal(withFiles(text, files))}
	for _, f := range files {
		if f.picture != nil {
			e.pictures = append(e.pictures, f.show)
		}
	}
	return e
}

func reply(text string, done bool) *entry {
	return &entry{kind: answered, text: ui.NewSignal(text), done: ui.NewSignal(done)}
}

// Make control and bidirectional override characters visible during review.
var hidden = regexp.MustCompile(`[\x{0000}-\x{0008}\x{000b}-\x{001f}\x{007f}-\x{009f}\x{061c}\x{200b}-\x{200f}\x{202a}-\x{202e}\x{2066}-\x{2069}\x{feff}]`)

func newCall(source string, open bool, state int) *entry {
	shown := hidden.ReplaceAllStringFunc(source, func(c string) string { return fmt.Sprintf("\\u%04x", []rune(c)[0]) })
	return &entry{kind: python, text: ui.NewSignal(shown), output: ui.NewSignal(""), state: ui.NewSignal(state), open: ui.NewSignal(open)}
}

func (e *entry) result(text string, bad bool) {
	if e == nil {
		return
	}
	e.output.Set(text)
	e.state.Set(finished)
	if bad {
		e.state.Set(failed)
	}
	e.open.Set(bad)
}

// take adds picked, dropped or pasted files to the next message.
func (a *app) take(list []Attachment) {
	a.report(nil)
	var ready []*attached
	bad := false
	a.later(func() {
		for _, file := range list {
			item := &attached{path: file.Path, name: file.Name}
			if file.Data != nil {
				p, err := newPicture(file.Data)
				if err != nil {
					bad = true
					continue
				}
				item.path, item.picture = "", p
			}
			ready = append(ready, item)
		}
	}, func() {
		if bad {
			a.report(errPicture)
		}
		for _, item := range ready {
			a.next++
			item.id = a.next
		}
		a.files.Update(func(now []*attached) []*attached { return append(slices.Clone(now), ready...) })
		a.focus()
	})
}

func (a *app) pickFiles() {
	var list []Attachment
	var err error
	a.later(func() { list, err = a.d.PickFiles(a.win) }, func() {
		if err != nil {
			a.report(err)
			return
		}
		a.take(list)
	})
}

func (a *app) drop(paths []string) {
	var list []Attachment
	a.later(func() { list = a.d.Files(paths) }, func() { a.take(list) })
}

func (a *app) detach(item *attached) {
	a.files.Update(func(now []*attached) []*attached {
		return slices.DeleteFunc(slices.Clone(now), func(other *attached) bool { return other == item })
	})
}

func (a *app) refresh() {
	var list []Session
	a.later(func() { list, _ = a.d.Sessions() }, func() { a.sessions.Set(list) })
}

func (a *app) clear() {
	a.session.Set("")
	a.entries.Set(nil)
	a.usage.Set("")
	a.files.Set(nil)
	a.report(nil)
}

func (a *app) newChat() {
	if a.busy.Peek() {
		return
	}
	var err error
	a.later(func() { err = a.d.Reset() }, func() {
		if err != nil {
			a.report(err)
			return
		}
		a.clear()
		a.draft.Set("")
		a.focus()
	})
}

func (a *app) openProject() {
	if a.busy.Peek() {
		return
	}
	var picked Workspace
	var err error
	a.later(func() { picked, err = a.d.PickFolder(a.win) }, func() {
		if err != nil {
			a.report(err)
		}
		if picked.Path == "" {
			return
		}
		a.clear()
		a.project.Set(picked)
		a.refresh()
		a.focus()
	})
}

// history gives the rows of a saved chat. The file is untrusted data.
func history(messages string) []*entry {
	var list []struct {
		Role    string
		Content json.RawMessage
	}
	if json.Unmarshal([]byte(messages), &list) != nil {
		return nil
	}
	type block struct {
		Type, Text, ID string
		Input          struct{ Code string }
		ToolUseID      string `json:"tool_use_id"`
		Content        json.RawMessage
		IsError        bool `json:"is_error"`
		Source         struct {
			MediaType string `json:"media_type"`
			Data      string
		}
	}
	var rows []*entry
	calls := map[string]*entry{}
	for _, m := range list {
		if m.Role != "user" && m.Role != "assistant" {
			continue
		}
		var blocks []block
		var plain string
		if json.Unmarshal(m.Content, &plain) == nil {
			blocks = []block{{Type: "text", Text: plain}}
		} else if json.Unmarshal(m.Content, &blocks) != nil {
			continue
		}
		var mine *entry
		for _, b := range blocks {
			switch {
			case b.Type == "text" && m.Role == "user":
				// The CLI interleaves accounting, context and restart notes with user messages.
				if !noteLine.MatchString(b.Text) {
					mine = &entry{kind: asked, text: ui.NewSignal(b.Text)}
					rows = append(rows, mine)
				}
			case b.Type == "text":
				rows = append(rows, reply(b.Text, true))
			case b.Type == "image" && m.Role == "user":
				if shown := oldPicture(b.Source.MediaType, b.Source.Data); shown != nil {
					if mine == nil {
						mine = &entry{kind: asked, text: ui.NewSignal("")}
						rows = append(rows, mine)
					}
					mine.pictures = append(mine.pictures, shown)
				}
			case b.Type == "tool_use":
				calls[b.ID] = newCall(b.Input.Code, false, runningCode)
				rows = append(rows, calls[b.ID])
			case b.Type == "tool_result":
				var text string
				if json.Unmarshal(b.Content, &text) != nil {
					var parts []struct{ Text string }
					_ = json.Unmarshal(b.Content, &parts)
					for _, part := range parts {
						text += part.Text
					}
				}
				calls[b.ToolUseID].result(text, b.IsError)
			}
		}
	}
	return rows
}

func (a *app) openChat(item Session) {
	if a.busy.Peek() || item.ID == a.session.Peek() {
		return
	}
	var messages string
	var err error
	a.later(func() {
		if messages, err = a.d.History(item.ID); err == nil {
			err = a.d.Reset()
		}
	}, func() {
		if err != nil {
			a.report(err)
			return
		}
		a.clear()
		a.draft.Set("")
		next := a.profiles[item.Provider]
		next.Provider, next.Model, next.Session = item.Provider, item.Model, ""
		a.settings.Set(next)
		rows := history(messages)
		for _, e := range rows {
			a.next++
			e.id = a.next
		}
		a.entries.Set(rows)
		a.session.Set(item.ID)
		a.focus()
	})
}

func (a *app) running(on bool) {
	a.busy.Set(on)
	a.approving.Set(false)
	a.stopping.Set(false)
}

func (a *app) stop() {
	if !a.busy.Peek() || a.stopping.Peek() {
		return
	}
	a.stopping.Set(true)
	a.later(func() { _ = a.d.Cancel() }, func() {})
}

// restore gives a note that the engine did not take back to the composer.
func (a *app) restore(n steered) {
	a.remove(n.said)
	text := n.text
	if rest := strings.TrimSpace(a.draft.Peek()); rest != "" {
		text += "\n\n" + rest
	}
	a.draft.Set(text)
	a.files.Update(func(now []*attached) []*attached { return append(slices.Clone(n.files), now...) })
}

// close ends the reply being written: the next text starts a new one.
func (a *app) close() {
	if a.reply != nil {
		a.reply.done.Set(true)
	}
	a.reply = nil
}

func (a *app) settle(id int, accepted bool) {
	n, ok := a.notes[id]
	if !ok {
		a.answers[id] = accepted
		return
	}
	delete(a.notes, id)
	if !accepted {
		a.restore(n)
		return
	}
	// The model starts a new reply after it reads the note.
	a.close()
}

func (a *app) steer() {
	text := strings.TrimSpace(a.draft.Peek())
	if text == "" || a.approving.Peek() || a.stopping.Peek() {
		return
	}
	files := a.files.Peek()
	a.draft.Set("")
	a.files.Set(nil)
	n := steered{text, a.add(message(text, files)), files}
	a.bottom()
	var id int
	var err error
	a.later(func() { id, err = a.d.Steer(withFiles(text, files), images(files)) }, func() {
		if err != nil {
			a.restore(n)
			a.report(err)
			return
		}
		a.notes[id] = n
		if accepted, ok := a.answers[id]; ok {
			delete(a.answers, id)
			a.settle(id, accepted)
		}
	})
}

// What the provider said, under its name. An account's client names itself.
func (a *app) failure(text string) string {
	if text == "" {
		return "Provider request failed. Check the model, key and connection."
	}
	if len(text) > 300 {
		text = strings.ToValidUTF8(text[:300], "")
	}
	name := a.settings.Peek().Provider
	if p, _ := a.provider(name); p.Login != "" {
		return text
	}
	return label(name) + ": " + text
}

func (a *app) send() {
	if a.busy.Peek() {
		a.steer()
		return
	}
	text := strings.TrimSpace(a.draft.Peek())
	if text == "" {
		return
	}
	if a.project.Peek().Path == "" {
		a.openProject()
		return
	}
	set := a.settings.Peek()
	p, ok := a.provider(set.Provider)
	if !ok || set.Model == "" || !p.Optional && set.Key == "" && !p.Configured || p.Name == "custom" && set.BaseURL == "" {
		a.preferences()
		return
	}
	files := a.files.Peek()
	if p.Login != "" && len(images(files)) > 0 {
		a.report("Images need a provider with an API key.")
		return
	}

	a.running(true)
	a.report(nil)
	a.draft.Set("")
	a.files.Set(nil)
	clear(a.notes)
	clear(a.answers)
	a.reply, a.call = nil, nil
	a.status.Set("Thinking…")
	mine := a.add(message(text, files))
	a.bottom()
	set.Session = a.session.Peek()
	var result Summary
	var err error
	events := func(line string) error {
		// Events come in order: each is shown before the next and before the end.
		if a.inline {
			a.event(line)
		} else {
			a.c.Post(func() { a.event(line) })
		}
		return nil
	}
	a.later(func() {
		result, err = a.d.prompt(context.Background(), set, withFiles(text, files), images(files), events)
	}, func() {
		a.finish(result, err, mine, text, files)
	})
}

// event shows one notification of the engine.
func (a *app) event(line string) {
	var msg struct {
		Method string
		Params struct {
			Text, Code, Token, Output string
			IsError                   bool `json:"is_error"`
			// A note's ID is a number. A Python call's ID is text.
			ID       json.RawMessage
			Accepted bool
		}
	}
	if json.Unmarshal([]byte(line), &msg) != nil {
		return
	}
	p := msg.Params
	switch msg.Method {
	case "delta":
		if a.reply == nil {
			a.reply = a.add(reply("", false))
		}
		a.status.Set("")
		a.reply.text.Set(a.reply.text.Peek() + p.Text)
	case "approval":
		a.close()
		a.call = a.add(newCall(p.Code, true, waiting))
		a.call.token = p.Token
		a.status.Set("Run with your permissions?")
		// The engine cannot take a note while it waits for an approval.
		a.approving.Set(true)
		a.bottom()
	case "tool_result":
		a.call.result(p.Output, p.IsError)
		a.call = nil
		a.status.Set("Thinking…")
	case "steer":
		var id int
		if json.Unmarshal(p.ID, &id) == nil {
			a.settle(id, p.Accepted)
		}
	}
}

func (a *app) approve(e *entry, allow bool) {
	e.state.Set(denied)
	a.status.Set("Denied")
	if allow {
		e.state.Set(runningCode)
		a.status.Set("Running Python…")
	}
	a.approving.Set(false)
	var err error
	a.later(func() { err = a.d.Approve(e.token, allow) }, func() {
		if err != nil {
			a.report(err)
		}
	})
}

func (a *app) finish(result Summary, err error, mine *entry, text string, files []*attached) {
	if err != nil {
		// A message that got no answer goes back to the composer.
		if list := a.entries.Peek(); len(list) > 0 && list[len(list)-1] == mine {
			a.remove(mine)
			a.draft.Set(text)
			a.files.Update(func(now []*attached) []*attached { return append(slices.Clone(files), now...) })
		}
		a.report(err)
	} else {
		a.session.Set(result.Session)
		if result.Message != "" {
			if a.reply == nil {
				a.reply = a.add(reply("", false))
			}
			a.reply.text.Set(result.Message)
		}
		switch result.Reason {
		case "done":
			a.usage.Set(grouped(result.Input+result.Read+result.Write+result.Output) + " tokens")
		case "cancelled":
			a.add(&entry{kind: remark, text: ui.NewSignal("Stopped")})
		case "api_error":
			a.report(a.failure(result.Error))
		default:
			a.report(strings.ReplaceAll(result.Reason, "_", " "))
		}
	}
	// Notes that arrive after the last action never reach the model.
	ids := make([]int, 0, len(a.notes))
	for id := range a.notes {
		ids = append(ids, id)
	}
	slices.Sort(ids)
	for _, id := range slices.Backward(ids) {
		a.restore(a.notes[id])
	}
	clear(a.notes)
	clear(a.answers)
	if a.call != nil && a.call.state.Peek() == waiting {
		a.call.state.Set(denied)
	}
	a.call = nil
	a.close()
	a.running(false)
	a.bottom()
	a.focus()
	a.refresh()
}

// grouped writes a count with a comma between each three digits.
func grouped(n int64) string {
	text := fmt.Sprint(n)
	for i := len(text) - 3; i > 0; i -= 3 {
		text = text[:i] + "," + text[i:]
	}
	return text
}

// start loads what the window shows first.
func (a *app) start() {
	var version string
	a.later(func() { version = a.d.Update() }, func() { a.update.Set(version) })

	var list []provider
	var err error
	a.later(func() { list, err = a.d.Providers() }, func() {
		if err != nil || len(list) == 0 {
			a.report(err)
			return
		}
		a.providers.Set(list)
		first := list[0]
		for _, p := range list {
			if p.Configured && !p.Optional {
				first = p
				break
			}
		}
		a.settings.Set(Settings{Provider: first.Name, Model: first.Model})
		a.refresh()
		untouched := func() bool {
			_, entered := a.profiles[first.Name]
			return a.settings.Peek().Provider == first.Name && !entered && a.session.Peek() == "" && !a.busy.Peek()
		}
		// Learn the newest model of each provider that can list them, and
		// start on it unless a choice was made meanwhile.
		found := map[Settings][]Model{}
		var names []string
		a.later(func() {
			var all sync.WaitGroup
			var mu sync.Mutex
			all.Go(func() { names = a.d.Accounts() })
			for _, p := range list {
				if p.Login != "" || p.Name == "custom" {
					continue
				}
				all.Go(func() {
					request := Settings{Provider: p.Name}
					if models, err := a.d.Models(request); err == nil {
						mu.Lock()
						found[request] = models
						mu.Unlock()
					}
				})
			}
			all.Wait()
		}, func() {
			for request, models := range found {
				a.prefs.listed[request] = models
			}
			if untouched() && a.settings.Peek().Model == first.Model {
				a.settings.Set(Settings{Provider: first.Name, Model: a.newest(first)})
			}
			// Without an API key, start on an account that is already signed in.
			a.signed(names)
			for _, p := range a.providers.Peek() {
				if p.SignedIn && !first.Configured && untouched() {
					a.settings.Set(Settings{Provider: p.Name, Model: p.Model})
					break
				}
			}
		})
	})
}

// signed notes which accounts their official clients report as signed in.
func (a *app) signed(names []string) {
	list := slices.Clone(a.providers.Peek())
	for i := range list {
		list[i].SignedIn = list[i].Login != "" && slices.Contains(names, list[i].Name)
	}
	a.providers.Set(list)
}

func (a *app) restart() {
	var err error
	a.later(func() { err = a.d.Restart() }, func() {
		if err != nil {
			a.report(err)
		}
	})
}
