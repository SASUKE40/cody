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
		Messages json.RawMessage
	}
	if err = json.NewDecoder(io.LimitReader(f, 32<<20)).Decode(&data); err != nil {
		return Session{}, "", err
	}
	if !data.Ask || data.Mode != "host" || len(data.Messages) == 0 || data.Messages[0] != '[' {
		return Session{}, "", errors.New("Incompatible session")
	}
	data.ID = id
	data.Updated = info.ModTime().UnixMilli()
	return data.Session, string(data.Messages), nil
}

// each reads the chats of the open folder that the desktop can resume, one at a time.
func (d *Desktop) each(see func(Session, string)) error {
	folder := d.Workspace().Path
	if folder == "" {
		return nil
	}
	root, err := os.OpenRoot(folder)
	if err != nil {
		return err
	}
	defer root.Close()
	dir, err := root.Open(filepath.Join(".cody", "sessions"))
	if errors.Is(err, os.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	defer dir.Close()
	files, err := dir.ReadDir(-1)
	if err != nil {
		return err
	}
	for _, file := range files {
		if !file.Type().IsRegular() || !strings.HasSuffix(file.Name(), ".json") {
			continue
		}
		id := strings.TrimSuffix(file.Name(), ".json")
		if s, messages, err := readSession(root, id); err == nil {
			see(s, messages)
		}
	}
	return nil
}

func (d *Desktop) Sessions() ([]Session, error) {
	list := []Session{}
	err := d.each(func(s Session, _ string) { list = append(list, s) })
	sort.Slice(list, func(i, j int) bool { return list[i].Updated > list[j].Updated })
	return list, err
}

// Notes the CLI writes between the user's messages: accounting, context files, restarts,
// retries and the summary of older work.
var noteLine = regexp.MustCompile(`^(\[turn \d+ \| context [\d,]+ tokens \| tokens so far:|\[context (replaced from|file rejected|file unreadable)|Session resumed with a fresh Python interpreter\. Files persist,|An interrupted tool batch may have changed files\. Inspect|Your last reply hit the output token limit and was cut off;|The last response was malformed or incomplete\. No calls ran\.|Files reported edited: .*\nEarlier work \(excerpts\):\n)`)

// A chat's search text is cut here, so one long chat cannot fill the page's memory.
const most = 256 << 10

// said gives what the user and the model wrote in a chat, without code or its output.
func said(messages string) string {
	var list []struct {
		Role    string
		Content json.RawMessage
	}
	if json.Unmarshal([]byte(messages), &list) != nil {
		return ""
	}
	var text strings.Builder
	for _, m := range list {
		if m.Role != "user" && m.Role != "assistant" {
			continue
		}
		var blocks []struct{ Type, Text string }
		var plain string
		if json.Unmarshal(m.Content, &plain) == nil {
			blocks = append(blocks, struct{ Type, Text string }{"text", plain})
		} else if json.Unmarshal(m.Content, &blocks) != nil {
			continue
		}
		for _, b := range blocks {
			if b.Type != "text" || m.Role == "user" && noteLine.MatchString(b.Text) {
				continue
			}
			text.WriteString(b.Text)
			text.WriteByte('\n')
			if text.Len() >= most {
				return strings.ToValidUTF8(text.String()[:most], "")
			}
		}
	}
	return text.String()
}

// Transcripts gives the text of each chat by its ID, for search.
func (d *Desktop) Transcripts() (map[string]string, error) {
	texts := map[string]string{}
	err := d.each(func(s Session, messages string) { texts[s.ID] = said(messages) })
	return texts, err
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
