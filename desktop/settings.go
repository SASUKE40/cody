package main

// The model settings: a provider, a model and, where one is needed, a key.

import (
	"net/url"
	"slices"
	"strings"
	"time"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type prefs struct {
	open *ui.Signal[bool]
	// The provider and model the dialog shows.
	chosen, model        *ui.Signal[string]
	key, baseURL, notice *ui.Signal[string]
	// models are the chosen provider's, newest first.
	models  *ui.Signal[[]Model]
	signing *ui.Signal[bool]
	// An untouched default follows the newest model once the list arrives.
	auto bool
	// listed keeps the models each provider lists, by provider and credentials.
	listed map[Settings][]Model
	// wait cancels a list that was asked for but not started.
	wait func()
}

func (p *prefs) init() {
	p.open = ui.NewSignal(false)
	p.chosen, p.model = ui.NewSignal(""), ui.NewSignal("")
	p.key, p.baseURL, p.notice = ui.NewSignal(""), ui.NewSignal(""), ui.NewSignal("")
	p.models = ui.NewSignalFunc[[]Model](nil, nil)
	p.signing = ui.NewSignal(false)
	p.listed = map[Settings][]Model{}
}

// What an account's official client reports. Copilot keeps its sign-in to itself.
func signedIn(p provider) string {
	switch {
	case !p.SignedIn:
		return ""
	case p.Name == "copilot":
		return "Installed"
	}
	return "Signed in"
}

// newest gives the newest listed model. Undated lists only fill in for a missing preset.
func (a *app) newest(p provider) string {
	if list := a.prefs.listed[Settings{Provider: p.Name}]; p.Login == "" && len(list) > 0 && (list[0].Created != nil || p.Model == "") {
		return list[0].ID
	}
	return p.Model
}

// A provider that works as it is: a key in the environment or typed here, a
// signed-in account, or a local server that answered.
func (a *app) usable(p provider) bool {
	entered := a.profiles[p.Name]
	return p.Configured || p.SignedIn || entered.Key != "" || entered.BaseURL != "" ||
		p.Optional && p.Login == "" && len(a.prefs.listed[Settings{Provider: p.Name}]) > 0
}

// accounts asks which accounts are signed in through their official client.
func (a *app) accounts() {
	var names []string
	a.later(func() { names = a.d.Accounts() }, func() { a.signed(names) })
}

func (a *app) preferences() {
	p := &a.prefs
	list := a.providers.Peek()
	if a.busy.Peek() || len(list) == 0 || p.open.Peek() || a.finder.open.Peek() {
		return
	}
	name := a.settings.Peek().Provider
	if _, ok := a.provider(name); !ok {
		name = list[0].Name
	}
	p.chosen.Set(name)
	a.fill()
	a.models()
	p.open.Set(true)
}

// fill shows what is known of the chosen provider.
func (a *app) fill() {
	p := &a.prefs
	chosen, _ := a.provider(p.chosen.Peek())
	profile := a.profiles[chosen.Name]
	if now := a.settings.Peek(); now.Provider == chosen.Name {
		profile = now
	}
	p.auto = profile.Model == ""
	p.model.Set(profile.Model)
	if p.auto {
		p.model.Set(a.newest(chosen))
	}
	p.baseURL.Set(profile.BaseURL)
	p.key.Set(profile.Key)
	p.notice.Set("")
}

// request gives the chosen provider with the credentials in the fields.
func (p *prefs) request(chosen provider) Settings {
	r := Settings{Provider: chosen.Name}
	if chosen.Login == "" {
		r.Key = strings.TrimSpace(p.key.Peek())
	}
	if chosen.Name == "custom" {
		r.BaseURL = strings.TrimSpace(p.baseURL.Peek())
	}
	return r
}

// models lists the chosen provider's models.
func (a *app) models() {
	p := &a.prefs
	chosen, _ := a.provider(p.chosen.Peek())
	request := p.request(chosen)
	show := func(list []Model) {
		p.models.Set(list)
		// An account starts on its own default: its plan may not include the newest model.
		if p.auto && chosen.Login == "" && len(list) > 0 && (list[0].Created != nil || p.model.Peek() == "") {
			p.model.Set(list[0].ID)
		}
	}
	p.models.Set(nil)
	if list, ok := p.listed[request]; ok {
		show(list)
		return
	}
	if chosen.Name == "custom" && request.BaseURL == "" {
		return
	}
	var list []Model
	var err error
	a.later(func() { list, err = a.d.Models(request) }, func() {
		same := p.chosen.Peek() == chosen.Name
		if err != nil {
			if same && p.notice.Peek() == "" {
				p.notice.Set(err.Error())
			}
			return
		}
		p.listed[request] = list
		if same && p.open.Peek() && p.request(chosen) == request {
			show(list)
		}
	})
}

// soon lists the models again once the typing in a field stops.
func (a *app) soon() {
	if a.prefs.wait != nil {
		a.prefs.wait()
	}
	a.prefs.wait = a.c.After(600*time.Millisecond, a.models)
}

func (a *app) login() {
	p := &a.prefs
	name := p.chosen.Peek()
	p.signing.Set(true)
	var err error
	a.later(func() { err = a.d.Login(name) }, func() {
		p.signing.Set(false)
		if p.chosen.Peek() != name {
			return
		}
		p.notice.Set("Finish in the terminal.")
		if err != nil {
			p.notice.Set(err.Error())
		}
	})
}

// apply saves the dialog as it closes. A choice that cannot work yet, such as
// one without a model or with a bad base URL, leaves the settings as they were.
func (a *app) apply() {
	p := &a.prefs
	chosen, _ := a.provider(p.chosen.Peek())
	next := p.request(chosen)
	next.Model = p.model.Peek()
	p.key.Set("")
	if next.Model == "" || next == a.settings.Peek() {
		return
	}
	if next.Provider == "custom" {
		u, err := url.Parse(next.BaseURL)
		if err != nil || u.Scheme != "https" && u.Scheme != "http" || u.Host == "" || u.User != nil || u.RawQuery != "" || u.Fragment != "" {
			return
		}
	}
	var err error
	a.later(func() { err = a.d.Reset() }, func() {
		if err != nil {
			a.report(err)
			return
		}
		a.settings.Set(next)
		a.profiles[next.Provider] = next
		// The next run starts on this choice.
		a.saved.Provider, a.saved.Model, a.saved.BaseURL = next.Provider, next.Model, next.BaseURL
		a.save()
		a.report(nil)
		a.focus()
	})
}

// An option is a row of a picker's list.
type option struct {
	name, tip string
	// face makes what the row shows.
	face         func()
	off, current bool
	pick         func()
}

func matches(query string, texts ...string) bool {
	for _, text := range texts {
		if strings.Contains(strings.ToLower(text), strings.ToLower(query)) {
			return true
		}
	}
	return false
}

// picker makes a button that opens a searchable list. rows gives the options
// for a query, and hint explains a short list.
func picker(name, search string, face func(), rows func(query string) []option, hint func() string) {
	open, query, at := ui.NewSignal(false), ui.NewSignal(""), ui.NewSignal(0)
	list := ui.NewMemoFunc(func() []option {
		if !open.Get() {
			return nil
		}
		return rows(strings.TrimSpace(query.Get()))
	}, nil)
	// The list starts on the current option, or on its first.
	ui.WatchFunc(list.Get, func(now, _ []option) {
		at.Set(max(slices.IndexFunc(now, func(o option) bool { return o.current }), 0))
	}, func(_, _ []option) bool { return false })

	var anchor ui.Element
	anchor = ui.ButtonBase().Label(name).OnClick(func() {
		query.Set("")
		open.Set(!open.Peek())
	}).Style(field, s.Gap(9), s.Justify(s.Start), s.Cursor(s.CursorPointer), s.When(open, s.BorderColor(strong))).Children(func() {
		face()
		glyph("down", 13).Style(s.TextColor(muted))
	})
	ui.Popover(anchor, open, func(box ui.Element) {
		var shown []ui.Element
		choose := func(o option) {
			o.pick()
			open.Set(false)
			anchor.Focus()
		}
		box.Style(s.Padding(6), s.Gap(6), s.Radius(9), s.Background(panel), s.BorderWidth(1), s.BorderColor(line))
		ui.TextInput(query).Placeholder(search).OnTextKey(func(k ui.TextKey) bool {
			now, i := list.Peek(), at.Peek()
			switch {
			case k.Key == ui.KeyEnter:
				if i < len(now) {
					choose(now[i])
				}
			case len(now) > 0 && (k.Key == ui.KeyDown || k.Key == ui.KeyUp):
				// Arrow keys move through the list, around its ends.
				i = (i + 1) % len(now)
				if k.Key == ui.KeyUp {
					i = (at.Peek() + len(now) - 1) % len(now)
				}
				at.Set(i)
				if i < len(shown) {
					shown[i].ScrollIntoView(ui.ScrollIntoViewOptions{})
				}
			default:
				return false
			}
			return true
		}).Style(field).AutoFocus()
		ui.ScrollView().Label(name).Style(s.MaxHeight(204)).Children(func() {
			ui.Dynamic(func() {
				shown = nil
				now := list.Get()
				for i, o := range now {
					row := ui.ButtonBase().Label(o.name).Tooltip(o.tip).OnClick(func() { choose(o) }).Style(
						s.Padding(6, 8), s.Margin(0, 0, 3, 0), s.Gap(9), s.Radius(7), s.Justify(s.Start), s.FontSize(13), s.Cursor(s.CursorPointer),
						s.Hover(s.Background(hover)), s.When(func() bool { return at.Get() == i }, s.Background(soft)), s.When(o.off, s.TextColor(muted)),
					).Children(o.face)
					shown = append(shown, row)
				}
				note := hint()
				if note == "" && len(now) == 0 {
					note = "No matches"
				}
				if note != "" {
					ui.Text(note).Style(small, s.Margin(8))
				}
			})
		})
	}, ui.Placement{MatchWidth: true})
}

func (p *prefs) view(a *app) {
	chosen := func() provider {
		got, _ := a.provider(p.chosen.Get())
		return got
	}
	// Search providers by name or model. Those that work as they are come first.
	providers := func(query string) []option {
		list := slices.Clone(a.providers.Get())
		slices.SortStableFunc(list, func(x, y provider) int {
			switch ux, uy := a.usable(x), a.usable(y); {
			case ux == uy:
				return 0
			case ux:
				return -1
			}
			return 1
		})
		var rows []option
		for _, item := range list {
			newest := a.newest(item)
			if !matches(query, item.Name, label(item.Name), newest, pretty(newest)) {
				continue
			}
			note := pretty(newest)
			if item.Login != "" {
				if note = signedIn(item); note == "" {
					note = "Sign in"
				}
			}
			rows = append(rows, option{name: label(item.Name), current: item.Name == p.chosen.Get(), off: !a.usable(item), face: func() {
				mark(item.Name)
				ui.Text(label(item.Name)).Style(s.Grow(1), s.SingleLine(true))
				ui.Text(note).Style(s.FontSize(11.5), s.TextColor(muted), s.SingleLine(true), s.MaxWidth(s.Percent(55)))
			}, pick: func() {
				p.chosen.Set(item.Name)
				a.fill()
				a.models()
			}})
		}
		return rows
	}
	// The provider's models, then the chosen one and the preset. An account's
	// default leads its list. Any other ID can be typed.
	models := func(query string) []option {
		item, model := chosen(), p.model.Get()
		known := slices.Clone(p.models.Get())
		for _, id := range []string{item.Model, model} {
			if id == "" || slices.ContainsFunc(known, func(m Model) bool { return m.ID == id }) {
				continue
			}
			if item.Login != "" {
				known = slices.Insert(known, 0, Model{ID: id})
			} else {
				known = append(known, Model{ID: id})
			}
		}
		use := func(id string) func() {
			return func() {
				p.model.Set(id)
				p.auto = false
			}
		}
		var rows []option
		for _, m := range known {
			if !matches(query, m.ID, pretty(m.ID)) {
				continue
			}
			date := ""
			if m.Created != nil {
				date = time.Unix(*m.Created, 0).Format("Jan 2006")
			}
			rows = append(rows, option{name: pretty(m.ID), tip: m.ID, current: m.ID == model, pick: use(m.ID), face: func() {
				ui.Text(pretty(m.ID)).Style(s.Grow(1), s.SingleLine(true))
				ui.Text(date).Style(s.FontSize(11.5), s.TextColor(muted))
			}})
		}
		if query != "" && !slices.ContainsFunc(known, func(m Model) bool { return m.ID == query }) {
			rows = append(rows, option{name: "Use “" + query + "”", pick: use(query), face: func() { ui.Text("Use “" + query + "”") }})
		}
		return rows
	}
	hint := func() string {
		item := chosen()
		switch {
		case len(p.models.Get()) > 0:
			return ""
		case item.Login != "":
			return "Type a model your plan includes, or keep the default."
		case item.Optional || item.Configured || strings.TrimSpace(p.key.Get()) != "":
			return "Type a model ID to use it."
		}
		return "Enter a key to list this provider’s models, or type a model ID."
	}
	named := func(name func() string, fill func()) {
		ui.Column().Style(s.Gap(6)).Children(func() {
			ui.Text(name).Style(s.FontSize(12.5), s.FontWeight(s.Medium), s.TextColor(sub))
			fill()
		})
	}
	done := func() { p.open.Set(false) }

	ui.Dialog(p.open, func(box ui.Element) {
		box.Label("Model settings").Style(card, s.Width(420), s.MaxWidth(s.Percent(90)), s.Padding(22), s.Gap(16))
		ui.Row().Children(func() {
			ui.Text("Model settings").Style(s.FontSize(17), s.FontWeight(s.Semibold), s.LetterSpacing(-0.3))
			ui.Spacer()
			tool("cross", "Close", "Close", 17).OnClick(done).Style(s.Padding(5), s.TextColor(muted))
		})
		named(func() string { return "Provider" }, func() {
			picker("Provider", "Search providers", func() {
				ui.DynamicOn(p.chosen.Get, mark)
				ui.Text(func() string { return label(p.chosen.Get()) }).Style(s.Grow(1), s.SingleLine(true))
				ui.Text(func() string { return signedIn(chosen()) }).Style(s.FontSize(11.5), s.TextColor(muted))
			}, providers, func() string { return "" })
		})
		named(func() string { return "Model" }, func() {
			picker("Model", "Search or enter a model ID", func() {
				ui.Text(func() string {
					if id := p.model.Get(); id != "" {
						return pretty(id)
					}
					return "Choose a model"
				}).Style(s.Grow(1), s.SingleLine(true))
			}, models, hint)
		})
		ui.Show(func() bool { return chosen().Name == "custom" }, func() {
			named(func() string { return "API base URL" }, func() {
				ui.TextInput(p.baseURL).Placeholder("http://localhost:4000/v1").OnSubmit(done).OnChange(func() {
					// A saved key belongs to the endpoint the user entered it for.
					p.key.Set("")
					a.soon()
				}).Style(field).Label("API base URL")
			})
		})
		ui.Show(func() bool { return chosen().Login == "" }, func() {
			named(func() string { return chosen().Key }, func() {
				ui.TextInput(p.key).Password(true).Placeholder(func() string {
					switch item := chosen(); {
					case item.Configured && item.Name != "custom":
						return "Using environment key"
					case item.Optional:
						return "Optional"
					}
					return "API key"
				}).OnSubmit(done).OnChange(a.soon).Style(field).Label("API key")
			})
		})
		ui.Row().Hidden(func() bool { return chosen().Login == "" && p.notice.Get() == "" }).Style(s.Gap(12)).Children(func() {
			button("Sign in", func() { ui.Text("Sign in") }).Hidden(func() bool { return chosen().Login == "" }).Disabled(p.signing).OnClick(a.login).
				Style(s.Padding(7, 14), s.BorderWidth(1), s.BorderColor(line), s.Radius(8), s.FontSize(13), s.NoShrink(true))
			ui.Text(p.notice).Selectable().Style(small, s.Grow(1), s.MinWidth(0))
		})
	})
	// Closing the dialog saves it.
	ui.Watch(p.open.Get, func(open, was bool) {
		if was && !open {
			a.apply()
		}
	})
}
