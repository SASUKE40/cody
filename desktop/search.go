package main

// Search opens over the window. It looks in each chat's title and in what
// was said in it.

import (
	"runtime"
	"strconv"
	"strings"
	"time"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type finder struct {
	open   *ui.Signal[bool]
	query  *ui.Signal[string]
	picked *ui.Signal[int]
	// texts holds what was said in each chat, by its ID.
	texts *ui.Signal[map[string]string]
}

func (f *finder) init() {
	f.open, f.query, f.picked = ui.NewSignal(false), ui.NewSignal(""), ui.NewSignal(0)
	f.texts = ui.NewSignalFunc[map[string]string](nil, nil)
}

// A hit is a chat that search found.
type hit struct {
	item Session
	// line holds the words around the match, when the title has none.
	line string
}

// locate finds query, in lower case, in text. Letters whose lower case has
// another length are compared as they are, so the place is one in text.
func locate(text, query string) int {
	if low := strings.ToLower(text); len(low) == len(text) {
		return strings.Index(low, query)
	}
	return strings.Index(text, query)
}

// search gives the chats that have query in their title or their text.
func search(sessions []Session, texts map[string]string, query string) []hit {
	query = strings.ToLower(strings.TrimSpace(query))
	var found []hit
	for _, item := range sessions {
		if locate(item.Task, query) >= 0 {
			found = append(found, hit{item: item})
			continue
		}
		text := texts[item.ID]
		at := locate(text, query)
		if at < 0 {
			continue
		}
		// The words around the match, on one line.
		from := max(0, at-40)
		line := strings.ToValidUTF8(text[from:min(len(text), at+len(query)+160)], "")
		line = strings.Join(strings.Fields(line), " ")
		if from > 0 {
			line = "…" + line
		}
		found = append(found, hit{item, line})
	}
	return found
}

// marked writes text with the searched words set apart.
func marked(text, query string, attrs ...s.Attr) {
	at := -1
	if query != "" {
		at = locate(text, query)
	}
	ui.RichText(func() {
		if at < 0 {
			ui.Text(text)
			return
		}
		ui.Text(text[:at])
		ui.Text(text[at:at+len(query)]).Style(s.FontWeight(s.Semibold), s.TextColor(ink))
		ui.Text(text[at+len(query):])
	}).Style(s.SingleLine(true), s.Of(attrs...))
}

func (a *app) find() {
	f := &a.finder
	if a.prefs.open.Peek() {
		return
	}
	if f.open.Peek() {
		f.open.Set(false)
		return
	}
	f.query.Set("")
	f.picked.Set(0)
	f.open.Set(true)
	// Titles are ready at once. What was said is read from the chats' files.
	var texts map[string]string
	a.later(func() { texts, _ = a.d.Transcripts() }, func() { f.texts.Set(texts) })
}

func (f *finder) view(a *app) {
	found := ui.NewMemoFunc(func() []hit {
		if !f.open.Get() {
			return nil
		}
		return search(a.sessions.Get(), f.texts.Get(), f.query.Get())
	}, nil)
	visit := func(h hit) {
		if a.busy.Peek() {
			return
		}
		f.open.Set(false)
		a.openChat(h.item)
	}
	ui.DialogBase(f.open, func(back, box ui.Element) {
		var rows []ui.Element
		pick := func(i int) {
			n := len(found.Peek())
			if n == 0 {
				return
			}
			i = (i + n) % n
			f.picked.Set(i)
			if i < len(rows) {
				rows[i].ScrollIntoView(ui.ScrollIntoViewOptions{})
			}
		}
		back.Style(s.Justify(s.Start), s.Background(s.RGBA(15, 18, 24, 0.4)))
		box.Label("Search chats").Style(card, s.Width(640), s.MaxWidth(s.Percent(92)), s.Height(440), s.MaxHeight(s.Percent(76)),
			s.Margin(a.c.Size().Peek().Height*0.12, 0, 0, 0), s.Overflow(s.Clip))
		ui.Shortcut(ui.Cmd, ui.KeyK, a.find)
		ui.TextInputBase(f.query).Placeholder("Search chats").OnChange(func() { f.picked.Set(0) }).OnTextKey(func(k ui.TextKey) bool {
			list := found.Peek()
			row := -1
			switch {
			case k.Key == ui.KeyDown:
				pick(f.picked.Peek() + 1)
				return true
			case k.Key == ui.KeyUp:
				pick(f.picked.Peek() - 1)
				return true
			case k.Key == ui.KeyEnter && k.Mods == 0:
				row = f.picked.Peek()
			case k.Mods == ui.Ctrl && k.Key >= ui.Key1 && k.Key <= ui.Key9:
				row = int(k.Key - ui.Key1)
			}
			if row < 0 || row >= len(list) {
				return false
			}
			visit(list[row])
			return true
		}).Style(s.Height(54), s.NoShrink(true), s.Padding(0, 20), s.FontSize(16), s.BorderWidth(0, 0, 1, 0), s.BorderColor(line)).Label("Search chats").AutoFocus()

		ui.ScrollView().Label("Chats").Style(s.Grow(1), s.MinHeight(0), s.Padding(6, 8, 8, 8)).Children(func() {
			ui.Dynamic(func() {
				rows = nil
				list, query := found.Get(), strings.ToLower(strings.TrimSpace(f.query.Get()))
				heading := "Chats"
				switch {
				case len(list) > 0:
				case len(a.sessions.Get()) > 0:
					heading = "No matching chats"
				default:
					heading = "No chats yet"
				}
				ui.Text(heading).Style(s.FontSize(12), s.TextColor(muted), s.Margin(8, 12, 4, 12))
				now := time.Now()
				today := time.Date(now.Year(), now.Month(), now.Day(), 0, 0, 0, 0, now.Location())
				for i, h := range list {
					row := ui.ButtonBase().Label(h.item.Task).Disabled(a.busy).OnClick(func() { visit(h) }).OnHover(func(in bool) {
						if in {
							f.picked.Set(i)
						}
					}).Style(s.MinHeight(40), s.Padding(8, 12), s.Gap(12), s.Radius(9), s.Justify(s.Start), s.Cursor(s.CursorPointer),
						s.When(func() bool { return f.picked.Get() == i }, s.Background(soft))).Children(func() {
						glyph("chat", 17).Style(s.TextColor(muted))
						ui.Column().Style(s.Grow(1), s.MinWidth(0), s.Gap(2)).Children(func() {
							marked(h.item.Task, query, s.FontWeight(s.Medium))
							if h.line != "" {
								marked(h.line, query, s.FontSize(12), s.TextColor(muted))
							}
						})
						date := "Today"
						if day := time.UnixMilli(h.item.Updated); day.Before(today) {
							date = day.Format("Jan 2")
						}
						ui.Text(date).Style(s.FontSize(12), s.TextColor(muted))
						if i < 9 {
							chip := "Ctrl+" + strconv.Itoa(i+1)
							if runtime.GOOS == "darwin" {
								chip = "⌃" + strconv.Itoa(i+1)
							}
							ui.Text(chip).Style(s.FontSize(11.5), s.TextColor(muted), s.Background(soft), s.Radius(999), s.Padding(1, 7))
						}
					})
					rows = append(rows, row)
				}
			})
		})
	})
}
