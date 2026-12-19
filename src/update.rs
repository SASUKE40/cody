//! Self-update from the project's GitHub releases. A download must match the
//! release's SHA256SUMS, as in scripts/install.sh.

use std::sync::mpsc::{self, Receiver};
use std::time::Duration;
use ureq::Agent;

const RELEASES: &str = "https://github.com/SASUKE40/cody/releases";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const LIMIT: u64 = 64 << 20;

/// The release asset for this build, where releases cover the platform.
fn asset() -> Option<&'static str> {
    Some(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "cody-macos-arm64",
        ("macos", "x86_64") => "cody-macos-x86_64",
        ("linux", "aarch64") => "cody-linux-arm64",
        ("linux", "x86_64") => "cody-linux-x86_64",
        ("windows", "x86_64") => "cody-windows-x86_64.exe",
        _ => return None,
    })
}

fn version(tag: &str) -> Option<[u64; 3]> {
    let mut parts = tag.strip_prefix('v').unwrap_or(tag).split('.');
    let mut number = || parts.next().filter(|n| n.bytes().all(|b| b.is_ascii_digit()))?.parse().ok();
    let found = [number()?, number()?, number()?];
    parts.next().is_none().then_some(found)
}

/// A newer release: its version and the verified executable.
pub struct Release {
    pub version: String,
    bytes: Vec<u8>,
}

fn get(agent: &Agent, url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let mut response = agent.get(url).call().map_err(|e| format!("{url}: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("{url}: {}", response.status()));
    }
    response.body_mut().with_config().limit(limit).read_to_vec().map_err(|e| format!("{url}: {e}"))
}

/// The latest release when it is newer than this build.
fn check() -> Result<Option<Release>, String> {
    let name = asset().ok_or("Cody releases do not cover this platform")?;
    // A mirror or a test serves the same layout as GitHub releases.
    let base = std::env::var("CODY_UPDATE_URL").unwrap_or_else(|_| RELEASES.into());
    let base = base.trim_end_matches('/');
    let agent = |redirects| -> Agent {
        Agent::config_builder()
            .tls_config(crate::api::tls(crate::ui::Output::Terminal))
            .timeout_global(Some(Duration::from_secs(300)))
            .max_redirects(redirects)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .build()
            .into()
    };
    // The latest release redirects to its tag.
    let url = format!("{base}/latest/download/SHA256SUMS");
    let response = agent(0).get(&url).call().map_err(|e| format!("{url}: {e}"))?;
    let location = response.headers().get("location").and_then(|v| v.to_str().ok()).unwrap_or_default();
    let latest = location.rsplit('/').nth(1).and_then(version).ok_or("could not find the latest Cody release")?;
    if Some(latest) <= version(CURRENT) {
        return Ok(None);
    }
    let version = format!("{}.{}.{}", latest[0], latest[1], latest[2]);
    let agent = agent(5);
    let sums = get(&agent, &format!("{base}/download/v{version}/SHA256SUMS"), 1 << 20)?;
    let sums = String::from_utf8_lossy(&sums);
    let listed = sums.lines().find_map(|line| line.strip_suffix(name)?.strip_suffix("  "));
    let listed = listed.ok_or(format!("Cody {version} has no {name}"))?;
    let bytes = get(&agent, &format!("{base}/download/v{version}/{name}"), LIMIT)?;
    let digest = ring::digest::digest(&ring::digest::SHA256, &bytes);
    let digest: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    if digest != listed {
        return Err(format!("{name} does not match the checksum of Cody {version}"));
    }
    Ok(Some(Release { version, bytes }))
}

impl Release {
    /// Replace this executable. The swap is a rename, so a failed update keeps the old one.
    fn install(&self) -> Result<(), String> {
        let exe = std::env::current_exe().and_then(|p| p.canonicalize()).map_err(|e| e.to_string())?;
        let new = exe.with_extension("new");
        let swap = || -> std::io::Result<()> {
            std::fs::write(&new, &self.bytes)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
            }
            // Windows cannot replace a running executable, but can move it aside.
            #[cfg(windows)]
            {
                let old = exe.with_extension("old");
                let _ = std::fs::remove_file(&old);
                std::fs::rename(&exe, &old)?;
            }
            std::fs::rename(&new, &exe)
        };
        swap().map_err(|e| {
            let _ = std::fs::remove_file(&new);
            format!("could not replace {}: {e}", exe.display())
        })
    }
}

/// `cody --update`: install the latest release now.
pub fn run() -> Result<String, String> {
    Ok(match check()? {
        Some(release) => {
            release.install()?;
            format!("Updated Cody {CURRENT} to {}.", release.version)
        }
        None => format!("Cody {CURRENT} is the latest version."),
    })
}

/// Whether this copy updates itself unasked. A development build and the engine
/// that ships inside Cody Desktop do not, and `CODY_NO_UPDATE` turns it off.
fn automatic() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let desktop = format!("cody-desktop{}", std::env::consts::EXE_SUFFIX);
    std::env::var_os("CODY_NO_UPDATE").is_none()
        && !exe.components().any(|part| part.as_os_str() == "target")
        && !exe.with_file_name(desktop).exists()
}

/// Look for a newer release while the terminal chat runs.
pub fn background() -> Receiver<Release> {
    let (found, receiver) = mpsc::channel();
    if automatic() {
        std::thread::spawn(move || {
            if let Ok(Some(release)) = check() {
                let _ = found.send(release);
            }
        });
    }
    receiver
}

/// Install what `background` found, once the chat has closed. Returns a line to print.
pub fn finish(found: Receiver<Release>) -> Option<String> {
    let release = found.try_recv().ok()?;
    Some(match release.install() {
        Ok(()) => format!("Updated Cody to {}.", release.version),
        Err(_) => format!("Cody {} is available. Run cody --update.", release.version),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        assert!(version("v0.10.0") > version("0.9.9"));
        assert_eq!(version("v1.2.3"), Some([1, 2, 3]));
        for bad in ["v1.2", "1.2.3.4", "v1.2.x", "latest", "v+1.2.3", ""] {
            assert_eq!(version(bad), None, "{bad}");
        }
    }
}
