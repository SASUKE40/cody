//! Local context reduction. Preserve instructions outside history, the original
//! task, and recent assistant/result pairs. Never run code during compaction.
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

pub fn instructions(agents: bool, skills: &[String], extensions: &[String]) -> Result<String, String> {
    let mut system = String::from(crate::SYSTEM_PROMPT);
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let mut paths = vec![];
    if agents {
        let mut dir = cwd.as_path();
        let root = cwd.ancestors().find(|p| p.join(".git").exists()).unwrap_or(&cwd);
        loop {
            let file = dir.join("AGENTS.md");
            if file.is_file() && !file.is_symlink() {
                paths.push(file);
            }
            if dir == root {
                break;
            }
            let Some(parent) = dir.parent() else {
                break;
            };
            dir = parent;
        }
        paths.reverse();
    }
    for skill in skills {
        let file = Path::new(skill);
        let path = if file.is_file() {
            file.to_owned()
        } else if file.is_dir() {
            file.join("SKILL.md")
        } else {
            [".cody/skills", ".agents/skills"]
                .into_iter()
                .map(|p| cwd.join(p).join(skill).join("SKILL.md"))
                .find(|p| p.is_file())
                .ok_or_else(|| format!("skill not found: {skill}"))?
        };
        paths.push(path);
    }
    for path in paths {
        let s = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        system.push_str(&format!("\n\nInstructions from {}:\n{s}", path.display()));
    }
    if !extensions.is_empty() {
        system.push_str("\n\nPython extensions are loaded. Call globals().keys() to see names and help(function) for usage.");
    }
    Ok(system)
}

pub fn note(history: &mut Vec<Value>, text: &str) {
    let block = json!({"type":"text","text":text});
    if let Some(last) = history.last_mut().filter(|m| m["role"] == "user") {
        if let Some(s) = last["content"].as_str() {
            last["content"] = json!([{"type":"text","text":s}]);
        }
        if let Some(blocks) = last["content"].as_array_mut() {
            blocks.push(block);
            return;
        }
    }
    history.push(json!({"role":"user","content":[block]}));
}

fn excerpt(s: &str, n: usize) -> String {
    let count = s.chars().count();
    if count <= n {
        return s.into();
    }
    let head: String = s.chars().take(n / 2).collect();
    let tail: String = s.chars().skip(count - n / 2).collect();
    format!("{head} … {tail}")
}

// Estimate with serialized bytes so this works offline on any provider.
// Keep tool results next to their calls even when a single result dominates.
pub fn compact(history: &mut Vec<Value>, task: &str, limit: usize, force: bool) -> bool {
    let before = serde_json::to_vec(history).unwrap().len();
    if history.len() < 3 || (!force && before <= limit) {
        return false;
    }
    let target = if force { limit.min(before / 2) } else { limit * 3 / 4 };
    let mut start = history.len();
    let mut used = task.len();
    // Select only complete pairs. The last user message may contain steering.
    while start >= 3 && history[start - 2]["role"] == "assistant" && history[start - 1]["role"] == "user" {
        let bytes = serde_json::to_vec(&history[start - 2..start]).unwrap().len();
        if start != history.len() && used + bytes > target * 2 / 3 {
            break;
        }
        used += bytes;
        start -= 2;
    }
    let mut tail = history[start..].to_vec();
    if used > target * 2 / 3 {
        for m in &mut tail {
            if let Some(blocks) = m["content"].as_array_mut() {
                for b in blocks {
                    if b["type"] == "tool_result"
                        && let Some(s) = b["content"].as_str()
                    {
                        b["content"] = json!(excerpt(s, (target / 10).max(64)));
                    }
                }
            }
        }
    }
    let mut notes = Vec::new();
    let mut errors = Vec::new();
    let mut edits = std::collections::BTreeSet::new();
    for m in &history[..start] {
        if let Some(text) = m["content"].as_str() {
            notes.push(excerpt(text, 500));
        }
        if let Some(blocks) = m["content"].as_array() {
            for b in blocks {
                if b["type"] == "tool_result" {
                    let output = b["content"].as_str().unwrap_or("");
                    edits.extend(output.lines().filter_map(|line| line.strip_prefix("Edited ")));
                    if b["is_error"] == true {
                        errors.push(excerpt(output, 300));
                    }
                } else if let Some(s) = b["text"].as_str().or_else(|| b["input"]["code"].as_str())
                    && s != task
                    && !s.starts_with("[turn ")
                {
                    notes.push(excerpt(s, 400));
                }
            }
        }
    }
    let mut reduced = vec![];
    note(&mut reduced, task);
    let summary = format!(
        "Files reported edited: {}\nEarlier work (excerpts):\n{}\nRecent errors:\n{}",
        excerpt(&edits.into_iter().collect::<Vec<_>>().join(", "), target / 12),
        excerpt(&notes.join("\n"), target / 5),
        excerpt(&errors.join("\n"), target / 10)
    );
    if start > 1 || !notes.is_empty() || !errors.is_empty() {
        note(&mut reduced, &summary);
    }
    reduced.extend(tail);
    if serde_json::to_vec(&reduced).unwrap().len() >= before {
        return false;
    }
    *history = reduced;
    true
}
