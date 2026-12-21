//! Persist conversation checkpoints, never executable interpreter snapshots.
use crate::{Args, atif, context, provider::Provider, validate_history};
use serde_json::{Value, json};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub struct Session {
    pub id: String,
    pub task: String,
    /// What the user has asked for since the last answer. Compaction keeps it whole, like the task.
    pub current: Vec<String>,
    pub history: Vec<Value>,
    pub resumed: bool,
    file: PathBuf,
    metadata: Value,
}

pub fn list(dir: &Path) -> Result<Vec<String>, String> {
    let folder = dir.join("sessions");
    let mut files = Vec::new();
    if folder.is_dir() {
        for entry in fs::read_dir(folder).map_err(|e| e.to_string())?.flatten() {
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) == Some("json") && entry.file_type().is_ok_and(|t| t.is_file()) {
                files.push((entry.metadata().and_then(|m| m.modified()).ok(), p));
            }
        }
    }
    files.sort_by(|a, b| b.cmp(a));
    Ok(files.into_iter().filter_map(|(_, p)| Some(p.file_stem()?.to_str()?.to_string())).collect())
}

#[cfg(feature = "cli")]
pub fn choose(dir: &Path) -> Result<String, String> {
    let ids = list(dir)?;
    if ids.is_empty() {
        return Err("no saved sessions in this state directory".into());
    }
    for (i, id) in ids.iter().enumerate() {
        if let Ok(v) = load(dir, id) {
            let title: String = v["task"].as_str().unwrap_or("").chars().take(70).collect();
            eprintln!("{}  {id}  {}", i + 1, title.escape_debug());
        }
    }
    eprint!("Resume number: ");
    let mut line = String::new();
    io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
    line.trim()
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1))
        .and_then(|i| ids.get(i).cloned())
        .ok_or("invalid selection".into())
}

fn load(dir: &Path, id: &str) -> Result<Value, String> {
    let path = dir.join("sessions").join(format!("{id}.json"));
    let data = fs::read(path).map_err(|e| format!("session {id}: {e}"))?;
    serde_json::from_slice(&data).map_err(|e| format!("invalid session: {e}"))
}

impl Session {
    pub fn open(args: &mut Args) -> Result<(Self, Provider), String> {
        if args.state_dir.is_symlink() || args.state_dir.join("sessions").is_symlink() {
            return Err("use a real directory for run state and sessions".into());
        }
        let cwd = &args.cwd;
        let resumed = args.resume.is_some();
        let (id, task, current, mut history) = if let Some(prefix) = &args.resume {
            let ids = list(&args.state_dir)?;
            let mut matches = ids.iter().filter(|s| s.starts_with(prefix));
            let id = matches.next().ok_or("no matching session")?.clone();
            if !prefix.is_empty() && matches.next().is_some() {
                return Err("ambiguous session prefix".into());
            }
            let v = load(&args.state_dir, &id)?;
            if v["cwd"] != json!(cwd) {
                return Err("session belongs to another working directory".into());
            }
            if v["mode"] != args.mode.name() || v["ask"] != args.ask {
                return Err("resume requires the original sandbox and approval options".into());
            }
            if args.provider.is_none() && args.model.is_none() && args.base_url.is_none() {
                args.provider = v["provider"].as_str().map(str::to_owned);
                args.model = v["model"].as_str().map(str::to_owned);
            }
            let mut history = v["messages"].as_array().ok_or("invalid session")?.clone();
            let answered = history.last().is_some_and(|m| m["role"] == "assistant");
            // A new message adds to a request that an error or a cancel left unanswered.
            let mut current: Vec<String> = v["current"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_owned)).collect();
            if !args.task.is_empty() {
                if answered {
                    current.clear();
                }
                current.push(args.task.clone());
            }
            if answered && args.task.is_empty() {
                args.task = "Continue from the previous response. Check for unfinished work.".into();
            }
            context::note(
                &mut history,
                "Session resumed with a fresh Python interpreter. Files persist, Python variables do not. Check the workspace before repeating any changes.",
            );
            if let Some(pending) = v["interrupted"].as_str() {
                context::note(
                    &mut history,
                    &format!(
                        "An interrupted tool batch may have changed files. Inspect results before continuing. Do not blindly repeat these calls: {pending}"
                    ),
                );
            }
            if !args.task.is_empty() {
                context::note(&mut history, &args.task);
            }
            let task = v["task"].as_str().ok_or("missing original task")?.to_string();
            (id, task, current, validate_history(&Value::Array(history), false)?)
        } else {
            (atif::uuid4(), args.task.clone(), Vec::new(), Vec::new())
        };
        if !resumed {
            context::note(&mut history, &task);
        }
        let provider = Provider::resolve(args.provider.take(), args.model.take(), args.base_url.take(), args.api_key.take())?;
        let folder = args.state_dir.join("sessions");
        fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let file = folder.join(format!("{id}.json"));
        let metadata = json!({"cwd":cwd,"task":task,"provider":provider.name,"model":provider.model,
                            "mode":args.mode.name(),"ask":args.ask});
        Ok((Self { id, task, current, history, resumed, file, metadata }, provider))
    }

    pub fn compact(&mut self, limit: usize, force: bool) -> bool {
        context::compact(&mut self.history, &self.task, &self.current, limit, force)
    }

    pub fn pending(&self, calls: &[Value]) -> io::Result<()> {
        let excerpt: String = serde_json::to_string(calls)?.chars().take(2000).collect();
        self.checkpoint(Some(excerpt))
    }

    pub fn save(&self) -> io::Result<()> {
        self.checkpoint(None)
    }

    fn checkpoint(&self, interrupted: Option<String>) -> io::Result<()> {
        let tmp = self.file.with_extension(format!("{}.tmp", std::process::id()));
        let mut options = fs::OpenOptions::new();
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let f = options.write(true).create_new(true).open(&tmp)?;
        let mut out = self.metadata.clone();
        out["messages"] = json!(self.history);
        out["current"] = json!(self.current);
        if let Some(s) = interrupted {
            out["interrupted"] = json!(s);
        }
        serde_json::to_writer(&f, &out)?;
        f.sync_all()?;
        fs::rename(tmp, &self.file)
    }
}

/// Claim a folder for this process's run files: the context, cumulative log,
/// latest summary and ATIF file. Two live workers never overwrite them. A chat
/// that finds the state directory taken keeps its run files in a folder of
/// its own inside it. Saved sessions stay together, one file each. A one-shot
/// run fails instead: a script looks for its files in the state directory.
pub fn lock(state: &Path, chat: bool) -> Result<(PathBuf, fs::File), String> {
    if let Some(file) = claim(state)? {
        return Ok((state.to_owned(), file));
    }
    for n in 2..=9 {
        if !chat {
            break;
        }
        let side = state.join(format!("chat-{n}"));
        if side.is_symlink() {
            return Err(format!("refusing symlink in run state: chat-{n}"));
        }
        fs::create_dir_all(&side).map_err(|e| e.to_string())?;
        if let Some(file) = claim(&side)? {
            return Ok((side, file));
        }
    }
    Err("Another Cody is running in this folder. Quit it first, or give this one its own --state-dir.".into())
}

// The lock on a folder of run files, unless another process holds it.
fn claim(state: &Path) -> Result<Option<fs::File>, String> {
    for name in [
        "context.json",
        "trajectory.json",
        "trajectory.jsonl",
        "trajectory.json.tmp",
        "summary.json",
        "sessions",
        "outputs",
        "run.lock",
    ] {
        if state.join(name).is_symlink() {
            return Err(format!("refusing symlink in run state: {name}"));
        }
    }
    let file = fs::OpenOptions::new().create(true).read(true).append(true).open(state.join("run.lock")).map_err(|e| e.to_string())?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(e)) => Err(format!("cannot lock run state, use a separate --state-dir: {e}")),
    }
}
