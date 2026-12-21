//! Local context reduction. Preserve instructions outside history, the original
//! task, the current request, and recent assistant/result pairs. Never run code during compaction.
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

/// Update the existing file in place so the Python sandbox's bind mount stays live.
pub fn write(path: &Path, history: &[Value]) -> Result<String, String> {
    if path.is_symlink() {
        return Err("refusing symlink in run state: context.json".into());
    }
    let snapshot = serde_json::to_string(history).map_err(|e| e.to_string())?;
    fs::write(path, &snapshot).map_err(|e| format!("context.json: {e}"))?;
    Ok(snapshot)
}

pub fn edited(path: &Path, snapshot: &str, after_reply: bool) -> Result<Option<Vec<Value>>, String> {
    if path.is_symlink() {
        return Err("refusing symlink in run state: context.json".into());
    }
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    if text == snapshot {
        return Ok(None);
    }
    let messages = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    crate::validate_history(&messages, after_reply).map(Some)
}

pub fn instructions(cwd: &Path, agents: bool, skills: &[String], extensions: &[String]) -> Result<String, String> {
    let mut system = String::from(crate::SYSTEM_PROMPT);
    let mut paths = vec![];
    if agents {
        let mut dir = cwd;
        let root = cwd.ancestors().find(|p| p.join(".git").exists()).unwrap_or(cwd);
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
    push(history, json!({"type":"text","text":text}));
}

/// Add images to the user message that carries their note.
pub fn attach(history: &mut Vec<Value>, images: Vec<Value>) {
    for image in images {
        push(history, image);
    }
}

fn push(history: &mut Vec<Value>, block: Value) {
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

// The blocks of a message. A model may write its text as a plain string.
fn blocks(message: &Value) -> Vec<Value> {
    match &message["content"] {
        Value::String(text) => vec![json!({"type":"text","text":text})],
        content => content.as_array().cloned().unwrap_or_default(),
    }
}

fn images(message: &Value) -> impl Iterator<Item = &Value> {
    message["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "image")
}

// Estimate with serialized bytes so this works offline on any provider.
// An image costs about a page of text, whatever its size in base64.
fn size(messages: &[Value]) -> usize {
    let data: usize = messages.iter().flat_map(images).map(|b| crate::image::data(b).len().saturating_sub(4096)).sum();
    serde_json::to_vec(messages).unwrap().len() - data
}

// Keep tool results next to their calls even when a single result dominates.
// `current` is what the user has asked for since the last answer, when that is not the task.
pub fn compact(history: &mut Vec<Value>, task: &str, current: &[String], limit: usize, force: bool) -> bool {
    let before = size(history);
    if history.len() < 3 || (!force && before <= limit) {
        return false;
    }
    let target = if force { limit.min(before / 2) } else { limit * 3 / 4 };
    let mut start = history.len();
    let mut used = task.len() + current.iter().map(String::len).sum::<usize>();
    // Select only complete pairs. The last user message may contain steering.
    while start >= 3 && history[start - 2]["role"] == "assistant" && history[start - 1]["role"] == "user" {
        let bytes = size(&history[start - 2..start]);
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
    // The task and the current requests keep the images that follow them. The
    // task opens the history, even when the model has reworded it.
    let mut kept: Vec<(&str, Vec<Value>)> = std::iter::once(task).chain(current.iter().map(String::as_str)).map(|s| (s, vec![])).collect();
    let mut owner = Some(0);
    let mut dropped = 0;
    for (i, b) in history[..start].iter().flat_map(blocks).enumerate() {
        if b["type"] == "tool_result" {
            let output = b["content"].as_str().unwrap_or("");
            edits.extend(output.lines().filter_map(|line| line.strip_prefix("Edited ")).map(str::to_owned));
            if b["is_error"] == true {
                errors.push(excerpt(output, 300));
            }
        } else if b["type"] == "image" {
            match owner {
                Some(k) => kept[k].1.push(b),
                None => dropped += 1,
            }
        } else if let Some(s) = b["text"].as_str().or_else(|| b["input"]["code"].as_str()) {
            let same = kept.iter().rposition(|(text, _)| *text == s);
            owner = if i == 0 { Some(0) } else { same };
            if same.is_none() && !s.starts_with("[turn ") {
                notes.push(excerpt(s, 400));
            }
        }
    }
    if dropped > 0 {
        notes.push(format!("[{dropped} earlier images dropped]"));
    }
    let mut kept = kept.into_iter();
    let mut reduced = vec![];
    if let Some((task, images)) = kept.next() {
        note(&mut reduced, task);
        attach(&mut reduced, images);
    }
    let summary = format!(
        "Files reported edited: {}\nEarlier work (excerpts):\n{}\nRecent errors:\n{}",
        excerpt(&edits.into_iter().collect::<Vec<_>>().join(", "), target / 12),
        excerpt(&notes.join("\n"), target / 5),
        excerpt(&errors.join("\n"), target / 10)
    );
    if start > 1 || !notes.is_empty() || !errors.is_empty() {
        note(&mut reduced, &summary);
    }
    // Requests come after the older work, unless the recent messages still hold them.
    let recent: Vec<Value> = tail.iter().flat_map(blocks).collect();
    for (text, images) in kept.filter(|(text, _)| !recent.iter().any(|b| b["text"] == *text)) {
        note(&mut reduced, text);
        attach(&mut reduced, images);
    }
    reduced.extend(tail);
    if size(&reduced) >= before {
        return false;
    }
    *history = reduced;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_weigh_little_and_stay_with_the_task() {
        let image = |data: &str| json!({"type":"image", "source":{"type":"base64", "media_type":"image/png", "data":data}});
        let big = "A".repeat(1 << 20);
        let mut history = vec![];
        note(&mut history, "task");
        attach(&mut history, vec![image(&big)]);
        assert!(size(&history) < 5000);
        for i in 0..40 {
            history.push(json!({"role":"assistant", "content":[{"type":"text", "text":"x".repeat(400)}]}));
            note(&mut history, &format!("note {i}"));
            if i == 0 {
                attach(&mut history, vec![image("later")]);
            }
        }
        assert!(compact(&mut history, "task", &[], 9000, false));
        assert_eq!(history[0]["content"][0]["text"], "task");
        assert_eq!(history[0]["content"][1], image(&big));
        assert!(history[0]["content"][2]["text"].as_str().unwrap().contains("[1 earlier images dropped]"));
        assert!(!serde_json::to_string(&history).unwrap().contains("later"));
    }

    #[test]
    fn the_current_request_survives_repeated_compaction() {
        let image = |data: &str| json!({"type":"image", "source":{"type":"base64", "media_type":"image/png", "data":data}});
        let request = format!("second {} keep the API {}", "a".repeat(600), "b".repeat(600));
        let steer = format!("steer {} never push {}", "c".repeat(600), "d".repeat(600));
        let mut history = vec![];
        note(&mut history, "task");
        history.push(json!({"role":"assistant", "content":[{"type":"text", "text":"done"}]}));
        note(&mut history, &request);
        attach(&mut history, vec![image("current")]);
        let mut current = vec![request.clone()];
        let whole = |history: &[Value], text: &str| history.iter().flat_map(blocks).filter(|b| b["text"] == text).count();
        for i in 0..60 {
            history.push(json!({"role":"assistant", "content":[{"type":"text", "text":"x".repeat(400)}]}));
            note(&mut history, &format!("note {i}"));
            if i == 10 {
                note(&mut history, &steer);
                current.push(steer.clone());
            }
            compact(&mut history, "task", &current, 9000, false);
            assert_eq!(whole(&history, &request), 1, "round {i}");
            assert_eq!(whole(&history, &steer), usize::from(i >= 10), "round {i}");
            assert_eq!(history.iter().flat_map(images).count(), 1, "round {i}");
        }
        assert!(history.len() < 60);
        // Once a new request replaces them, they are older work like any other.
        history.push(json!({"role":"assistant", "content":[{"type":"text", "text":"x".repeat(9000)}]}));
        note(&mut history, "third");
        assert!(compact(&mut history, "task", &["third".into()], 9000, true));
        assert_eq!((whole(&history, &request), whole(&history, "third")), (0, 1));
        assert_eq!(history.iter().flat_map(images).count(), 0);
    }
}
