//! Assemble provider SSE events before allowing the agent to execute any tools.
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::BufRead;

fn append(target: &mut Value, delta: &Value) {
    if let Value::String(fragment) = delta {
        if !target.is_string() {
            *target = json!("");
        }
        if let Value::String(text) = target {
            text.push_str(fragment);
        }
    }
}

pub fn read(reader: impl BufRead, provider: &crate::provider::Provider, output: crate::ui::Output) -> Result<Value, String> {
    let anthropic = provider.anthropic();
    let mut response = json!({});
    let mut blocks = BTreeMap::<usize, Value>::new();
    let mut msg = json!({"role":"assistant"});
    let mut finish = Value::Null;
    let mut complete = false;
    let mut printed = false;
    let mut data = Vec::new();
    for line in reader.lines().chain(std::iter::once(Ok(String::new()))) {
        let line = line.map_err(|e| format!("stream read: {e}"))?;
        if let Some(field) = line.strip_prefix("data:") {
            data.push(field.trim_start().to_owned());
        }
        if !line.is_empty() || data.is_empty() {
            continue;
        }
        let payload = data.join("\n");
        data.clear();
        if payload == "[DONE]" {
            break;
        }
        let v: Value = serde_json::from_str(&payload).map_err(|e| format!("invalid SSE event: {e}"))?;
        if !v["error"].is_null() {
            return Err(format!("stream error: {}", v["error"]["message"]));
        }
        let piece = if provider.responses() {
            // Function argument deltas are provisional. Only consume the terminal response.
            match v["type"].as_str() {
                Some("response.output_text.delta") => v["delta"].as_str(),
                Some("response.completed" | "response.incomplete" | "response.failed") => {
                    response = v["response"].clone();
                    complete = true;
                    break;
                }
                Some("error") => return Err(format!("stream error: {}", v["message"])),
                _ => None,
            }
        } else if anthropic {
            let i = v["index"].as_u64().unwrap_or(0) as usize;
            match v["type"].as_str().unwrap_or("") {
                "message_start" => response = v["message"].clone(),
                "content_block_start" => {
                    blocks.insert(i, v["content_block"].clone());
                }
                "content_block_delta" => {
                    let block = blocks.get_mut(&i).ok_or("delta before content block")?;
                    let d = &v["delta"];
                    for key in ["text", "thinking", "signature", "partial_json"] {
                        if d[key].is_string() {
                            append(&mut block[key], &d[key]);
                        }
                    }
                }
                "message_delta" => {
                    for k in ["stop_reason", "stop_details"] {
                        if !v["delta"][k].is_null() {
                            response[k] = v["delta"][k].clone();
                        }
                    }
                    if let Some(usage) = v["usage"].as_object() {
                        for (k, n) in usage {
                            if !n.is_null() {
                                response["usage"][k] = n.clone();
                            }
                        }
                    }
                }
                "message_stop" => {
                    complete = true;
                    break;
                }
                _ => {}
            }
            v["delta"]["text"].as_str().or_else(|| v["content_block"]["text"].as_str())
        } else {
            for k in ["id", "model", "usage"] {
                if !v[k].is_null() {
                    response[k] = v[k].clone();
                }
            }
            let c = &v["choices"][0];
            if !c["finish_reason"].is_null() {
                finish = c["finish_reason"].clone();
                complete = true;
            }
            let d = &c["delta"];
            for k in ["content", "reasoning_content", "refusal"] {
                if d[k].is_string() {
                    append(&mut msg[k], &d[k]);
                }
            }
            if let Some(list) = d["reasoning_details"].as_array() {
                if !msg["reasoning_details"].is_array() {
                    msg["reasoning_details"] = json!([]);
                }
                msg["reasoning_details"].as_array_mut().unwrap().extend(list.iter().cloned());
            }
            if let Some(calls) = d["tool_calls"].as_array() {
                for call in calls {
                    let index = call["index"].as_u64().ok_or("missing streamed tool index")? as usize;
                    let b = blocks.entry(index).or_insert_with(|| json!({"type":"function","function":{}}));
                    for k in ["id", "extra_content"] {
                        if !call[k].is_null() {
                            b[k] = call[k].clone();
                        }
                    }
                    for k in ["name", "arguments"] {
                        append(&mut b["function"][k], &call["function"][k]);
                    }
                }
            }
            d["content"].as_str()
        };
        if let Some(text) = piece.filter(|s| !s.is_empty()) {
            output.delta(text);
            printed = true;
        }
    }
    if printed && output == crate::ui::Output::Terminal {
        eprintln!();
    }
    if !complete {
        return Err("incomplete stream, no calls executed".into());
    }
    if provider.responses() {
        if !response.is_object() {
            return Err("missing terminal response".into());
        }
    } else if anthropic {
        let cut = response["stop_reason"] == "max_tokens";
        if !response["stop_reason"].is_string() {
            return Err("missing stream stop reason".into());
        }
        for b in blocks.values_mut() {
            if let Some(s) = b.as_object_mut().and_then(|o| o.remove("partial_json"))
                && !cut
            {
                b["input"] = serde_json::from_str(s.as_str().unwrap()).map_err(|e| format!("invalid tool arguments: {e}"))?;
            }
        }
        response["content"] = Value::Array(blocks.into_values().collect());
    } else {
        if !blocks.is_empty() {
            msg["tool_calls"] = Value::Array(blocks.into_values().collect());
        }
        response["choices"] = json!([{"message":msg,"finish_reason":finish}]);
    }
    response["streamed"] = json!(printed);
    Ok(response)
}
