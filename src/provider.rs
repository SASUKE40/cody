//! Select a provider before starting the tool process or writing task state.
use crate::account;
use std::env;

struct Preset {
    name: &'static str,
    base: &'static str,
    model: &'static str,
}

const fn preset(name: &'static str, base: &'static str, model: &'static str) -> Preset {
    Preset { name, base, model }
}

#[rustfmt::skip]
const PRESETS: &[Preset] = &[
    preset("anthropic", "https://api.anthropic.com", "claude-opus-5-5"),
    preset("openai", "https://api.openai.com/v1", "gpt-6.3-astra"),
    preset("gemini", "https://generativelanguage.googleapis.com/v1beta/openai", "gemini-flash-latest"),
    preset("deepseek", "https://api.deepseek.com/v1", "deepseek-v4-flash"),
    preset("mistral", "https://api.mistral.ai/v1", "mistral-small-latest"),
    preset("groq", "https://api.groq.com/openai/v1", "openai/gpt-oss-120b"),
    preset("xai", "https://api.x.ai/v1", "grok-4.7"),
    preset("openrouter", "https://openrouter.ai/api/v1", "openrouter/auto"),
    preset("together", "https://api.together.xyz/v1", "meta-llama/Llama-3.3-70B-Instruct-Turbo"),
    preset("fireworks", "https://api.fireworks.ai/inference/v1", "accounts/fireworks/models/deepseek-v4-flash"),
    preset("cerebras", "https://api.cerebras.ai/v1", "qwen-3-32b"),
    preset("moonshot", "https://api.moonshot.ai/v1", "kimi-k2.5"),
    preset("zai", "https://api.z.ai/api/paas/v4", "glm-4.7"),
    preset("ollama", "http://127.0.0.1:11434/v1", ""),
    preset("lmstudio", "http://127.0.0.1:1234/v1", ""),
    preset("custom", "", ""),
];

impl Preset {
    fn prefix(&self) -> String {
        if self.name == "custom" { "CODY".into() } else { self.name.to_ascii_uppercase() }
    }

    fn key_optional(&self) -> bool {
        matches!(self.name, "ollama" | "lmstudio" | "custom")
    }

    fn key(&self) -> String {
        format!("{}_API_KEY", self.prefix())
    }
}

// Desktop uses the same presets as the CLI. Never return key values.
#[cfg(feature = "cli")]
pub fn catalog() -> serde_json::Value {
    let mut presets: Vec<_> = PRESETS.iter().map(|p| {
        let configured = var(&p.key()).is_some() || (p.name == "anthropic" && var("ANTHROPIC_AUTH_TOKEN").is_some());
        serde_json::json!({"name": p.name, "model": p.model, "key": p.key(),
                           "optional": p.key_optional(), "configured": configured})
    }).collect();
    presets.extend(account::ACCOUNTS.iter().map(|a| serde_json::json!({
        "name":a.name, "model":"default", "key":"", "optional":true, "configured":false,
        "login":format!("cody --login {}", a.name)
    })));
    serde_json::json!(presets)
}

#[cfg(feature = "cli")]
pub fn list() {
    println!("{:<14} {:<28} DEFAULT MODEL", "PROVIDER", "KEY OR SIGN-IN");
    for p in PRESETS {
        let (key, model) =
            if p.key_optional() { (format!("{} (optional)", p.key()), "specify --model") } else { (p.key(), p.model) };
        println!("{:<14} {:<28} {model}", p.name, key);
    }
    for a in account::ACCOUNTS {
        println!("{:<14} {:<28} default", a.name, format!("cody --login {}", a.name));
    }
    println!("Use --model provider/model or --provider provider. For custom, set --base-url or CODY_BASE_URL.");
}

// Keep provider credentials out of the model-controlled interpreter's environment.
// The worker still runs as the same OS user. This is not a security sandbox.
pub fn remove_keys(cmd: &mut std::process::Command) {
    for p in PRESETS {
        cmd.env_remove(p.key());
        cmd.env_remove(format!("CODY_{}", p.key()));
    }
    for key in ["CLAUDE_CODE_OAUTH_TOKEN", "CODEX_ACCESS_TOKEN", "COPILOT_GITHUB_TOKEN", "GOOGLE_API_KEY"] {
        cmd.env_remove(key);
    }
    cmd.env_remove("ANTHROPIC_AUTH_TOKEN").env_remove("CODY_ANTHROPIC_AUTH_TOKEN");
}

pub struct Provider {
    pub name: &'static str,
    pub model: String,
    pub url: String,
    pub auth: Option<(&'static str, String)>,
}

fn var(key: &str) -> Option<String> {
    env::var(key).ok().filter(|v| !v.trim().is_empty())
}

fn detect() -> Result<&'static str, String> {
    // Preserve the original default when Anthropic credentials are present.
    if var("ANTHROPIC_API_KEY").is_some() || var("ANTHROPIC_AUTH_TOKEN").is_some() {
        return Ok("anthropic");
    }
    let mut found = PRESETS.iter().filter(|p| !p.key_optional() && var(&p.key()).is_some());
    match (found.next(), found.next()) {
        (Some(p), None) => Ok(p.name),
        (None, _) => Err("set a provider key or select a local model. Run cody --providers for options".into()),
        _ => Err("multiple provider keys found. Choose one with --provider or CODY_PROVIDER".into()),
    }
}

impl Provider {
    pub fn anthropic(&self) -> bool {
        self.name == "anthropic"
    }

    pub fn responses(&self) -> bool {
        self.url.ends_with("/responses")
    }

    // Compatible servers can reject extra fields. Only opt in known models,
    // including their unprefixed IDs when routed through a custom gateway.
    pub fn supports_effort(&self) -> bool {
        let model = self.model.as_str();
        self.anthropic()
            || self.responses()
            || (matches!(self.name, "gemini" | "custom")
                && (matches!(model, "gemini-flash-latest" | "gemini-pro-latest")
                    || model.starts_with("gemini-3")
                    || model.starts_with("gemini-4")))
            || (matches!(self.name, "openai" | "custom")
                && matches!(model, "o3" | "o3-mini" | "o4-mini" | "gpt-5" | "gpt-5-mini" | "gpt-5-nano"))
    }

    pub fn resolve(provider: Option<String>, model: Option<String>, base: Option<String>, api_key: Option<String>) -> Result<Self, String> {
        // A CLI provider/endpoint starts a fresh selection. Otherwise load
        // saved defaults. With an explicit provider a slash belongs to the ID.
        let (name, model) = if provider.is_some() || base.is_some() {
            (Some(provider.unwrap_or_else(|| "custom".into())), model)
        } else {
            let name = var("CODY_PROVIDER").or_else(|| var("CODY_BASE_URL").map(|_| "custom".into()));
            (name, model.or_else(|| var("CODY_MODEL")))
        };
        let (name, model) = match (name.as_deref(), model.as_deref().and_then(|s| s.split_once('/'))) {
            (Some(name), _) => (name, model.as_deref()),
            (None, Some((prefix, id))) => (prefix, Some(id)),
            (None, None) => match model.as_deref() {
                Some(id) if account::find(id).is_some() || PRESETS.iter().any(|p| !p.key_optional() && p.name == id) => (id, None),
                id => (detect()?, id),
            },
        };
        if let Some(account) = account::find(name) {
            if api_key.is_some() {
                return Err("account providers do not accept API keys".into());
            }
            if base.is_some() {
                return Err("an account cannot be combined with --base-url".into());
            }
            let model = model.unwrap_or("default");
            if !model.starts_with(|c: char| c.is_ascii_alphanumeric())
                || !model.chars().all(|c| c.is_ascii_alphanumeric() || "-._/:".contains(c))
            {
                return Err("invalid account model ID".into());
            }
            return Ok(Self { name: account.name, model: model.into(), url: String::new(), auth: None });
        }
        let p = PRESETS.iter().find(|p| p.name.eq_ignore_ascii_case(name)).ok_or_else(|| {
            format!("unknown provider {name:?}. Run cody --providers, or use --base-url for a compatible API")
        })?;
        let model = model.unwrap_or(p.model).trim().to_owned();
        if model.is_empty() {
            return Err(format!("specify --model for {}", p.name));
        }
        let base_var = format!("{}_BASE_URL", p.prefix());
        let base = base.or_else(|| var(&base_var)).unwrap_or_else(|| p.base.into());
        let base = base.trim_end_matches('/');
        if base.is_empty() {
            return Err(format!("set --base-url or {base_var} for {}", p.name));
        }
        let uri = base.parse::<ureq::http::Uri>().map_err(|_| format!("invalid --base-url or {base_var}"))?;
        if !matches!(uri.scheme_str(), Some("http" | "https"))
            || uri.host().is_none()
            || uri.query().is_some()
            || base.contains(['@', '#'])
        {
            return Err(format!(
                "set --base-url or {base_var} to an HTTP(S) API base without credentials, query or fragment"
            ));
        }
        let key = api_key.or_else(|| var(&p.key()));
        let auth = if p.name == "anthropic" {
            key.map(|k| ("x-api-key", k))
                .or_else(|| var("ANTHROPIC_AUTH_TOKEN").map(|t| ("authorization", format!("Bearer {t}"))))
        } else {
            key.map(|k| ("authorization", format!("Bearer {k}")))
        };
        if auth.is_none() && !p.key_optional() {
            let alternative = if p.name == "anthropic" { " or ANTHROPIC_AUTH_TOKEN" } else { "" };
            return Err(format!("set {}{alternative} for {}", p.key(), p.name));
        }
        let path = match p.name {
            "anthropic" if base.ends_with("/v1") => "/messages",
            "anthropic" => "/v1/messages",
            "openai" if model == "gpt-6.3-astra" => "/responses",
            _ => "/chat/completions",
        };
        let url = format!("{base}{path}");
        Ok(Self { name: p.name, model, url, auth })
    }
}
