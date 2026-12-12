package main

// Cody Desktop updates itself from the project's GitHub releases. The archive
// must match the release's SHA256SUMS, as in scripts/install.sh. It is
// unpacked next to the running copy and swapped in on restart or quit.

import (
	"archive/tar"
	"archive/zip"
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"log"
	"net/http"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/egoist/mygo"
)

const (
	releases     = "https://github.com/SASUKE40/cody/releases"
	archiveLimit = 256 << 20
)

// update is a newer release, unpacked and ready to replace the running copy.
type update struct {
	version string
	stage   string
	// swaps pairs each unpacked path with the installed path it replaces.
	swaps [][2]string
}

func archiveName() string {
	system := map[string]string{"darwin": "macos", "windows": "windows", "linux": "linux"}[runtime.GOOS]
	arch := map[string]string{"amd64": "x86_64", "arm64": "arm64"}[runtime.GOARCH]
	if system == "" || arch == "" || (system == "windows" && arch != "x86_64") {
		return ""
	}
	if system == "linux" {
		return "cody-desktop-linux-" + arch + ".tar.gz"
	}
	return "cody-desktop-" + system + "-" + arch + ".zip"
}

func version(tag string) (v [3]int, ok bool) {
	parts := strings.Split(strings.TrimPrefix(tag, "v"), ".")
	if len(parts) != 3 {
		return v, false
	}
	for i, part := range parts {
		n, err := strconv.ParseUint(part, 10, 31)
		if err != nil || strings.HasPrefix(part, "+") {
			return v, false
		}
		v[i] = int(n)
	}
	return v, true
}

func download(client *http.Client, url string, limit int64) ([]byte, error) {
	response, err := client.Get(url)
	if err != nil {
		return nil, err
	}
	defer response.Body.Close()
	if response.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("%s: %s", url, response.Status)
	}
	data, err := io.ReadAll(io.LimitReader(response.Body, limit+1))
	if err == nil && int64(len(data)) > limit {
		err = fmt.Errorf("%s is too large", url)
	}
	return data, err
}

// findUpdate stages the latest release next to exe when it is newer than
// current. It returns nil when there is nothing to install.
func findUpdate(base, current, exe string) (*update, error) {
	name := archiveName()
	now, ok := version(current)
	if name == "" || !ok {
		return nil, errors.New("no releases for this build")
	}
	// The latest release redirects to its tag.
	first := &http.Client{Timeout: 30 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error {
		return http.ErrUseLastResponse
	}}
	response, err := first.Get(base + "/latest/download/SHA256SUMS")
	if err != nil {
		return nil, err
	}
	response.Body.Close()
	parts := strings.Split(response.Header.Get("Location"), "/")
	latest, ok := [3]int{}, false
	if len(parts) > 1 {
		latest, ok = version(parts[len(parts)-2])
	}
	if !ok {
		return nil, errors.New("could not find the latest Cody release")
	}
	if slices.Compare(latest[:], now[:]) <= 0 {
		return nil, nil
	}
	next := fmt.Sprintf("%d.%d.%d", latest[0], latest[1], latest[2])
	client := &http.Client{Timeout: 10 * time.Minute}
	sums, err := download(client, base+"/download/v"+next+"/SHA256SUMS", 1<<20)
	if err != nil {
		return nil, err
	}
	archive, err := download(client, base+"/download/v"+next+"/"+name, archiveLimit)
	if err != nil {
		return nil, err
	}
	digest := sha256.Sum256(archive)
	if !slices.Contains(strings.Split(string(sums), "\n"), hex.EncodeToString(digest[:])+"  "+name) {
		return nil, fmt.Errorf("%s does not match the checksum of Cody %s", name, next)
	}

	// On macOS the whole bundle is replaced, so its signature stays valid.
	root, files := filepath.Dir(exe), []string{filepath.Base(exe), "cody" + filepath.Ext(exe)}
	u := &update{version: next}
	if runtime.GOOS == "darwin" {
		app := filepath.Dir(filepath.Dir(root))
		if filepath.Ext(app) != ".app" {
			return nil, errors.New("Cody is not running from an app bundle")
		}
		root = filepath.Dir(app)
		u.stage = filepath.Join(root, ".cody-update")
		u.swaps = [][2]string{{filepath.Join(u.stage, "Cody.app"), app}}
		for i, file := range files {
			files[i] = filepath.Join("Cody.app", "Contents", "MacOS", file)
		}
	} else {
		u.stage = filepath.Join(root, ".cody-update")
		for _, file := range files {
			u.swaps = append(u.swaps, [2]string{filepath.Join(u.stage, file), filepath.Join(root, file)})
		}
	}
	if err = os.RemoveAll(u.stage); err == nil {
		err = unpack(archive, u.stage)
	}
	for _, file := range files {
		if info, statErr := os.Stat(filepath.Join(u.stage, file)); err == nil && (statErr != nil || info.Mode()&0o111 == 0 && runtime.GOOS != "windows") {
			err = fmt.Errorf("Cody %s has no %s", next, file)
		}
	}
	if err == nil && runtime.GOOS == "darwin" {
		err = command("codesign", "--verify", "--deep", "--strict", u.swaps[0][0]).Run()
	}
	if err != nil {
		os.RemoveAll(u.stage)
		return nil, err
	}
	return u, nil
}

// unpack writes the regular files of a release archive under dir.
func unpack(archive []byte, dir string) error {
	write := func(name string, mode fs.FileMode, from io.Reader) error {
		if !filepath.IsLocal(name) {
			return fmt.Errorf("unsafe path %q in the update", name)
		}
		path := filepath.Join(dir, filepath.FromSlash(name))
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			return err
		}
		file, err := os.OpenFile(path, os.O_CREATE|os.O_EXCL|os.O_WRONLY, mode.Perm()|0o600)
		if err != nil {
			return err
		}
		_, err = io.Copy(file, io.LimitReader(from, archiveLimit))
		return errors.Join(err, file.Close())
	}
	if runtime.GOOS == "linux" {
		packed, err := gzip.NewReader(bytes.NewReader(archive))
		if err != nil {
			return err
		}
		for files := tar.NewReader(packed); ; {
			header, err := files.Next()
			if err == io.EOF {
				return nil
			}
			if err == nil && header.Typeflag != tar.TypeReg {
				err = fmt.Errorf("unexpected %q in the update", header.Name)
			}
			if err == nil {
				err = write(header.Name, header.FileInfo().Mode(), files)
			}
			if err != nil {
				return err
			}
		}
	}
	files, err := zip.NewReader(bytes.NewReader(archive), int64(len(archive)))
	if err != nil {
		return err
	}
	for _, file := range files.File {
		// ditto stores extended attributes as ._ entries, which are not part of the bundle.
		if file.FileInfo().IsDir() || strings.HasPrefix(filepath.Base(file.Name), "._") {
			continue
		}
		if !file.Mode().IsRegular() {
			return fmt.Errorf("unexpected %q in the update", file.Name)
		}
		from, err := file.Open()
		if err != nil {
			return err
		}
		err = write(file.Name, file.Mode(), from)
		from.Close()
		if err != nil {
			return err
		}
	}
	return nil
}

// apply swaps the unpacked release in. A failure puts the running copy back.
func (u *update) apply() (err error) {
	done := 0
	for ; done < len(u.swaps) && err == nil; done++ {
		from, to := u.swaps[done][0], u.swaps[done][1]
		// A running executable can be renamed on every platform, not overwritten.
		if err = os.Rename(to, from+".old"); err == nil {
			if err = os.Rename(from, to); err != nil {
				os.Rename(from+".old", to)
			}
		}
	}
	if err != nil {
		for _, swap := range u.swaps[:done-1] {
			os.Rename(swap[1], swap[0])
			os.Rename(swap[0]+".old", swap[1])
		}
	}
	// Windows keeps the old executables until they exit. The next check removes them.
	os.RemoveAll(u.stage)
	return err
}

// Update looks for a newer release and returns its version once it is ready
// to install, or "" when there is none. A development build keeps itself.
func (d *Desktop) Update() string {
	exe, err := os.Executable()
	if err == nil {
		exe, err = filepath.EvalSymlinks(exe)
	}
	if err != nil || os.Getenv("CODY_NO_UPDATE") != "" || slices.Contains(strings.Split(filepath.ToSlash(exe), "/"), "target") {
		return ""
	}
	out, err := command(d.binary, "--version").Output()
	if err != nil {
		return ""
	}
	base := releases
	// A mirror serves the same layout as GitHub releases.
	if mirror := os.Getenv("CODY_UPDATE_URL"); mirror != "" {
		base = strings.TrimRight(mirror, "/")
	}
	found, err := findUpdate(base, strings.TrimPrefix(strings.TrimSpace(string(out)), "cody "), exe)
	if found == nil {
		if err != nil {
			log.Print("update: ", err)
		}
		return ""
	}
	d.mu.Lock()
	defer d.mu.Unlock()
	d.update = found
	return found.version
}

// install swaps in the release Update found, once.
func (d *Desktop) install() error {
	d.mu.Lock()
	found := d.update
	d.update = nil
	d.mu.Unlock()
	if found == nil {
		return nil
	}
	return found.apply()
}

// Restart installs the update and starts Cody again.
func (d *Desktop) Restart() error {
	d.mu.Lock()
	busy := d.busy
	d.mu.Unlock()
	if busy {
		return errBusy
	}
	d.shutdown()
	if err := d.install(); err != nil {
		return err
	}
	mygo.App.Relaunch()
	return nil
}
