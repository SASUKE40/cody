// Cody Desktop embeds its local web UI and speaks JSON-RPC to the bundled agent.
package main

import (
	"context"
	"embed"
	"encoding/json"
	"errors"
	"io/fs"
	"log"
	"os"
	"path/filepath"
	"runtime"
	"sync"

	"github.com/egoist/mygo"
)

//go:embed web
var assets embed.FS

type Desktop struct {
	mu             sync.Mutex
	binary, folder string
	agent          *worker
	busy           bool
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

func (d *Desktop) Providers() ([]provider, error) {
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

func (d *Desktop) Prompt(ctx context.Context, settings Settings, text string, events *mygo.Channel[string]) (Summary, error) {
	return d.prompt(ctx, settings, text, events.Send)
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
	d := &Desktop{binary: filepath.Join(filepath.Dir(exe), name)}
	if len(os.Args) == 2 {
		if err := d.setFolder(os.Args[1]); err != nil {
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
		})
		if runtime.GOOS == "darwin" {
			_ = mygo.App.Dock.SetIcon(icon)
		} else {
			_ = w.SetIcon(icon)
		}
	})
	mygo.App.OnQuit(d.shutdown)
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
