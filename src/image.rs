//! Images travel as Anthropic image blocks in the history. Other providers
//! get them translated at the HTTP boundary.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

/// Account clients take text prompts only.
pub const ACCOUNT: &str = "images require an API provider";

/// Providers reject larger images.
const LIMIT: usize = 5 << 20;

// Trust the bytes, not a file name or a declared type.
fn kind(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

fn block(name: &str, bytes: &[u8]) -> Result<Value, String> {
    if bytes.len() > LIMIT {
        return Err(format!("{name}: images are limited to 5 MB"));
    }
    let media = kind(bytes).ok_or_else(|| format!("{name}: expected a PNG, JPEG, GIF or WebP image"))?;
    Ok(json!({"type":"image", "source":{"type":"base64", "media_type":media, "data":STANDARD.encode(bytes)}}))
}

#[cfg(feature = "cli")]
pub fn read(path: &str) -> Result<Value, String> {
    let size = std::fs::metadata(path).map_err(|e| format!("{path}: {e}"))?.len();
    if size > LIMIT as u64 {
        return Err(format!("{path}: images are limited to 5 MB"));
    }
    block(path, &std::fs::read(path).map_err(|e| format!("{path}: {e}"))?)
}

/// Blocks from the base64 strings of an RPC request.
pub fn decode(list: &Value) -> Result<Vec<Value>, String> {
    let Some(list) = list.as_array() else {
        return if list.is_null() { Ok(Vec::new()) } else { Err("expected an array of base64 images".into()) };
    };
    list.iter()
        .map(|data| {
            let bytes = data.as_str().and_then(|s| STANDARD.decode(s).ok()).ok_or("expected base64 image data")?;
            block("image", &bytes)
        })
        .collect()
}

pub fn data(block: &Value) -> &str {
    block["source"]["data"].as_str().unwrap_or_default()
}

pub fn url(block: &Value) -> String {
    format!("data:{};base64,{}", block["source"]["media_type"].as_str().unwrap_or_default(), data(block))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_images_within_the_limit() {
        let png = b"\x89PNG\r\n\x1a\n....";
        let block = block("a.png", png).unwrap();
        assert_eq!(block["source"]["media_type"], "image/png");
        assert_eq!(decode(&json!([data(&block)])).unwrap(), std::slice::from_ref(&block));
        assert!(url(&block).starts_with("data:image/png;base64,iVBORw0KGgo"));
        assert_eq!(kind(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(kind(b"GIF89a"), Some("image/gif"));
        assert_eq!(kind(b"\xff\xd8\xff\xe0"), Some("image/jpeg"));
        assert!(super::block("notes.png", b"<svg onload=alert(1)>").unwrap_err().contains("expected a PNG"));
        assert!(super::block("big.png", &vec![0; LIMIT + 1]).unwrap_err().contains("5 MB"));
        assert!(decode(&json!(["not base64!"])).is_err() && decode(&json!("x")).is_err());
        assert!(decode(&Value::Null).unwrap().is_empty());
    }
}
