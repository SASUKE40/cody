//! Provider API client over HTTP.

use crate::{chat, provider::Provider};
use serde_json::{Value, json};
use std::time::Duration;
use ureq::Agent;
use ureq::tls::{PemItem, RootCerts, TlsConfig};

/// Trust roots: the PEM bundle in `SSL_CERT_FILE` when set (sandboxes that intercept TLS,
/// such as Runta, point it at a bundle holding their CA), otherwise Mozilla's roots.
fn root_certs() -> RootCerts {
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
            eprintln!("[cody] ignoring SSL_CERT_FILE {}: {e}", path.to_string_lossy());
            Vec::new()
        }
    };
    if certs.is_empty() { RootCerts::WebPki } else { RootCerts::new_with_certs(&certs) }
}

const BETAS: &[&str] = &["thinking-binding-controls-2026-08-01", "server-side-fallback-2026-07-01"];

pub struct Client {
    agent: Agent,
    pub provider: Provider,
    stream: bool,
    rpc: bool,
    fallbacks: bool,
    betas: String,
}

impl Client {
    pub fn new(provider: Provider, fallbacks: bool, stream: bool, rpc: bool) -> Self {
        // ring instead of aws-lc so the binary builds statically for musl without a C toolchain for it.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let agent: Agent = Agent::config_builder()
            .tls_config(TlsConfig::builder().root_certs(root_certs()).build())
            .timeout_global(Some(Duration::from_secs(20 * 60)))
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .into();
        let betas: Vec<_> = BETAS.iter().copied().filter(|b| fallbacks || !b.starts_with("server-side-fallback")).collect();
        Self { agent, provider, fallbacks, stream, rpc, betas: betas.join(",") }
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

    /// Retry rate limits, overloads, 5xx and transport errors.
    fn post(&self, body: &Value) -> Result<Value, String> {
        let mut last_err = String::new();
        for attempt in 0..8u32 {
            if attempt > 0 {
                let backoff = Duration::from_secs((2u64 << attempt.min(5)).min(60));
                eprintln!("[cody] retrying in {}s after: {last_err}", backoff.as_secs());
                std::thread::sleep(backoff);
            }
            let mut req = self.agent.post(&self.provider.url).header("content-type", "application/json");
            if let Some((name, value)) = &self.provider.auth {
                req = req.header(*name, value);
            }
            if self.provider.anthropic() {
                req = req.header("anthropic-version", "2026-10-21");
                if !self.betas.is_empty() {
                    req = req.header("anthropic-beta", &self.betas);
                }
            }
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
                    self.rpc,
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
