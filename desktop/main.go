// Cody Desktop embeds its local web UI and speaks JSON-RPC to the bundled agent.
package main

import (
	"context"
	"embed"
	"encoding/json"
	"errors"
	"io/fs"
	"log"
	"net/http"
	"os"
	"path/filepath"
	"runtime"
	"sync"

	"github.com/egoist/mygo"
)

//go:embed web
var assets embed.FS

// The Dock icon: the logo on the rounded square macOS apps share.
//
//go:embed app.png
var dock []byte

type Desktop struct {
	mu             sync.Mutex
	binary, folder string
	agent          *worker
	busy           bool
	update         *update
	catalog        catalog
	// environment closes once the login shell's environment is imported.
	environment chan struct{}
}

type provider struct {
	Name       string `json:"name"`
	Login      string `json:"login"`
	Key        string `json:"key"`
	Model      string `json:"model"`
	Configured bool   `json:"configured"`
	Optional   bool   `json:"optional"`
}

type Workspace struct {
	Name string `json:"name"`
	Path string `json:"path"`
}

func (d *Desktop) Workspace() Workspace {
	d.mu.Lock()
	defer d.mu.Unlock()
	if d.folder == "" {
		return Workspace{}
	}
	return Workspace{filepath.Base(d.folder), d.folder}
}

func (d *Desktop) PickFolder(ctx context.Context) (Workspace, error) {
	paths, err := mygo.Dialog.Open(mygo.OpenDialogOptions{Parent: mygo.CallerWindow(ctx), Title: "Open project", Directory: true})
	if err != nil || len(paths) == 0 {
		return Workspace{}, err
	}
	if err = d.setFolder(paths[0]); err != nil {
		return Workspace{}, err
	}
	return d.Workspace(), nil
}

func (d *Desktop) setFolder(name string) error {
	path, err := filepath.Abs(name)
	if err != nil {
		return err
	}
	info, err := os.Stat(path)
	if err != nil {
		return err
	}
	if !info.IsDir() {
		return errors.New("Choose a project folder")
	}
	d.mu.Lock()
	defer d.mu.Unlock()
	if d.busy {
		return errBusy
	}
	d.closeWorker()
	d.folder = path
	return nil
}

// Attachment is a file picked or dropped for the next message. An image
// carries its bytes. Any other file is named by path for Cody to read.
type Attachment struct {
	Path string `json:"path"`
	Name string `json:"name"`
	Type string `json:"type,omitempty"`
	Data []byte `json:"data,omitempty"`
}

// imageLimit is the largest image read into the page, which shrinks it.
const imageLimit = 32 << 20

func (d *Desktop) PickFiles(ctx context.Context) ([]Attachment, error) {
	paths, err := mygo.Dialog.Open(mygo.OpenDialogOptions{Parent: mygo.CallerWindow(ctx), Title: "Attach files", Multiple: true})
	if err != nil {
		return nil, err
	}
	return d.Files(paths), nil
}

// Files describes picked or dropped paths. Unreadable ones are skipped.
func (d *Desktop) Files(paths []string) []Attachment {
	list := []Attachment{}
	for _, path := range paths {
		info, err := os.Stat(path)
		if err != nil || !filepath.IsAbs(path) {
			continue
		}
		file := Attachment{Path: path, Name: filepath.Base(path)}
		if info.Mode().IsRegular() && info.Size() <= imageLimit {
			if data, err := os.ReadFile(path); err == nil {
				switch kind := http.DetectContentType(data); kind {
				case "image/png", "image/jpeg", "image/gif", "image/webp":
					file.Type, file.Data = kind, data
				}
			}
		}
		list = append(list, file)
	}
	return list
}

func (d *Desktop) Providers() ([]provider, error) {
	if d.environment != nil {
		<-d.environment
	}
	data, err := command(d.binary, "--providers-json").Output()
	if err != nil {
		return nil, errors.New("Could not start the bundled Cody engine. Keep both executables together.")
	}
	var list []provider
	if err = json.Unmarshal(data, &list); err != nil || len(list) == 0 {
		return nil, errors.New("Incompatible Cody engine")
	}
	return list, nil
}

func (d *Desktop) Prompt(ctx context.Context, settings Settings, text string, images []string, events *mygo.Channel[string]) (Summary, error) {
	return d.prompt(ctx, settings, text, images, events.Send)
}

// titleBarHeight is the height of the page's header (--bar in web/style.css).
const titleBarHeight = 52

// SetTheme makes the window buttons and dialogs match the page: "light", "dark" or "system".
func (d *Desktop) SetTheme(source string) {
	switch source {
	case "light":
		mygo.Theme.SetSource(mygo.ThemeLight)
	case "dark":
		mygo.Theme.SetSource(mygo.ThemeDark)
	default:
		mygo.Theme.SetSource(mygo.ThemeSystem)
	}
}

func main() {
	exe, err := os.Executable()
	if err != nil {
		log.Fatal(err)
	}
	name := "cody"
	if runtime.GOOS == "windows" {
		name += ".exe"
	}
	d := &Desktop{binary: filepath.Join(filepath.Dir(exe), name), environment: make(chan struct{})}
	go func() {
		importShell()
		close(d.environment)
	}()
	// Without a folder argument Cody works in the home folder, so the first
	// message needs no folder picker.
	folder, _ := os.UserHomeDir()
	if len(os.Args) == 2 {
		folder = os.Args[1]
	}
	if folder != "" {
		if err := d.setFolder(folder); err != nil {
			log.Print(err)
		}
	}

	web, err := fs.Sub(assets, "web")
	if err != nil {
		log.Fatal(err)
	}
	icon, err := fs.ReadFile(web, "icon.png")
	if err != nil {
		log.Fatal(err)
	}
	mygo.App.SetName("Cody")
	mygo.SetFrontend(web)
	mygo.Bind(d)
	mygo.App.WhenReady(func() {
		// The page draws the title bar. The system keeps the window buttons, shadow and edges.
		w := mygo.NewWindow(mygo.WindowOptions{
			Title: "Cody", URL: "/", Width: 1180, Height: 780, MinWidth: 720, MinHeight: 520,
			TitleBarStyle: mygo.TitleBarHidden, TitleBarHeight: titleBarHeight,
			TrafficLightPosition: &mygo.Point{X: 18, Y: (titleBarHeight - 14) / 2},
			BackgroundColor:      "light-dark(#fcfcfa, #0f1218)",
			// A right click offers no Inspect Element.
			Page: mygo.PageOptions{DevTools: mygo.DevToolsDisabled},
		})
		if runtime.GOOS == "darwin" {
			_ = mygo.App.Dock.SetIcon(dock)
		} else {
			_ = w.SetIcon(icon)
		}
	})
	// Quitting installs a downloaded update, so the next launch runs it.
	mygo.App.OnQuit(func() {
		d.shutdown()
		if err := d.install(); err != nil {
			log.Print(err)
		}
	})
	if err := mygo.App.Run(); err != nil {
		log.Fatal(err)
	}
}

// Login opens only the bundled engine, with a fixed sign-in operation.
// The provider client owns the browser flow and its credential store.
func (d *Desktop) Login(name string) error {
	providers, err := d.Providers()
	if err != nil {
		return err
	}
	for _, p := range providers {
		if p.Name == name && p.Login != "" {
			if err := signInTerminal(d.binary, p.Name); err != nil {
				return errors.New("Run " + p.Login + " in a terminal")
			}
			return nil
		}
	}
	return errors.New("Choose an account provider")
}
