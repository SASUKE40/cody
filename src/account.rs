//! Provider sign-in belongs to the official client. Cody never imports its tokens.
use crate::{atif::uuid4, provider::Provider};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub struct Account {
    pub name: &'static str,
    client: &'static str,
    #[cfg_attr(not(feature = "cli"), allow(dead_code))]
    login: &'static [&'static str],
}

pub const ACCOUNTS: &[Account] = &[
    Account { name: "chatgpt", client: "codex", login: &["login"] },
    Account { name: "claude", client: "claude", login: &["auth", "login", "--claudeai"] },
    Account { name: "gemini-cli", client: "gemini", login: &[] },
    Account { name: "copilot", client: "copilot", login: &["login"] },
];

pub fn find(name: &str) -> Option<&'static Account> {
    ACCOUNTS.iter().find(|a| a.name.eq_ignore_ascii_case(name))
}

#[cfg(feature = "cli")]
pub fn named(name: &str) -> Result<&'static Account, String> {
    find(if name == "gemini" { "gemini-cli" } else { name })
        .ok_or_else(|| "choose chatgpt, claude, gemini or copilot".into())
}

/// The accounts whose official client is installed and signed in, for pickers.
/// Copilot keeps its sign-in to itself, so it only has to be installed.
#[cfg(feature = "cli")]
pub fn ready() -> Vec<&'static str> {
    let Ok(scratch) = Scratch::new() else { return Vec::new() };
    let dir = &scratch.0;
    std::thread::scope(|scope| {
        let checks: Vec<_> = ACCOUNTS.iter().map(|a| scope.spawn(move || a.check(dir).is_ok().then_some(a.name))).collect();
        checks.into_iter().filter_map(|check| check.join().ok().flatten()).collect()
    })
}

// Avoid loading configuration, hooks, instructions or executables from the project.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self, String> {
        let path = env::temp_dir().join(format!("cody-{}", uuid4()));
        let mut dir = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dir.mode(0o700);
        }
        dir.create(&path).map_err(|e| e.to_string())?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Account {
    fn command(&self, cwd: &Path) -> Result<Command, String> {
        let path = env::var_os("PATH").unwrap_or_default();
        let directories: Vec<_> = env::split_paths(&path).filter(|d| d.is_absolute()).collect();
        let suffixes: &[&str] = if cfg!(windows) { &[".exe", ".cmd"] } else { &[""] };
        let bin = directories
            .iter()
            .flat_map(|d| suffixes.iter().map(move |s| d.join(format!("{}{s}", self.client))))
            .find(|p| p.is_file())
            .ok_or_else(|| format!("install {} and add it to PATH for {}", self.client, self.name))?;
        let mut cmd = Command::new(bin);
        cmd.current_dir(cwd).env_clear().env("PATH", env::join_paths(directories).map_err(|e| e.to_string())?);
        // In particular, never forward API keys, tokens, BYOK settings or provider URL overrides.
        for key in [
            "HOME",
            "USER",
            "LOGNAME",
            "USERPROFILE",
            "HOMEDRIVE",
            "HOMEPATH",
            "APPDATA",
            "LOCALAPPDATA",
            "SystemRoot",
            "PROGRAMFILES",
            "COMSPEC",
            "PATHEXT",
            "TEMP",
            "TMP",
            "TMPDIR",
            "LANG",
            "LC_ALL",
            "TERM",
            "COLORTERM",
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "DBUS_SESSION_BUS_ADDRESS",
            "SSH_CONNECTION",
            "XDG_RUNTIME_DIR",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "SSL_CERT_FILE",
            "NODE_EXTRA_CA_CERTS",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "NO_PROXY",
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
            "GEMINI_CLI_HOME",
            "COPILOT_HOME",
        ] {
            if let Some(v) = env::var_os(key) {
                cmd.env(key, v);
            }
        }
        if self.name == "gemini-cli" {
            cmd.env("GEMINI_DEFAULT_AUTH_TYPE", "oauth-personal");
        }
        Ok(cmd)
    }

    #[cfg(feature = "cli")]
    pub fn login(&self) -> Result<(), String> {
        let scratch = Scratch::new()?;
        if self.name == "gemini-cli" {
            eprintln!("Choose Sign in with Google, then exit Gemini CLI with /quit.");
        }
        let status = self.command(&scratch.0)?.args(self.login).status().map_err(|e| e.to_string())?;
        if !status.success() {
            return Err(format!("{} sign-in failed", self.client));
        }
        self.check(&scratch.0)
    }

    fn check(&self, dir: &Path) -> Result<(), String> {
        let mut cmd = self.command(dir)?;
        let signed_in = match self.name {
            "chatgpt" => {
                let out = cmd.args(["login", "status"]).output().map_err(|e| e.to_string())?;
                out.status.success()
                    && [out.stdout, out.stderr]
                        .iter()
                        .any(|s| String::from_utf8_lossy(s).to_lowercase().contains("logged in using chatgpt"))
            }
            "claude" => {
                let out = cmd.args(["auth", "status", "--json"]).output().map_err(|e| e.to_string())?;
                let auth: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
                out.status.success() && auth["loggedIn"] == true && auth["authMethod"] == "claude.ai"
            }
            "gemini-cli" => {
                let base = env::var_os("GEMINI_CLI_HOME")
                    .map(PathBuf::from)
                    .or_else(|| env::home_dir().map(|p| p.join(".gemini")))
                    .ok_or("missing Gemini settings directory")?;
                let settings: Value = fs::read(base.join("settings.json"))
                    .ok()
                    .and_then(|data| serde_json::from_slice(&data).ok())
                    .unwrap_or_default();
                settings["security"]["auth"]["selectedType"] == "oauth-personal"
            }
            // Copilot checks its own credential store when invoked.
            _ => true,
        };
        if !signed_in {
            return Err(format!("sign in to your account with cody --login {}", self.name));
        }
        Ok(())
    }

    /// The models the client offers this account, best first, for pickers.
    /// Empty where the client does not say.
    #[cfg(feature = "cli")]
    pub fn models(&self) -> Vec<String> {
        match self.name {
            "chatgpt" => self.catalog().unwrap_or_default(),
            // Claude Code takes these names for the newest model of each line.
            "claude" => ["fable", "opus", "sonnet"].map(String::from).to_vec(),
            _ => Vec::new(),
        }
    }

    // Codex knows which models a ChatGPT plan includes. The API's list is another.
    #[cfg(feature = "cli")]
    fn catalog(&self) -> Option<Vec<String>> {
        let scratch = Scratch::new().ok()?;
        let mut cmd = self.command(&scratch.0).ok()?;
        let out = cmd.args(["debug", "models", "-c", "forced_login_method=\"chatgpt\""]).stderr(Stdio::null()).output().ok()?;
        let listed: Value = serde_json::from_slice(&out.stdout).ok()?;
        let models = listed["models"].as_array()?.iter().filter(|m| m["visibility"] == "list");
        Some(models.filter_map(|m| m["slug"].as_str().map(str::to_owned)).collect())
    }

    pub fn create(&self, provider: &Provider, system: &str, history: &[Value], tools: &Value) -> Result<Value, String> {
        let scratch = Scratch::new()?;
        let dir = &scratch.0;
        self.check(dir)?;
        let mut cmd = self.command(dir)?;
        match self.name {
            "chatgpt" => {
                cmd.args([
                    "exec",
                    "--ignore-user-config",
                    "--ephemeral",
                    "--skip-git-repo-check",
                    "--sandbox",
                    "read-only",
                    "-c",
                    "forced_login_method=\"chatgpt\"",
                    "-c",
                    "web_search=\"disabled\"",
                    "--color",
                    "never",
                    "--output-last-message",
                    "reply.txt",
                ]);
                for feature in ["shell_tool", "view_image", "apps", "plugins", "hooks", "multi_agent"] {
                    cmd.args(["--disable", feature]);
                }
            }
            "claude" => {
                cmd.args([
                    "--print",
                    "--tools",
                    "",
                    "--strict-mcp-config",
                    "--setting-sources",
                    "",
                    "--no-session-persistence",
                    "--permission-mode",
                    "dontAsk",
                    "--disable-slash-commands",
                    "--output-format",
                    "json",
                ]);
            }
            "gemini-cli" => {
                fs::write(dir.join("deny.toml"), "[[rule]]\ndecision = \"deny\"\npriority = 999\n")
                    .map_err(|e| e.to_string())?;
                cmd.args([
                    "--policy",
                    "deny.toml",
                    "--extensions",
                    "none",
                    "--output-format",
                    "json",
                    "--prompt",
                    "Respond with the requested JSON.",
                ]);
            }
            "copilot" => {
                cmd.args([
                    "--silent",
                    "--no-color",
                    "--no-auto-update",
                    "--no-ask-user",
                    "--no-custom-instructions",
                    "--disable-builtin-mcps",
                    "--available-tools",
                    "--deny-tool",
                    "*",
                    "--stream",
                    "off",
                    "--prompt",
                    "Respond with the requested JSON.",
                ]);
            }
            _ => unreachable!(),
        }
        if provider.model != "default" {
            cmd.args(["--model", &provider.model]);
        }
        if self.name == "chatgpt" {
            cmd.arg("-");
        }
        let prompt = json!({
            "instructions":system, "messages":history, "tool":tools[0],
            "response_format":r#"Return exactly one JSON object. To request Python execution, return {"code":"Python source"}. To finish, return {"answer":"your reply"}. Never run commands or use any tools yourself. Cody runs the code and sends you the result on the next turn. Do not use Markdown fences."#
        });
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", self.client))?;
        let mut stdin = child.stdin.take().unwrap();
        let writer = std::thread::spawn(move || writeln!(stdin, "{prompt}"));
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(match reason(&out.stderr).or_else(|| reason(&out.stdout)) {
                Some(why) => format!("{}: {why}", self.client),
                None => format!(
                    "{} exited with {}. Check the model, plan limits and cody --login {}",
                    self.client, out.status, self.name
                ),
            });
        }
        writer.join().map_err(|_| "account prompt interrupted")?.map_err(|e| e.to_string())?;
        let raw = String::from_utf8(out.stdout).map_err(|_| "invalid client output")?;
        let envelope = serde_json::from_str::<Value>(&raw).unwrap_or_default();
        let text = match self.name {
            "chatgpt" => fs::read_to_string(dir.join("reply.txt")).map_err(|_| "missing ChatGPT reply")?,
            "claude" if envelope["is_error"] != true => {
                envelope["result"].as_str().ok_or("missing Claude reply")?.to_owned()
            }
            "claude" => return Err("Claude returned an error. Check your account and plan limits.".into()),
            "gemini-cli" => envelope["response"].as_str().ok_or("missing Gemini reply")?.to_owned(),
            _ => raw,
        };
        let mut reply = parse(&text)?;
        if self.name == "claude" {
            reply["usage"] = envelope["usage"].clone();
        }
        Ok(reply)
    }
}

/// What the client said went wrong: the message of its last error line.
fn reason(output: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(output);
    let line = text.lines().rev().find_map(|line| {
        let line = line.trim();
        ["ERROR:", "Error:", "error:"].iter().find_map(|prefix| line.strip_prefix(prefix))
    })?;
    let line = line.trim();
    let message = serde_json::from_str::<Value>(line).ok().and_then(|v| v["error"]["message"].as_str().map(str::to_owned));
    let message = message.unwrap_or_else(|| line.to_owned());
    (!message.is_empty()).then(|| message.chars().take(300).collect())
}

fn parse(text: &str) -> Result<Value, String> {
    let text = text.trim();
    let text = text.strip_prefix("```json").and_then(|s| s.strip_suffix("```")).unwrap_or(text);
    let invalid = "expected one account reply containing only answer or code";
    let v: Value = serde_json::from_str(text).map_err(|_| invalid)?;
    if v.as_object().map(|o| o.len()) != Some(1) {
        return Err(invalid.into());
    }
    if let Some(code) = v["code"].as_str().filter(|c| !c.trim().is_empty()) {
        return Ok(
            json!({"stop_reason":"tool_use","content":[{"type":"tool_use","id":uuid4(),"name":"code","input":{"code":code}}]}),
        );
    }
    let answer = v["answer"].as_str().filter(|s| !s.trim().is_empty()).ok_or(invalid)?;
    Ok(json!({"stop_reason":"end_turn","content":[{"type":"text","text":answer}]}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_client_gives_its_reason() {
        let codex = br#"warning: Model metadata not found
ERROR: {"type":"error","status":400,"error":{"message":"The 'x' model is not supported when using Codex with a ChatGPT account."}}
"#;
        assert_eq!(reason(codex).unwrap(), "The 'x' model is not supported when using Codex with a ChatGPT account.");
        assert_eq!(reason(b"Error: usage limit reached\n").unwrap(), "usage limit reached");
        assert_eq!(reason(b"Traceback\n  AssertionError\nERROR:\n"), None);
    }

    #[test]
    fn only_explicit_complete_code_can_be_a_tool_call() {
        for text in [
            "print(1)",
            "{}",
            r#"{"name":"shell"}"#,
            r#"{"answer":"a","code":"bad"}"#,
            r#"{"code":"partial"#,
            r#"{"code":null}"#,
        ] {
            assert!(parse(text).is_err());
        }
        assert_eq!(parse(r#"{"answer":"print(1)"}"#).unwrap()["stop_reason"], "end_turn");
        let response = parse(r#"{"code":"x = 1"}"#).unwrap();
        assert_eq!(response["content"][0]["name"], "code");
        assert_eq!(response["content"][0]["input"]["code"], "x = 1");
    }
}
