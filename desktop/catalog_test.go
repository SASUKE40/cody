package main

import "testing"

func TestCatalog(t *testing.T) {
	found := parseCatalog([]byte(`{"google":{"models":{
		"old":{"id":"old","release_date":"2026-01-02","tool_call":true,"modalities":{"output":["text"]}},
		"new-special":{"id":"new-special","release_date":"2026-11-18","tool_call":true,"modalities":{"output":["text"]}},
		"new":{"id":"new","release_date":"2026-11-18","tool_call":true,"modalities":{"output":["text"]}},
		"retired":{"id":"retired","release_date":"2026-12-01","tool_call":true,"status":"deprecated","modalities":{"output":["text"]}},
		"painter":{"id":"painter","release_date":"2026-12-01","tool_call":true,"modalities":{"output":["text","image"]}},
		"no-tools":{"id":"no-tools","release_date":"2026-12-01","modalities":{"output":["text"]}},
		"undated":{"id":"undated","tool_call":true,"modalities":{"output":["text"]}}
	}},"unknown":{"models":{"x":{"id":"x","release_date":"2026-12-01","tool_call":true,"modalities":{"output":["text"]}}}}}`))
	list := found["gemini"]
	if len(list) != 3 || list[0].ID != "new" || list[1].ID != "new-special" || list[2].ID != "old" || *list[2].Created != 1767312000 {
		t.Fatal(list)
	}
	if len(found["openai"]) != 0 || found["unknown"] != nil || parseCatalog([]byte("<html>")) != nil {
		t.Fatal(found)
	}
}
