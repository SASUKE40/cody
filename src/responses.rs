//! Stateless Responses API turns for models that require it to combine effort and tools.
use serde_json::{Value, json};

pub fn request(model: &str, system: &str, history: &[Value], tools: &Value) -> Value {
    let mut input = Vec::new();
    for message in history {
        let role = &message["role"];
        let Some(blocks) = message["content"].as_array() else {
            input.push(json!({"role":role, "content":message["content"]}));
            continue;
        };
        for b in blocks {
            input.push(match b["type"].as_str() {
                Some("text") => json!({"role":role, "content":b["text"]}),
                Some("image") => {
                    json!({"role":role, "content":[{"type":"input_image", "image_url":crate::image::url(b)}]})
                }
                Some("tool_use") => json!({
                    "type":"function_call", "call_id":b["id"], "name":b["name"], "arguments":b["input"].to_string()
                }),
                Some("tool_result") => {
                    json!({"type":"function_call_output", "call_id":b["tool_use_id"], "output":b["content"]})
                }
                Some("thinking") if b["encrypted_content"].is_string() => json!({
                    "type":"reasoning", "id":b["id"], "summary":[], "encrypted_content":b["encrypted_content"]
                }),
                _ => continue,
            });
        }
    }
    let functions: Vec<_> = tools.as_array().unwrap().iter().map(|t| json!({
        "type":"function", "name":t["name"], "description":t["description"], "parameters":t["input_schema"], "strict":false
    })).collect();
    json!({
        "model":model, "instructions":system, "input":input, "tools":functions,
        "store":false, "include":["reasoning.encrypted_content"]
    })
}

pub fn response(raw: Value) -> Result<Value, String> {
    let reason = raw["incomplete_details"]["reason"].as_str();
    let mut stop = match (raw["status"].as_str(), reason) {
        (Some("completed"), _) => "end_turn",
        (Some("incomplete"), Some("max_output_tokens")) => "max_tokens",
        (Some("incomplete"), Some("content_filter")) => "refusal",
        _ => return Err(format!("response failed: {}", raw["error"]["message"])),
    };
    let mut detail = reason.unwrap_or_default();
    let mut content = Vec::new();
    for item in raw["output"].as_array().ok_or("missing response output")? {
        match item["type"].as_str() {
            Some("reasoning") if item["encrypted_content"].is_string() => {
                content
                    .push(json!({"type":"thinking", "id":item["id"], "encrypted_content":item["encrypted_content"]}));
            }
            Some("message") => {
                for part in item["content"].as_array().ok_or("missing message content")? {
                    if let Some(refusal) = part["refusal"].as_str() {
                        stop = "refusal";
                        detail = refusal;
                    } else if let Some(text) = part["text"].as_str() {
                        content.push(json!({"type":"text", "text":text}));
                    }
                }
            }
            Some("function_call") if !matches!(stop, "max_tokens" | "refusal") => {
                if item["status"].as_str().is_some_and(|s| s != "completed") {
                    return Err("incomplete function call".into());
                }
                let id = item["call_id"].as_str().filter(|s| !s.is_empty()).ok_or("tool call missing ID")?;
                let name = item["name"].as_str().ok_or("tool call missing name")?;
                let args = item["arguments"].as_str().ok_or("missing tool arguments")?;
                let input: Value = serde_json::from_str(args).map_err(|e| format!("invalid tool arguments: {e}"))?;
                content.push(json!({"type":"tool_use", "id":id, "name":name, "input":input}));
                stop = "tool_use";
            }
            _ => {}
        }
    }
    let usage = &raw["usage"];
    let input = usage["input_tokens"].as_u64();
    let details = &usage["input_tokens_details"];
    let cached = details["cached_tokens"].as_u64().unwrap_or(0).min(input.unwrap_or(0));
    let written = details["cache_write_tokens"].as_u64().unwrap_or(0).min(input.unwrap_or(0) - cached);
    Ok(json!({
        "id":raw["id"], "model":raw["model"], "content":content, "stop_reason":stop,
        "stop_details":detail, "streamed":raw["streamed"], "usage":{
            "input_tokens":input.map(|n| n - cached - written), "output_tokens":usage["output_tokens"],
            "cache_read_input_tokens":cached, "cache_creation_input_tokens":written
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_become_input_images() {
        let image = json!({"type":"image", "source":{"type":"base64", "media_type":"image/jpeg", "data":"abc"}});
        let history = [json!({"role":"user", "content":[{"type":"text", "text":"look"}, image]})];
        let input = request("m", "s", &history, &json!([]))["input"].clone();
        assert_eq!(input[0], json!({"role":"user", "content":"look"}));
        assert_eq!(input[1]["content"], json!([{"type":"input_image", "image_url":"data:image/jpeg;base64,abc"}]));
    }
}
