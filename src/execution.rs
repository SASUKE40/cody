//! External process policy for the Python worker.
use std::{
    path::{Path, PathBuf},
    process::Command,
};

/// Python execution policy. Sandbox modes require Linux and Bubblewrap.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Mode {
    /// Run with the host application's permissions.
    #[default]
    Host,
    /// Mount the workspace read-write and disable network access.
    Workspace,
    /// Mount the workspace read-only and disable network access.
    ReadOnly,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Workspace => "workspace",
            Self::ReadOnly => "readonly",
        }
    }
}

pub struct Execution {
    pub cwd: PathBuf,
    pub mode: Mode,
    pub python: String,
    /// The state directory, which a sandbox hides from the project.
    pub state: PathBuf,
    /// This run's context file. A second chat keeps its own.
    pub context: PathBuf,
    pub extensions: Vec<String>,
}

impl Execution {
    pub fn check(&self) -> Result<(), String> {
        if self.mode == Mode::Host {
            return Ok(());
        }
        if !cfg!(target_os = "linux") {
            return Err("sandbox modes require Linux and Bubblewrap".into());
        }
        let status = self
            .command()
            .map_err(|e| e.to_string())?
            .args(["-I", "-c", "import sys; sys.exit(0)"])
            .status()
            .map_err(|e| format!("cannot launch bwrap: {e}"))?;
        if !status.success() {
            return Err("sandbox unavailable. Check Bubblewrap, user namespaces and system Python".into());
        }
        Ok(())
    }

    pub fn command(&self) -> std::io::Result<Command> {
        if self.mode == Mode::Host {
            let mut cmd = Command::new(&self.python);
            cmd.current_dir(&self.cwd);
            crate::provider::remove_keys(&mut cmd);
            return Ok(cmd);
        }
        let cwd = self.cwd.as_path();
        if cwd == Path::new("/") || cwd.starts_with(&self.state) {
            return Err(std::io::Error::other("choose a project directory and separate state directory"));
        }
        // Use a fresh mount namespace, environment, network and PID tree. No
        // fallback to a host interpreter if creating any namespace fails.
        let mut cmd = Command::new("bwrap");
        cmd.env_clear().env("PATH", "/usr/bin:/bin").args([
            "--unshare-all",
            "--die-with-parent",
            "--new-session",
            "--cap-drop",
            "ALL",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
            "--setenv",
            "HOME",
            "/tmp",
            "--setenv",
            "LANG",
            "C.UTF-8",
        ]);
        for dir in ["/usr", "/bin", "/lib", "/lib64", "/etc/alternatives", "/etc/ld.so.cache"] {
            if Path::new(dir).exists() {
                cmd.args(["--ro-bind", dir, dir]);
            }
        }
        cmd.arg(if self.mode == Mode::ReadOnly { "--ro-bind" } else { "--bind" }).arg(cwd).arg("/work");
        if let Ok(rel) = self.state.strip_prefix(cwd) {
            cmd.arg("--tmpfs").arg(Path::new("/work").join(rel));
        }
        // Only the context file is shared with the host's run state.
        cmd.arg("--bind")
            .arg(&self.context)
            .arg("/tmp/context.json")
            .args(["--chdir", "/work", "--"])
            .arg(&self.python);
        Ok(cmd)
    }
}
