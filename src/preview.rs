//! Shorten successful code output only on the way to the model. Rebuild the
//! index from the current history so compaction cannot leave stale references.
use serde_json::Value;
use std::borrow::Cow;
use std::collections::HashMap;

const MIN_REPEAT_BYTES: usize = 512;
const PREVIEW_CHARS: usize = 4096;
const EDGE_CHARS: usize = 1800;

pub fn messages(history: &[Value]) -> Cow<'_, [Value]> {
    let mut view = Cow::Borrowed(history);
    let mut seen = HashMap::new();
    for (i, message) in history.iter().enumerate() {
        let Some(blocks) = message["content"].as_array() else { continue };
        for (j, block) in blocks.iter().enumerate() {
            if block["type"] != "tool_result" || block["is_error"] == true {
                continue;
            }
            let Some(text) = block["content"].as_str() else { continue };
            if text.len() < MIN_REPEAT_BYTES {
                continue;
            }
            let mut preview = String::new();
            let count = text.chars().count();
            if count > PREVIEW_CHARS {
                let head = text.char_indices().nth(EDGE_CHARS).unwrap().0;
                let tail = text.char_indices().rev().nth(EDGE_CHARS - 1).unwrap().0;
                append(&mut preview, &text[..head], &mut seen);
                preview.push_str(&format!("\n[{} characters omitted]\n", count - 2 * EDGE_CHARS));
                append(&mut preview, &text[tail..], &mut seen);
            } else {
                append(&mut preview, text, &mut seen);
            }
            if preview != text {
                preview.push_str(&format!("\n[Inspect via json.load(open(context_path))[{i}]['content'][{j}]['content']]"));
                view.to_mut()[i]["content"][j]["content"] = Value::String(preview);
            }
        }
    }
    view
}

// Index line starts in visible text only. Match complete consecutive lines
// byte for byte so a changed line between two repeated sections survives.
fn append<'a>(out: &mut String, mut text: &'a str, seen: &mut HashMap<&'a str, &'a str>) {
    while let Some(line) = text.split_inclusive('\n').next() {
        if let Some(previous) = seen.get(line) {
            let bytes: usize = text
                .split_inclusive('\n')
                .zip(previous.split_inclusive('\n'))
                .take_while(|(a, b)| a == b)
                .map(|(s, _)| s.len())
                .sum();
            if bytes >= MIN_REPEAT_BYTES {
                out.push_str(&format!("[{bytes} repeated bytes omitted]\n"));
                text = &text[bytes..];
                continue;
            }
        }
        seen.insert(line, text);
        out.push_str(line);
        text = &text[line.len()..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unchanged_sections_fold_around_a_changed_line() {
        let section = |key| (0..50).map(|i| format!("{key} line {i}\n")).collect::<String>();
        let (before, after) = (section("first"), section("last"));
        let result = |line| json!({"type":"tool_result", "content": format!("{before}{line}\n{after}")});
        let history = vec![json!({"role":"user", "content":[result("old"), result("new")]})];
        let view = messages(&history);
        assert_eq!(view[0]["content"][0], result("old"));
        let changed = view[0]["content"][1]["content"].as_str().unwrap();
        assert_eq!(changed.matches("repeated").count(), 2);
        assert!(changed.contains("\nnew\n"));
        assert_eq!(history[0]["content"][1], result("new"));
    }
}
