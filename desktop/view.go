package main

// The window: the sidebar with the project's chats, the conversation and
// the composer. MyGo draws all of it. There is no web page.

import (
	"net/url"
	"os"
	"strings"
	"time"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/transfer"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/markdown"
)

// column is the conversation's and the composer's place in the window.
var column = s.Of(s.Width(s.Percent(88)), s.MaxWidth(720), s.AlignSelf(s.Center))

func (a *app) view() {
	c := ui.Current()
	a.c = c
	a.look()
	bar := c.TitleBar()
	ui.Row().OnFileDrop(a.drop).
		Style(s.Width(s.Fill), s.Height(s.Fill), s.Align(s.Stretch), s.Background(paper), s.TextColor(ink), s.FontSize(14)).
		Children(func() {
			a.sidebar(bar)
			a.conversation(bar)
		})
	a.prefs.view(a)
	a.finder.view(a)

	ui.Shortcut(ui.Cmd, ui.KeyN, a.newChat)
	ui.Shortcut(ui.Cmd, ui.KeyO, a.openProject)
	ui.Shortcut(ui.Cmd, ui.KeyK, a.find)
	ui.Shortcut(ui.Cmd, ui.KeyComma, a.preferences)
	ui.Shortcut(0, ui.KeyEscape, a.stop)
	// Signing in happens in a terminal. Look again when the window is back in front.
	ui.Watch(c.WindowActive().Get, func(active, _ bool) {
		if active && a.prefs.open.Peek() {
			a.accounts()
		}
	})
	if !a.inline {
		a.start()
	}
}

func tip(text string, key ui.Key) string { return text + " (" + ui.ShortcutText(ui.Cmd, key) + ")" }

// day names the part of the chat list that a time belongs to.
func day(at, now time.Time) string {
	start := func(back int) time.Time {
		return time.Date(now.Year(), now.Month(), now.Day()-back, 0, 0, 0, 0, now.Location())
	}
	switch {
	case !at.Before(start(0)):
		return "Today"
	case !at.Before(start(1)):
		return "Yesterday"
	case !at.Before(start(7)):
		return "Previous 7 days"
	}
	return "Earlier"
}

// place names the folder Cody works in.
func place(w Workspace) string {
	if home, err := os.UserHomeDir(); err == nil && w.Path == home {
		return "Home folder"
	}
	if w.Name == "" {
		return "Open project"
	}
	return w.Name
}

func (a *app) sidebar(bar ui.Reader[ui.TitleBar]) {
	size := a.c.Size()
	narrow := func() bool { return size.Get().Width < 950 }
	ui.Column().Hidden(func() bool { return !a.side.Get() }).Style(
		s.Width(func() s.Length {
			if narrow() {
				return 200
			}
			return 236
		}),
		s.NoShrink(true), s.Padding(0, 12), s.When(narrow, s.Padding(0, 8)), s.Background(rail), s.BorderWidth(0, 1, 0, 0), s.BorderColor(line),
	).Children(func() {
		// Window buttons on the left get a line of their own above the brand.
		ui.Box().DragWindow().Style(s.NoShrink(true), s.Height(func() s.Length {
			if bar.Get().Left > 0 {
				return titleBarHeight - 12
			}
			return 0
		}))
		ui.Row().DragWindow().Style(s.Height(titleBarHeight), s.NoShrink(true), s.Padding(0, 0, 0, 10), s.Margin(0, 0, 6, 0), s.Gap(8)).Children(func() {
			ui.Image(logo).Style(s.Width(22), s.Height(22))
			ui.Text("Cody").Style(s.FontSize(17), s.FontWeight(s.Semibold), s.LetterSpacing(-0.3))
			ui.Spacer()
			tool("search", "Search chats", tip("Search chats", ui.KeyK), 17).OnClick(a.find)
		})
		button("New chat", func() {
			glyph("write", 17)
			ui.Text("New chat")
		}).Tooltip(tip("New chat", ui.KeyN)).Disabled(a.busy).OnClick(a.newChat).Style(s.Height(34), s.Padding(0, 10), s.NoShrink(true))

		ui.ScrollView().Label("Project chats").Style(s.Grow(1), s.MinHeight(0)).Children(func() {
			ui.Dynamic(func() {
				now := time.Now()
				group := ""
				for _, item := range a.sessions.Get() {
					date := day(time.UnixMilli(item.Updated), now)
					if group != date {
						group = date
						ui.Text(date).Style(s.FontSize(11.5), s.FontWeight(s.Medium), s.TextColor(muted), s.Margin(14, 10, 4, 10))
					}
					button(item.Task, func() {
						ui.Text(item.Task).Style(s.SingleLine(true), s.Grow(1))
					}).Tooltip(item.Task).Disabled(a.busy).OnClick(func() { a.openChat(item) }).Style(
						s.Height(34), s.Padding(0, 10), s.Margin(0, 0, 4, 0), s.FontSize(13), quiet,
						s.When(func() bool { return a.session.Get() == item.ID }, s.TextColor(ink), s.Background(soft), s.FontWeight(s.Medium)),
					)
				}
			})
		})

		button("Restart to update", func() {
			glyph("arrow", 17)
			ui.Text("Restart to update")
		}).Hidden(func() bool { return a.update.Get() == "" }).
			Tooltip(func() string { return "Cody " + a.update.Get() + " is ready" }).OnClick(a.restart).
			Style(s.Height(34), s.NoShrink(true), s.Padding(0, 10), s.Margin(0, 0, 10, 0), s.Background(panel), s.BorderWidth(1), s.BorderColor(line), s.Radius(8))

		ui.Row().Style(s.NoShrink(true), s.Padding(10, 0), s.BorderWidth(1, 0, 0, 0), s.BorderColor(line)).Children(func() {
			tool("tune", "Settings", tip("Settings", ui.KeyComma), 17).Disabled(a.busy).OnClick(a.preferences)
		})
	})
}

func (a *app) conversation(bar ui.Reader[ui.TitleBar]) {
	empty := ui.NewMemo(func() bool { return len(a.entries.Get()) == 0 })
	ui.Column().Style(s.Grow(1), s.MinWidth(0)).Children(func() {
		ui.Row().DragWindow().Style(s.Height(titleBarHeight), s.NoShrink(true), s.Gap(4), s.TextColor(sub), s.Dynamic(func() s.Attr {
			b, left := bar.Get(), float32(14)
			if !a.side.Get() {
				left += b.Left
			}
			return s.Padding(0, 14+b.Right, 0, left)
		})).Children(func() {
			button("Toggle sidebar", func() { glyph("panel", 17) }).Tooltip("Toggle sidebar").OnClick(a.toggleSide).Style(s.Padding(7))
		})

		ui.Show(empty, func() {}, func() {
			// The live row is last while a task runs.
			now := &entry{id: -1, kind: live}
			rows := ui.NewMemoFunc(func() []*entry {
				list := a.entries.Get()
				if a.busy.Get() {
					return append(append([]*entry{}, list...), now)
				}
				return list
			}, nil)
			a.list = ui.List(rows, func(e *entry) int { return e.id }, a.row).FollowEnd().Label("Conversation").
				Style(s.Grow(1), s.MinHeight(0), s.Padding(8, 0, 16, 0))
		})

		ui.Column().Style(s.Dynamic(func() s.Attr {
			if empty.Get() {
				// The first message is written in the middle of the window.
				return s.Of(s.Grow(1), s.Justify(s.Center), s.Padding(0, 0, a.c.Size().Get().Height*0.09, 0))
			}
			return s.Of(s.NoShrink(true), s.Padding(12, 0, 24, 0))
		})).Children(func() {
			ui.Column().Style(column).Children(func() {
				ui.Column().Hidden(func() bool { return !empty.Get() }).Style(s.Align(s.Center)).Children(func() {
					ui.Image(logo).Style(s.Width(112), s.Height(112), s.Margin(0, 0, 10, 0))
					ui.Text("What are we building?").Style(s.FontSize(28), s.FontWeight(s.Semibold), s.LetterSpacing(-0.9), s.LineHeight(1.2),
						s.TextAlign(s.Center), s.Margin(10, 0, 28, 0))
				})
				ui.Text(a.problem).Selectable().Hidden(func() bool { return a.problem.Get() == "" }).
					Style(s.TextColor(warn), s.FontSize(13), s.MaxLines(4), s.Margin(0, 0, 10, 0))
				a.composer()
			})
		})
	})
}

// fitted shows a picture no larger than wide×high.
func fitted(b *ui.Bitmap, wide, high, radius float32) ui.Element {
	w, h := b.Size()
	scale := min(1, wide/float32(w), high/float32(h))
	return ui.Box().Style(s.Width(float32(w)*scale), s.Height(float32(h)*scale), s.NoShrink(true), s.Radius(radius), s.Overflow(s.Clip)).Children(func() {
		ui.Image(b).Fit(ui.Cover).Style(s.Width(s.Fill), s.Height(s.Fill))
	})
}

// row makes one row of the conversation.
func (a *app) row(e *entry, _ ui.ListRow) {
	// Rows under Cody's mark start where its text starts.
	const indent = 34
	note := s.Of(s.Margin(12, 0, 0, indent), small)
	ui.Column().Style(column).Children(func() {
		switch e.kind {
		case asked:
			ui.Column().Selectable().Style(s.AlignSelf(s.End), s.MaxWidth(s.Percent(80)), s.Margin(24, 0, 20, 0), s.Padding(9, 15), s.Gap(8),
				s.Radius(14), s.Background(soft), s.FontSize(14.5), s.LineHeight(1.65)).Children(func() {
				if e.text.Peek() != "" {
					ui.Text(e.text)
				}
				for _, shown := range e.pictures {
					fitted(shown, 420, 200, 8)
				}
			})
		case answered:
			ui.Row().Style(s.Align(s.Start), s.Gap(12), s.Margin(14, 0)).Children(func() {
				ui.Box().Style(s.Width(22), s.Height(22), s.NoShrink(true), s.Margin(1, 0, 0, 0)).Children(func() {
					if e.first {
						ui.Image(logo).Style(s.Width(22), s.Height(22))
					}
				})
				ui.Column().Style(s.Grow(1), s.MinWidth(0)).Children(func() {
					if e.done.Peek() {
						markdown.View(e.text, &a.md)
					} else {
						markdown.Stream(e.text, e.done, &a.md)
					}
				})
			})
		case python:
			a.python(e, indent)
		case remark:
			ui.Text(e.text).Style(note)
		case live:
			ui.Row().Hidden(func() bool { return a.status.Get() == "" }).Style(note, s.Gap(8)).Children(func() {
				ui.Spinner().Label("Working").Style(s.Width(14), s.Height(14))
				ui.Text(a.status)
				ui.Text(a.elapsed)
			})
		}
	})
}

// python shows a Python call: its code, the question before it runs and its result.
func (a *app) python(e *entry, indent float32) {
	pre := func(text *ui.Signal[string], attrs ...s.Attr) {
		ui.ScrollView().Style(s.MaxHeight(300), s.Margin(0, 8, 6, 8), s.Padding(13, 15), s.Radius(9), s.Of(attrs...)).Children(func() {
			ui.Text(text).Selectable().Style(s.Font(mono), s.FontSize(12.5), s.LineHeight(1.6), s.BreakAll(true))
		})
	}
	ui.Column().Style(s.Margin(6, 0, 6, indent), s.Background(panel), s.BorderWidth(1), s.BorderColor(line), s.Radius(9), s.Overflow(s.Clip)).Children(func() {
		part := ui.CollapsibleBase(e.open)
		part.Trigger.Style(s.Gap(9), s.Padding(8, 12), s.Justify(s.Start), s.FontSize(12.5), s.FontWeight(s.Medium), quiet, s.Cursor(s.CursorPointer)).Children(func() {
			glyph("down", 11).Style(s.Dynamic(func() s.Attr {
				if e.open.Get() {
					return s.Attr{}
				}
				return s.Rotate(-90)
			}))
			ui.Text(func() string {
				switch e.state.Get() {
				case finished:
					return "Python · Done"
				case failed:
					return "Python · Error"
				case stopped:
					return "Python · Stopped"
				}
				return "Python"
			}).Style(s.NoShrink(true), s.When(func() bool { return e.state.Get() == failed }, s.TextColor(warn)))
			ui.Text(func() string { return about(e.text.Get()) }).
				Style(s.SingleLine(true), s.Grow(1), s.MinWidth(0), s.FontWeight(s.Regular), s.TextColor(muted))
			ui.Text(e.took).Style(s.NoShrink(true), s.FontWeight(s.Regular), s.TextColor(muted))
		})
		part.Panel(func(ui.Element) {
			pre(e.text, s.Background(code), s.TextColor(s.Hex("#e9ecf4")))
			ui.Show(func() bool { return e.state.Get() == finished || e.state.Get() == failed }, func() {
				pre(e.output, s.Background(rail), s.BorderWidth(1), s.BorderColor(line))
			})
		})
	})
}

// pasted takes an image or files from the clipboard. It reports whether it took any.
func (a *app) pasted() bool {
	board := a.c.Clipboard()
	data := board.Data(transfer.FileList, transfer.PNG)
	if list, err := data.Read(transfer.FileList); err == nil && len(list) > 0 {
		var paths []string
		for _, line := range strings.Fields(string(list)) {
			if u, err := url.Parse(line); err == nil && u.Scheme == "file" {
				paths = append(paths, u.Path)
			}
		}
		if len(paths) > 0 {
			a.drop(paths)
			return true
		}
	}
	if image, err := data.Read(transfer.PNG); err == nil && len(image) > 0 {
		a.take([]Attachment{{Name: "image.png", Type: "image/png", Data: image}})
		return true
	}
	return false
}

func (a *app) composer() {
	round := s.Of(s.Width(32), s.Height(32), s.Padding(0), s.Radius(16), s.Justify(s.Center), s.Background(ink), s.TextColor(paper),
		s.Hover(s.Background(ink), s.Opacity(0.86)), s.Pressed(s.Background(ink)))
	ui.Column().Style(s.Padding(14, 14, 12, 14), s.Background(panel), s.BorderWidth(1), s.BorderColor(line), s.Radius(16),
		s.Shadow(s.BoxShadow{Y: 1, Blur: 2, Color: s.RGBA(0, 0, 0, 0.04)}, s.BoxShadow{Y: 8, Blur: 24, Spread: -12, Color: s.RGBA(15, 20, 33, 0.15)}),
		s.FocusWithin(s.BorderColor(strong))).Children(func() {
		// Each attachment has its own button to take it off. On a picture it sits on the corner.
		remove := func(item *attached, name string) ui.Element {
			return button("Remove "+name, func() { glyph("cross", 12) }).Tooltip("Remove").OnClick(func() { a.detach(item) }).
				Style(s.Padding(3), s.Radius(9), quiet)
		}
		ui.Row().Hidden(func() bool { return len(a.files.Get()) == 0 }).Style(s.Wrap(true), s.Gap(10), s.Margin(2, 0, 10, 0)).Children(func() {
			ui.For(a.files, func(item *attached) int { return item.id }, func(item *attached) {
				if item.picture != nil {
					ui.Box().Children(func() {
						fitted(item.show, 160, 56, 7)
						remove(item, "image").Style(s.Attach(s.AnchorTopRight, s.AnchorCenter), s.Background(panel), s.BorderWidth(1), s.BorderColor(line),
							s.Hover(s.Background(panel)))
					})
					return
				}
				ui.Row().Tooltip(item.path).Style(s.Height(34), s.MaxWidth(220), s.Gap(6), s.Padding(0, 5, 0, 10), s.BorderWidth(1), s.BorderColor(line),
					s.Radius(8), s.FontSize(12.5), s.TextColor(sub)).Children(func() {
					glyph("file", 13).Style(s.TextColor(muted))
					ui.Text(item.name).Style(s.SingleLine(true))
					remove(item, item.name)
				})
			})
		})

		area := ui.TextAreaBase(a.draft).Lines(3, 9).Placeholder(func() string {
			switch {
			case a.stopping.Get():
				return "Stopping after the current action…"
			case a.busy.Get():
				return "Steer Cody…"
			}
			return "Ask Cody anything…"
		}).ReadOnly(a.stopping).OnTextKey(func(k ui.TextKey) bool {
			switch {
			case k.Key == ui.KeyEnter && k.Mods == 0:
				a.send()
			case k.Key == ui.KeyEscape && a.busy.Peek():
				a.stop()
			case k.Key == ui.KeyV && k.Mods == ui.Cmd:
				return a.pasted()
			default:
				return false
			}
			return true
		})
		area.Label("Message Cody")
		area.Style(s.Width(s.Fill), s.MinHeight(0), s.Padding(2, 4), s.FontSize(15), s.LineHeight(1.55))
		a.prompt = area.Element
		area.AutoFocus()

		ui.Row().Style(s.Gap(9), s.Margin(10, 0, 0, 0)).Children(func() {
			tool("plus", "Attach images or files", "Attach images or files", 17).OnClick(a.pickFiles).Style(s.Padding(5))
			// Python runs here without asking, so the folder is always in view.
			ui.Row().Style(s.Grow(1), s.MinWidth(0)).Children(func() {
				button("Project folder", func() {
					glyph("folder", 15)
					ui.Text(func() string { return place(a.project.Get()) }).Style(s.SingleLine(true))
				}).Tooltip(func() string { return tip(a.project.Get().Path, ui.KeyO) }).Disabled(a.busy).OnClick(a.openProject).
					Style(s.Padding(5, 8), s.Gap(6), s.FontSize(12.5), s.MaxWidth(s.Percent(100)), quiet)
			})
			button("Model", func() {
				ui.DynamicOn(func() string { return a.settings.Get().Provider }, mark)
				ui.Text(func() string {
					set := a.settings.Get()
					if set.Provider == "" {
						return "Choose model"
					}
					if set.Model == "" {
						return label(set.Provider)
					}
					return label(set.Provider) + "  ·  " + pretty(set.Model)
				}).Style(s.SingleLine(true))
				glyph("down", 13).Style(s.TextColor(muted))
			}).Tooltip(func() string { return a.settings.Get().Model }).Disabled(a.busy).OnClick(a.preferences).
				Style(s.Padding(5, 8), s.Gap(5), s.FontSize(12.5), s.MaxWidth(s.Percent(60)), quiet)
			ui.Show(a.busy, func() {
				button("Stop task", func() { glyph("stop", 15) }).Tooltip("Stop at the next action").Disabled(a.stopping).OnClick(a.stop).Style(round)
			}, func() {
				button("Send", func() { glyph("arrow", 17) }).Tooltip("Send (Enter)").OnClick(a.send).Style(round)
			})
		})
	})
}
