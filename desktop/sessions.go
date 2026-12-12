package main

import (
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
)

type Session struct {
	ID       string `json:"id"`
	Task     string `json:"task"`
	Provider string `json:"provider"`
	Model    string `json:"model"`
	Updated  int64  `json:"updated"`
}

var sessionID = regexp.MustCompile(`^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$`)

func validID(id string) bool { return sessionID.MatchString(id) }

// Only show sessions that the desktop can resume under the same policy.
// The folder and its checkpoints are untrusted data, including symlinks.
func readSession(root *os.Root, id string) (Session, string, error) {
	if !validID(id) {
		return Session{}, "", errors.New("Invalid session ID")
	}
	f, err := root.Open(filepath.Join(".cody", "sessions", id+".json"))
	if err != nil {
		return Session{}, "", err
	}
	defer f.Close()
	info, err := f.Stat()
	if err != nil || !info.Mode().IsRegular() || info.Size() > 32<<20 {
		return Session{}, "", errors.New("Invalid session file")
	}
	var data struct {
		Session
		Ask      bool
		Mode     string
		Verify   *string
		Messages json.RawMessage
	}
	if err = json.NewDecoder(io.LimitReader(f, 32<<20)).Decode(&data); err != nil {
		return Session{}, "", err
	}
	if !data.Ask || data.Mode != "host" || data.Verify != nil || len(data.Messages) == 0 || data.Messages[0] != '[' {
		return Session{}, "", errors.New("Incompatible session")
	}
	data.ID = id
	data.Updated = info.ModTime().UnixMilli()
	return data.Session, string(data.Messages), nil
}

func (d *Desktop) Sessions() ([]Session, error) {
	folder := d.Workspace().Path
	if folder == "" {
		return []Session{}, nil
	}
	root, err := os.OpenRoot(folder)
	if err != nil {
		return nil, err
	}
	defer root.Close()
	dir, err := root.Open(filepath.Join(".cody", "sessions"))
	if errors.Is(err, os.ErrNotExist) {
		return []Session{}, nil
	}
	if err != nil {
		return nil, err
	}
	defer dir.Close()
	files, err := dir.ReadDir(-1)
	if err != nil {
		return nil, err
	}
	list := []Session{}
	for _, file := range files {
		if !file.Type().IsRegular() || !strings.HasSuffix(file.Name(), ".json") {
			continue
		}
		id := strings.TrimSuffix(file.Name(), ".json")
		s, _, err := readSession(root, id)
		if err == nil {
			list = append(list, s)
		}
	}
	sort.Slice(list, func(i, j int) bool { return list[i].Updated > list[j].Updated })
	return list, nil
}

func (d *Desktop) History(id string) (string, error) {
	root, err := os.OpenRoot(d.Workspace().Path)
	if err != nil {
		return "", err
	}
	defer root.Close()
	_, messages, err := readSession(root, id)
	return messages, err
}
