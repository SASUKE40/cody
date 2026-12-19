//! A provider's chat models for pickers, newest release first.
use crate::{account, api::Client, provider::Provider};
use serde_json::{Value, json};

// Listings mix in models that cannot hold a tool conversation.
const OTHER: &[&str] = &[
    "embed", "tts", "whisper", "dall-e", "image", "imagine", "imagen", "veo", "sora", "video", "audio", "speech",
    "voice", "transcri", "realtime", "moderation", "rerank", "guard", "ocr", "babbage", "davinci", "aqa",
];

// Unix seconds from `created`, or from the date of an RFC 3339 `created_at`.
fn released(item: &Value) -> Option<u64> {
    if let Some(seconds) = item["created"].as_u64().or_else(|| item["created_at"].as_u64()) {
        return Some(seconds);
    }
    let date = item["created_at"].as_str()?;
    let part = |range: std::ops::Range<usize>| date.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (part(0..4)?, part(5..7)?, part(8..10)?);
    let year = if month <= 2 { year - 1 } else { year };
    let (era, of_era) = (year.div_euclid(400), year.rem_euclid(400));
    let of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    u64::try_from(days * 86_400).ok()
}

fn chat(item: &Value) -> bool {
    let kind = item["type"].as_str().unwrap_or("chat");
    let text = item["architecture"]["output_modalities"].as_array().is_none_or(|out| out.iter().any(|m| m == "text"));
    let id = item["id"].as_str().unwrap_or_default().to_lowercase();
    matches!(kind, "chat" | "language" | "code" | "model")
        && text
        && item["capabilities"]["completion_chat"] != false
        && !OTHER.iter().any(|word| id.contains(word))
}

// Providers without release dates keep their own order after dated models.
pub fn sort(raw: &Value) -> Value {
    let items = raw["data"].as_array().or_else(|| raw.as_array()).map(Vec::as_slice).unwrap_or_default();
    let mut models: Vec<(Option<u64>, &str)> = Vec::new();
    for item in items.iter().filter(|item| chat(item)) {
        let Some(id) = item["id"].as_str().filter(|id| !id.trim().is_empty()) else { continue };
        let id = id.strip_prefix("models/").unwrap_or(id);
        if !models.iter().any(|(_, seen)| *seen == id) {
            models.push((released(item), id));
        }
    }
    models.sort_by_key(|m| std::cmp::Reverse(m.0));
    models.into_iter().map(|(created, id)| json!({"id":id, "created":created})).collect()
}

pub fn list(provider: Option<String>, base: Option<String>) -> Result<Value, String> {
    // An account has no dated listing: its client names what the plan includes.
    if let Some(account) = provider.as_deref().and_then(account::find) {
        return Ok(account.models().into_iter().map(|id| json!({"id":id, "created":null})).collect());
    }
    // The listing needs an endpoint and a key, not a model.
    let provider = Provider::resolve(provider, Some("any".into()), base, None)?;
    Ok(sort(&Client::new(provider, false, false, crate::ui::Output::Terminal).models()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_models_newest_first() {
        let raw = json!({"data":[
            {"id":"old-chat", "created":100},
            {"id":"text-embedding-3", "created":900},
            {"id":"models/undated"},
            {"id":"picture", "created":800, "type":"image"},
            {"id":"claude-new", "type":"model", "created_at":"2026-03-01T00:00:00Z"},
            {"id":"speaker", "created":700, "architecture":{"output_modalities":["audio"]}},
            {"id":"no-chat", "created":600, "capabilities":{"completion_chat":false}},
            {"id":"old-chat", "created":500},
        ]});
        assert_eq!(
            sort(&raw),
            json!([{"id":"claude-new","created":1_772_323_200u64}, {"id":"old-chat","created":100}, {"id":"undated","created":null}])
        );
        assert_eq!(sort(&json!([{"id":"bare", "created":1}])), json!([{"id":"bare","created":1}]));
    }
}
