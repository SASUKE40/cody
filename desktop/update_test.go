package main

import (
	"archive/tar"
	"archive/zip"
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"fmt"
	"io/fs"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

// release packs a build as the release workflow does and returns the archive.
func release(t *testing.T) []byte {
	t.Helper()
	dir := t.TempDir()
	root, bin := dir, dir
	if runtime.GOOS == "darwin" {
		// A bundle is only accepted with a valid signature, so pack real executables.
		bin = filepath.Join(dir, "Cody.app", "Contents", "MacOS")
		must(t, os.MkdirAll(bin, 0o755))
		must(t, os.WriteFile(filepath.Join(bin, "..", "Info.plist"), []byte(`<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>CFBundleExecutable</key><string>cody-desktop</string>
<key>CFBundleIdentifier</key><string>test.cody</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>`), 0o644))
	}
	self, err := os.ReadFile(os.Args[0])
	must(t, err)
	for _, name := range []string{"cody", "cody-desktop"} {
		must(t, os.WriteFile(filepath.Join(bin, name+suffix), self, 0o755))
	}
	if runtime.GOOS == "darwin" {
		for _, path := range []string{filepath.Join(bin, "cody"), filepath.Join(dir, "Cody.app")} {
			if out, err := exec.Command("codesign", "--force", "--sign", "-", path).CombinedOutput(); err != nil {
				t.Fatalf("%v: %s", err, out)
			}
		}
	}
	var packed bytes.Buffer
	zipped, tarred := zip.NewWriter(&packed), (*tar.Writer)(nil)
	squeezed := gzip.NewWriter(&packed)
	if runtime.GOOS == "linux" {
		tarred = tar.NewWriter(squeezed)
	}
	must(t, filepath.WalkDir(root, func(path string, entry fs.DirEntry, err error) error {
		if err != nil || entry.IsDir() {
			return err
		}
		info, _ := entry.Info()
		data, _ := os.ReadFile(path)
		name, _ := filepath.Rel(root, path)
		if tarred != nil {
			header, _ := tar.FileInfoHeader(info, "")
			header.Name = filepath.ToSlash(name)
			tarred.WriteHeader(header)
			_, err = tarred.Write(data)
			return err
		}
		header, _ := zip.FileInfoHeader(info)
		header.Name = filepath.ToSlash(name)
		file, _ := zipped.CreateHeader(header)
		_, err = file.Write(data)
		return err
	}))
	if tarred != nil {
		must(t, tarred.Close())
		must(t, squeezed.Close())
	} else {
		must(t, zipped.Close())
	}
	return packed.Bytes()
}

// suffix ends the name of an executable.
var suffix = map[bool]string{true: ".exe"}[runtime.GOOS == "windows"]

func must(t *testing.T, err error) {
	t.Helper()
	if err != nil {
		t.Fatal(err)
	}
}

func TestUpdate(t *testing.T) {
	if archiveName() == "" {
		t.Skip("no releases for this platform")
	}
	archive, listed := release(t), ""
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch {
		case r.URL.Path == "/latest/download/SHA256SUMS":
			http.Redirect(w, r, "/download/v2.0.0/SHA256SUMS", http.StatusFound)
		case strings.HasSuffix(r.URL.Path, "/SHA256SUMS"):
			fmt.Fprintf(w, "%s  %s\n", listed, archiveName())
		case r.URL.Path == "/download/v2.0.0/"+archiveName():
			w.Write(archive)
		default:
			http.NotFound(w, r)
		}
	}))
	defer server.Close()

	// The installed copy: a bundle on macOS, two executables elsewhere.
	root := t.TempDir()
	bin, whole := root, ""
	if runtime.GOOS == "darwin" {
		whole = filepath.Join(root, "Mine.app")
		bin = filepath.Join(whole, "Contents", "MacOS")
		must(t, os.MkdirAll(bin, 0o755))
	}
	exe := filepath.Join(bin, "cody-desktop"+suffix)
	engine := filepath.Join(bin, "cody"+suffix)
	for _, path := range []string{exe, engine} {
		must(t, os.WriteFile(path, []byte("old"), 0o755))
	}
	installed := func() string {
		data, err := os.ReadFile(engine)
		must(t, err)
		return string(data)
	}
	stage := filepath.Join(root, ".cody-update")

	listed = fmt.Sprintf("%x", sha256.Sum256(archive))
	for _, current := range []string{"2.0.0", "2.0.1", "10.0.0"} {
		if found, err := findUpdate(server.URL, current, exe); found != nil || err != nil {
			t.Fatalf("%s: %v %v", current, found, err)
		}
	}
	// A download that does not match its checksum leaves nothing behind.
	listed = fmt.Sprintf("%x", sha256.Sum256([]byte("another build")))
	if found, err := findUpdate(server.URL, "1.9.9", exe); found != nil || err == nil {
		t.Fatal(found, err)
	}
	if _, err := os.Stat(stage); err == nil || installed() != "old" {
		t.Fatal("a refused update changed the installation")
	}

	listed = fmt.Sprintf("%x", sha256.Sum256(archive))
	found, err := findUpdate(server.URL, "1.9.9", exe)
	must(t, err)
	if found == nil || found.version != "2.0.0" || installed() != "old" {
		t.Fatal(found)
	}
	must(t, found.apply())
	info, err := os.Stat(exe)
	must(t, err)
	if installed() == "old" || info.Size() < 1000 || (runtime.GOOS != "windows" && info.Mode()&0o111 == 0) {
		t.Fatal("the update was not installed")
	}
	if entries, _ := os.ReadDir(root); len(entries) != map[bool]int{true: 1, false: 2}[whole != ""] {
		t.Fatal("the update left files behind", entries)
	}
}
