//! Provider API client over HTTP.

use crate::{chat, provider::Provider, ui::Output};
use serde_json::{Value, json};
use std::time::Duration;
use ureq::Agent;
use ureq::tls::{PemItem, RootCerts, TlsConfig};

/// Trust roots: the PEM bundle in `SSL_CERT_FILE` when set (sandboxes that intercept TLS,
/// such as Runta, point it at a bundle holding their CA), otherwise Mozilla's roots.
fn root_certs(output: Output) -> RootCerts {
    let Some(path) = std::env::var_os("SSL_CERT_FILE") else {
        return RootCerts::WebPki;
    };
    let certs: Vec<_> = match std::fs::read(&path) {
        Ok(pem) => ureq::tls::parse_pem(&pem)
            .filter_map(|item| match item {
                Ok(PemItem::Certificate(c)) => Some(c),
                _ => None,
            })
            .collect(),
        Err(e) => {
            output.log(format_args!("[cody] ignoring SSL_CERT_FILE {}: {e}", path.to_string_lossy()));
            Vec::new()
        }
    };
    if certs.is_empty() { RootCerts::WebPki } else { RootCerts::new_with_certs(&certs) }
}

/// TLS for every request Cody makes.
pub fn tls(output: Output) -> TlsConfig {
    // ring instead of aws-lc so the binary builds statically for musl without a C toolchain for it.
    #[allow(deprecated)]
    let crypto = rustls::crypto::ring::default_provider();
    TlsConfig::builder()
        .unversioned_rustls_crypto_provider(crypto.into())
        .root_certs(root_certs(output))
        .build()
}

const BETAS: &[&str] = &["thinking-binding-controls-2026-08-01", "server-side-fallback-2026-07-01"];

pub struct Client {
    agent: Agent,
    pub provider: Provider,
    stream: bool,
    output: Output,
    fallbacks: bool,
    betas: String,
}

impl Client {
    pub fn new(provider: Provider, fallbacks: bool, stream: bool, output: Output) -> Self {
        let agent: Agent = Agent::config_builder()
            .tls_config(tls(output))
            .timeout_global(Some(Duration::from_secs(20 * 60)))
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .into();
        let betas: Vec<_> = BETAS.iter().copied().filter(|b| fallbacks || !b.starts_with("server-side-fallback")).collect();
        Self { agent, provider, fallbacks, stream, output, betas: betas.join(",") }
    }

    pub fn create(
        &self,
        system: &str,
        history: &[Value],
        tools: &Value,
        max_tokens: Option<u64>,
        effort: Option<&str>,
    ) -> Result<Value, String> {
        let model = &self.provider.model;
        let history = crate::preview::messages(history);
        if let Some(account) = crate::account::find(self.provider.name) {
            if max_tokens.is_some() {
                return Err("--max-tokens requires an API provider".into());
            }
            if history.iter().any(|m| m["content"].as_array().is_some_and(|blocks| blocks.iter().any(|b| b["type"] == "image"))) {
                return Err(crate::image::ACCOUNT.into());
            }
            return account.create(&self.provider, system, &history, tools);
        }
        if self.provider.responses() {
            let mut body = crate::responses::request(model, system, &history, tools);
            if let Some(level) = effort {
                body["reasoning"] = json!({"effort":level});
            }
            if let Some(limit) = max_tokens {
                body["max_output_tokens"] = json!(limit);
            }
            if self.stream {
                body["stream"] = json!(true);
            }
            return crate::responses::response(self.post(&body)?);
        }
        if self.provider.anthropic() {
            let mut body = json!({
                "model": model,
                "max_tokens": max_tokens.unwrap_or(32_000),
                "system": [{"type": "text", "text": system}],
                "tools": tools,
                "messages": history,
                "thinking": {"type": "adaptive", "block_binding": {"prefix_mismatch_behavior": "drop_block"}},
                "output_config": {"effort": effort},
                "cache_control": {"type": "ephemeral"},
            });
            if self.fallbacks {
                body["fallbacks"] = json!("default");
            }
            if self.stream {
                body["stream"] = json!(true);
            }
            let raw = self.post(&body)?;
            if !raw["content"].is_array() || !raw["stop_reason"].is_string() {
                return Err("invalid Messages response".into());
            }
            return Ok(raw);
        }
        let mut body = json!({
            "model": model,
            "tools": chat::tools(tools),
            "messages": chat::messages(system, &history),
        });
        if let Some(level) = effort {
            body["reasoning_effort"] = json!(level);
        }
        if let Some(limit) = max_tokens {
            let field = if self.provider.name == "openai" { "max_completion_tokens" } else { "max_tokens" };
            body[field] = json!(limit);
        }
        if self.stream {
            body["stream"] = json!(true);
            body["stream_options"] = json!({"include_usage":true});
        }
        let raw = match self.post(&body) {
            Err(error) if self.stream && error.starts_with("HTTP 400:") && error.contains("stream_options") => {
                // Some compatible servers support streaming without usage options.
                body.as_object_mut().unwrap().remove("stream_options");
                self.post(&body)?
            }
            result => result?,
        };
        let streamed = raw["streamed"] == true;
        let mut response = chat::response(raw)?;
        if streamed {
            response["streamed"] = json!(true);
        }
        Ok(response)
    }

    fn authorize<B>(&self, mut req: ureq::RequestBuilder<B>) -> ureq::RequestBuilder<B> {
        if let Some((name, value)) = &self.provider.auth {
            req = req.header(*name, value);
        }
        if self.provider.anthropic() {
            req = req.header("anthropic-version", "2026-10-21");
            if !self.betas.is_empty() {
                req = req.header("anthropic-beta", &self.betas);
            }
        }
        req
    }

    /// The provider's own model listing, unfiltered.
    #[cfg(feature = "cli")]
    pub fn models(&self) -> Result<Value, String> {
        let url = &self.provider.url;
        let base = ["/chat/completions", "/responses", "/messages"].iter().find_map(|s| url.strip_suffix(s)).unwrap_or(url);
        // Anthropic pages its listing.
        let page = if self.provider.anthropic() { "?limit=1000" } else { "" };
        let req = self.agent.get(format!("{base}/models{page}")).config().timeout_global(Some(Duration::from_secs(15))).build();
        let mut resp = self.authorize(req).call().map_err(|e| format!("transport error: {e}"))?;
        let status = resp.status().as_u16();
        let text = resp.body_mut().read_to_string().map_err(|e| format!("model list: {e}"))?;
        if status != 200 {
            return Err(format!("HTTP {status}: {}", text.chars().take(300).collect::<String>()));
        }
        serde_json::from_str(&text).map_err(|e| format!("bad JSON from API: {e}"))
    }

    /// Retry rate limits, overloads, 5xx and transport errors.
    fn post(&self, body: &Value) -> Result<Value, String> {
        let mut last_err = String::new();
        for attempt in 0..8u32 {
            if attempt > 0 {
                let backoff = Duration::from_secs((2u64 << attempt.min(5)).min(60));
                self.output.log(format_args!("[cody] retrying in {}s after: {last_err}", backoff.as_secs()));
                std::thread::sleep(backoff);
            }
            let req = self.authorize(self.agent.post(&self.provider.url).header("content-type", "application/json"));
            let mut resp = match req.send_json(body) {
                Ok(r) => r,
                Err(e) => {
                    last_err = format!("transport error: {e}");
                    continue;
                }
            };
            let status = resp.status().as_u16();
            if status == 200
                && resp
                    .headers()
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|t| t.starts_with("text/event-stream"))
            {
                return crate::stream::read(
                    std::io::BufReader::new(resp.body_mut().as_reader()),
                    &self.provider,
                    self.output,
                );
            }
            let text = resp.body_mut().read_to_string().unwrap_or_default();
            match status {
                200 => return serde_json::from_str(&text).map_err(|e| format!("bad JSON from API: {e}")),
                408 | 409 | 429 | 500..=599 => last_err = format!("HTTP {status}: {text}"),
                _ => return Err(format!("HTTP {status}: {text}")),
            }
        }
        Err(last_err)
    }
}

/// A provider's error as a person reads it: its own message, then the status.
/// The raw text stays in the trajectory, and the engine's checks read that.
pub fn plain(error: &str) -> String {
    let Some((status, body)) = error.strip_prefix("HTTP ").and_then(|rest| rest.split_once(": ")) else {
        return error.to_owned();
    };
    let parsed = serde_json::from_str::<Value>(body).unwrap_or_default();
    // Gemini wraps its error in a list.
    let parsed = if parsed.is_array() { &parsed[0] } else { &parsed };
    let said = [&parsed["error"]["message"], &parsed["error"], &parsed["message"], &parsed["detail"]];
    let message = said.iter().find_map(|v| v.as_str()).or_else(|| (!parsed.is_object() && !body.trim_start().starts_with('<')).then_some(body));
    let message = message.unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
    if message.is_empty() {
        return format!("The provider answered HTTP {status}.");
    }
    format!("{} (HTTP {status})", message.chars().take(300).collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::plain;

    #[test]
    fn provider_errors_read_as_sentences() {
        for (raw, neat) in [
            (r#"HTTP 403: {"code":"permission-denied","error":"I'm sorry, I can't help with that request."}"#, "I'm sorry, I can't help with that request. (HTTP 403)"),
            (r#"HTTP 401: {"error":{"message":"Incorrect API key\n provided.","type":"invalid_request_error"}}"#, "Incorrect API key provided. (HTTP 401)"),
            (r#"HTTP 400: [{"error":{"code":400,"message":"API key not valid."}}]"#, "API key not valid. (HTTP 400)"),
            (r#"HTTP 422: {"detail":"Unknown model"}"#, "Unknown model (HTTP 422)"),
            ("HTTP 429: Too many requests", "Too many requests (HTTP 429)"),
            ("HTTP 502: <html><body>Bad Gateway</body></html>", "The provider answered HTTP 502."),
            (r#"HTTP 500: {"status":"down"}"#, "The provider answered HTTP 500."),
            ("HTTP 503: ", "The provider answered HTTP 503."),
            ("transport error: timed out", "transport error: timed out"),
        ] {
            assert_eq!(plain(raw), neat);
        }
    }
}
