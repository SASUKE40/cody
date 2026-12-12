package main

// A provider lists its models only for a key. Without one, models.dev, a
// public catalogue, names them with their release dates. Accounts are left
// out: what a plan includes is for its client to say.

import (
	"cmp"
	"encoding/json"
	"net/http"
	"slices"
	"sync"
	"time"
)

const catalogURL = "https://models.dev/api.json"

// catalogNames maps Cody's providers to the catalogue's.
var catalogNames = map[string]string{
	"anthropic": "anthropic", "openai": "openai", "gemini": "google", "deepseek": "deepseek", "mistral": "mistral",
	"groq": "groq", "xai": "xai", "openrouter": "openrouter", "together": "togetherai", "fireworks": "fireworks-ai",
	"cerebras": "cerebras", "moonshot": "moonshotai", "zai": "zai",
}

type catalog struct {
	mu     sync.Mutex
	models map[string][]Model
}

// parseCatalog keeps the models that can hold a tool conversation, newest
// first. Of models released together, the plainest name leads.
func parseCatalog(data []byte) map[string][]Model {
	var raw map[string]struct {
		Models map[string]struct {
			ID         string `json:"id"`
			Released   string `json:"release_date"`
			ToolCall   bool   `json:"tool_call"`
			Status     string `json:"status"`
			Modalities struct {
				Output []string `json:"output"`
			} `json:"modalities"`
		} `json:"models"`
	}
	if json.Unmarshal(data, &raw) != nil {
		return nil
	}
	found := map[string][]Model{}
	for name, theirs := range catalogNames {
		list := []Model{}
		for _, m := range raw[theirs].Models {
			day, err := time.Parse(time.DateOnly, m.Released)
			if m.ID == "" || err != nil || !m.ToolCall || m.Status == "deprecated" || !slices.Equal(m.Modalities.Output, []string{"text"}) {
				continue
			}
			created := day.Unix()
			list = append(list, Model{m.ID, &created})
		}
		slices.SortFunc(list, func(a, b Model) int {
			return cmp.Or(cmp.Compare(*b.Created, *a.Created), cmp.Compare(len(a.ID), len(b.ID)), cmp.Compare(a.ID, b.ID))
		})
		found[name] = list
	}
	return found
}

// list returns the catalogue's models of a provider. It is fetched once.
func (c *catalog) list(name string) []Model {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.models == nil {
		client := &http.Client{Timeout: 20 * time.Second}
		if data, err := download(client, catalogURL, 64<<20); err == nil {
			c.models = parseCatalog(data)
		}
	}
	return c.models[name]
}
