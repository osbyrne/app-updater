//! macOS update routing and release verification, extracted from MacClean.
mod signature;
mod stage;
mod swift;

use semver::Version;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn macos_app_bundle_from_exe(exe: &Path) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name().and_then(|s| s.to_str()) != Some("MacOS") {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name().and_then(|s| s.to_str()) != Some("Contents") {
        return None;
    }
    let bundle_dir = contents_dir.parent()?;
    let ext = bundle_dir.extension().and_then(|s| s.to_str())?;
    ext.eq_ignore_ascii_case("app")
        .then(|| bundle_dir.to_path_buf())
}

/// Only accept an unambiguous root input. Never pass arbitrary lock names as Nix flags.
pub fn flake_input(lock: &Value, repo: &str) -> Option<String> {
    let (owner, project) = repo.split_once('/')?;
    let nodes = &lock["nodes"];
    let inputs = nodes[lock["root"].as_str()?]["inputs"].as_object()?;
    let mut names = inputs.iter().filter_map(|(name, key)| {
        let source = &nodes[key.as_str()?]["locked"];
        (source["type"] == "github"
            && source["owner"] == owner
            && source["repo"] == project
            && name.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')))
        .then_some(name.clone())
    });
    let name = names.next()?;
    names.next().is_none().then_some(name)
}

pub fn open_store_updates() -> Result<()> {
    run("/usr/bin/open", &["nix-app-store://updates"])?;
    Ok(())
}

pub(crate) fn run(cmd: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(cmd).args(args).output()?;
    if !out.status.success() {
        return Err(format!(
            "{cmd} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )
        .into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

pub(crate) fn plist(app: &Path, key: &str) -> Result<String> {
    run(
        "/usr/bin/plutil",
        &[
            "-extract",
            key,
            "raw",
            "-o",
            "-",
            app.join("Contents/Info.plist")
                .to_str()
                .ok_or("Invalid bundle path")?,
        ],
    )
}

fn version(raw: &str) -> Result<Version> {
    let raw = raw.strip_prefix('v').unwrap_or(raw);
    // Older macOS bundles (including MacUp) used a two-part short version.
    if raw.matches('.').count() == 1 && raw.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return Ok(Version::parse(&format!("{raw}.0"))?);
    }
    Ok(Version::parse(raw)?)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Asset {
    pub(crate) url: String,
    pub(crate) digest: String,
}

#[derive(Debug, PartialEq, Eq)]
struct ReleaseCandidate {
    version: String,
    asset: Asset,
}

#[derive(Debug, PartialEq, Eq)]
struct GitHubPlan {
    current: String,
    update: Option<ReleaseCandidate>,
}

#[derive(Debug, PartialEq, Eq)]
enum Status {
    Nix {
        current: String,
        input: Option<String>,
        managed: bool,
    },
    GitHub {
        current: String,
        available: Option<String>,
    },
}

impl Status {
    fn into_json(self) -> Value {
        match self {
            Self::Nix {
                current,
                input,
                managed,
            } => json!({"channel":"nix","current":current,"input":input,"managed":managed}),
            Self::GitHub { current, available } => {
                json!({"channel":"github","current":current,"available":available})
            }
        }
    }
}

fn asset(data: &Value, repo: &str, pattern: &str) -> Result<Asset> {
    let tag = data["tag_name"].as_str().ok_or("No release tag")?;
    let ver = version(tag)?;
    let name = pattern.replace("{version}", &ver.to_string());
    let url = format!("https://github.com/{repo}/releases/download/{tag}/{name}");
    let assets = data["assets"].as_array().ok_or("Missing assets")?;
    let file = assets
        .iter()
        .find(|a| a["name"] == name && a["browser_download_url"] == url)
        .ok_or("Missing matching release image")?;
    let signature_name = format!("{name}.sig");
    let signature_url = format!("{url}.sig");
    if !assets.iter().any(|a| {
        a["name"] == signature_name && a["browser_download_url"] == signature_url && a["size"] == 64
    }) {
        return Err("Missing matching Ed25519 release signature".into());
    }
    let digest = file["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or("Missing release SHA-256")?;
    Ok(Asset {
        url,
        digest: digest.into(),
    })
}

fn plan_github_update(
    current: &str,
    data: &Value,
    repo: &str,
    pattern: &str,
) -> Result<GitHubPlan> {
    let latest = version(data["tag_name"].as_str().ok_or("No release tag")?)?;
    let update = if latest.cmp_precedence(&version(current)?).is_gt() {
        Some(ReleaseCandidate {
            version: latest.to_string(),
            asset: asset(data, repo, pattern)?,
        })
    } else {
        None
    };
    Ok(GitHubPlan {
        current: current.to_owned(),
        update,
    })
}

fn approve_release<'a>(plan: &'a GitHubPlan, approved: &str) -> Result<&'a Asset> {
    let candidate = plan.update.as_ref().ok_or("No newer release")?;
    if candidate.version != approved {
        return Err("Release changed. Check again.".into());
    }
    Ok(&candidate.asset)
}

impl Asset {
    pub(crate) fn fetch_signature(&self) -> Result<Vec<u8>> {
        let signature = Command::new("/usr/bin/curl")
            .args([
                "-q",
                "-fsSL",
                "--proto",
                "=https",
                "--max-time",
                "30",
                "--max-filesize",
                "64",
                &format!("{}.sig", self.url),
            ])
            .output()?;
        if !signature.status.success() {
            return Err("Failed to download the Ed25519 signature".into());
        }
        Ok(signature.stdout)
    }

    fn verify(&self, app: &Path, dmg: &Path) -> Result<()> {
        let sig = self.fetch_signature()?;
        signature::verify(app, dmg, &self.digest, &sig)
    }
}

/// Fetch the complete metadata for clients that also display release notes.
pub fn latest_release(repo: &str) -> Result<String> {
    let api = format!("https://api.github.com/repos/{repo}/releases/latest");
    run(
        "/usr/bin/curl",
        &["-q", "-fsSL", "--proto", "=https", "--max-time", "20", &api],
    )
}

fn check_nix(app: &Path, flake: &Path, repo: &str, current: String) -> Result<Status> {
    let input = fs::read(flake.join("flake.lock"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .and_then(|lock| flake_input(&lock, repo));
    let name = app.file_name().ok_or("Missing bundle name")?;
    let in_user_store = std::env::home_dir().is_some_and(|home| {
        home.join("Applications/Nix App Store Apps/Applications")
            .join(name)
            .canonicalize()
            .is_ok_and(|path| path == app)
    });
    let in_system_store = Path::new("/Applications/Nix Apps")
        .join(name)
        .canonicalize()
        .is_ok_and(|path| path == app);
    let managed = input.is_some() && (in_user_store || in_system_store);
    Ok(Status::Nix {
        current,
        input,
        managed,
    })
}

pub struct Updater<'a> {
    pub repo: &'a str,
    pub dmg_pattern: &'a str,
    pub app: &'a Path,
    pub flake: &'a Path,
}

enum Operation<'a> {
    Check,
    Install {
        version: &'a str,
        pid: u32,
        downloaded: Option<&'a Path>,
    },
    Verify {
        version: &'a str,
        image: &'a Path,
    },
}

impl Updater<'_> {
    /// An install always rechecks the approved version against the live release.
    pub fn check(&self, install: Option<(&str, u32)>) -> Result<Value> {
        self.resolve(match install {
            Some((version, pid)) => Operation::Install {
                version,
                pid,
                downloaded: None,
            },
            None => Operation::Check,
        })
        .map(Status::into_json)
    }

    /// Revalidate an image downloaded by a client with its own progress and cancellation UI.
    pub fn install_downloaded(&self, approved: &str, dmg: &Path) -> Result<()> {
        self.resolve(Operation::Install {
            version: approved,
            pid: std::process::id(),
            downloaded: Some(dmg),
        })?;
        Ok(())
    }

    /// Authenticate a client download before opening a manual installer on read-only volumes.
    pub fn verify_downloaded(&self, approved: &str, dmg: &Path) -> Result<()> {
        self.resolve(Operation::Verify {
            version: approved,
            image: dmg,
        })?;
        Ok(())
    }

    fn resolve(&self, operation: Operation<'_>) -> Result<Status> {
        let app = self.app.canonicalize()?;
        let current = plist(&app, "CFBundleShortVersionString")?;
        if app.starts_with("/nix/store") {
            if !matches!(operation, Operation::Check) {
                return Err("Use Nix to update this app".into());
            }
            return check_nix(&app, self.flake, self.repo, current);
        }
        let release: Value = serde_json::from_str(&latest_release(self.repo)?)?;
        let plan = plan_github_update(&current, &release, self.repo, self.dmg_pattern)?;
        match operation {
            Operation::Check => {}
            Operation::Verify { version, image } => {
                approve_release(&plan, version)?.verify(&app, image)?;
            }
            Operation::Install {
                version,
                pid,
                downloaded,
            } => {
                let image = approve_release(&plan, version)?;
                if pid < 2 {
                    return Err("Invalid parent PID".into());
                }
                stage::install(&app, image, version, pid, downloaded)?;
            }
        }
        Ok(Status::GitHub {
            current: plan.current,
            available: plan.update.map(|u| u.version),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_release(tag: &str, version: &str) -> Value {
        let name = format!("App-{version}.dmg");
        let url = format!("https://github.com/example/app/releases/download/{tag}/{name}");
        json!({
            "tag_name": tag,
            "assets": [
                {
                    "name": name,
                    "browser_download_url": url,
                    "digest": format!("sha256:{}", "a".repeat(64)),
                },
                {
                    "name": format!("{name}.sig"),
                    "browser_download_url": format!("{url}.sig"),
                    "size": 64,
                },
            ],
        })
    }

    #[test]
    fn bundle_path() {
        assert_eq!(
            macos_app_bundle_from_exe(Path::new("/Applications/My App.app/Contents/MacOS/helper")),
            Some(PathBuf::from("/Applications/My App.app"))
        );
        assert!(macos_app_bundle_from_exe(Path::new("/tmp/helper")).is_none());
    }

    #[test]
    fn selects_only_unique_safe_root_input() {
        let mut lock = json!({"root":"root","nodes":{"root":{"inputs":{"my_store":"store"}},"store":{"locked":{"type":"github","owner":"example","repo":"app"}}}});
        assert_eq!(
            flake_input(&lock, "example/app").as_deref(),
            Some("my_store")
        );
        assert_eq!(flake_input(&lock, "other/app"), None);
        lock["nodes"]["root"]["inputs"]["second"] = json!("store");
        assert_eq!(flake_input(&lock, "example/app"), None);
        lock["nodes"]["root"]["inputs"] = json!({"--help":"store"});
        assert_eq!(flake_input(&lock, "example/app"), None);
    }

    #[test]
    fn requires_exact_release_and_digest() {
        let pattern = "App-{version}.dmg";
        let mut data = json!({"tag_name":"v1.2.3","assets":[{"name":"App-1.2.3.dmg","browser_download_url":"https://github.com/example/app/releases/download/v1.2.3/App-1.2.3.dmg","digest":format!("sha256:{}","a".repeat(64))}]});
        assert!(asset(&data, "example/app", pattern).is_err());
        data["assets"].as_array_mut().unwrap().push(json!({"name":"App-1.2.3.dmg.sig","browser_download_url":"https://github.com/example/app/releases/download/v1.2.3/App-1.2.3.dmg.sig","size":64}));
        assert!(asset(&data, "example/app", pattern).is_ok());
        data["assets"][1]["size"] = json!(65);
        assert!(asset(&data, "example/app", pattern).is_err());
        data["assets"][1]["size"] = json!(64);
        assert!(asset(&data, "other/app", pattern).is_err());
        data["assets"][0]["digest"] = Value::Null;
        assert!(asset(&data, "example/app", pattern).is_err());
    }

    #[test]
    fn release_precedence() {
        assert_eq!(version("1.0").unwrap(), version("1.0.0").unwrap());
        assert!(version("v1.10.0").unwrap() > version("1.9.9").unwrap());
        assert!(version("1.0.0").unwrap() > version("1.0.0-beta.1").unwrap());
        assert!(version("../1.0.0").is_err());
    }

    #[test]
    fn plans_and_approves_github_updates_purely() {
        let release = sample_release("v1.2.0", "1.2.0");
        let newer =
            plan_github_update("1.1.0", &release, "example/app", "App-{version}.dmg").unwrap();
        assert_eq!(newer.update.as_ref().unwrap().version, "1.2.0");
        assert!(approve_release(&newer, "1.2.0").is_ok());
        assert!(approve_release(&newer, "1.1.9").is_err());

        let up_to_date =
            plan_github_update("1.2.0", &release, "example/app", "App-{version}.dmg").unwrap();
        assert!(up_to_date.update.is_none());
        assert!(approve_release(&up_to_date, "1.2.0").is_err());
    }

    #[test]
    fn status_json_schema_matches_wire_contract() {
        assert_eq!(
            Status::GitHub {
                current: "1.0.0".into(),
                available: Some("1.1.0".into()),
            }
            .into_json(),
            json!({"channel":"github","current":"1.0.0","available":"1.1.0"})
        );
        assert_eq!(
            Status::Nix {
                current: "1.0.0".into(),
                input: Some("store".into()),
                managed: true,
            }
            .into_json(),
            json!({"channel":"nix","current":"1.0.0","input":"store","managed":true})
        );
    }
}
