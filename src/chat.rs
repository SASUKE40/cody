//! Translate at the HTTP boundary. context.json and the agent loop always use
//! the same content blocks, regardless of the provider.
use serde_json::{Value, json};

/// Only retry a validation error about the optional effort field.
pub fn effort_rejected(error: &str) -> bool {
    let Some(body) = error.strip_prefix("HTTP 400: ").or_else(|| error.strip_prefix("HTTP 422: ")) else {
        return false;
    };
    let parsed = serde_json::from_str::<Value>(body).unwrap_or_default();
    let err = &parsed["error"];
    if let Some(param) = err["param"].as_str() {
        return param == "reasoning_effort";
    }
    let message = err["message"].as_str().or_else(|| err.as_str()).unwrap_or(body).to_lowercase();
    let rejected = ["unsupported", "not support", "unknown", "unrecognized", "not permitted", "not allowed", "invalid"];
    message.contains("reasoning_effort") && rejected.iter().any(|s| message.contains(s))
}

pub fn tools(definitions: &Value) -> Vec<Value> {
    definitions
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": {"name": t["name"], "description": t["description"], "parameters": t["input_schema"]}
            })
        })
        .collect()
}

pub fn messages(system: &str, history: &[Value]) -> Vec<Value> {
    let mut out = vec![json!({"role": "system", "content": system})];
    for msg in history {
        let Some(blocks) = msg["content"].as_array() else {
            // Compacted histories can use plain string content.
            out.push(json!({"role": msg["role"], "content": msg["content"]}));
            continue;
        };
        let mut next = json!({"role": msg["role"]});
        let mut text = Vec::new();
        let mut calls = Vec::new();
        let mut images = Vec::new();
        for block in blocks {
            match block["type"].as_str() {
                Some("text") => text.push(block["text"].as_str().unwrap_or_default()),
                Some("image") => images.push(json!({"type":"image_url", "image_url":{"url":crate::image::url(block)}})),
                Some("tool_result") => out.push(json!({
                    "role": "tool", "tool_call_id": block["tool_use_id"], "content": block["content"]
                })),
                Some("tool_use") => {
                    let mut call = json!({
                        "id": block["id"], "type": "function",
                        "function": {"name": block["name"], "arguments": block["input"].to_string()}
                    });
                    // Gemini returns a signature with function calls that must be replayed.
                    if let Some(extra) = block.get("extra_content") {
                        call["extra_content"] = extra.clone();
                    }
                    calls.push(call);
                }
                Some("thinking") => {
                    if let Some(reasoning) = block.get("thinking") {
                        next["reasoning_content"] = reasoning.clone();
                    }
                    if let Some(details) = block.get("reasoning_details") {
                        next["reasoning_details"] = details.clone();
                    }
                }
                _ => {}
            }
        }
        if !images.is_empty() {
            images.insert(0, json!({"type":"text", "text":text.join("\n")}));
            next["content"] = json!(images);
            out.push(next);
        } else if !text.is_empty() || !calls.is_empty() {
            next["content"] = json!(text.join("\n"));
            if !calls.is_empty() {
                next["tool_calls"] = Value::Array(calls);
            }
            out.push(next);
        }
    }
    out
}

/// Normalize a non-streaming Chat Completions response. Never execute a
/// partial call or treat an invalid provider response as successful work.
pub fn response(raw: Value) -> Result<Value, String> {
    let choice = raw["choices"].get(0).ok_or("expected a Chat Completions response with choices")?;
    let msg = &choice["message"];
    let finish = choice["finish_reason"].as_str().unwrap_or("");
    if !choice["error"].is_null() || !matches!(finish, "" | "stop" | "tool_calls" | "length" | "content_filter") {
        return Err(format!("chat completion failed (finish_reason {finish:?})"));
    }
    let mut content = Vec::new();
    if msg["reasoning_content"].is_string() || msg["reasoning_details"].is_array() {
        let mut block = json!({"type": "thinking"});
        if let Some(reasoning) = msg.get("reasoning_content") {
            block["thinking"] = reasoning.clone();
        }
        if let Some(details) = msg.get("reasoning_details") {
            block["reasoning_details"] = details.clone();
        }
        content.push(block);
    }
    let text = msg["content"].as_str().unwrap_or_default();
    if !text.is_empty() {
        content.push(json!({"type": "text", "text": text}));
    }
    let stop = if finish == "content_filter" || msg["refusal"].as_str().is_some_and(|s| !s.is_empty()) {
        "refusal"
    } else if finish == "length" {
        "max_tokens"
    } else if let Some(calls) = msg["tool_calls"].as_array().filter(|a| !a.is_empty()) {
        for call in calls {
            let id = call["id"].as_str().filter(|s| !s.is_empty()).ok_or("tool call missing ID")?;
            let f = &call["function"];
            let name = f["name"].as_str().ok_or("tool call missing function name")?;
            let input = match &f["arguments"] {
                Value::String(s) => serde_json::from_str(s).map_err(|e| format!("invalid tool arguments: {e}"))?,
                v if v.is_object() => v.clone(),
                _ => return Err("missing tool arguments".into()),
            };
            let mut block = json!({"type": "tool_use", "id": id, "name": name, "input": input});
            if let Some(extra) = call.get("extra_content") {
                block["extra_content"] = extra.clone();
            }
            content.push(block);
        }
        "tool_use"
    } else if !text.trim().is_empty() && matches!(finish, "stop" | "") {
        "end_turn"
    } else {
        return Err(format!("no usable reply (finish_reason {finish:?}). Choose a tool-capable chat model"));
    };
    let usage = &raw["usage"];
    let prompt = usage["prompt_tokens"].as_u64().unwrap_or(0);
    let cached = usage["prompt_tokens_details"]["cached_tokens"]
        .as_u64()
        .or_else(|| usage["prompt_cache_hit_tokens"].as_u64())
        .unwrap_or(0)
        .min(prompt);
    Ok(json!({
        "id": raw["id"], "model": raw["model"], "content": content, "stop_reason": stop,
        "stop_details": msg["refusal"].as_str().unwrap_or(finish),
        "usage": {"input_tokens": usage["prompt_tokens"].as_u64().map(|n| n-cached), "cache_read_input_tokens": cached,
                  "output_tokens": usage["completion_tokens"]}
    }))
}
