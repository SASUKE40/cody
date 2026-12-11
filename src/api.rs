//! Minimal Messages API client over raw HTTP (there is no official Rust SDK).

use serde_json::Value;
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
    if certs.is_empty() {
        RootCerts::WebPki
    } else {
        RootCerts::new_with_certs(&certs)
    }
}

pub struct Client {
    agent: Agent,
    url: String,
    auth: (&'static str, String),
    betas: String,
}

impl Client {
    pub fn from_env(betas: &[&str]) -> Result<Self, String> {
        // ring instead of aws-lc so the binary builds statically for musl without a C toolchain for it.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let base = std::env::var("ANTHROPIC_BASE_URL").unwrap_or_else(|_| "https://api.anthropic.com".into());
        let auth = if let Ok(k) = std::env::var("ANTHROPIC_API_KEY") {
            ("x-api-key", k)
        } else if let Ok(t) = std::env::var("ANTHROPIC_AUTH_TOKEN") {
            ("authorization", format!("Bearer {t}"))
        } else {
            return Err("set ANTHROPIC_API_KEY (or ANTHROPIC_AUTH_TOKEN)".into());
        };
        let agent: Agent = Agent::config_builder()
            .tls_config(TlsConfig::builder().root_certs(root_certs()).build())
            .timeout_global(Some(Duration::from_secs(20 * 60)))
            .http_status_as_error(false)
            .build()
            .into();
        Ok(Self {
            agent,
            url: format!("{}/v1/messages", base.trim_end_matches('/')),
            auth,
            betas: betas.join(","),
        })
    }

    /// POST /v1/messages, retrying rate limits, overloads, 5xx and transport errors.
    pub fn create(&self, body: &Value) -> Result<Value, String> {
        let mut last_err = String::new();
        for attempt in 0..8u32 {
            if attempt > 0 {
                let backoff = Duration::from_secs((2u64 << attempt.min(5)).min(60));
                eprintln!("[cody] retrying in {}s after: {last_err}", backoff.as_secs());
                std::thread::sleep(backoff);
            }
            let mut req = self
                .agent
                .post(&self.url)
                .header(self.auth.0, &self.auth.1)
                .header("anthropic-version", "2026-10-21")
                .header("content-type", "application/json");
            if !self.betas.is_empty() {
                req = req.header("anthropic-beta", &self.betas);
            }
            let mut resp = match req.send_json(body) {
                Ok(r) => r,
                Err(e) => {
                    last_err = format!("transport error: {e}");
                    continue;
                }
            };
            let status = resp.status().as_u16();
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
