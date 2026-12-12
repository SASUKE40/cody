//! What a draft that starts with a slash can become: a command, then its argument.
use crate::provider;
use std::collections::HashMap;

/// A command's name, its argument and what it does.
pub const COMMANDS: &[(&str, &str, &str)] = &[
    ("model", "provider/model", "Choose the provider and model"),
    ("login", "account", "Sign in with a ChatGPT, Claude, Gemini or Copilot plan"),
    ("image", "path", "Attach an image to your next message"),
    ("new", "", "Start a new conversation"),
    ("cancel", "", "Stop the running task"),
    ("help", "", "Show commands and keys"),
    ("quit", "", "Leave Cody"),
];

const ACCOUNTS: &[(&str, &str)] = &[
    ("chatgpt", "ChatGPT plan, through Codex"),
    ("claude", "Claude plan, through Claude Code"),
    ("gemini", "Google account, through Gemini CLI"),
    ("copilot", "GitHub Copilot plan, through Copilot CLI"),
];

#[derive(Debug, PartialEq)]
pub struct Choice {
    /// The draft once this is chosen.
    pub draft: String,
    pub label: String,
    pub note: String,
    /// Whether that draft is a whole command.
    pub run: bool,
}

/// Names that start with the query, then names that contain it.
fn matching<T>(query: &str, items: Vec<T>, name: impl Fn(&T) -> &str) -> Vec<T> {
    let query = query.to_lowercase();
    let (mut first, mut rest) = (Vec::new(), Vec::new());
    for item in items {
        let lower = name(&item).to_lowercase();
        if lower.starts_with(&query) {
            first.push(item);
        } else if lower.contains(&query) {
            rest.push(item);
        }
    }
    first.extend(rest);
    first
}

/// The provider's default model, when Cody knows the provider.
pub fn preset(name: &str) -> Option<String> {
    let catalog = provider::catalog();
    let found = catalog.as_array()?.iter().find(|p| p["name"] == name)?;
    found["model"].as_str().map(str::to_owned)
}

// Providers that can answer now come first.
fn providers(query: &str, ready: &[&str]) -> Vec<Choice> {
    let catalog = provider::catalog();
    let mut rows: Vec<(u8, Choice)> = Vec::new();
    for p in catalog.as_array().into_iter().flatten() {
        let name = p["name"].as_str().unwrap_or_default();
        let model = p["model"].as_str().unwrap_or_default();
        // A key or a sign-in, then servers that need neither, then the rest.
        let (rank, note) = if p["login"].is_string() {
            if ready.contains(&name) { (0, "Signed in".into()) } else { (2, "Sign in with /login".into()) }
        } else if p["configured"] == true {
            (0, model.to_owned())
        } else if p["optional"] == true {
            (1, "Type a model ID".into())
        } else {
            (2, format!("Set {}", p["key"].as_str().unwrap_or_default()))
        };
        rows.push((rank, Choice { draft: format!("/model {name}/"), label: name.into(), note, run: false }));
    }
    rows.sort_by_key(|(rank, _)| *rank);
    matching(query, rows.into_iter().map(|(_, choice)| choice).collect(), |c| &c.label)
}

/// The choices for a draft. `listed` holds the models each provider has named
/// so far, and `ready` the accounts that are signed in.
pub fn choices(draft: &str, listed: &HashMap<String, Vec<String>>, ready: &[&str]) -> Vec<Choice> {
    let Some(body) = draft.strip_prefix('/').filter(|body| !body.contains('\n')) else {
        return Vec::new();
    };
    let Some((command, argument)) = body.split_once(' ') else {
        return matching(body, COMMANDS.to_vec(), |c| c.0)
            .into_iter()
            .map(|(name, argument, about)| Choice {
                draft: if argument.is_empty() { format!("/{name}") } else { format!("/{name} ") },
                label: if argument.is_empty() { name.into() } else { format!("{name} {argument}") },
                note: about.into(),
                run: argument.is_empty(),
            })
            .collect();
    };
    let argument = argument.trim_start();
    match command {
        "login" => matching(argument, ACCOUNTS.to_vec(), |a| a.0)
            .into_iter()
            .map(|(name, about)| Choice { draft: format!("/login {name}"), label: name.into(), note: about.into(), run: true })
            .collect(),
        "model" => match argument.split_once('/') {
            None => providers(argument, ready),
            // Until the provider answers, its default is the one choice.
            Some((name, query)) => {
                let models = listed.get(name).filter(|models| !models.is_empty()).cloned();
                let models = models.or_else(|| preset(name).map(|model| vec![model])).unwrap_or_default();
                matching(query, models, |id| id)
                    .into_iter()
                    .map(|id| Choice { draft: format!("/model {name}/{id}"), label: id, note: String::new(), run: true })
                    .collect()
            }
        },
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slash_offers_commands_then_their_arguments() {
        let none = HashMap::new();
        let labels = |draft: &str| choices(draft, &none, &[]).into_iter().map(|c| c.label).collect::<Vec<_>>();
        assert_eq!(labels("/").len(), COMMANDS.len());
        // A prefix comes before a mention.
        assert_eq!(labels("/n"), ["new", "login account", "cancel"]);
        assert_eq!(choices("/he", &none, &[]), [Choice { draft: "/help".into(), label: "help".into(), note: "Show commands and keys".into(), run: true }]);
        assert_eq!(choices("/mo", &none, &[])[0].draft, "/model ");
        assert!(!choices("/mo", &none, &[])[0].run);
        assert_eq!(labels("/login c"), ["chatgpt", "claude", "copilot"]);
        assert!(labels("/model ").contains(&"xai".to_owned()));
        assert_eq!(choices("/model xa", &none, &[])[0].draft, "/model xai/");
        // A signed-in account comes before a provider without a key.
        let signed = choices("/model c", &none, &["claude"]);
        let at = |name: &str| signed.iter().position(|c| c.label == name).unwrap();
        assert!(at("claude") < at("chatgpt") && signed[at("claude")].note == "Signed in");
        // Nothing is offered for text, paths, unknown commands or several lines.
        for draft in ["", "hello", "/Users/me/a.png", "/nope", "/image a", "/help\nmore"] {
            assert!(choices(draft, &none, &[]).is_empty(), "{draft}");
        }
    }

    #[test]
    fn a_provider_offers_its_models() {
        let mut listed = HashMap::new();
        let first = choices("/model xai/", &listed, &[]);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].draft, format!("/model xai/{}", preset("xai").unwrap()));
        listed.insert("openrouter".to_owned(), vec!["openai/gpt-b".to_owned(), "x/gpt-a".to_owned(), "other".to_owned()]);
        let found = choices("/model openrouter/gpt", &listed, &[]);
        assert_eq!(found.iter().map(|c| c.draft.as_str()).collect::<Vec<_>>(), ["/model openrouter/openai/gpt-b", "/model openrouter/x/gpt-a"]);
        assert!(found.iter().all(|c| c.run));
        assert!(choices("/model openrouter/typed-by-hand", &listed, &[]).is_empty());
        assert!(choices("/model nobody/", &listed, &[]).is_empty());
    }
}
