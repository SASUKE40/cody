package main

// The look of the window: its colors, its two themes, its icons and the
// small parts every pane uses.

import (
	"embed"
	"path"
	"strings"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

func pair(light, dark string) s.Color { return s.LightDark(s.Hex(light), s.Hex(dark)) }

var (
	paper = pair("#fcfcfa", "#0f1218")
	rail  = pair("#f6f6f3", "#0c0f14")
	panel = pair("#ffffff", "#161a22")
	ink   = pair("#14171f", "#f2f3f5")
	sub   = pair("#5a606d", "#a9b0bf")
	muted = pair("#868b96", "#7d8495")
	line  = pair("#e4e4df", "#252b37")
	hover = pair("#14171f0a", "#ffffff0b")
	soft  = pair("#14171f0d", "#ffffff10")
	blue  = pair("#2852f8", "#8aa4ff")
	warn  = pair("#c2383b", "#ff9f9e")
	dot   = pair("#cdd3e3", "#39435c")
	code  = pair("#12151d", "#0a0d13")
	// Fields darken their border while they have the keyboard.
	strong = pair("#9c9ea0", "#6d7380")
	shade  = s.RGBA(15, 20, 33, 0.25)
)

const mono = "ui-monospace, SF Mono, Menlo, Consolas, monospace"

func theme(base *ui.Theme, paper, panel, ink, muted, line, blue, warn string) *ui.Theme {
	t := *base
	back, text := s.Hex(paper), s.Hex(ink)
	t.Background = back
	t.Surface = s.Hex(panel)
	t.SurfaceHover = text.Alpha(0.05).Over(t.Surface)
	t.SurfacePressed = text.Alpha(0.09).Over(t.Surface)
	t.Border = s.Hex(line)
	t.Text = text
	t.TextMuted = s.Hex(muted)
	// The main action is ink on paper, as the rest of the window.
	t.Accent = text
	t.AccentHover = text.Mix(back, 0.16)
	t.AccentPressed = text.Mix(back, 0.28)
	t.AccentText = back
	t.InactiveAccent = text.Mix(back, 0.35)
	t.Danger = s.Hex(warn)
	t.Selection = s.Hex(blue).Alpha(0.28)
	t.Focus = text.Alpha(0.22)
	t.FontSize = 14
	t.Radius = 7
	return &t
}

var (
	lightTheme = theme(ui.LightTheme(), "#fcfcfa", "#ffffff", "#14171f", "#868b96", "#e4e4df", "#2852f8", "#c2383b")
	darkTheme  = theme(ui.DarkTheme(), "#0f1218", "#161a22", "#f2f3f5", "#7d8495", "#252b37", "#8aa4ff", "#ff9f9e")
)

//go:embed icons/*.svg
var iconFiles embed.FS

// glyphs holds the icons by name. A provider's mark is named logo-<provider>.
var glyphs = map[string]*ui.SVG{}

func init() {
	files, err := iconFiles.ReadDir("icons")
	if err != nil {
		panic(err)
	}
	for _, file := range files {
		data, err := iconFiles.ReadFile(path.Join("icons", file.Name()))
		if err != nil {
			panic(err)
		}
		glyphs[strings.TrimSuffix(file.Name(), ".svg")] = ui.MustParseSVG(data)
	}
}

var logo, _ = ui.DecodeBitmap(icon)

func glyph(name string, size float32) ui.Element {
	return ui.Icon(glyphs[name]).Style(s.Width(size), s.Height(size), s.NoShrink(true))
}

var (
	// plain is the look of the buttons: no face until the pointer is over them.
	plain = s.Of(s.Gap(9), s.Padding(7, 10), s.Radius(7), s.FontWeight(s.Medium), s.Justify(s.Start),
		s.Cursor(s.CursorPointer), s.Hover(s.Background(hover)), s.Pressed(s.Background(soft)))
	// quiet buttons are in the secondary color until the pointer is over them.
	quiet = s.Of(s.TextColor(sub), s.Hover(s.TextColor(ink)))
	// field is the look of the settings' fields and lists.
	field = s.Of(s.Width(s.Fill), s.Height(38), s.Padding(8, 10), s.Background(paper), s.BorderWidth(1), s.BorderColor(line),
		s.Radius(7), s.FontSize(13.5), s.Focused(s.BorderColor(strong)))
	small = s.Of(s.FontSize(12.5), s.TextColor(muted))
	card  = s.Of(s.Background(panel), s.BorderWidth(1), s.BorderColor(line), s.Radius(14),
		s.Shadow(s.BoxShadow{Y: 24, Blur: 64, Spread: -16, Color: shade}))
)

// button makes a button without a face that shows what fill makes.
func button(name string, fill func()) ui.Element {
	return ui.ButtonBase().Label(name).Style(plain).Children(fill)
}

// tool makes a button that shows only an icon.
func tool(icon, name, tip string, size float32) ui.Element {
	return button(name, func() { glyph(icon, size) }).Tooltip(tip).Style(s.Padding(7), quiet)
}

// names gives the providers whose name is not their ID with a capital.
var names = map[string]string{
	"chatgpt": "ChatGPT", "claude": "Claude", "gemini-cli": "Gemini account", "copilot": "GitHub Copilot",
	"anthropic": "Anthropic", "openai": "OpenAI", "openrouter": "OpenRouter", "gemini": "Gemini",
	"deepseek": "DeepSeek", "xai": "xAI", "lmstudio": "LM Studio", "zai": "Z.ai", "custom": "Custom",
}

func label(name string) string {
	if known := names[name]; known != "" || name == "" {
		return known
	}
	return strings.ToUpper(name[:1]) + name[1:]
}

// Providers that share a mark. One without a mark shows its initial.
var marks = map[string]string{"chatgpt": "openai", "gemini-cli": "gemini"}

func mark(name string) {
	id := name
	if shared := marks[name]; shared != "" {
		id = shared
	}
	if glyphs["logo-"+id] != nil {
		glyph("logo-"+id, 14)
		return
	}
	initial := strings.ToUpper(label(name + " ")[:1])
	ui.Text(initial).Style(s.Width(16), s.Height(16), s.NoShrink(true), s.Radius(4), s.Background(soft), s.FontSize(10),
		s.FontWeight(s.Semibold), s.TextAlign(s.Center), s.FixedLineHeight(16))
}

// Words of a model ID that are not written as plain capitalized words.
var spelled = map[string]string{"gpt": "GPT", "glm": "GLM", "oss": "OSS", "mai": "MAI", "ai": "AI", "deepseek": "DeepSeek"}

func digits(part string) int {
	n := 0
	for _, r := range part {
		if r >= '0' && r <= '9' {
			n++
		}
	}
	return n
}

// A number of one or two digits: a part of a version.
func version2(part string) bool { return part != "" && len(part) <= 2 && digits(part) == len(part) }

// pretty gives a model ID as a name: gpt-6.3-astra reads GPT 6.3 Astra. The
// folder of an ID such as openai/gpt-oss-120b is left out, and a :variant
// goes in brackets.
func pretty(id string) string {
	name, variant, _ := strings.Cut(id[strings.LastIndex(id, "/")+1:], ":")
	variant, _, _ = strings.Cut(variant, ":")
	var words []string
	for _, part := range strings.FieldsFunc(name, func(r rune) bool { return r == '-' || r == '_' }) {
		last := ""
		if len(words) > 0 {
			last = words[len(words)-1]
		}
		switch known := spelled[strings.ToLower(part)]; {
		// claude-opus-5-5 is version 5.5.
		case version2(part) && version2(last):
			words[len(words)-1] = last + "." + part
		case known != "":
			words = append(words, known)
		// Sizes and short version tags: 120b, v4, k3.1, a3b.
		case part[0] >= '0' && part[0] <= '9' || len(part) <= 4 && digits(part) > 0:
			words = append(words, strings.ToUpper(part))
		default:
			words = append(words, strings.ToUpper(part[:1])+part[1:])
		}
	}
	out := strings.Join(words, " ")
	if variant != "" {
		out += " (" + variant + ")"
	}
	if out == "" {
		return id
	}
	return out
}
