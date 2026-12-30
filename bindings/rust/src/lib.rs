//! Synchronous binding for the signed helper in a macOS application bundle.
//! Run off the UI thread. Only quit on Outcome::Restarting.
use std::{env, io, process::Command};

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Current,
    Available(String),
    Store,
    External,
    Restarting,
    Delegated,
}

pub enum Action {
    Check,
    Install(String),
    OpenStore,
}

pub fn update(repo: &str, pattern: &str, action: Action) -> io::Result<Outcome> {
    update_with_session(repo, pattern, action, None)
}

/// Supply a private per-operation directory. Read phase and create cancel there
/// before handoff. Keep the directory alive until the call returns.
pub fn update_with_session(
    repo: &str,
    pattern: &str,
    action: Action,
    session: Option<&std::path::Path>,
) -> io::Result<Outcome> {
    let helper = env::current_exe()?.with_file_name("mac-app-updater");
    let mut command = Command::new(helper);
    command.env_remove("APP_UPDATER_SESSION");
    if let Some(dir) = session {
        command.env("APP_UPDATER_SESSION", dir);
    }
    if matches!(action, Action::OpenStore) {
        command.arg("store");
    } else {
        let home = env::var_os("HOME").ok_or_else(|| io::Error::other("Missing home directory"))?;
        command
            .args([repo, pattern])
            .arg(std::path::PathBuf::from(home).join(".config/nix-app-store"));
        if let Action::Install(version) = &action {
            command.arg(version).arg(std::process::id().to_string());
        }
    }
    let output = command.output()?;
    if !output.status.success() {
        if let Ok(reply) = serde_json::from_slice::<serde_json::Value>(&output.stderr) {
            let kind = match reply["code"].as_str() {
                Some("request") => io::ErrorKind::InvalidInput,
                Some("transport") => io::ErrorKind::ConnectionAborted,
                Some("verification" | "changed") => io::ErrorKind::InvalidData,
                Some("managed") => io::ErrorKind::PermissionDenied,
                Some("cancelled") => io::ErrorKind::Interrupted,
                Some("handoff") => io::ErrorKind::WouldBlock,
                _ => io::ErrorKind::Other,
            };
            return Err(io::Error::new(
                kind,
                reply["error"]
                    .as_str()
                    .unwrap_or("Update failed")
                    .to_owned(),
            ));
        }
        return Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    if matches!(action, Action::OpenStore) {
        return Ok(Outcome::Delegated);
    }
    decode(&output.stdout, action)
}

fn decode(bytes: &[u8], action: Action) -> io::Result<Outcome> {
    let reply: serde_json::Value = serde_json::from_slice(bytes)?;
    let invalid = || io::Error::other("Unexpected updater response");
    match reply["channel"].as_str() {
        Some("github") => match (reply.get("available"), action) {
            (Some(serde_json::Value::String(v)), Action::Install(approved)) if *v == approved => {
                Ok(Outcome::Restarting)
            }
            (Some(serde_json::Value::String(v)), Action::Check) => {
                Ok(Outcome::Available(v.clone()))
            }
            (Some(serde_json::Value::Null), Action::Check) => Ok(Outcome::Current),
            _ => Err(invalid()),
        },
        Some("nix") if matches!(action, Action::Check) => {
            if reply["managed"] == true {
                Ok(Outcome::Store)
            } else {
                Ok(Outcome::External)
            }
        }
        _ => Err(invalid()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_matching_install_can_quit() {
        let reply = br#"{"channel":"github","available":"2.0.0"}"#;
        assert_eq!(
            decode(reply, Action::Check).unwrap(),
            Outcome::Available("2.0.0".into())
        );
        assert!(decode(reply, Action::Install("1.0.0".into())).is_err());
        assert_eq!(
            decode(reply, Action::Install("2.0.0".into())).unwrap(),
            Outcome::Restarting
        );
        assert!(decode(br#"{"channel":"github"}"#, Action::Check).is_err());
        assert_eq!(
            decode(br#"{"channel":"nix","managed":true}"#, Action::Check).unwrap(),
            Outcome::Store
        );
    }
}
